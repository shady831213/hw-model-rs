//! Input ownership survives cancellation and backpressure.
use hw_model_pipeline::{
    AsyncExecutor, AsyncInteractionBackend, AsyncRunError, HardwareDriver, Operation, Stage,
    StepOutcome, StepResult,
};
use std::{
    future::{Future, ready},
    sync::Mutex,
    task::{Context, Waker},
};

#[derive(Default)]
struct Backend(Mutex<Vec<&'static str>>);
impl AsyncInteractionBackend<Vec<&'static str>> for Backend {
    type Error = ();
    async fn yield_now(&self) {
        tokio::task::yield_now().await;
    }
    fn interact<O: Send, E: Send, F>(
        &self,
        interaction: F,
    ) -> impl Future<Output = Result<StepResult<O, E>, ()>> + Send
    where
        F: FnOnce(&mut Vec<&'static str>) -> StepResult<O, E> + Send,
    {
        ready(
            self.0
                .lock()
                .map(|mut context| interaction(&mut context))
                .map_err(|_| ()),
        )
    }
}

struct Recoverable {
    accepted: bool,
    terminal_error: bool,
    reject_offer: bool,
}
impl Stage<Vec<&'static str>> for Recoverable {
    type Input = ();
    type Output = ();
    type Error = ();
    fn step(
        &mut self,
        effects: &mut Vec<&'static str>,
        input: &mut Option<()>,
    ) -> StepOutcome<(), ()> {
        if std::mem::take(&mut self.reject_offer) {
            effects.push("rejected");
            return StepOutcome::InProgress;
        }
        if std::mem::take(&mut self.accepted) {
            effects.push("completed");
            return StepOutcome::Complete(if self.terminal_error { Err(()) } else { Ok(()) });
        }
        if input.take().is_some() {
            self.accepted = true;
            effects.push("accepted");
            return StepOutcome::InProgress;
        }
        StepOutcome::InProgress
    }
}

#[tokio::test]
async fn cancelled_operation_resumes_with_the_same_input() {
    // Given: hardware accepts a request and needs another step.
    let executor = AsyncExecutor::new(Backend::default());
    let mut hardware = Recoverable {
        accepted: false,
        terminal_error: false,
        reject_offer: false,
    };
    let mut operation = Operation::new(());
    // When: the driver is cancelled after acceptance.
    let mut run = Box::pin(executor.run(&mut hardware, &mut operation));
    assert!(
        run.as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    drop(run);
    assert!(!operation.is_complete());
    assert_eq!(
        *executor
            .backend()
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        ["accepted"]
    );
    let result = executor.run(&mut hardware, &mut operation).await;
    // Then: the retained invocation completes exactly once after resumption.
    assert_eq!(result, Ok(()));
    assert!(operation.is_complete());
    assert_eq!(
        *executor
            .backend()
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        ["accepted", "completed"]
    );
}

#[tokio::test]
async fn cancelled_driver_resumes_with_the_same_input() {
    // Given: a driver owns an unfinished service.
    let executor = AsyncExecutor::new(Backend::default());
    let mut hardware = Recoverable {
        accepted: false,
        terminal_error: true,
        reject_offer: false,
    };
    let mut driver = HardwareDriver::new();
    // When: cancellation occurs after admission.
    let mut run = Box::pin(executor.drive(&mut hardware, &mut driver));
    assert!(
        run.as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    drop(run);
    assert!(!driver.is_complete());
    assert_eq!(
        *executor
            .backend()
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        ["accepted"]
    );
    let result = executor.drive(&mut hardware, &mut driver).await;
    // Then: only the later domain completion terminates the hardware invocation.
    assert_eq!(result, Err(AsyncRunError::Stage(())));
    assert!(driver.is_complete());
    assert_eq!(
        *executor
            .backend()
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        ["accepted", "completed"]
    );
}

#[test]
fn driver_preserves_an_unaccepted_offer_across_backpressure() {
    // Given: the first offer stalls before the hardware accepts its offered request.
    let mut hardware = Recoverable {
        accepted: false,
        terminal_error: true,
        reject_offer: true,
    };
    let mut driver = HardwareDriver::new();
    let mut effects = Vec::new();
    // When: driving is retried through rejection, acceptance and completion.
    assert_eq!(
        driver.step(&mut hardware, &mut effects),
        Ok(StepOutcome::InProgress)
    );
    assert_eq!(
        driver.step(&mut hardware, &mut effects),
        Ok(StepOutcome::InProgress)
    );
    let result = driver.step(&mut hardware, &mut effects);
    // Then: the original offer reaches hardware and completes once.
    assert_eq!(result, Ok(StepOutcome::Complete(Err(()))));
    assert_eq!(effects, ["rejected", "accepted", "completed"]);
}
