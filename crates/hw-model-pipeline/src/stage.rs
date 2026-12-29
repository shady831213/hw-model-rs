use crate::StepOutcome;

/// Reusable hardware with typed ports and stage-owned transient state.
///
/// Taking input accepts it; busy stages leave new offers untouched through completion.
/// `None` offers no input; `Some(None)` is an actual optional domain input.
/// An idle stage with no offer is inert. Completion leaves transient storage reusable.
/// Each step performs bounded work. `InProgress` retains the invocation without
/// promising forward progress. `Complete` transfers the result and releases all
/// invocation intermediates; persistent hardware configuration remains reusable.
/// Domain faults needing downstream handling belong in Output; Error terminates
/// the operation. Waiting for another stage returns `InProgress` so its peers
/// can also advance. No context borrow escapes a step.
pub trait Stage<C>: Sized {
    /// Owned request accepted by this hardware.
    type Input;
    /// Owned result passed downstream.
    type Output;
    /// Structural failure terminating this operation.
    type Error;
    /// Advances one invocation through bounded hardware work.
    ///
    /// A blocked stage returns [`StepOutcome::InProgress`]. An accepted
    /// invocation retains its continuation until [`StepOutcome::Complete`].
    /// [`crate::RunError`] belongs to the external driver.
    ///
    /// ```compile_fail,E0053
    /// use hw_model_pipeline::{Stage, StepResult, RunError};
    /// struct Waiting;
    /// impl Stage<()> for Waiting {
    ///     type Input = ();
    ///     type Output = ();
    ///     type Error = ();
    ///     fn step(&mut self, _: &mut (), _: &mut Option<()>) -> StepResult<(), ()> {
    ///         Err(RunError::Exhausted)
    ///     }
    /// }
    /// ```
    fn step(
        &mut self,
        context: &mut C,
        input: &mut Option<Self::Input>,
    ) -> StepOutcome<Self::Output, Self::Error>;
}

impl<C, S: Stage<C>> Stage<C> for &mut S {
    type Input = S::Input;
    type Output = S::Output;
    type Error = S::Error;

    fn step(
        &mut self,
        context: &mut C,
        input: &mut Option<Self::Input>,
    ) -> StepOutcome<Self::Output, Self::Error> {
        S::step(self, context, input)
    }
}
