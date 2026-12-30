//! Native and QEMU use the same event loop and the same model.
//! Only the worker owns model state. MMIO reads sample its last snapshot.
#![forbid(unsafe_code)]
mod wire;

use crate::node::{Access, Memory, Node, Snapshot};
pub use hw_model_host_io::Service;
use hw_model_host_io::{Port, framed};
use hw_model_pipeline::StepOutcome;
use std::{io, thread, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::{UnixListener, UnixStream},
    sync::{mpsc, oneshot, watch},
    time::{MissedTickBehavior, interval},
};

// Pace this test host independently of MMIO, traffic and memory latency.
const TICK_PERIOD: Duration = Duration::from_millis(1);

/// Memory completion returned to the node.
#[derive(Debug)]
pub struct Feedback {
    /// Ticket supplied by the node.
    pub ticket: u64,
    /// Value for reads, absent for writes.
    pub data: Option<u64>,
}

#[derive(Clone, Copy)]
/// Memory service used by the native host.
#[derive(Debug)]
pub enum Backend {
    /// Execute accesses immediately.
    Local,
    /// Wait this long before executing each access.
    Deferred(Duration),
}

struct MemoryService {
    memory: Memory,
    backend: Backend,
}

impl Service<Access> for MemoryService {
    type Response = Feedback;
    async fn call(&mut self, access: Access) -> io::Result<Feedback> {
        if let Backend::Deferred(delay) = self.backend {
            tokio::time::sleep(delay).await;
        }
        Ok(Feedback {
            ticket: access.ticket,
            data: self.memory.execute(access),
        })
    }
}

fn protocol(error: impl std::fmt::Debug) -> io::Error {
    io::Error::other(format!("node protocol error {error:?}"))
}

async fn run(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    mut starts: mpsc::Receiver<u64>,
    published: watch::Sender<Snapshot>,
    service: impl Service<Access, Response = Feedback>,
) -> io::Result<()> {
    let (mut rx, mut tx) = framed(stream, wire::encode, wire::decode);
    let mut memory = Port::spawn(service);
    let mut node = Node::default();
    let mut clock = interval(TICK_PERIOD);
    clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut eof = false;

    loop {
        tokio::select! {
            _ = clock.tick() => {
                let outcome = node.step().map_err(io::Error::other)?;
                if let StepOutcome::Complete(Err(error)) = outcome {
                    return Err(protocol(error));
                }
                memory.submit(|| node.take_access())?;
                tx.submit(|| node.take_output());
                let snapshot = node.snapshot();
                if *published.borrow() != snapshot {
                    published.send_replace(snapshot);
                }
            }
            cmd = starts.recv(), if !eof => match cmd {
                Some(seed) => node.start(seed).map_err(protocol)?,
                None => return Ok(()),
            },
            result = memory.recv(), if !memory.ready() => {
                let Feedback {ticket, data} = result?;
                node.finish(ticket, data).map_err(protocol)?;
            }
            frame = rx.recv(), if !eof && node.can_receive() => if let Some(frame) = frame? { node.receive(frame).map_err(protocol)? } else {
                starts.close();
                eof = true;
            },
            result = tx.flush(), if !tx.ready() => result?,
        }
        // The peer can close its write half while a received reply is still
        // moving through the pipeline. Keep ticking until local retirement.
        if eof {
            if node.awaiting_reply() || !starts.is_empty() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            if node.drained() && tx.ready() && memory.ready() {
                return Ok(());
            }
        }
    }
}

/// Handle to the worker that owns a node and its peer stream.
#[derive(Debug)]
pub struct Host {
    submits: mpsc::Sender<u64>,
    submitted: u64,
    view: watch::Receiver<Snapshot>,
    worker: Option<(oneshot::Sender<()>, thread::JoinHandle<()>)>,
}

impl Host {
    /// Server binds before returning. Neither accept nor peer I/O holds up a
    /// host callback. The launcher owns the socket's temporary directory.
    pub fn open(profile: &str, backend: Backend) -> io::Result<Self> {
        Self::open_with_service(
            profile,
            MemoryService {
                memory: Memory::default(),
                backend,
            },
        )
    }

    /// Inject a real or simulated memory service at assembly time.
    pub fn open_with_service(
        profile: &str,
        service: impl Service<Access, Response = Feedback>,
    ) -> io::Result<Self> {
        let (role, path) = profile.split_once(':').ok_or(io::ErrorKind::InvalidInput)?;
        let listener = match role {
            "listen" => {
                let listener = std::os::unix::net::UnixListener::bind(path)?;
                listener.set_nonblocking(true)?;
                Some(listener)
            }
            "connect" => None,
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        let path = path.to_owned();
        let (submits, starts) = mpsc::channel(1);
        let (published, view) = watch::channel(Snapshot::default());
        let (stop, closed) = oneshot::channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let worker = thread::Builder::new()
            .name("resident-node".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let session = async move {
                        let stream = match listener {
                            Some(s) => UnixListener::from_std(s)?.accept().await?.0,
                            None => UnixStream::connect(path).await?,
                        };
                        run(stream, starts, published, service).await
                    };
                    tokio::select! {
                        _ = closed => {}
                        result = session => if let Err(e) = result {
                            eprintln!("resident link closed ({e})");
                        }
                    }
                });
            })?;
        Ok(Self {
            submits,
            submitted: 0,
            view,
            worker: Some((stop, worker)),
        })
    }

    /// Submit a command to the worker, leaving completion to the node.
    pub fn start(&mut self, seed: u64) -> io::Result<()> {
        if self.snapshot()?.busy {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.submits.try_send(seed).map_err(io::Error::other)?;
        self.submitted += 1;
        Ok(())
    }

    /// Read the latest published counters without driving a tick.
    pub fn snapshot(&self) -> io::Result<Snapshot> {
        self.view
            .has_changed()
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        let mut view = *self.view.borrow();
        // A queued command is busy even before its first worker visit.
        view.busy = view.completed < self.submitted;
        Ok(view)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Some((stop, worker)) = self.worker.take() {
            let _ = stop.send(());
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests;
