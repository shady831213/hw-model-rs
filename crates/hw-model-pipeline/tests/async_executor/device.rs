use super::{BackendFault, Context, ScriptedBackend, lock, poll_once};
use hw_model_pipeline::{
    AsyncExecutor, AsyncRunError, Device, RunError, Stage, StagePorts, StepOutcome, device,
};
use std::sync::atomic::Ordering;

struct Record(&'static str, bool);
impl StagePorts for Record {
    type Input = ();
    type Output = ();
    type Error = &'static str;
}

impl Stage<Context> for Record {
    fn step(&mut self, log: &mut Context, input: &mut Option<()>) -> StepOutcome<(), Self::Error> {
        assert_eq!(input.take(), Some(()));
        log.push(self.0);
        if self.1 {
            StepOutcome::Complete(Err(self.0))
        } else {
            StepOutcome::Complete(Ok(()))
        }
    }
}

#[tokio::test]
async fn cancelled_terminal_tick_does_not_replay_a_projected_pair() {
    let exec = AsyncExecutor::new(ScriptedBackend::configured(true, true, None));
    let pair = device(Record("a", false)).and(device(Record("b", true)));
    let mut dut = pair
        .on(|c: &mut Context| {
            c.push("select");
            c
        })
        .and(device(Record("c", true)))
        .boxed();
    assert!(poll_once(Box::pin(exec.drive(&mut dut)).as_mut()).is_pending());
    assert!(dut.is_stopped());
    assert_eq!(exec.drive(&mut dut).await, Err(AsyncRunError::Stage("b")));
    assert_eq!(
        exec.drive(&mut dut).await,
        Err(AsyncRunError::Run(RunError::Exhausted))
    );
    assert_eq!(*lock(&exec.backend().context), ["select", "a", "b"]);
    assert_eq!(exec.backend().interactions.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn after_lost_ack_regrouping_retains_the_fault_and_never_restarts_a_sibling() {
    let exec = AsyncExecutor::new(ScriptedBackend::failing(BackendFault::After));
    let mut fail = device(Record("x", true));
    assert_eq!(
        exec.drive(&mut fail).await,
        Err(AsyncRunError::BackendInteraction(BackendFault::After))
    );
    let mut dut = device(Record("new", false)).and(&mut fail);
    let mut log = vec![];
    assert_eq!(dut.step(&mut log), Ok(StepOutcome::Complete(Err("x"))));
    assert_eq!(dut.step(&mut log), Err(RunError::Exhausted));
    assert!(log.is_empty());
    assert_eq!(fail.step(&mut log), Err(RunError::Exhausted));
    assert_eq!(*lock(&exec.backend().context), ["x"]);
}

struct TwoSteps(bool);
impl StagePorts for TwoSteps {
    type Input = ();
    type Output = ();
    type Error = &'static str;
}

impl Stage<Context> for TwoSteps {
    fn step(&mut self, log: &mut Context, input: &mut Option<()>) -> StepOutcome<(), Self::Error> {
        if self.0 {
            assert!(
                input.is_none(),
                "a new unit was offered during the continuation"
            );
            log.push("finish");
            self.0 = false;
            StepOutcome::Complete(Ok(()))
        } else {
            assert_eq!(input.take(), Some(()));
            log.push("accept");
            self.0 = true;
            StepOutcome::InProgress
        }
    }
}

#[test]
fn borrowing_a_resident_mid_invocation_preserves_the_continuation() {
    let trace = ["accept", "finish", "peer", "accept", "peer", "finish"];
    let mut owned = device(TwoSteps(false));
    let mut actual = Context::new();
    assert_eq!(owned.step(&mut actual), Ok(StepOutcome::InProgress));
    assert!(owned.stage().0);
    {
        let mut subsystem = (&mut owned).and(device(Record("peer", false)));
        for _ in 0..2 {
            assert_eq!(subsystem.step(&mut actual), Ok(StepOutcome::InProgress));
        }
    }
    assert_eq!(owned.step(&mut actual), Ok(StepOutcome::InProgress));
    assert_eq!(actual, trace);
}

#[tokio::test]
async fn two_cancelled_roots_keep_both_pending_faults_in_order() {
    let exec = AsyncExecutor::new(ScriptedBackend::configured(true, true, None));
    let mut a = device(Record("a", true));
    let mut b = device(Record("b", true));
    for dut in [&mut a, &mut b] {
        assert!(poll_once(Box::pin(exec.drive(dut)).as_mut()).is_pending());
    }
    let mut pair = device(Record("idle", false)).and(a.and(b));
    assert_eq!(exec.drive(&mut pair).await, Err(AsyncRunError::Stage("a")));
    assert_eq!(pair.take_failure(), Some("b"));
    assert_eq!(pair.step(&mut Context::new()), Err(RunError::Exhausted));
    assert_eq!(exec.backend().interactions.load(Ordering::SeqCst), 2);
}

#[test]
fn static_assembly_accepts_borrowed_non_send_stages_and_selectors() {
    use std::rc::Rc;

    struct Local<'a>(&'a Rc<()>);
    impl StagePorts for Local<'_> {
        type Input = ();
        type Output = ();
        type Error = &'static str;
    }
    impl Stage<Context> for Local<'_> {
        fn step(
            &mut self,
            log: &mut Context,
            input: &mut Option<()>,
        ) -> StepOutcome<(), Self::Error> {
            assert_eq!(Rc::strong_count(self.0), 1);
            assert_eq!(input.take(), Some(()));
            log.push("local");
            StepOutcome::Complete(Ok(()))
        }
    }

    let local = Rc::new(());
    let mut ip = Local(&local);
    let mut board = [Context::new(), Context::new()];
    let field = 1;
    let mut dut = device(&mut ip)
        .and(device(Record("peer", false)))
        .on(|board: &mut [Context; 2]| board.get_mut(field).expect("selected board field"));
    assert_eq!(dut.step(&mut board), Ok(StepOutcome::InProgress));
    assert_eq!(board, [vec![], vec!["local", "peer"]]);
}
