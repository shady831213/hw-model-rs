//! Guest-backed inbox for a resident node. A peer writes the word and can
//! read it back. The local guest registers a buffer once and sleeps on MSI-X.
#![forbid(unsafe_code)]
use hw_model_pipeline_ffi::{Fault, Model};
use hw_model_qemu_pcie::endpoint::{
    Acceptance, Access, Bar, Command, Completion, Device, Endpoint, Function, FunctionReset,
    Notifier, Resources,
};
use std::{cell::Cell, io, rc::Rc};
use tokio::sync::{mpsc, oneshot};
use transaction_model::{
    host::{Feedback, Host, Service},
    node::{Access as Request, Bank, Request as Operation},
};

type Return = oneshot::Sender<io::Result<Feedback>>;

/// Only this adapter knows that Inbox is backed by the guest. Never wait
/// for a QEMU callback on the session thread or borrow the node across it.
struct GuestMemory {
    requests: mpsc::Sender<(Request, Return)>,
    notify: Notifier,
}

impl Service<Request> for GuestMemory {
    type Response = Feedback;

    async fn call(&mut self, request: Request) -> io::Result<Feedback> {
        let (reply, result) = oneshot::channel();
        self.requests
            .send((request, reply))
            .await
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        self.notify.notify()?;
        result.await.map_err(|_| io::ErrorKind::BrokenPipe)?
    }
}

struct Registration {
    _node: Host,
    requests: mpsc::Receiver<(Request, Return)>,
    address: u64,
}

struct Inbox {
    link: String,
    registration: Option<Registration>,
    pending: Option<Return>,
    interrupt: bool,
    completed: u64,
    error: u32,
    notify: Notifier,
    device_completed: Rc<Cell<u64>>,
    // Optional test gate. Release only after observing an actual Retry.
    hold: bool,
    retries: u64,
}

impl Function for Inbox {
    fn read(&mut self, access: Access) -> Result<u64, Fault> {
        match (access.bar, access.offset, access.size) {
            (0, offset, 8) => Ok(offset),
            (5, 0, 8) => Ok(self.registration.as_ref().map_or(0, |r| r.address)),
            (5, 8, 8) => Ok(self.completed),
            (5, 16, 8) => {
                let closed = self
                    .registration
                    .as_ref()
                    .is_some_and(|r| r.requests.is_closed());
                Ok(if closed && self.error == 0 {
                    1 << 31
                } else {
                    self.error.into()
                })
            }
            (5, 24, 8) => Ok(self.retries),
            (5, 32, 8) => Ok(self.device_completed.get()),
            _ => Err(Fault::Rejected),
        }
    }

    fn write(&mut self, access: Access, value: u64) -> Result<(), Fault> {
        if (access.bar, access.offset, access.size) == (5, 24, 8)
            && self.hold
            && self.retries != 0
            && value == 1
        {
            self.hold = false;
            return self.notify.notify().map_err(|_| Fault::Fatal);
        }
        if (access.bar, access.offset, access.size) != (5, 0, 8)
            || self.registration.is_some()
            || !value.is_multiple_of(8)
        {
            return Err(Fault::Rejected);
        }
        // No peer is allowed to submit into an unregistered or reset inbox.
        // The worker does the actual connect/accept outside the BAR callback.
        let (tx, requests) = mpsc::channel(1);
        let node = Host::open_with_service(
            &self.link,
            GuestMemory {
                requests: tx,
                notify: self.notify.clone(),
            },
        )
        .map_err(|_| Fault::Fatal)?;
        self.registration = Some(Registration {
            _node: node,
            requests,
            address: value,
        });
        Ok(())
    }

