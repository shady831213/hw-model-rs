use crate::{Fan, FanPolicy, Stage, StagePorts, StepOutcome};
use std::fmt;
mod arbitrate;
pub use arbitrate::{Arbitrate, Arbitration, SelectFn, arbitrate, arbitrate_snapshots};
/// N-to-one specialization of the shared fan lifecycle.
pub struct FanIn<S: StagePorts, P, T: StagePorts>(Fan<S, P, T>);
impl<S, P, T> FanIn<S, P, T>
where
    S: StagePorts,
    T: StagePorts<Error = S::Error>,
    P: FanPolicy<S::Output, T::Input, S::Error>,
{
    /// Connects multiple input stages to one reusable output stage.
    pub fn new(inputs: Vec<S>, policy: P, output: T) -> Self {
        Self(Fan::new(inputs, policy, vec![output]))
    }
}

impl<S, P, T> StagePorts for FanIn<S, P, T>
where
    S: StagePorts,
    T: StagePorts<Error = S::Error>,
    P: FanPolicy<S::Output, T::Input, S::Error>,
{
    type Input = Vec<S::Input>;
    type Output = Vec<(usize, T::Output)>;
    type Error = crate::BranchError<S::Error>;
}

impl<C, S, P, T> Stage<C> for FanIn<S, P, T>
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
        self.0.step(context, input)
    }
}

impl<S: StagePorts, P, T: StagePorts> fmt::Debug for FanIn<S, P, T>
where
    Fan<S, P, T>: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FanIn").field(&self.0).finish()
    }
}
