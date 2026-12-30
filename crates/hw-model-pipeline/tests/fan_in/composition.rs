use super::{
    policy::Policy,
    sources::{Accept, Candidate, Context, Job, finish},
};
use hw_model_pipeline::{BranchError, Device, FanIn, Stage, StagePorts, StepOutcome, Then, device};
struct Inputs;
impl StagePorts for Inputs {
    type Input = ();
    type Output = Vec<()>;
    type Error = BranchError<&'static str>;
}

impl Stage<Context> for Inputs {
    fn step(
        &mut self,
        _: &mut Context,
        input: &mut Option<()>,
    ) -> StepOutcome<Self::Output, Self::Error> {
        let Some(()) = input.take() else {
            return StepOutcome::InProgress;
        };
        StepOutcome::Complete(Ok(vec![(); 3]))
    }
}
struct Next;
impl StagePorts for Next {
    type Input = Vec<(usize, Option<Job>)>;
    type Output = ();
    type Error = BranchError<&'static str>;
}

impl Stage<Context> for Next {
    fn step(
        &mut self,
        context: &mut Context,
        state: &mut Option<Self::Input>,
    ) -> StepOutcome<Self::Output, Self::Error> {
        let Some(receipts) = state.take() else {
            return StepOutcome::InProgress;
        };
        assert!(receipts.iter().all(|(_, job)| job.is_some()));
        context.updates += 1;
        StepOutcome::Complete(Ok(()))
    }
}
#[test]
fn external_driver_preserves_round_robin_across_finite_invocations() {
    // Given: each unit-input service composes one finite fan and receipt collection.
    let fan = FanIn::new(
        (0..3).map(Candidate).collect(),
        Policy::RoundRobin(1),
        Accept::new(super::sources::Behavior::Normal),
    );
    let mut driver = device(Then::new(Inputs, Then::new(fan, Next)));
    let mut context = Context::with_jobs(&[0, 1, 2]);
    // When: the external driver advances until three finite invocations finish.
    for _ in 0..100 {
        assert_eq!(driver.step(&mut context), Ok(StepOutcome::InProgress));
        if context.updates == 3 {
            break;
        }
    }
    // Then: only one acceptance per invocation and hardware policy position survives.
    assert_eq!(context.updates, 3);
    assert_eq!(context.accepted, [1, 2, 0]);
}

struct Identity;
impl StagePorts for Identity {
    type Input = Option<usize>;
    type Output = Option<usize>;
    type Error = &'static str;
}

impl Stage<Context> for Identity {
    fn step(
        &mut self,
        _: &mut Context,
        state: &mut Option<Self::Input>,
    ) -> StepOutcome<Self::Output, Self::Error> {
        state.take().map_or(StepOutcome::InProgress, |value| {
            StepOutcome::Complete(Ok(value))
        })
    }
}
#[test]
fn composed_sources_finish_before_candidate_values_reach_policy() {
    // Given: each source has two value-producing stages.
    let mut hardware = FanIn::new(
        (0..2).map(|i| Then::new(Candidate(i), Identity)).collect(),
        Policy::Fixed,
        Accept::new(super::sources::Behavior::Normal),
    );
    let mut state = hw_model_pipeline::Operation::new(vec![(); 2]);
    let mut context = Context::with_jobs(&[1]);
    // When: the first input/plan/output sweep has no completed composite sources yet.
    for _ in 0..3 {
        assert_eq!(
            state.step(&mut hardware, &mut context),
            Ok(StepOutcome::InProgress)
        );
    }
    assert_eq!(context.observed, [0, 1]);
    assert_eq!(context.accepted, []);
    let result = finish(&mut hardware, &mut state, &mut context);
    // Then: composed source boundaries are preserved before acceptance.
    assert!(matches!(result, Ok(StepOutcome::Complete(Ok(_)))));
    assert_eq!(context.accepted, [1]);
    assert_eq!(context.observed, [0, 1]);
}
