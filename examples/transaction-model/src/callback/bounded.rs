//! A host with a bounded output buffer may retry without consuming an event.
use super::{CallbackModel, Event, Phase, Report};
use crate::Error;
use hw_model_pipeline::{Stage, StagePorts, StepOutcome};

#[derive(Clone, Copy, Debug)]
/// An interaction with a host that supplies output capacity up front.
pub enum Call {
    /// Read counters without advancing the model.
    Status,
    /// Reset an idle model.
    Reset,
    /// Submit an event with space for zero or one read command.
    Dispatch {
        /// Proposed input.
        event: Event,
        /// Whether the host can accept one read command.
        read_slot: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Reasons a bounded callback can fail.
pub enum CallError {
    /// Retry the same event with more capacity. No device state changed.
    NoReadSlot,
    /// The device rejected the event or failed during execution.
    Device(Error),
}

impl From<Error> for CallError {
    fn from(error: Error) -> Self {
        Self::Device(error)
    }
}

#[derive(Default)]
/// Check command capacity before passing a new event to the model.
#[derive(Debug)]
pub struct BoundedModel(CallbackModel);

impl BoundedModel {
    /// Check before starting a separate host operation on this session.
    pub const fn has_pending_call(&self) -> bool {
        self.0.has_pending_call()
    }
}

impl StagePorts for BoundedModel {
    type Input = Call;
    type Output = Report;
    type Error = CallError;
}

impl Stage<()> for BoundedModel {
    fn step(&mut self, ctx: &mut (), input: &mut Option<Call>) -> StepOutcome<Report, CallError> {
        // Command space belongs to the next call. Check it only on admission.
        let offer = if self.has_pending_call() {
            None
        } else {
            input.take()
        };
        let mut call = match offer {
            Some(Call::Dispatch { event, read_slot }) => {
                if !read_slot && matches!(self.0.phase, Phase::Idle) {
                    if let Err(e) = self.0.top.validate(event) {
                        return StepOutcome::Complete(Err(e.into()));
                    }
                    if self.0.top.requires_read_slot(event) {
                        return StepOutcome::Complete(Err(CallError::NoReadSlot));
                    }
                }
                Some(super::Call::Dispatch(event))
            }
            Some(Call::Status) => Some(super::Call::Status),
            Some(Call::Reset) => Some(super::Call::Reset),
            None => None,
        };
        match self.0.step(ctx, &mut call) {
            StepOutcome::InProgress => StepOutcome::InProgress,
            StepOutcome::Complete(r) => StepOutcome::Complete(r.map_err(Into::into)),
        }
    }
}
