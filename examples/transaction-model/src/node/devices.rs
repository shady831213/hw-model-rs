//! Fabric, memory target and peer bridge. The initiator is supplied separately.
#[cfg(test)]
mod tests;

use super::{Access, Bank, Error, Frame, MemorySlot, Reply, Request, State};
use hw_model_pipeline::channel::{Rx, Tx, channel};
use hw_model_pipeline::{
    Device, PipelineExt, Stage, StagePorts,
    StepOutcome::{self, Complete, InProgress},
    device, map_error, stage_fn,
};

pub(super) type Routed = (Bank, Request);

/// Only this end of the connection is visible to an initiator.
pub(super) struct Initiator {
    pub issue: Tx<Routed>,
    pub results: [Rx<Reply>; 2],
}

pub(super) fn wire() -> (impl Device<State, Error = Error> + Send, Initiator) {
    let (issue, issued) = channel(1);
    let (local, local_requests) = channel(1);
    let (remote, requests) = channel(1);
    let (to_fabric, inbound) = channel(1);
    let (to_initiator, local_result) = channel(1);
    let (to_peer, replies) = channel(1);
    let (returning, remote_result) = channel(1);

    let initiator = Initiator {
        issue,
        results: [local_result, remote_result],
    };
    let route = device(map_error(issued, Error::from).then(router(local, remote)));

    let arbiter = Arbiter::new(local_requests, inbound);
    let memory = MemoryPort {
        to_initiator,
        to_peer,
    };
    let access = device(arbiter.then(memory));

    let incoming = device(ingress(to_fabric, returning)).on(|s: &mut State| &mut s.incoming);
    let outgoing = device(egress(replies, requests)).on(|s: &mut State| &mut s.outgoing);
    let bridge = incoming.and(outgoing);
    (route.and(access).and(bridge), initiator)
}

fn router(
    mut local: Tx<Request>,
    mut remote: Tx<Request>,
) -> impl Stage<State, Input = Routed, Output = (), Error = Error> {
    stage_fn(move |_: &mut State, input: &mut Option<Routed>| {
        let Some((bank, op)) = *input else {
            return InProgress;
        };
        let tx = match bank {
            Bank::Local => &mut local,
            Bank::Inbox => &mut remote,
        };
        let Complete(result) = tx.send(&mut Some(op)) else {
            return InProgress;
        };
        input.take();
        Complete(result.map_err(Error::from))
    })
}

/// Both one-entry FIFOs feed one memory pipeline. Only a dequeue changes priority.
struct Arbiter {
    local: Rx<Request>,
    inbound: Rx<Request>,
    preferred: Bank,
}

impl Arbiter {
    const fn new(local: Rx<Request>, inbound: Rx<Request>) -> Self {
        Self {
            local,
            inbound,
            preferred: Bank::Local,
        }
    }
}

impl StagePorts for Arbiter {
    type Input = ();
    type Output = Routed;
    type Error = Error;
}

impl Stage<State> for Arbiter {
    fn step(&mut self, _: &mut State, credit: &mut Option<()>) -> StepOutcome<Routed, Error> {
        if credit.is_none() {
            return InProgress;
        }
        let mut ports = [
            (Bank::Local, &mut self.local),
            (Bank::Inbox, &mut self.inbound),
        ];
        if self.preferred == Bank::Inbox {
            ports.swap(0, 1);
        }
        for (bank, port) in ports {
            let Complete(result) = port.recv(credit) else {
                continue;
            };
            let op = match result {
                Ok(op) => op,
                Err(e) => {
                    credit.take();
                    return Complete(Err(e.into()));
                }
            };
            self.preferred = match bank {
                Bank::Local => Bank::Inbox,
                Bank::Inbox => Bank::Local,
            };
            return Complete(Ok((bank, op)));
        }
        InProgress
    }
}

fn ingress(
    mut to_fabric: Tx<Request>,
    mut returning: Tx<Reply>,
) -> impl Stage<Option<Frame>, Input = (), Output = (), Error = Error> {
    stage_fn(move |slot: &mut Option<Frame>, credit: &mut Option<()>| {
        if credit.is_none() {
            return InProgress;
        }
        let outcome = match *slot {
            Some(Frame::Request(op)) => to_fabric.send(&mut Some(op)),
            Some(Frame::Reply(reply)) => returning.send(&mut Some(reply)),
            None => return InProgress,
        };
        let Complete(result) = outcome else {
            return InProgress;
        };
        credit.take();
        if result.is_ok() {
            slot.take();
        }
        Complete(result.map_err(Error::from))
    })
}

fn egress(
    mut replies: Rx<Reply>,
    mut requests: Rx<Request>,
) -> impl Stage<Option<Frame>, Input = (), Output = (), Error = Error> {
    stage_fn(move |slot: &mut Option<Frame>, credit: &mut Option<()>| {
        if credit.is_none() || slot.is_some() {
            return InProgress;
        }
        let frame = match replies.recv(credit) {
            Complete(result) => result.map(Frame::Reply),
            InProgress => match requests.recv(credit) {
                Complete(result) => result.map(Frame::Request),
                InProgress => return InProgress,
            },
        };
        match frame {
            Ok(frame) => {
                *slot = Some(frame);
                Complete(Ok(()))
            }
            Err(e) => {
                credit.take();
                Complete(Err(e.into()))
            }
        }
    })
}

struct MemoryPort {
    to_initiator: Tx<Reply>,
    to_peer: Tx<Reply>,
}

impl StagePorts for MemoryPort {
    type Input = Routed;
    type Output = ();
    type Error = Error;
}

impl Stage<State> for MemoryPort {
    fn step(&mut self, s: &mut State, input: &mut Option<Routed>) -> StepOutcome<(), Error> {
        if matches!(s.memory, MemorySlot::Idle)
            && let Some((bank, op)) = input.take()
        {
            let Some(ticket) = s.ticket.checked_add(1) else {
                return Complete(Err(Error::TicketOverflow));
            };
            s.ticket = ticket;
            s.memory = MemorySlot::Offered(Access { ticket, bank, op });
        }
        let MemorySlot::Returned(access, data) = s.memory else {
            return InProgress;
        };
        match (access.op, data) {
            (Request::Write(value), None) => {
                if access.bank == Bank::Inbox {
                    s.view.inbox = value;
                    s.target_work -= 1;
                }
            }
            (Request::Read(tag), Some(value)) => {
                let tx = match access.bank {
                    Bank::Local => &mut self.to_initiator,
                    Bank::Inbox => &mut self.to_peer,
                };
                match tx.try_send(&mut Some(Reply { tag, value })) {
                    Err(e) => return Complete(Err(e.into())),
                    Ok(false) => return InProgress,
                    Ok(true) if access.bank == Bank::Inbox => s.view.served += 1,
                    Ok(true) => {}
                }
            }
            _ => return Complete(Err(Error::BadFeedback)),
        }
        s.memory = MemorySlot::Idle;
        Complete(Ok(()))
    }
}
