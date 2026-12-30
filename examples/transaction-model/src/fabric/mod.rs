//! Routing and arbitration, not a device protocol port.
mod switch;

use crate::{
    Destination, Error, Source,
    protocol::{Initiator, Reply, Request, RequesterLink, ResponderLink, Target, link},
};
use hw_model_pipeline::{Stage, StagePorts, StepOutcome};
use switch::Switch;

type Crossbar<T> = Switch<T, fn(&T) -> usize, 2, 2>;
/// Independent switches for requests and replies.
#[derive(Debug)]
pub struct Fabric {
    requests: Crossbar<Request>,
    returns: Crossbar<Reply>,
}

impl Fabric {
    /// Connect two requester links to two target links in lane order.
    pub fn new(
        [(from_a, to_a), (from_b, to_b)]: [ResponderLink; 2],
        [(to_x, from_x), (to_y, from_y)]: [RequesterLink; 2],
    ) -> Self {
        Self {
            requests: Switch::new([from_a, from_b], [to_x, to_y], |r| match r.destination() {
                Destination::X => 0,
                Destination::Y => 1,
            }),
            returns: Switch::new([from_x, from_y], [to_a, to_b], |r| r.source().lane()),
        }
    }

    /// Build all four duplex links with the same capacity per direction.
    pub fn wire(capacity: usize) -> (Self, [Initiator; 2], [Target; 2]) {
        let (a, from_a) = link(capacity);
        let (b, from_b) = link(capacity);
        let (to_x, x) = link(capacity);
        let (to_y, y) = link(capacity);
        (
            Self::new([from_a, from_b], [to_x, to_y]),
            [Initiator::new(Source::A, a), Initiator::new(Source::B, b)],
            [
                Target::new(Destination::X, x),
                Target::new(Destination::Y, y),
            ],
        )
    }
}

impl StagePorts for Fabric {
    type Input = ();
    type Output = ();
    type Error = Error;
}

impl<C> Stage<C> for Fabric {
    fn step(&mut self, ctx: &mut C, unit: &mut Option<()>) -> StepOutcome<(), Error> {
        if unit.take().is_none() {
            return StepOutcome::InProgress;
        }
        if !matches!(
            self.requests.step(ctx, &mut Some(())),
            StepOutcome::Complete(Ok(()))
        ) {
            return StepOutcome::Complete(Err(Error::Internal));
        }
        match self.returns.step(ctx, &mut Some(())) {
            StepOutcome::Complete(Ok(())) => StepOutcome::Complete(Ok(())),
            _ => StepOutcome::Complete(Err(Error::Internal)),
        }
    }
}
