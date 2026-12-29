use crate::{
    AsyncInteractionBackend, Device, Operation, RunError, Stage, StepOutcome, device::sealed::Tick,
};
use std::convert::Infallible;

/// A statically dispatched asynchronous pipeline executor.
#[derive(Debug)]
pub struct AsyncExecutor<B> {
    backend: B,
}

impl<B> AsyncExecutor<B> {
    /// Creates an executor that owns its interaction backend.
    pub const fn new(backend: B) -> Self {
        Self { backend }
    }

    /// Returns a shared reference to the interaction backend.
    pub const fn backend(&self) -> &B {
        &self.backend
    }

    /// Drive a device or subsystem continuously, with one interaction per tick.
    ///
    /// For a bounded callback use [`Device::step`]. If an interaction fails after
    /// executing its closure, the caller gets [`AsyncRunError::BackendInteraction`]
    /// first. The device retains any fault committed by that closure.
    ///
    /// After cancellation, retain the device and resume it. A fault is saved
    /// before the backend returns, including across the final yield. A stopped
    /// device delivers one pending fault per call without another interaction.
    pub async fn drive<C, D>(&self, device: &mut D) -> Result<(), AsyncRunError<B::Error, D::Error>>
    where
        B: AsyncInteractionBackend<C> + Sync,
        D: Device<C> + Send + ?Sized,
        D::Error: Send,
    {
        while !device.is_stopped() {
            let outcome = self
                .backend
                .interact(|ctx| {
                    device.advance(Tick(ctx));
                    Ok::<StepOutcome<(), Infallible>, _>(if device.is_stopped() {
                        StepOutcome::Complete(Ok(()))
                    } else {
                        StepOutcome::InProgress
                    })
                })
                .await
                .map_err(AsyncRunError::BackendInteraction)?;
            self.backend.yield_now().await;
            let _ = outcome.map_err(AsyncRunError::Run)?;
        }
        Err(device.take_failure().map_or(
            AsyncRunError::Run(RunError::Exhausted),
            AsyncRunError::Stage,
        ))
    }

    /// Drives a retained operation, yielding cooperatively after every interaction.
    ///
    /// # Cancel safety
    /// Dropping this future releases any pending backend acquisition. The caller's
    /// operation retains pending input; hardware retains accepted work and committed effects.
    /// Calling this method again resumes that operation without reconstructing hardware.
    /// Terminal results remain in the operation until delivered after the final yield.
    pub async fn run<C, S>(
        &self,
        stage: &mut S,
        operation: &mut Operation<S, C>,
    ) -> Result<S::Output, AsyncRunError<B::Error, S::Error>>
    where
        B: AsyncInteractionBackend<C> + Sync,
        S: Stage<C> + Send,
        S::Input: Send,
        S::Output: Send,
        S::Error: Send,
    {
        loop {
            if let Some(result) = operation.take_completion() {
                return result.map_err(AsyncRunError::Stage);
            }
            if operation.is_complete() {
                return Err(AsyncRunError::Run(RunError::Exhausted));
            }
            let outcome = self
                .backend
                .interact(|context| operation.advance(stage, context))
                .await
                .map_err(AsyncRunError::BackendInteraction)?;
            self.backend.yield_now().await;
            let _ = outcome.map_err(AsyncRunError::Run)?;
        }
    }
}

/// A typed asynchronous pipeline execution failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use = "an asynchronous pipeline error must be handled"]
pub enum AsyncRunError<B, S> {
    /// Context interaction failed before or after closure-scoped access.
    BackendInteraction(B),
    /// The stage completed with its typed error.
    Stage(S),
    /// The retained operation rejected the driving call.
    Run(RunError),
}

impl<B: std::fmt::Display, S: std::fmt::Display> std::fmt::Display for AsyncRunError<B, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BackendInteraction(error) => {
                write!(f, "pipeline backend interaction failed: {error}")
            }
            Self::Stage(error) => write!(f, "pipeline stage failed: {error}"),
            Self::Run(error) => error.fmt(f),
        }
    }
}

impl<B, S> std::error::Error for AsyncRunError<B, S>
where
    B: std::error::Error + 'static,
    S: std::error::Error + 'static,
{
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::BackendInteraction(error) => Some(error),
            Self::Stage(error) => Some(error),
            Self::Run(error) => Some(error),
        }
    }
}
