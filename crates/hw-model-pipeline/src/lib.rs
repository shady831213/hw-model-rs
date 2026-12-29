#![doc = include_str!("../README.md")]
mod backend;
mod combinators;
pub mod device;
mod executor;
mod operation;
mod outcome;
mod stage;
pub use backend::AsyncInteractionBackend;
pub use combinators::{
    Arbitrate, Arbitration, BranchError, Dispatch, Fan, FanIn, FanOut, FanPlan, FanPolicy,
    MapError, PipelineExt, Route, Then,
};
pub use device::{BoxedDevice, Device, Resident, device};
pub use executor::{AsyncExecutor, AsyncRunError, ImmediateExecutor, RunError, StepExecutor};
pub use operation::Operation;
pub use outcome::{StepOutcome, StepResult};
pub use stage::Stage;
