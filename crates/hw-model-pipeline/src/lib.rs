#![doc = include_str!("../README.md")]
mod backend;
pub mod channel;
mod combinators;
pub mod device;
mod executor;
mod operation;
mod outcome;
mod stage;
pub use backend::AsyncInteractionBackend;
pub use combinators::{
    Arbitrate, Arbitration, BranchError, Dispatch, Fan, FanIn, FanOut, FanPlan, FanPolicy,
    MapError, PipelineExt, Route, RouteFn, SelectFn, Then, arbitrate, arbitrate_snapshots,
    dispatch, fan, fan_in, fan_out, map_error, then,
};
pub use device::{BoxedDevice, Device, Resident, device};
pub use executor::{AsyncExecutor, AsyncRunError, ImmediateExecutor, RunError, StepExecutor};
pub use operation::Operation;
pub use outcome::{StepOutcome, StepResult};
pub use stage::{Stage, StageFn, StagePorts, stage_fn};
