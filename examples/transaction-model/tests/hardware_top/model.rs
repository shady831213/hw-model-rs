#![expect(
    clippy::redundant_pub_crate,
    reason = "Expose helpers only to the parent test or executable"
)]
//! One finite unit service visits both objects once. The two typed rendezvous
//! links retain their own receiver slots between services.
use hw_model_pipeline::channel::{LinkError, Rx, Tx, channel};
use hw_model_pipeline::{Stage, StagePorts, StepOutcome, Then};
use std::convert::Infallible;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Request(pub(super) u32);
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Packet(pub(super) u32);
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Notice(pub(super) u32);

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Effects {
    pub(super) packet_sent: bool,
    pub(super) notice_sent: bool,
    pub(super) packet_received: Option<Packet>,
    pub(super) notice_received: Option<Notice>,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Ports {
    /// External one-place offer slots. The producer fills only an empty slot.
    pub(super) request: Option<Request>,
    pub(super) notice: Option<Notice>,
    /// Permission to post a new request receive; cannot revoke a posted one.
    pub(super) enable_receive: bool,
    /// Observations of the last logical step, not an output queue.
    pub(super) effects: Effects,
}

fn receipt<T>(result: StepOutcome<T, LinkError>) -> Option<T> {
    match result {
        StepOutcome::InProgress => None,
        StepOutcome::Complete(result) => Some(result.expect("peer is connected")),
    }
}

struct Encode;
impl StagePorts for Encode {
    type Input = Request;
    type Output = Packet;
    type Error = LinkError;
}

impl Stage<()> for Encode {
    fn step(&mut self, (): &mut (), offer: &mut Option<Request>) -> StepOutcome<Packet, LinkError> {
        match offer.take() {
            Some(Request(id)) => StepOutcome::Complete(Ok(Packet(id))),
            None => StepOutcome::InProgress,
        }
    }
}

struct Initiator {
    outbound: Then<Encode, Tx<Packet>>,
    inbound: Rx<Notice>,
}

impl StagePorts for Initiator {
    type Input = ();
    type Output = ();
    type Error = Infallible;
}

impl Stage<Ports> for Initiator {
    fn step(&mut self, ports: &mut Ports, unit: &mut Option<()>) -> StepOutcome<(), Infallible> {
        if unit.take().is_none() {
            return StepOutcome::InProgress;
        }
        ports.effects.packet_sent =
            receipt(self.outbound.step(&mut (), &mut ports.request)).is_some();
        ports.effects.notice_received = receipt(self.inbound.recv(&mut Some(())));
        StepOutcome::Complete(Ok(()))
    }
}

struct Target {
    inbound: Rx<Packet>,
    outbound: Tx<Notice>,
}

impl StagePorts for Target {
    type Input = ();
    type Output = ();
    type Error = Infallible;
}

impl Stage<Ports> for Target {
    fn step(&mut self, ports: &mut Ports, unit: &mut Option<()>) -> StepOutcome<(), Infallible> {
        if unit.take().is_none() {
            return StepOutcome::InProgress;
        }
        ports.effects.packet_received =
            receipt(self.inbound.recv(&mut ports.enable_receive.then_some(())));
        ports.effects.notice_sent = receipt(self.outbound.send(&mut ports.notice)).is_some();
        StepOutcome::Complete(Ok(()))
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum VisitOrder {
    InitiatorFirst,
    TargetFirst,
}

pub(super) struct Hardware {
    initiator: Initiator,
    target: Target,
    order: VisitOrder,
}

impl Hardware {
    pub(super) fn new(order: VisitOrder) -> Self {
        let (send, receive) = channel(0);
        let (notify, listen) = channel(0);
        Self {
            initiator: Initiator {
                outbound: Then::new(Encode, send),
                inbound: listen,
            },
            target: Target {
                inbound: receive,
                outbound: notify,
            },
            order,
        }
    }
}

impl StagePorts for Hardware {
    type Input = ();
    type Output = ();
    type Error = Infallible;
}

impl Stage<Ports> for Hardware {
    fn step(&mut self, ports: &mut Ports, input: &mut Option<()>) -> StepOutcome<(), Infallible> {
        fn advance(
            actor: &mut impl Stage<Ports, Input = (), Output = (), Error = Infallible>,
            ports: &mut Ports,
        ) {
            assert_eq!(
                actor.step(ports, &mut Some(())),
                StepOutcome::Complete(Ok(()))
            );
        }
        if input.take().is_none() {
            return StepOutcome::InProgress;
        }
        match self.order {
            VisitOrder::InitiatorFirst => {
                advance(&mut self.initiator, ports);
                advance(&mut self.target, ports);
            }
            VisitOrder::TargetFirst => {
                advance(&mut self.target, ports);
                advance(&mut self.initiator, ports);
            }
        }
        StepOutcome::Complete(Ok(()))
    }
}
