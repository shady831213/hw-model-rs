//! Local target behavior shared by QEMU Y and the autonomous responders.
use crate::{
    Error,
    protocol::{Reply, Request},
};
use hw_model_pipeline::{Stage, StagePorts, StepOutcome};

/// A local target that immediately returns each request to its source.
#[derive(Debug)]
pub struct Echo;
impl StagePorts for Echo {
    type Input = Request;
    type Output = Reply;
    type Error = Error;
}

impl<C> Stage<C> for Echo {
    fn step(&mut self, _: &mut C, input: &mut Option<Request>) -> StepOutcome<Reply, Error> {
        input.take().map_or(StepOutcome::InProgress, |request| {
            StepOutcome::Complete(Ok(request.into_reply()))
        })
    }
}
