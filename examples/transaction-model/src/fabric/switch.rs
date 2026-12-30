//! Continuous unicast. A native Fan arbitrates completed inputs of a finite
//! operation; this component re-arms each empty ingress independently.
#[cfg(test)]
mod tests;

use hw_model_pipeline::channel::{LinkError, Rx, Tx};
use hw_model_pipeline::{Stage, StagePorts, StepOutcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SwitchError {
    Link(LinkError),
    InvalidDestination(usize),
}

impl From<LinkError> for SwitchError {
    fn from(e: LinkError) -> Self {
        Self::Link(e)
    }
}

impl std::fmt::Display for SwitchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Link(e) => e.fmt(f),
            Self::InvalidDestination(n) => write!(f, "no switch output {n}"),
        }
    }
}

impl std::error::Error for SwitchError {}

#[derive(Debug)]
struct Ingress<T> {
    rx: Rx<T>,
    head: Option<T>,
    destination: usize,
}
#[derive(Debug)]
struct Egress<T> {
    tx: Tx<T>,
    next: usize,
    grant: Option<usize>,
}

/// One retained word per ingress; one non-preemptive RR grant per output.
/// FIFO per ingress, not virtual output queuing: a blocked word can hold up a
/// later word from the SAME ingress. Never advances RR on readiness alone.
#[derive(Debug)]
pub(super) struct Switch<T, R, const I: usize, const O: usize> {
    inputs: [Ingress<T>; I],
    outputs: [Egress<T>; O],
    route: R,
}

impl<T, R: Fn(&T) -> usize, const I: usize, const O: usize> Switch<T, R, I, O> {
    pub(super) fn new(inputs: [Rx<T>; I], outputs: [Tx<T>; O], route: R) -> Self {
        assert!(I > 0 && O > 0, "a switch needs an input and an output");
        Self {
            inputs: inputs.map(|rx| Ingress {
                rx,
                head: None,
                destination: 0,
            }),
            outputs: outputs.map(|tx| Egress {
                tx,
                next: 0,
                grant: None,
            }),
            route,
        }
    }
}

impl<T, R, const I: usize, const O: usize> StagePorts for Switch<T, R, I, O> {
    type Input = ();
    type Output = ();
    type Error = SwitchError;
}

impl<C, T, R: Fn(&T) -> usize, const I: usize, const O: usize> Stage<C> for Switch<T, R, I, O> {
    #[expect(
        clippy::indexing_slicing,
        reason = "Each saved grant is an ingress index reduced modulo I"
    )]
    fn step(&mut self, _: &mut C, unit: &mut Option<()>) -> StepOutcome<(), SwitchError> {
        if unit.take().is_none() {
            return StepOutcome::InProgress;
        }
        // A grant and its ingress offer survive InProgress together. Only a
        // completed Tx can free that head or advance this output's RR turn.
        for (dest, out) in self.outputs.iter_mut().enumerate() {
            let grant = out.grant.or_else(|| {
                (0..I)
                    .map(|offset| (out.next + offset) % I)
                    .find(|&i| self.inputs[i].head.is_some() && self.inputs[i].destination == dest)
            });
            if let Some(i) = grant {
                match out.tx.send(&mut self.inputs[i].head) {
                    StepOutcome::InProgress => out.grant = Some(i),
                    StepOutcome::Complete(Ok(())) => {
                        out.grant = None;
                        out.next = (i + 1) % I;
                    }
                    StepOutcome::Complete(Err(e)) => {
                        return StepOutcome::Complete(Err(e.into()));
                    }
                }
            }
        }
        for input in &mut self.inputs {
            if input.head.is_none() {
                match input.rx.recv(&mut Some(())) {
                    StepOutcome::InProgress => continue,
                    StepOutcome::Complete(Err(e)) => {
                        return StepOutcome::Complete(Err(e.into()));
                    }
                    StepOutcome::Complete(Ok(word)) => {
                        input.destination = (self.route)(&word);
                        input.head = Some(word);
                    }
                }
            }
            if input.destination >= O {
                return StepOutcome::Complete(Err(SwitchError::InvalidDestination(
                    input.destination,
                )));
            }
        }
        StepOutcome::Complete(Ok(()))
    }
}
