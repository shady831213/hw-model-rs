//! One Linux eventfd per device. The mask carries identity, the counter only
//! makes the QEMU main loop runnable. Neither advances a model clock.
use super::{Adapter, Endpoint, Fault, Function, Resources, State, wire};
use hw_model_pipeline_ffi::{Handler, Model, Session};
use rustix::event::{EventfdFlags, eventfd};
use rustix::io::{Errno, retry_on_intr, write};
use std::io;
use std::num::NonZeroUsize;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

const FUNCTIONS: usize = 8;
pub(super) const LAYOUT: usize = 8 + FUNCTIONS * 88;

#[derive(Debug)]
struct Ready {
    fd: OwnedFd,
    mask: AtomicU32,
}

/// Cloneable notification for one function. Publish work *before* notifying.
///
/// Multiple notifications may merge. A pending result takes precedence over
/// the next command. After Retry, notify again when the result can be accepted.
#[derive(Clone, Debug)]
pub struct Notifier {
    ready: Arc<Ready>,
    bit: u32,
}

impl Notifier {
    /// Mark this function ready and wake the host on the first pending bit.
    pub fn notify(&self) -> io::Result<()> {
        // The host clears the fd BEFORE swapping the mask. Concurrent work
        // either joins that batch or sets a fresh edge for the next one.
        if self.ready.mask.fetch_or(self.bit, Ordering::Release) == 0 {
            match retry_on_intr(|| write(&self.ready.fd, &1u64.to_ne_bytes())) {
                Ok(_) | Err(Errno::AGAIN) => (),
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}

/// The static functions of one conventional PCI device in a single session.
///
/// Factories can capture the same hardware. Only Notifier needs to be shared
/// with a background producer. The functions themselves need not be Send.
pub struct Device {
    ready: Arc<Ready>,
    functions: Vec<Adapter>,
}

impl std::fmt::Debug for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Device")
            .field("functions", &self.functions.len())
            .finish_non_exhaustive()
    }
}

impl Device {
    /// Create an empty device and its nonblocking Linux event descriptor.
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            ready: Arc::new(Ready {
                fd: eventfd(0, EventfdFlags::NONBLOCK | EventfdFlags::CLOEXEC)?,
                mask: AtomicU32::new(0),
            }),
            functions: Vec::new(),
        })
    }

    /// Allocate the next function (0..=7). Invalid layouts and excess
    /// functions are rejected before the factory runs.
    pub fn add_function<F: Function + 'static>(
        &mut self,
        resources: Resources,
        make: impl FnOnce(Notifier) -> F,
    ) -> Option<()> {
        let index = self.functions.len();
        if index >= FUNCTIONS {
            return None;
        }
        resources.encode()?;
        let notify = Notifier {
            ready: self.ready.clone(),
            bit: 1 << index,
        };
        self.functions.push(Adapter {
            function: Box::new(make(notify)),
            resources,
            generation: 0,
            state: State::Idle,
        });
        Some(())
    }

    /// Freeze the resource map. The descriptor is borrowed until session close.
    pub fn bind(self) -> Option<Model<Endpoint>> {
        if self.functions.is_empty() {
            return None;
        }
        let mut bytes = [0; LAYOUT];
        bytes[..4].copy_from_slice(&u32::try_from(self.functions.len()).ok()?.to_ne_bytes());
        bytes[4..8].copy_from_slice(&self.ready.fd.as_raw_fd().to_ne_bytes());
        for (chunk, port) in bytes[8..].chunks_exact_mut(88).zip(&self.functions) {
            chunk.copy_from_slice(&port.resources.encode()?);
        }
        Some(Model::new(bytes, Session::new(self, NonZeroUsize::MIN)))
    }
}

impl Handler for Device {
    type Event = wire::Request;
    type Reply = wire::Reply;

    fn handle(&mut self, request: Self::Event, _: NonZeroUsize) -> Result<Self::Reply, Fault> {
        match request {
            wire::Request::Ready => Ok(wire::Reply::Mask(
                self.ready.mask.swap(0, Ordering::Acquire),
            )),
            wire::Request::FlrMask => {
                let mut mask = 0;
                for (index, port) in self.functions.iter_mut().enumerate() {
                    if port.function.flr().is_some() {
                        mask |= 1 << index;
                    }
                }
                Ok(wire::Reply::Mask(mask))
            }
            wire::Request::Function {
                index,
                generation,
                event,
            } => {
                let port = self
                    .functions
                    .get_mut(index as usize)
                    .ok_or(Fault::Rejected)?;
                if generation != port.generation {
                    return Err(Fault::Rejected);
                }
                port.handle(event)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_merge_and_rearm_across_the_read_swap_boundary() {
        let mut dev = Device::new().unwrap();
        let port = |bit| Notifier {
            ready: dev.ready.clone(),
            bit,
        };
        let a = port(1);
        let b = port(2);
        let drain = || {
            let mut count = [0; 8];
            rustix::io::read(&a.ready.fd, &mut count).map(|_| u64::from_ne_bytes(count))
        };
        let mut mask = || match dev.handle(wire::Request::Ready, NonZeroUsize::MIN).unwrap() {
            wire::Reply::Mask(mask) => mask,
            _ => panic!("expected a ready mask"),
        };
        a.notify().unwrap();
        a.notify().unwrap();
        assert_eq!(drain(), Ok(1));
        b.notify().unwrap(); // After fd read and before mask swap.
        assert_eq!(mask(), 3);
        assert_eq!(drain(), Err(Errno::AGAIN));
        b.notify().unwrap();
        assert_eq!(drain(), Ok(1));
        assert_eq!(mask(), 2);
        assert_eq!(mask(), 0);
    }
}
