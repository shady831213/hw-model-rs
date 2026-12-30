use hw_model_pipeline::{Route, RunError, Stage, StagePorts, StepOutcome, StepResult};
#[derive(Default)]
pub(super) struct Context {
    pub deliveries: Vec<(usize, String)>,
    pub attempts: Vec<usize>,
    pub source_calls: usize,
    pub released: bool,
}

#[derive(Debug)]
pub(super) struct Request {
    pub target: usize,
    pub payload: String,
}
pub(super) fn request(target: usize) -> Request {
    Request {
        target,
        payload: "owned payload".into(),
    }
}
pub(super) struct Source;
impl StagePorts for Source {
    type Input = Request;
    type Output = Request;
    type Error = &'static str;
}

impl Stage<Context> for Source {
    fn step(
        &mut self,
        context: &mut Context,
        state: &mut Option<Self::Input>,
    ) -> StepOutcome<Request, Self::Error> {
        let Some(value) = state.take() else {
            return StepOutcome::InProgress;
        };
        context.source_calls += 1;
        StepOutcome::Complete(Ok(value))
    }
}
pub(super) enum Behavior {
    Complete,
    Stall,
    Progress,
    Error,
    StallOnce,
}
pub(super) struct Destination {
    pub id: usize,
    pub behavior: Behavior,
    pub pending: (Option<Request>, bool),
}

impl Destination {
    pub(super) const fn new(id: usize) -> Self {
        Self {
            id,
            behavior: Behavior::Complete,
            pending: (None, false),
        }
    }
}

impl StagePorts for Destination {
    type Input = Request;
    type Output = ();
    type Error = &'static str;
}

impl Stage<Context> for Destination {
    fn step(
        &mut self,
        context: &mut Context,
        input: &mut Option<Self::Input>,
    ) -> StepOutcome<(), Self::Error> {
        if self.pending.0.is_none() {
            self.pending = (input.take(), false);
        }
        if self.pending.0.is_none() {
            return StepOutcome::InProgress;
        }
        let state = &mut self.pending;
        context.attempts.push(self.id);
        match self.behavior {
            Behavior::Stall if !context.released => return StepOutcome::InProgress,
            Behavior::Progress if !state.1 => {
                if let Some(value) = &mut state.0 {
                    value.payload.push_str(" advanced");
                }
                state.1 = true;
                return StepOutcome::InProgress;
            }
            Behavior::Error => {
                state.0 = None;
                return StepOutcome::Complete(Err("destination failed"));
            }
            Behavior::StallOnce => {
                self.behavior = Behavior::Complete;
                return StepOutcome::InProgress;
            }
            Behavior::Complete | Behavior::Stall | Behavior::Progress => {}
        }
        let Some(value) = state.0.take() else {
            return StepOutcome::InProgress;
        };
        context.deliveries.push((self.id, value.payload));
        StepOutcome::Complete(Ok(()))
    }
}
pub(super) enum Routing {
    Accept,
    Reject,
}

impl Route<Request, &'static str> for Routing {
    fn target(&mut self, input: &Request) -> Result<usize, &'static str> {
        match self {
            Self::Accept => Ok(input.target),
            Self::Reject => Err("route failed"),
        }
    }
}
pub(super) fn finish<S: Stage<Context>>(
    hardware: &mut S,
    state: &mut hw_model_pipeline::Operation<S, Context>,
    context: &mut Context,
) -> StepResult<S::Output, S::Error> {
    for _ in 0..100 {
        match state.step(hardware, context) {
            Ok(StepOutcome::InProgress) => {}
            terminal => return terminal,
        }
    }
    Err(RunError::BudgetExhausted)
}
