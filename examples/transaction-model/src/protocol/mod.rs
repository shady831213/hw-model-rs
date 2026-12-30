//! Protocol data and assembly. Request and return directions have separate custody.
mod initiator;
mod target;

use crate::{Destination, Error, Source};
use hw_model_pipeline::StepOutcome;
use hw_model_pipeline::channel::{LinkError, Rx, Tx, channel};
pub use initiator::{
    Connected, Initiator, InitiatorPort, ReceiveReply, ReplyReceiver, RequestSender, SendRequest,
};
pub use target::{ReplySender, RequestReceiver, Target};

/// A destination and tag supplied by the initiator.
pub type Word = (Destination, u64);

/// Physical ends of one duplex connection. Assembly moves them once; a model
/// bound to an initiator never receives either tuple.
pub type RequesterLink = (Tx<Request>, Rx<Reply>);
/// Target end of the same duplex link.
pub type ResponderLink = (Rx<Request>, Tx<Reply>);

#[derive(Debug)]
/// A word tagged with its originating source.
pub struct Request {
    source: Source,
    destination: Destination,
    tag: u64,
}
#[derive(Debug)]
/// Return token carrying the original source and tag.
pub struct Reply {
    source: Source,
    tag: u64,
}
impl Request {
    /// Target selected by the initiator.
    pub const fn destination(&self) -> Destination {
        self.destination
    }
    /// Owner of the request.
    pub const fn source(&self) -> Source {
        self.source
    }
    /// Identifier chosen by the owner.
    pub const fn tag(&self) -> u64 {
        self.tag
    }
    /// Consume the request and preserve its return identity.
    pub const fn into_reply(self) -> Reply {
        Reply {
            source: self.source,
            tag: self.tag,
        }
    }
}
impl Reply {
    /// Initiator entitled to collect this reply.
    pub const fn source(&self) -> Source {
        self.source
    }
    /// Identifier of the completed request.
    pub const fn tag(&self) -> u64 {
        self.tag
    }
}

/// A duplex connection has two independently backpressured directions.
pub fn link(capacity: usize) -> (RequesterLink, ResponderLink) {
    let (tx, target_rx) = channel(capacity);
    let (target_tx, rx) = channel(capacity);
    ((tx, rx), (target_rx, target_tx))
}

fn checked<T>(
    result: StepOutcome<T, LinkError>,
    valid: impl FnOnce(&T) -> bool,
) -> StepOutcome<T, Error> {
    match result {
        StepOutcome::InProgress => StepOutcome::InProgress,
        StepOutcome::Complete(Ok(value)) if valid(&value) => StepOutcome::Complete(Ok(value)),
        StepOutcome::Complete(_) => StepOutcome::Complete(Err(Error::Internal)),
    }
}
