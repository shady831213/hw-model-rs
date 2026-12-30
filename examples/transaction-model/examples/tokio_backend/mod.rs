#![expect(
    clippy::redundant_pub_crate,
    reason = "Expose helpers only to the parent test or executable"
)]
//! Scoped access to the executor context and cooperative yielding through Tokio.
use hw_model_pipeline::{AsyncInteractionBackend, StepResult};
use std::{convert::Infallible, sync::Mutex};

pub(super) struct Backend<C>(Mutex<C>);

impl<C> Backend<C> {
    pub(super) const fn new(context: C) -> Self {
        Self(Mutex::new(context))
    }
    pub(super) fn context(&self) -> std::sync::MutexGuard<'_, C> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl<C: Send> AsyncInteractionBackend<C> for Backend<C> {
    type Error = Infallible;

    async fn interact<O: Send, E: Send, F>(&self, step: F) -> Result<StepResult<O, E>, Infallible>
    where
        F: FnOnce(&mut C) -> StepResult<O, E> + Send,
    {
        Ok(step(&mut self.context()))
    }

    async fn yield_now(&self) {
        tokio::task::yield_now().await;
    }
}
