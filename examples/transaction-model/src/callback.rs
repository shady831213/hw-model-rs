//! The combined device's host port. One native Operation is one callback,
//! not one hardware visit. An external read completes in a later callback.
mod actors;
pub mod bounded;
mod top;

use crate::{CREDITS_PER_SOURCE, Destination, Error, Source};
use hw_model_pipeline::{BoxedDevice, Device, Stage, StagePorts, StepOutcome};
use std::num::NonZeroUsize;
use top::Top;

#[derive(Clone, Copy, Debug)]
/// An external stimulus to the fabric.
pub enum Event {
    /// Offer a tagged request from one initiator.
    Submit(Source, Destination, u64),
    /// Complete the active read with the matching tag.
    Feedback(u64),
}

#[derive(Clone, Copy, Debug)]
/// One finite interaction with the device.
pub enum Call {
    /// Sample counters without ticking.
    Status,
    /// Rebuild an idle device.
    Reset,
    /// Admit an event and run to the next host boundary.
    Dispatch(Event),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
/// Counters visible at a callback boundary.
pub struct Status {
    /// Number of reads handed to the host.
    pub issued: u64,
    /// True when both requesters have reclaimed all credits.
    pub idle: bool,
    sources: [(u64, u64); 2],
}

#[expect(
    clippy::indexing_slicing,
    reason = "Source::lane is 0 or 1 by construction"
)]
impl Status {
    /// Number of replies collected by this source.
    pub const fn completed(self, s: Source) -> u64 {
        self.sources[s.lane()].0
    }
    /// Last tag collected by this source, initially zero.
    pub const fn last(self, s: Source) -> u64 {
        self.sources[s.lane()].1
    }
}

#[derive(Debug, Eq, PartialEq)]
/// Result of one callback.
pub struct Report {
    /// State after processing the call.
    pub status: Status,
    /// New read tag to service outside this callback, if any.
    pub read: Option<u64>,
}

// Four source credits, each with at most four links (post/send/collect),
// two grants and one local reply build; eight initial receive posts.
// This is a topology-specific work bound, not a clock or a latency.
/// Maximum internal steps to reach a host boundary with this topology.
pub const MAX_CALLBACK_STEPS: NonZeroUsize =
    NonZeroUsize::new(8 + 2 * CREDITS_PER_SOURCE * (4 * 3 + 2 + 1)).unwrap();

struct Window {
    remaining: usize,
    issued_before: u64,
    read: Option<u64>,
    awaiting_retirement: Option<u64>,
}

enum Phase {
    Idle,
    Applying(Window),
    Faulted,
}

/// One dispatch at a time. A busy stage advances the current call and leaves
/// the next offer untouched. A host using `Operation` must resume the same
/// operation until it receives the report.
pub struct CallbackModel {
    top: Top,
    hardware: BoxedDevice<Top, Error>,
    phase: Phase,
}

impl std::fmt::Debug for CallbackModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallbackModel")
            .field("status", &self.top.status())
            .finish_non_exhaustive()
    }
}

impl Default for CallbackModel {
    fn default() -> Self {
        let mut model = Self {
            top: Top::default(),
            hardware: Top::hardware().boxed(),
            phase: Phase::Idle,
        };
        assert_eq!(
            model.tick(),
            Ok(top::Effects::default()),
            "post initial receive credits"
        );
        model
    }
}

impl CallbackModel {
    /// A host callback still owns the next report. A DMA read awaiting
    /// external feedback can outlive that callback.
    pub const fn has_pending_call(&self) -> bool {
        matches!(self.phase, Phase::Applying(_))
    }

    fn tick(&mut self) -> Result<top::Effects, Error> {
        match self.hardware.step(&mut self.top) {
            Ok(StepOutcome::InProgress) => Ok(self.top.take_effects()),
            _ => Err(Error::Internal),
        }
    }

    fn report(&self, read: Option<u64>) -> Report {
        Report {
            status: self.top.status(),
            read,
        }
    }

    fn advance(&mut self, input: &mut Option<Call>) -> Result<Option<Report>, Error> {
        if !self.has_pending_call() {
            let Some(call) = input.take() else {
                return Ok(None);
            };
            if matches!(self.phase, Phase::Faulted) {
                return Err(Error::Internal);
            }
            match call {
                Call::Status => return Ok(Some(self.report(None))),
                Call::Reset => {
                    if !self.top.status().idle {
                        return Err(Error::Busy);
                    }
                    *self = Self::default();
                    return Ok(Some(self.report(None)));
                }
                Call::Dispatch(event) => {
                    self.top.validate(event)?;
                    self.top.accept(event)?;
                    self.phase = Phase::Applying(Window {
                        remaining: MAX_CALLBACK_STEPS.get(),
                        issued_before: self.top.status().issued,
                        read: None,
                        awaiting_retirement: match event {
                            Event::Feedback(tag) => Some(tag),
                            Event::Submit(..) => None,
                        },
                    });
                }
            }
        }

        let effects = self.tick()?;
        let Phase::Applying(window) = &mut self.phase else {
            return Err(Error::Internal);
        };
        if window.awaiting_retirement.is_some()
            && effects.retired.contains(&window.awaiting_retirement)
        {
            window.awaiting_retirement = None;
        }
        if let Some(tag) = effects.read
            && window.read.replace(tag).is_some()
        {
            return Err(Error::Internal);
        }
        window.remaining -= 1;
        if window.remaining != 0
            && (window.awaiting_retirement.is_some() || !self.top.only_external_read_remains())
        {
            return Ok(None);
        }
        if window.awaiting_retirement.is_some()
            || self.top.status().issued.wrapping_sub(window.issued_before)
                != u64::from(window.read.is_some())
            || !self.top.can_return_to_host()
        {
            return Err(Error::Internal);
        }
        let read = window.read;
        self.phase = Phase::Idle;
        Ok(Some(self.report(read)))
    }
}

impl StagePorts for CallbackModel {
    type Input = Call;
    type Output = Report;
    type Error = Error;
}

impl Stage<()> for CallbackModel {
    fn step(&mut self, (): &mut (), input: &mut Option<Call>) -> StepOutcome<Report, Error> {
        match self.advance(input) {
            Ok(None) => StepOutcome::InProgress,
            Ok(Some(report)) => StepOutcome::Complete(Ok(report)),
            Err(e) => {
                if e == Error::Internal {
                    self.phase = Phase::Faulted;
                }
                StepOutcome::Complete(Err(e))
            }
        }
    }
}