    fn take_command(&mut self) -> Result<Option<Command>, Fault> {
        if std::mem::take(&mut self.interrupt) {
            return Ok(Some(Command::Msix { vector: 0 }));
        }
        let Some(reg) = &mut self.registration else {
            return Ok(None);
        };
        let address = reg.address;
        let Ok((request, reply)) = reg.requests.try_recv() else {
            return Ok(None);
        };
        if request.bank != Bank::Inbox || self.pending.is_some() {
            return Err(Fault::Fatal);
        }
        self.pending = Some(reply);
        let token = request.ticket;
        Ok(Some(match request.op {
            Operation::Write(value) => Command::Write {
                token,
                address,
                data: value.to_le_bytes().to_vec(),
            },
            Operation::Read(_) => Command::Read {
                token,
                address,
                size: 8,
            },
        }))
    }

    fn complete(&mut self, result: Completion<'_>) -> Result<Acceptance, Fault> {
        if self.hold {
            self.retries += 1;
            return Ok(Acceptance::Retry);
        }
        let (ticket, word) = match result {
            Completion::Read { token, result, .. } => (
                token,
                match result {
                    Ok(data) => Ok(Some(u64::from_le_bytes(
                        data.try_into().map_err(|_| Fault::Fatal)?,
                    ))),
                    Err(e) => Err(e),
                },
            ),
            Completion::Write { token, result, .. } => {
                self.interrupt = result.is_ok();
                (token, result.map(|()| None))
            }
        };
        let feedback = word.map(|data| Feedback { ticket, data }).map_err(|e| {
            self.error = e.0;
            io::Error::other(format!("guest transaction failed: {}", e.0))
        });
        self.pending
            .take()
            .ok_or(Fault::Fatal)?
            .send(feedback)
            .map_err(|_| Fault::Fatal)?;
        self.completed += 1;
        self.device_completed.set(self.device_completed.get() + 1);
        Ok(Acceptance::Accepted)
    }

    fn flr(&mut self) -> Option<&mut dyn FunctionReset> {
        // A connector can start a new session on the next registration.
        // A listener cannot reclaim the launcher's socket pathname.
        if self.link.starts_with("connect:") {
            Some(self)
        } else {
            None
        }
    }

    fn reset_idle(&mut self) -> Result<(), Fault> {
        // System reset still requires an idle, unregistered port.
        if self.registration.is_some() {
            return Err(Fault::Rejected);
        }
        Ok(())
    }
}

impl FunctionReset for Inbox {
    fn reset(&mut self, issued: Option<Completion<'_>>) -> Result<(), Fault> {
        if issued.is_some() != self.pending.is_some() {
            return Err(Fault::Fatal);
        }
        // The protocol has no cancellation frame. Closing the old connection
        // cancels the peer request, including any saved result. Host::drop
        // stops the producer without waiting for a QEMU reply. No old word
        // or IRQ may reach the next buffer lease.
        self.registration = None;
        self.pending = None;
        self.interrupt = false;
        self.completed = 0;
        self.error = 0;
        self.hold = false;
        self.retries = 0;
        Ok(())
    }
}

fn open(profile: &[u8]) -> Option<Model<Endpoint>> {
    let profile = std::str::from_utf8(profile).ok()?;
    let mut device = Device::new().ok()?;
    let device_completed = Rc::new(Cell::new(0));
    // One link per function, in PCI function order. All ports observe the
    // same device counter, while requests and buffer leases stay local.
    for spec in profile.split('|') {
        let link = spec.strip_prefix("hold:").unwrap_or(spec);
        let (role, path) = link.split_once(':')?;
        if !matches!(role, "listen" | "connect") || path.is_empty() {
            return None;
        }
        let resources = Resources::new()
            .bar(Bar::memory64(0, 8 << 30).prefetchable())
            .bar(Bar::memory32(5, 4096))
            .msix(2, 1)
            .dma(8, 8);
        device.add_function(resources, |notify| Inbox {
            link: link.to_owned(),
            registration: None,
            pending: None,
            interrupt: false,
            completed: 0,
            error: 0,
            notify,
            device_completed: device_completed.clone(),
            hold: spec != link,
            retries: 0,
        })?;
    }
    device.bind()
}

hw_model_pipeline_ffi::export_model!(Endpoint, open);
