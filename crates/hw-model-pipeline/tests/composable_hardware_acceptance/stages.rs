use std::convert::Infallible;

use hw_model_pipeline::{Stage, StagePorts, StepOutcome};

#[derive(Debug)]
pub struct Request {
    pub id: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
pub struct Decoded {
    id: u64,
    bytes: Vec<u8>,
}

#[derive(Debug)]
pub struct Executed {
    id: u64,
    result: Result<Vec<u8>, Overflow>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Response {
    pub id: u64,
    pub result: Result<u32, Overflow>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Overflow;

#[derive(Clone, Debug, Default)]
pub struct Environment {
    pub writable: bool,
    pub accepted: Vec<u64>,
    pub executed: Vec<u64>,
    pub responses: Vec<u64>,
}

#[derive(Debug)]
pub struct Decode;

#[derive(Debug)]
pub struct Compute {
    pub factor: u8,
}

#[derive(Debug)]
pub struct Publish;

impl StagePorts for Decode {
    type Input = Request;
    type Output = Decoded;
    type Error = Infallible;
}

impl Stage<Environment> for Decode {
    fn step(
        &mut self,
        environment: &mut Environment,
        state: &mut Option<Self::Input>,
    ) -> StepOutcome<Decoded, Infallible> {
        let Some(Request { id, bytes }) = state.take() else {
            return StepOutcome::InProgress;
        };
        environment.accepted.push(id);
        StepOutcome::Complete(Ok(Decoded { id, bytes }))
    }
}

impl StagePorts for Compute {
    type Input = Decoded;
    type Output = Executed;
    type Error = Infallible;
}

impl Stage<Environment> for Compute {
    fn step(
        &mut self,
        environment: &mut Environment,
        state: &mut Option<Self::Input>,
    ) -> StepOutcome<Executed, Infallible> {
        let Some(Decoded { id, bytes }) = state.take() else {
            return StepOutcome::InProgress;
        };
        environment.executed.push(id);
        let result = bytes
            .into_iter()
            .map(|byte| byte.checked_mul(self.factor).ok_or(Overflow))
            .collect();
        StepOutcome::Complete(Ok(Executed { id, result }))
    }
}

impl StagePorts for Publish {
    type Input = Executed;
    type Output = Response;
    type Error = Infallible;
}

impl Stage<Environment> for Publish {
    fn step(
        &mut self,
        environment: &mut Environment,
        state: &mut Option<Self::Input>,
    ) -> StepOutcome<Response, Infallible> {
        if !environment.writable {
            return StepOutcome::InProgress;
        }
        let Some(Executed { id, result }) = state.take() else {
            return StepOutcome::InProgress;
        };
        environment.responses.push(id);
        StepOutcome::Complete(Ok(Response {
            id,
            result: result.map(|bytes| bytes.into_iter().map(u32::from).sum()),
        }))
    }
}
