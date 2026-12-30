//! Serialized host callbacks into a pipeline model. No bus, wire format, or device map.
#![deny(unsafe_code)]
mod binding;
#[allow(unsafe_code)]
pub mod ffi;
pub use binding::{Binding, Model, WireBytes};
use hw_model_pipeline::{ImmediateExecutor, Operation, Stage, StepOutcome};
use std::num::NonZeroUsize;

/// Whether an event can be retried on the same session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Input rejected before commit. A later call is allowed.
    Rejected,
    /// Work may already have committed. Only closing is safe.
    Fatal,
}

/// One bounded host callback. Return an external effect to the host before
/// waiting for its reply. A handler may retain a run across several calls.
pub trait Handler {
    /// One request from the host.
    type Event;
    /// One synchronous response to the host.
    type Reply;

    /// Process one event within the supplied step budget. A custom handler
    /// must enforce this bound itself and return control for external work.
    /// Return [`Fault::Rejected`] only when retrying cannot repeat an effect.
    fn handle(&mut self, event: Self::Event, budget: NonZeroUsize) -> Result<Self::Reply, Fault>;
}

/// A finite pipeline uses one native operation per event.
impl<M: Stage<(), Error = Fault>> Handler for M {
    type Event = M::Input;
    type Reply = M::Output;

    fn handle(&mut self, event: M::Input, budget: NonZeroUsize) -> Result<M::Output, Fault> {
        match ImmediateExecutor::new(budget).run(self, &mut Operation::new(event), &mut ()) {
            Ok(StepOutcome::Complete(result)) => result,
            _ => Err(Fault::Fatal),
        }
    }
}

/// One serialized model instance with a per-call budget and latched failure.
#[derive(Debug)]
pub struct Session<M> {
    model: M,
    budget: NonZeroUsize,
    failed: bool,
}

impl<M: Handler> Session<M> {
    /// Create a live session with a nonzero budget for each call.
    pub const fn new(model: M, budget: NonZeroUsize) -> Self {
        Self {
            model,
            budget,
            failed: false,
        }
    }

    /// Dispatch one event, refusing further calls after a fatal error.
    /// This Rust API propagates handler panics. The exported C entry points
    /// catch unwinding panics at the plugin boundary.
    pub fn call(&mut self, event: M::Event) -> Result<M::Reply, Fault> {
        if self.failed {
            return Err(Fault::Fatal);
        }
        let result = self.model.handle(event, self.budget);
        self.failed = matches!(result, Err(Fault::Fatal));
        result
    }
}

type Dispatch<B> = Box<dyn FnMut(<B as Binding>::Event) -> Result<<B as Binding>::Reply, Fault>>;
