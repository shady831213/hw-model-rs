use super::{
    AsyncExecutor, AsyncRunError, BackendFault, Leaf, Operation, Ordering, RunError,
    ScriptedBackend, StepOutcome, lock, poll_once,
};

#[tokio::test]
async fn interaction_failure_after_commit_redelivers_without_another_interaction() {
    for result in [Ok("done"), Err("failed")] {
        let executor = AsyncExecutor::new(ScriptedBackend::failing(BackendFault::After));
        let mut leaf = Leaf::new("effect", result);
        let mut operation = Operation::new("input");
        assert_eq!(
            executor.run(&mut leaf, &mut operation).await,
            Err(AsyncRunError::BackendInteraction(BackendFault::After))
        );
        assert!(operation.is_complete());
        assert_eq!(
            executor.run(&mut leaf, &mut operation).await,
            result.map_err(AsyncRunError::Stage)
        );
        assert_eq!(
            executor.run(&mut leaf, &mut operation).await,
            Err(AsyncRunError::Run(RunError::Exhausted))
        );
        assert_eq!(*lock(&executor.backend().context), ["effect"]);
        assert_eq!(executor.backend().interactions.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn synchronous_driver_recovers_the_receipt_after_cancellation_at_final_yield() {
    for result in [Ok("done"), Err("failed")] {
        let executor = AsyncExecutor::new(ScriptedBackend::configured(true, true, None));
        let mut leaf = Leaf::new("effect", result);
        let mut operation = Operation::new("input");
        let mut run = Box::pin(executor.run(&mut leaf, &mut operation));
        assert!(poll_once(run.as_mut()).is_pending());
        drop(run);
        assert!(operation.is_complete());
        let mut context = lock(&executor.backend().context);
        assert_eq!(
            operation.step(&mut leaf, &mut context),
            Ok(StepOutcome::Complete(result))
        );
        assert_eq!(
            operation.step(&mut leaf, &mut context),
            Err(RunError::Exhausted)
        );
        assert_eq!(*context, ["effect"]);
        drop(context);
    }
}

#[tokio::test]
async fn cancelling_a_closure_after_acceptance_or_final_yield_does_not_replay() {
    use hw_model_pipeline::{
        StepOutcome::{Complete, InProgress},
        stage_fn,
    };

    let executor = AsyncExecutor::new(ScriptedBackend::configured(true, true, None));
    let mut held = None;
    let mut stage = stage_fn(
        |log: &mut super::Context, slot: &mut Option<&'static str>| {
            if let Some(value) = held.take() {
                log.push("finish");
                return Complete(Ok::<_, ()>(value));
            }
            if let Some(word) = slot.take() {
                held = Some(word);
                log.push("accepted");
            }
            InProgress
        },
    );
    let mut op = Operation::new("payload");
    for done in [false, true] {
        let mut run = Box::pin(executor.run(&mut stage, &mut op));
        assert!(poll_once(run.as_mut()).is_pending());
        drop(run);
        assert_eq!(op.is_complete(), done);
    }
    assert_eq!(executor.run(&mut stage, &mut op).await, Ok("payload"));
    assert_eq!(*lock(&executor.backend().context), ["accepted", "finish"]);
    assert_eq!(executor.backend().interactions.load(Ordering::SeqCst), 2);
}
