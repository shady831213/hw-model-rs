//! A downstream consumer cannot connect a numeric output to a string input.
//!
//! ```compile_fail,E0271
//! use std::convert::Infallible;
//! use hip::{PipelineExt, Stage, StagePorts, StepOutcome};
//!
//! struct Source;
//! impl StagePorts for Source {
//!     type Input = ();
//!     type Output = u32;
//!     type Error = Infallible;
//! }
//! impl Stage<()> for Source {
//!     fn step(&mut self, _: &mut (), input: &mut Option<()>) -> StepOutcome<u32, Infallible> {
//!         let Some(()) = input.take() else { return StepOutcome::InProgress; };
//!         StepOutcome::Complete(Ok(42))
//!     }
//! }
//!
//! struct Sink;
//! impl StagePorts for Sink {
//!     type Input = String;
//!     type Output = ();
//!     type Error = Infallible;
//! }
//! impl Stage<()> for Sink {
//!     fn step(&mut self, _: &mut (), input: &mut Option<String>) -> StepOutcome<(), Infallible> {
//!         let Some(_) = input.take() else { return StepOutcome::InProgress; };
//!         StepOutcome::Complete(Ok(()))
//!     }
//! }
//!
//! let _hardware = Source.then(Sink);
//! ```
