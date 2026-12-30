use crate::StepOutcome;

/// Port types for a pipeline stage, independent of the step context.
///
/// Each stage type has one signature, even when it implements [`Stage`] for
/// several contexts. Combinators can check this signature and allocate
/// intermediate buffers without knowing the execution context.
pub trait StagePorts {
    /// Input value.
    type Input;
    /// Output value.
    type Output;
    /// Operation error.
    type Error;
}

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
pub trait Stage<C>: StagePorts + Sized {
    /// Advances one invocation through bounded hardware work.
    ///
    /// A blocked stage returns [`StepOutcome::InProgress`]. An accepted
    /// invocation retains its continuation until [`StepOutcome::Complete`].
    /// [`crate::RunError`] belongs to the external driver.
    ///
    /// ```compile_fail,E0053
    /// use hw_model_pipeline::{Stage, StepResult, RunError};
    /// struct Waiting;
    /// impl hw_model_pipeline::StagePorts for Waiting {
    ///     type Input = ();
    ///     type Output = ();
    ///     type Error = ();
    /// }
    /// impl Stage<()> for Waiting {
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

impl<S: StagePorts> StagePorts for &mut S {
    type Input = S::Input;
    type Output = S::Output;
    type Error = S::Error;
}

impl<C, S: Stage<C>> Stage<C> for &mut S {
    fn step(
        &mut self,
        context: &mut C,
        input: &mut Option<Self::Input>,
    ) -> StepOutcome<Self::Output, Self::Error> {
        S::step(self, context, input)
    }
}

/// A stage whose step is implemented by a function or closure. See [`stage_fn`].
#[derive(Debug)]
pub struct StageFn<F, I, O, E> {
    step: F,
    ports: std::marker::PhantomData<fn(I) -> Result<O, E>>,
}

// Keep the bound on F. A direct FnMut or StageFn: Stage<C> bound on the
// constructor can pin the lifetime in an inline closure's View<'_> too
// early. See the per-tick borrowing tests in tests/functional.rs.
/// Checks the closure signature before assembly without storing its context.
pub trait StepSignature<C, I, O, E> {}

impl<F, C, I, O, E> StepSignature<C, I, O, E> for F where StageFn<F, I, O, E>: Stage<C> {}

/// Adapt one bounded step to a [`Stage`].
///
/// The closure sees the original input slot on every step, including empty
/// slots. It decides when to accept the offer and keeps any continuation in
/// its captures. Supply parameter types when inference needs a hint.
///
/// The constructor checks the step signature without storing its context type.
/// A stage may borrow a fresh context on each call.
///
/// ```compile_fail,E0593
/// use hw_model_pipeline::stage_fn;
/// let _ = stage_fn(|| 8u64);
/// ```
pub const fn stage_fn<I, F, O, E, C>(step: F) -> StageFn<F, I, O, E>
where
    F: StepSignature<C, I, O, E>,
{
    StageFn {
        step,
        ports: std::marker::PhantomData,
    }
}

impl<F, I, O, E> StagePorts for StageFn<F, I, O, E> {
    type Input = I;
    type Output = O;
    type Error = E;
}

impl<C, I, O, E, F> Stage<C> for StageFn<F, I, O, E>
where
    F: FnMut(&mut C, &mut Option<I>) -> StepOutcome<O, E>,
{
    fn step(&mut self, context: &mut C, input: &mut Option<I>) -> StepOutcome<O, E> {
        (self.step)(context, input)
    }
}
