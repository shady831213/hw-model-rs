use crate::{Stage, StagePorts, StepOutcome};

/// Convert a terminal stage error using [`MapError::new`] without adding a step.
///
/// ```compile_fail,E0631
/// use hw_model_pipeline::{StagePorts, map_error};
/// fn invalid<S: StagePorts<Error = u8>>(stage: S) {
///     let _ = map_error(stage, |_: String| ());
/// }
/// ```
pub const fn map_error<S: StagePorts, F: FnMut(S::Error) -> E, E>(
    stage: S,
    map: F,
) -> MapError<S, F> {
    MapError::new(stage, map)
}

/// Changes application errors without changing the driving call contract.
#[derive(Debug)]
pub struct MapError<S, F> {
    stage: S,
    map: F,
}

impl<S: StagePorts, F: FnMut(S::Error) -> E, E> MapError<S, F> {
    /// Wraps existing hardware with an application error conversion.
    pub const fn new(stage: S, map: F) -> Self {
        Self { stage, map }
    }
}

impl<S: StagePorts, F, E> StagePorts for MapError<S, F>
where
    F: FnMut(S::Error) -> E,
{
    type Input = S::Input;
    type Output = S::Output;
    type Error = E;
}

impl<C, S, F, E> Stage<C> for MapError<S, F>
where
    S: Stage<C>,
    F: FnMut(S::Error) -> E,
{
    fn step(
        &mut self,
        context: &mut C,
        input: &mut Option<Self::Input>,
    ) -> StepOutcome<Self::Output, E> {
        match self.stage.step(context, input) {
            StepOutcome::InProgress => StepOutcome::InProgress,
            StepOutcome::Complete(result) => StepOutcome::Complete(result.map_err(&mut self.map)),
        }
    }
}
