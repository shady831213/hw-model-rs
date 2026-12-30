use hw_model_pipeline::{Stage, StagePorts, StepOutcome};

#[derive(Clone, Copy, Debug, Default)]
pub(super) enum Reply {
    #[default]
    Complete,
    InProgress,
    Failure,
}

impl Reply {
    const fn outcome(self, input: u32) -> StepOutcome<u32, Fault> {
        match self {
            Self::Complete => StepOutcome::Complete(Ok(input + 1)),
            Self::InProgress => StepOutcome::InProgress,
            Self::Failure => StepOutcome::Complete(Err(Fault)),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Fault;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Call {
    Prepare(u32),
    Effect(u32),
}

#[derive(Default)]
pub(super) struct Context {
    pub calls: Vec<Call>,
    pub effect_reply: Reply,
}

#[derive(Debug, Default)]
pub(super) struct Prepare {
    reply: Reply,
    pending: Option<u32>,
}

impl Prepare {
    pub(super) const fn new(reply: Reply) -> Self {
        Self {
            reply,
            pending: None,
        }
    }
}

impl StagePorts for Prepare {
    type Input = u32;
    type Output = u32;
    type Error = Fault;
}

impl Stage<Context> for Prepare {
    fn step(&mut self, context: &mut Context, input: &mut Option<u32>) -> StepOutcome<u32, Fault> {
        if self.pending.is_none() {
            self.pending = input.take();
        }
        let Some(value) = self.pending else {
            return StepOutcome::InProgress;
        };
        context.calls.push(Call::Prepare(value));
        let result = self.reply.outcome(value);
        if matches!(result, StepOutcome::Complete(_)) {
            self.pending = None;
        }
        result
    }
}

#[derive(Debug, Default)]
pub(super) struct Effect {
    pending: Option<u32>,
}

impl StagePorts for Effect {
    type Input = u32;
    type Output = u32;
    type Error = Fault;
}

impl Stage<Context> for Effect {
    fn step(&mut self, context: &mut Context, input: &mut Option<u32>) -> StepOutcome<u32, Fault> {
        if self.pending.is_none() {
            self.pending = input.take();
        }
        let Some(value) = self.pending else {
            return StepOutcome::InProgress;
        };
        context.calls.push(Call::Effect(value));
        let result = context.effect_reply.outcome(value);
        if matches!(result, StepOutcome::Complete(_)) {
            self.pending = None;
        }
        result
    }
}
