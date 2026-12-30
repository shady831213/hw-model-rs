//! Check acceptance and exhaustion across one host callback.
use hw_model_pipeline::{Stage, StagePorts, StepOutcome};
use hw_model_pipeline_ffi::{Fault, Session};
use std::{cell::Cell, num::NonZeroUsize};

// A device with no BAR map: prove the host neither predicts admission nor
// replays an accepted input when it cannot complete a synchronous operation.
struct Delayed<'a> {
    accepts: &'a Cell<u32>,
}

impl StagePorts for Delayed<'_> {
    type Input = &'static str;
    type Output = usize;
    type Error = Fault;
}

impl Stage<()> for Delayed<'_> {
    fn step(&mut self, (): &mut (), input: &mut Option<Self::Input>) -> StepOutcome<usize, Fault> {
        if input.take().is_some() {
            self.accepts.set(self.accepts.get() + 1);
            StepOutcome::InProgress
        } else {
            StepOutcome::Complete(Ok(42))
        }
    }
}

#[test]
fn native_continuation_and_exhaustion_have_distinct_results() {
    for (budget, expected) in [(2, Ok(42)), (1, Err(Fault::Fatal))] {
        let count = Cell::new(0);
        let mut session = Session::new(
            Delayed { accepts: &count },
            NonZeroUsize::new(budget).unwrap(),
        );
        assert_eq!(session.call("start"), expected);
        if expected.is_err() {
            assert_eq!(session.call("again"), Err(Fault::Fatal));
        }
        assert_eq!(count.get(), 1);
    }
}
