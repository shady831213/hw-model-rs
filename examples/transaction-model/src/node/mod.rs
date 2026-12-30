//! One resident node. There are no sockets, clocks, threads or QEMU calls here.
//! An initiator can be idle while its target continues to serve the other node.
#![forbid(unsafe_code)]
mod devices;
mod generator;

use generator::CommandPort;
use hw_model_pipeline::channel::LinkError;
use hw_model_pipeline::{BoxedDevice, Device, StepResult, device};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// One peer memory operation.
pub enum Request {
    /// Store a word without a reply.
    Write(u64), // posted
    /// Read a word and echo the supplied tag.
    Read(u64), // tag
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Response to a peer read.
pub struct Reply {
    /// Tag of the original read.
    pub tag: u64,
    /// Word returned by the target.
    pub value: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Unit transferred by the peer adapter.
pub enum Frame {
    /// Operation for the receiving node.
    Request(Request),
    /// Completion for the receiving initiator.
    Reply(Reply),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Memory word selected by the target.
pub enum Bank {
    /// Private word for the local generator.
    Local,
    /// Word shared with the peer.
    Inbox,
}

/// The service ticket covers a single access, independently of the read tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    /// Unique identifier for the service call.
    pub ticket: u64,
    /// Selected memory word.
    pub bank: Bank,
    /// Action requested by the node.
    pub op: Request,
}

#[derive(Default)]
/// Two-word reference memory service.
#[derive(Debug)]
pub struct Memory {
    local: u64,
    inbox: u64,
}

impl Memory {
    /// Apply one operation and return data only for a read.
    pub const fn execute(&mut self, access: Access) -> Option<u64> {
        let word = match access.bank {
            Bank::Local => &mut self.local,
            Bank::Inbox => &mut self.inbox,
        };
        match access.op {
            Request::Read(_) => Some(*word),
            Request::Write(value) => {
                *word = value;
                None
            }
        }
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
/// Host-visible state of one node.
pub struct Snapshot {
    /// A local command is in progress.
    pub busy: bool,
    /// Number of finished local commands.
    pub completed: u64,
    /// Last value read from local memory.
    pub local: u64,
    /// Last value read back from the peer.
    pub remote: u64,
    /// Last value written by the peer.
    pub inbox: u64,
    /// Number of peer reads serviced.
    pub served: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Failures during admission or execution.
pub enum Error {
    /// The requested input slot is occupied.
    Busy,
    /// A reply does not match a published read.
    BadReply,
    /// Completion ticket or data shape does not match the issued access.
    BadFeedback,
    /// A channel endpoint was dropped.
    Disconnected,
    /// No more distinct read tags are available.
    TagOverflow,
    /// No more distinct memory tickets are available.
    TicketOverflow,
}

/// One slot, with ownership moving from device to adapter to device.
#[derive(Default, Clone, Copy)]
enum MemorySlot {
    #[default]
    Idle,
    Offered(Access),
    Issued(Access),
    Returned(Access, Option<u64>),
}

#[derive(Default)]
struct State {
    view: Snapshot,
    start: Option<u64>,
    outgoing: Option<Frame>,
    incoming: Option<Frame>,
    published_read: Option<u64>,
    target_work: usize,
    memory: MemorySlot,
    ticket: u64,
}

impl From<LinkError> for Error {
    fn from(_: LinkError) -> Self {
        Self::Disconnected
    }
}

/// A resident initiator and target sharing a memory service.
pub struct Node {
    state: State,
    hardware: BoxedDevice<State, Error>,
}

impl std::fmt::Debug for Node {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Node")
            .field("state", &self.snapshot())
            .finish_non_exhaustive()
    }
}

impl Default for Node {
    fn default() -> Self {
        let (dut, port) = devices::wire();
        let hardware = device(CommandPort::new(port)).and(dut).boxed();
        Self {
            state: State::default(),
            hardware,
        }
    }
}

impl Node {
    /// One external tick visits the command port and all network services,
    /// even while there is no local START. Check the snapshot for completion.
    pub fn step(&mut self) -> StepResult<(), Error> {
        self.hardware.step(&mut self.state)
    }

    /// Sample current state without advancing either direction.
    pub const fn snapshot(&self) -> Snapshot {
        self.state.view
    }

    /// Queue one local program seeded with a word.
    pub const fn start(&mut self, seed: u64) -> Result<(), Error> {
        if self.state.view.busy {
            return Err(Error::Busy);
        }
        self.state.view.busy = true;
        self.state.start = Some(seed);
        Ok(())
    }

    /// Local ownership only. Bytes handed to an adapter still have to drain
    /// there, and the peer must stop submitting before a system-wide drain.
    pub const fn drained(&self) -> bool {
        !self.state.view.busy && self.state.target_work == 0
    }

    /// Whether the input register can accept one frame.
    pub const fn can_receive(&self) -> bool {
        self.state.incoming.is_none()
    }

    /// A read left this node and its reply has yet to reach the input port.
    pub const fn awaiting_reply(&self) -> bool {
        self.state.published_read.is_some()
    }

    /// Accept one peer frame after checking space and any reply tag.
    pub fn receive(&mut self, frame: Frame) -> Result<(), Error> {
        if !self.can_receive() {
            return Err(Error::Busy);
        }
        if let Frame::Reply(reply) = frame {
            if self.state.published_read != Some(reply.tag) {
                return Err(Error::BadReply);
            }
            self.state.published_read = None;
        } else {
            self.state.target_work += 1;
        }
        self.state.incoming = Some(frame);
        Ok(())
    }

    /// Only call once the adapter owns space for one frame.
    pub fn take_output(&mut self) -> Option<Frame> {
        let frame = self.state.outgoing.take()?;
        match frame {
            Frame::Request(Request::Read(tag)) => self.state.published_read = Some(tag),
            Frame::Reply(_) => self.state.target_work -= 1,
            Frame::Request(Request::Write(_)) => {}
        }
        Some(frame)
    }

    /// Transferring the access to an adapter does not complete it.
    pub const fn take_access(&mut self) -> Option<Access> {
        let MemorySlot::Offered(access) = self.state.memory else {
            return None;
        };
        self.state.memory = MemorySlot::Issued(access);
        Some(access)
    }

    /// Return the outstanding memory access to the node.
    pub const fn finish(&mut self, ticket: u64, data: Option<u64>) -> Result<(), Error> {
        let MemorySlot::Issued(access) = self.state.memory else {
            return Err(Error::BadFeedback);
        };
        if ticket != access.ticket || matches!(access.op, Request::Read(_)) != data.is_some() {
            return Err(Error::BadFeedback);
        }
        self.state.memory = MemorySlot::Returned(access, data);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hw_model_pipeline::StepOutcome;

    #[test]
    fn identifier_overflow_is_a_device_failure_and_never_reuses_an_id() {
        for (completed, ticket, fault) in [
            (1 << 63, 0, Error::TagOverflow),
            (0, u64::MAX, Error::TicketOverflow),
        ] {
            let mut node = Node::default();
            node.state.view.completed = completed;
            node.state.ticket = ticket;
            node.start(42).unwrap();
            for _ in 0..8 {
                match node.step().unwrap() {
                    StepOutcome::InProgress => {}
                    StepOutcome::Complete(result) => {
                        assert_eq!(result, Err(fault));
                        break;
                    }
                }
            }
            assert!(node.hardware.is_stopped());
            assert_eq!(node.snapshot().completed, completed);
            assert_eq!(node.take_access(), None);
            assert_eq!(node.take_output(), None);
        }
    }
}
