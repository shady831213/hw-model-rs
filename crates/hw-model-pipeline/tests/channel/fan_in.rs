//! A blocked peer branch must not prevent the ready branch from supplying its value.
use hw_model_pipeline::channel::{LinkError, Rx, Tx, channel};
use hw_model_pipeline::{
    Operation, Stage, StagePorts, StepExecutor, StepOutcome, arbitrate, fan_in,
};

enum Input {
    Local,
    Peer(Rx<u32>),
}

impl StagePorts for Input {
    type Input = ();
    type Output = u32;
    type Error = LinkError;
}

impl Stage<()> for Input {
    fn step(&mut self, w: &mut (), input: &mut Option<()>) -> StepOutcome<u32, LinkError> {
        match self {
            Self::Local => input
                .take()
                .map_or(StepOutcome::InProgress, |()| StepOutcome::Complete(Ok(19))),
            Self::Peer(rx) => rx.step(w, input),
        }
    }
}
struct Output(Tx<u32>);
impl StagePorts for Output {
    type Input = u32;
    type Output = u32;
    type Error = LinkError;
}

impl Stage<()> for Output {
    fn step(&mut self, w: &mut (), input: &mut Option<u32>) -> StepOutcome<u32, LinkError> {
        let Some(value) = input.take() else {
            return StepOutcome::InProgress;
        };
        if value == 19 {
            // Completing the local branch supplies the awaited peer input.
            let mut reply = Some(29);
            assert_eq!(self.0.step(w, &mut reply), StepOutcome::Complete(Ok(())));
        } else {
            assert_eq!(value, 29);
        }
        StepOutcome::Complete(Ok(value))
    }
}

#[test]
fn a_stalled_branch_does_not_stop_a_runnable_sibling() {
    let (tx, rx) = channel(0);
    let mut graph = fan_in(
        [Input::Local, Input::Peer(rx)],
        arbitrate(|values| Ok(values.iter().position(Option::is_some))),
        Output(tx),
    );
    let mut op = Operation::new(vec![(), ()]);
    assert_eq!(
        StepExecutor.step(&mut graph, &mut op, &mut ()).unwrap(),
        StepOutcome::InProgress
    );
    // No external peer event follows. The native FanIn must run its local branch.
    for _ in 0..16 {
        if let StepOutcome::Complete(done) =
            StepExecutor.step(&mut graph, &mut op, &mut ()).unwrap()
        {
            assert_eq!(done.unwrap(), vec![(0, 19), (0, 29)]);
            return;
        }
    }
    panic!("the positive control failed to progress without external input");
}
