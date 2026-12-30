use crate::StagePorts;
mod error;
mod fan;
mod fan_in;
mod fan_out;
mod map_error;
mod then;
pub use error::BranchError;
pub use fan::{Fan, FanPlan, FanPolicy};
pub use fan_in::{Arbitrate, Arbitration, FanIn, SelectFn, arbitrate, arbitrate_snapshots};
pub use fan_out::{Dispatch, FanOut, Route, RouteFn, dispatch};
pub use map_error::{MapError, map_error};
pub use then::{PipelineExt, Then, then};

/// Connect input and output stages with a [`FanPolicy`]. Both iterators
/// are collected once at construction, in port order.
pub fn fan<S, P, T>(
    inputs: impl IntoIterator<Item = S>,
    policy: P,
    outputs: impl IntoIterator<Item = T>,
) -> Fan<S, P, T>
where
    S: StagePorts,
    T: StagePorts<Error = S::Error>,
    P: FanPolicy<S::Output, T::Input, S::Error>,
{
    Fan::new(
        inputs.into_iter().collect(),
        policy,
        outputs.into_iter().collect(),
    )
}

/// Connect several sources to one stage using [`arbitrate()`],
/// [`arbitrate_snapshots`] or a custom [`FanPolicy`].
///
/// ```compile_fail,E0277
/// use hw_model_pipeline::{StagePorts, fan_in};
/// fn invalid<S: StagePorts>(a: S, b: S) {
///     let _ = fan_in([a], (), b);
/// }
/// ```
pub fn fan_in<S, P, T>(inputs: impl IntoIterator<Item = S>, policy: P, output: T) -> FanIn<S, P, T>
where
    S: StagePorts,
    T: StagePorts<Error = S::Error>,
    P: FanPolicy<S::Output, T::Input, S::Error>,
{
    FanIn::new(inputs.into_iter().collect(), policy, output)
}

/// Connect one source to several stages using [`dispatch()`] or a custom [`FanPolicy`].
pub fn fan_out<S, P, T>(
    input: S,
    policy: P,
    outputs: impl IntoIterator<Item = T>,
) -> FanOut<S, P, T>
where
    S: StagePorts,
    T: StagePorts<Error = S::Error>,
    P: FanPolicy<S::Output, T::Input, S::Error>,
{
    FanOut::new(input, policy, outputs.into_iter().collect())
}
