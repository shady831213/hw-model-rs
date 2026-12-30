use crate::{Fan, FanPolicy, Stage, StagePorts, StepOutcome};
use std::fmt;
mod dispatch;
pub use dispatch::{Dispatch, Route, RouteFn, dispatch};
/// One-to-M specialization of the shared fan lifecycle.
pub struct FanOut<S: StagePorts, P, T: StagePorts>(Fan<S, P, T>);
impl<S, P, T> FanOut<S, P, T>
where
    S: StagePorts,
    T: StagePorts<Error = S::Error>,
    P: FanPolicy<S::Output, T::Input, S::Error>,
{
    /// Connects one input stage to multiple output stages.
    pub fn new(input: S, policy: P, outputs: Vec<T>) -> Self {
        Self(Fan::new(vec![input], policy, outputs))
    }
}

impl<S, P, T> StagePorts for FanOut<S, P, T>
where
    S: StagePorts,
    T: StagePorts<Error = S::Error>,
    P: FanPolicy<S::Output, T::Input, S::Error>,
{
    type Input = S::Input;
    type Output = Vec<(usize, T::Output)>;
    type Error = crate::BranchError<S::Error>;
}

impl<C, S, P, T> Stage<C> for FanOut<S, P, T>
where
    S: Stage<C>,
    T: Stage<C, Error = S::Error>,
    P: FanPolicy<S::Output, T::Input, S::Error>,
{
    fn step(
        &mut self,
        context: &mut C,
        input: &mut Option<Self::Input>,
    ) -> StepOutcome<Self::Output, Self::Error> {
        if self.0.is_active() {
            return self.0.step(context, &mut None);
        }
        let mut offered = input.take().map(|value| vec![value]);
        let result = self.0.step(context, &mut offered);
        *input = offered.and_then(|mut values| values.pop());
        result
    }
}

impl<S: StagePorts, P, T: StagePorts> fmt::Debug for FanOut<S, P, T>
where
    Fan<S, P, T>: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FanOut").field(&self.0).finish()
    }
}
