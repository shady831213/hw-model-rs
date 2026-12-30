//! Host-side I/O on Tokio. [`Port`] runs a request/response [`Service`].
//! [`framed`] transports fixed-size messages over a duplex byte stream.
//! The caller owns the runtime, protocol and clock.
#![forbid(unsafe_code)]

mod service;
mod stream;

pub use service::{Port, Service};
pub use stream::{Reader, Writer, framed};
