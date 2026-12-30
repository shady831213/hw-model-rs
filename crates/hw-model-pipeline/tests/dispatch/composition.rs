use super::fixtures::{Context, Destination, Routing, Source, finish, request};
use hw_model_pipeline::{BranchError, Dispatch, FanOut, Stage, StagePorts, StepOutcome, Then};
struct Count;
impl StagePorts for Count {
    type Input = Vec<(usize, ())>;
    type Output = usize;
    type Error = BranchError<&'static str>;
}

impl Stage<Context> for Count {
    fn step(
        &mut self,
        _: &mut Context,
        state: &mut Option<Self::Input>,
    ) -> StepOutcome<usize, Self::Error> {
        state.take().map_or(StepOutcome::InProgress, |items| {
            StepOutcome::Complete(Ok(items.len()))
        })
    }
}
#[test]
fn then_consumes_dispatch_receipts_after_a_separate_boundary() {
    // Given: a routed fan followed by an application receipt reducer.
    let fan = FanOut::new(
        Source,
        Dispatch::new(Routing::Accept),
        vec![Destination::new(0)],
    );
    let mut hardware = Then::new(fan, Count);
    let mut state = hw_model_pipeline::Operation::new(request(0));
    let mut context = Context::default();
    // When: delivery completes before downstream reduction.
    for _ in 0..3 {
        assert_eq!(
            state.step(&mut hardware, &mut context),
            Ok(StepOutcome::InProgress)
        );
    }
    assert_eq!(context.deliveries.len(), 1);
    let result = finish(&mut hardware, &mut state, &mut context);
    // Then: the reducer receives exactly the committed receipt.
    assert_eq!(result, Ok(StepOutcome::Complete(Ok(1))));
}
