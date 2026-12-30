use crate::{
    Error,
    protocol::{Reply, ReplySender, RequestReceiver, Target},
};
use StepOutcome::{Complete, InProgress};
use hw_model_pipeline::{Stage, StagePorts, StepOutcome};

/// Receive both real requests before offering either reply. This peer models
/// out-of-order completion, not a memory array or an interconnect scheduler.
#[derive(Debug)]
pub struct ReversePairResponder {
    rx: RequestReceiver,
    tx: ReplySender,
    phase: Phase,
}

#[derive(Debug)]
enum Phase {
    Receive {
        older: Option<Reply>,
    },
    Return {
        next: Option<Reply>,
        last: Option<Reply>,
    },
}

impl ReversePairResponder {
    /// Bind a target that collects a pair before replying in reverse order.
    pub fn new(target: Target) -> Self {
        let (rx, tx) = target.split();
        Self {
            rx,
            tx,
            phase: Phase::Receive { older: None },
        }
    }
}

impl StagePorts for ReversePairResponder {
    type Input = ();
    type Output = ();
    type Error = Error;
}

impl<C> Stage<C> for ReversePairResponder {
    fn step(&mut self, _: &mut C, input: &mut Option<()>) -> StepOutcome<(), Error> {
        let outcome = match &mut self.phase {
            Phase::Receive { older } => {
                // The caller's unit starts the first receive only. The second
                // receive belongs to this invocation, even if a new unit is offered.
                let mut second = Some(());
                match self
                    .rx
                    .recv(if older.is_none() { input } else { &mut second })
                {
                    Complete(Ok(request)) => {
                        let reply = request.into_reply();
                        if let Some(first) = older.take() {
                            self.phase = Phase::Return {
                                next: Some(reply),
                                last: Some(first),
                            };
                        } else {
                            *older = Some(reply);
                        }
                        InProgress
                    }
                    Complete(Err(e)) => Complete(Err(e)),
                    InProgress => InProgress,
                }
            }
            Phase::Return { next, last } => match self.tx.reply(next) {
                Complete(Ok(())) if last.is_some() => {
                    *next = last.take();
                    InProgress
                }
                other => other,
            },
        };
        if matches!(outcome, Complete(_)) {
            self.phase = Phase::Receive { older: None };
        }
        outcome
    }
}
