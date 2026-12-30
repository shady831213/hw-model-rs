//! Transaction models for a 2×2 fabric and a pair of peer nodes.
#![forbid(unsafe_code)]

pub mod callback;
mod echo;
pub use echo::Echo;
pub mod fabric;
#[cfg(feature = "host")]
pub mod host;
pub mod node;
pub mod pattern;
pub mod protocol;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Initiator identity carried on both wires.
pub enum Source {
    /// First requester.
    A,
    /// Second requester.
    B,
}
impl Source {
    /// Index into per-initiator state.
    pub const fn lane(self) -> usize {
        match self {
            Self::A => 0,
            Self::B => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Target selected by a request.
pub enum Destination {
    /// First target, backed by DMA in the callback example.
    X,
    /// Second target, serviced locally.
    Y,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Failures reported by transaction devices.
pub enum Error {
    /// The required resource is occupied (source admission or callback/reset ownership).
    Busy,
    /// Duplicate live tag or feedback that does not name the active X read.
    Invalid,
    /// Structural fault, not a retryable host event.
    Internal,
}

/// Maximum number of live tags on each callback requester.
pub const CREDITS_PER_SOURCE: usize = 2;
