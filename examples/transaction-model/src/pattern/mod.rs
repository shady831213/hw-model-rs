//! Initiator and target models. No scenario-specific scheduler.
mod duplex_dma;
mod generator;
mod memory;
pub use memory::{expected_word, guest_word_address};
mod responder;
mod reverse_pair;
mod system;
pub use system::{fabric_with_targets, fixed_programs, generator_pair};

use crate::{
    Destination, Source,
    protocol::{Connected, InitiatorPort},
};
pub use duplex_dma::TwoSlotDma;
pub use generator::Generator;
pub use responder::{respond_with, responder};
pub use reverse_pair::ReversePairResponder;

pub use crate::protocol::Word;
use hw_model_pipeline::{Stage, StepOutcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// One event observed in the transaction trace.
pub struct Observation {
    /// Order in the bench's event log, not elapsed time.
    pub sequence: usize,
    /// Initiator that owns the tag.
    pub source: Source,
    /// Request identifier within the source.
    pub tag: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// A request accepted and processed by a target.
pub struct Service {
    /// Target that handled the request.
    pub target: Destination,
    /// Acceptance at the target.
    pub started: Observation,
    /// Reply construction, not send acceptance or initiator retirement.
    pub ready_sequence: usize,
}
#[derive(Default, Debug, PartialEq, Eq)]
/// Events observed since the last collection.
pub struct Report {
    /// Requests in reply construction order.
    pub services: Vec<Service>,
    /// Replies in initiator retirement order.
    pub collected: Vec<Observation>,
}

/// Passive measurements; no connection depends on an observer for progress.
#[derive(Default, Debug)]
pub struct Bench {
    report: Report,
    sequence: usize,
}

impl Bench {
    const fn next_sequence(&mut self) -> usize {
        self.sequence += 1;
        self.sequence
    }
    /// Start a fresh report without rewinding the observation ordinal.
    pub fn take_report(&mut self) -> Report {
        std::mem::take(&mut self.report)
    }
}

// The bench observes actual inbound collection. An uninstrumented device
// drives the same connection with unit context.
impl<M> Stage<Bench> for Connected<M>
where
    M: for<'p> Stage<InitiatorPort<'p>, Error = crate::Error>,
{
    fn step(
        &mut self,
        bench: &mut Bench,
        input: &mut Option<M::Input>,
    ) -> StepOutcome<M::Output, crate::Error> {
        self.step_observed(input, |r| {
            let sequence = bench.next_sequence();
            bench.report.collected.push(Observation {
                sequence,
                source: r.source(),
                tag: r.tag(),
            });
        })
    }
}
