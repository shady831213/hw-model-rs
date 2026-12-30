#![expect(
    clippy::redundant_pub_crate,
    reason = "Expose helpers only to the parent test or executable"
)]
use hw_model_pipeline::{ImmediateExecutor, Operation, StepOutcome};
use transaction_model::callback::{
    Event, MAX_CALLBACK_STEPS, Report, Status,
    bounded::{BoundedModel, Call, CallError},
};

// External test host: no private device access or second progress loop.
#[derive(Default)]
pub(super) struct Host(BoundedModel);

impl Host {
    pub(super) fn call(&mut self, call: Call) -> Result<Report, CallError> {
        match ImmediateExecutor::new(MAX_CALLBACK_STEPS)
            .run(&mut self.0, &mut Operation::new(call), &mut ())
            .unwrap()
        {
            StepOutcome::Complete(result) => result,
            StepOutcome::InProgress => panic!("callback did not complete"),
        }
    }
    pub(super) fn dispatch(
        &mut self,
        event: Event,
        read_slot: bool,
    ) -> Result<Option<u64>, CallError> {
        self.call(Call::Dispatch { event, read_slot })
            .map(|report| report.read)
    }
    pub(super) fn status(&mut self) -> Status {
        self.call(Call::Status).unwrap().status
    }
}
