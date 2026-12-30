use super::{Reply, Request, ResponderLink, checked};
use crate::{Destination, Error};
use hw_model_pipeline::channel::{Rx, Tx};
use hw_model_pipeline::{PipelineExt, Stage, StagePorts, StepOutcome};

/// A target bound to a specific destination.
#[derive(Debug)]
pub struct Target {
    requests: RequestReceiver,
    replies: ReplySender,
}

impl Target {
    /// Attach the target to both directions of a link.
    pub fn new(destination: Destination, (rx, tx): ResponderLink) -> Self {
        Self {
            requests: RequestReceiver { destination, rx },
            replies: ReplySender(tx),
        }
    }

    /// Address accepted by this port.
    pub const fn destination(&self) -> Destination {
        self.requests.destination
    }
    /// Accept one request, run its service, then return its reply.
    /// A target that needs several requests before replying can use `split`.
    pub fn serve<C>(
        self,
        service: impl Stage<C, Input = Request, Output = Reply, Error = Error>,
    ) -> impl Stage<C, Input = (), Output = (), Error = Error> {
        let (rx, tx) = self.split();
        rx.then(service).then(tx)
    }

    /// Give each direction to a separate device.
    pub fn split(self) -> (RequestReceiver, ReplySender) {
        (self.requests, self.replies)
    }
}

/// Inbound half of a target.
#[derive(Debug)]
pub struct RequestReceiver {
    destination: Destination,
    rx: Rx<Request>,
}

impl RequestReceiver {
    /// Post a credit and verify the delivered destination.
    pub fn recv(&mut self, credit: &mut Option<()>) -> StepOutcome<Request, Error> {
        checked(self.rx.recv(credit), |r| {
            r.destination() == self.destination
        })
    }
}

impl StagePorts for RequestReceiver {
    type Input = ();
    type Output = Request;
    type Error = Error;
}

impl<C> Stage<C> for RequestReceiver {
    fn step(&mut self, _: &mut C, credit: &mut Option<()>) -> StepOutcome<Request, Error> {
        self.recv(credit)
    }
}

/// Outbound half of a target.
#[derive(Debug)]
pub struct ReplySender(Tx<Reply>);
impl ReplySender {
    /// Offer a reply until the return wire accepts it.
    pub fn reply(&mut self, offer: &mut Option<Reply>) -> StepOutcome<(), Error> {
        checked(self.0.send(offer), |()| true)
    }
}

impl StagePorts for ReplySender {
    type Input = Reply;
    type Output = ();
    type Error = Error;
}

impl<C> Stage<C> for ReplySender {
    fn step(&mut self, _: &mut C, offer: &mut Option<Reply>) -> StepOutcome<(), Error> {
        self.reply(offer)
    }
}
