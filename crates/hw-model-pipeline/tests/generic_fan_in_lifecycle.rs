//! Retained owned values and child failures during gathering.
use hw_model_pipeline::{
    BranchError, FanIn, FanPlan, FanPolicy, RunError, Stage, StagePorts, StepOutcome,
};
#[derive(Default)]
struct Context {
    consumed: Vec<u8>,
    released: bool,
    outputs: usize,
}
struct Owned(String);
struct Source(u8, SourceState);
enum SourceState {
    New,
    Waiting(Owned),
    Done,
}

impl StagePorts for Source {
    type Input = ();
    type Output = Owned;
    type Error = u8;
}

impl Stage<Context> for Source {
    fn step(&mut self, context: &mut Context, input: &mut Option<()>) -> StepOutcome<Owned, u8> {
        if matches!(self.1, SourceState::Done) {
            let Some(()) = input.take() else {
                return StepOutcome::InProgress;
            };
            self.1 = SourceState::New;
        }
        let state = &mut self.1;
        match std::mem::replace(state, SourceState::Done) {
            SourceState::New => {
                context.consumed.push(self.0);
                match self.0 {
                    0 => StepOutcome::Complete(Ok(Owned("first".into()))),
                    1 => {
                        *state = SourceState::Waiting(Owned("second".into()));
                        StepOutcome::InProgress
                    }
                    2 => StepOutcome::Complete(Err(42)),
                    _ => {
                        *state = SourceState::Waiting(Owned("resumed".into()));
                        StepOutcome::InProgress
                    }
                }
            }
            SourceState::Waiting(value) => {
                if context.released {
                    StepOutcome::Complete(Ok(value))
                } else {
                    *state = SourceState::Waiting(value);
                    StepOutcome::InProgress
                }
            }
            SourceState::Done => StepOutcome::InProgress,
        }
    }
}
struct Gather {
    fail: bool,
}

impl FanPolicy<Owned, String, u8> for Gather {
    fn plan(&mut self, values: &[Option<Owned>], _: &[bool]) -> Result<FanPlan, u8> {
        if values.iter().any(Option::is_none) {
            return Ok(FanPlan::default());
        }
        Ok(FanPlan {
            inputs: (0..values.len()).collect(),
            outputs: vec![0],
        })
    }
    fn route(&mut self, values: Vec<Owned>) -> Result<Vec<String>, u8> {
        if self.fail {
            Err(19)
        } else {
            Ok(vec![values.into_iter().map(|v| v.0).collect()])
        }
    }
}
struct Sink;
impl StagePorts for Sink {
    type Input = String;
    type Output = String;
    type Error = u8;
}

impl Stage<Context> for Sink {
    fn step(
        &mut self,
        context: &mut Context,
        state: &mut Option<Self::Input>,
    ) -> StepOutcome<String, u8> {
        let Some(value) = state.take() else {
            return StepOutcome::InProgress;
        };
        context.outputs += 1;
        StepOutcome::Complete(Ok(value))
    }
}
#[test]
fn partial_gather_keeps_owned_results_across_incomplete_inputs() {
    // Given: a non-Clone completed value and a delayed peer.
    let mut hardware = FanIn::new(
        vec![Source(0, SourceState::Done), Source(1, SourceState::Done)],
        Gather { fail: false },
        Sink,
    );
    let mut state = hw_model_pipeline::Operation::new(vec![(); 2]);
    let mut context = Context::default();
    for _ in 0..6 {
        assert!(matches!(
            state.step(&mut hardware, &mut context),
            Ok(StepOutcome::InProgress)
        ));
    }
    // When: the delayed source becomes runnable.
    context.released = true;
    assert!(matches!(
        state.step(&mut hardware, &mut context),
        Ok(StepOutcome::InProgress)
    ));
    assert!(matches!(
        state.step(&mut hardware, &mut context),
        Ok(StepOutcome::InProgress)
    ));
    let result = state.step(&mut hardware, &mut context);
    // Then: both original owned values reach reduction without source replay.
    assert_eq!(
        result,
        Ok(StepOutcome::Complete(Ok(vec![(0, "firstsecond".into())])))
    );
    assert_eq!(context.consumed, [0, 1]);
    assert_eq!(context.outputs, 1);
}
#[test]
fn reducer_failure_terminalizes_without_output_effects() {
    // Given: reduction rejects a completed source value.
    let mut hardware = FanIn::new(
        vec![Source(0, SourceState::Done)],
        Gather { fail: true },
        Sink,
    );
    let mut state = hw_model_pipeline::Operation::new(vec![()]);
    let mut context = Context::default();
    assert!(matches!(
        state.step(&mut hardware, &mut context),
        Ok(StepOutcome::InProgress)
    ));
    // When: the validated selection is reduced.
    let result = state.step(&mut hardware, &mut context);
    // Then: the error is returned once and output hardware remains untouched.
    assert_eq!(
        result,
        Ok(StepOutcome::Complete(Err(BranchError::Application(19))))
    );
    assert_eq!(context.outputs, 0);
    assert!(state.is_complete());
    assert_eq!(
        state.step(&mut hardware, &mut context),
        Err(RunError::Exhausted)
    );
}
#[test]
fn only_terminal_failure_stops_later_input_admission() {
    // Given: a completed branch precedes a failing source and a later source.
    for (id, expected) in [
        (
            2,
            Ok(StepOutcome::Complete(Err(BranchError::Application(42)))),
        ),
        (3, Ok(StepOutcome::InProgress)),
    ] {
        let mut hardware = FanIn::new(
            vec![
                Source(0, SourceState::Done),
                Source(id, SourceState::Done),
                Source(1, SourceState::Done),
            ],
            Gather { fail: false },
            Sink,
        );
        let mut state = hw_model_pipeline::Operation::new(vec![(); 3]);
        let mut context = Context::default();
        // When: the input sweep encounters a failing or stalled child.
        let result = state.step(&mut hardware, &mut context);
        // Then: a stall lets the peer accept its input during this sweep.
        assert_eq!(result, expected);
        if id == 2 {
            assert_eq!(context.consumed, [0, id]);
        } else {
            assert_eq!(context.consumed, [0, id, 1]);
        }
        assert_eq!(context.outputs, 0);
        assert_eq!(state.is_complete(), id == 2);
        if id == 3 {
            context.released = true;
            let mut completed = false;
            for _ in 0..16 {
                if let Ok(StepOutcome::Complete(result)) = state.step(&mut hardware, &mut context) {
                    assert_eq!(result, Ok(vec![(0, "firstresumedsecond".to_owned())]));
                    completed = true;
                    break;
                }
            }
            assert!(completed);
            assert_eq!(context.consumed, [0, 3, 1]);
            assert_eq!(context.outputs, 1);
        }
    }
}
