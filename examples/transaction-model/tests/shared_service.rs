//! A delayed miss must still belong to the same request when a shared
//! translation slot becomes free. This checks composition, not a `PCIe` protocol.
#![cfg(test)]
#![expect(
    clippy::indexing_slicing,
    reason = "Invalid fixture indices must fail the test"
)]
use hw_model_pipeline::channel::{LinkError, Rx, Tx, channel};
use hw_model_pipeline::{
    Device, Stage, StagePorts,
    StepOutcome::{self, Complete, InProgress},
    device,
};

// Each port can reuse its own request number. Candidates are move-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    id: usize,
    generation: u8,
}
#[derive(Debug, PartialEq, Eq)]
struct Miss(Box<Key>);

#[derive(Default)]
struct Port {
    owners: [Option<Key>; 2],
    offer: Option<Miss>,
}

impl Port {
    fn admit(&mut self, key: Key) {
        assert!(self.owners[key.id].replace(key).is_none());
        assert!(self.offer.replace(Miss(Box::new(key))).is_none());
    }
}

struct Endpoint {
    requests: Tx<Miss>,
    replies: Rx<Key>,
}

impl StagePorts for Endpoint {
    type Input = ();
    type Output = ();
    type Error = LinkError;
}

impl Stage<Port> for Endpoint {
    fn step(&mut self, port: &mut Port, input: &mut Option<()>) -> StepOutcome<(), LinkError> {
        if input.take().is_none() {
            return InProgress;
        }
        // A blocked miss still allows an independent lookup to finish.
        if let Complete(Err(e)) = self.requests.send(&mut port.offer) {
            return Complete(Err(e));
        }
        match self.replies.try_recv() {
            Ok(Some(reply)) => {
                assert_eq!(port.owners[reply.id].take(), Some(reply));
                if port.offer.as_ref().is_some_and(|m| *m.0 == reply) {
                    port.offer = None;
                }
            }
            Ok(None) => {}
            Err(e) => return Complete(Err(e)),
        }
        Complete(Ok(()))
    }
}

#[derive(Default)]
struct Board {
    ports: [Port; 2],
    next: usize,
    slot: Option<(usize, Key)>,
}

struct MissArbiter([Rx<Miss>; 2]);

impl StagePorts for MissArbiter {
    type Input = ();
    type Output = ();
    type Error = LinkError;
}

impl Stage<Board> for MissArbiter {
    fn step(&mut self, b: &mut Board, input: &mut Option<()>) -> StepOutcome<(), LinkError> {
        if input.take().is_none() {
            return InProgress;
        }
        if b.slot.is_some() {
            return Complete(Ok(()));
        }
        for i in [b.next, 1 - b.next] {
            match self.0[i].try_recv() {
                Ok(Some(Miss(key))) if b.ports[i].owners[key.id] == Some(*key) => {
                    b.slot = Some((i, *key));
                    b.next = 1 - i;
                    break;
                }
                Ok(_) => {}
                Err(e) => return Complete(Err(e)),
            }
        }
        Complete(Ok(()))
    }
}

fn wire(reverse: bool) -> (impl Device<Board, Error = LinkError>, [Tx<Key>; 2]) {
    let (tx_a, rx_a) = channel(1);
    let (tx_b, rx_b) = channel(1);
    let (reply_a, ret_a) = channel(1);
    let (reply_b, ret_b) = channel(1);
    let a = Endpoint {
        requests: tx_a,
        replies: ret_a,
    };
    let b = Endpoint {
        requests: tx_b,
        replies: ret_b,
    };
    let a = device(a).on(|b: &mut Board| &mut b.ports[0]);
    let b = device(b).on(|b: &mut Board| &mut b.ports[1]);
    let ports = if reverse {
        b.and(a).boxed()
    } else {
        a.and(b).boxed()
    };
    // The service sees both candidates. The port traversal does not grant a slot.
    (
        ports.and(device(MissArbiter([rx_a, rx_b]))),
        [reply_a, reply_b],
    )
}

const OLD: Key = Key {
    id: 0,
    generation: 1,
};
const NEW: Key = Key {
    id: 0,
    generation: 2,
};

const OTHER: Key = Key {
    id: 1,
    generation: 1,
};

#[test]
fn a_single_slot_follows_the_turn_even_when_the_other_port_runs_first() {
    for reverse in [false, true] {
        for next in [0, 1] {
            let (mut system, _returns) = wire(reverse);
            let mut b = Board {
                next,
                ..Board::default()
            };
            for p in &mut b.ports {
                p.admit(OLD);
            }
            assert_eq!(system.step(&mut b), Ok(InProgress));
            assert_eq!(b.slot.take(), Some((next, OLD)));
            assert_eq!(b.next, 1 - next);
            // Both contenders are ready again. The previous winner must yield.
            b.ports[next].admit(OTHER);
            assert_eq!(system.step(&mut b), Ok(InProgress));
            assert_eq!(b.slot.take(), Some((1 - next, OLD)));
            assert_eq!(b.next, next);
            assert_eq!(system.step(&mut b), Ok(InProgress));
            assert_eq!(b.slot.take(), Some((next, OTHER)));
            assert_eq!(b.next, 1 - next);
        }
    }
}

#[test]
fn stale_candidate_cannot_take_a_turn_or_attach_to_a_reused_id() {
    for reverse in [false, true] {
        let (mut system, [mut reply_a, _reply_b]) = wire(reverse);
        let mut b = Board::default();
        // B occupies the slot. Resource pressure leaves the next A candidate in its FIFO.
        b.ports[1].admit(OLD);
        assert_eq!(system.step(&mut b), Ok(InProgress));
        assert_eq!(b.slot, Some((1, OLD)));
        b.ports[0].admit(OLD);
        assert!(reply_a.try_send(&mut Some(OLD)).unwrap());
        assert_eq!(system.step(&mut b), Ok(InProgress));
        assert_eq!(b.ports[0].owners[OLD.id], None);
        b.ports[0].admit(NEW);
        b.slot = None;
        // The old A candidate blocks NEW, then fails the generation check at the service.
        assert_eq!(system.step(&mut b), Ok(InProgress));
        assert_eq!(b.slot, None);
        assert_eq!(b.next, 0);
        assert_eq!(b.ports[0].offer.as_ref().map(|m| *m.0), Some(NEW));
        assert_eq!(system.step(&mut b), Ok(InProgress));
        assert_eq!(b.slot.take(), Some((0, NEW)));
        assert_eq!(system.step(&mut b), Ok(InProgress));
        assert_eq!(b.slot, None);
    }
}

#[test]
fn a_blocked_send_cannot_hold_up_a_reply_or_the_other_port() {
    for reverse in [false, true] {
        let (mut system, [mut reply_a, _reply_b]) = wire(reverse);
        let mut b = Board::default();
        b.ports[1].admit(OLD);
        assert_eq!(system.step(&mut b), Ok(InProgress));
        assert_eq!(b.slot, Some((1, OLD)));
        b.ports[0].admit(OLD);
        assert_eq!(system.step(&mut b), Ok(InProgress));
        assert!(b.ports[0].offer.is_none());
        // Both A entries are live. OLD blocks OTHER in the request direction.
        // Its independent reply must not discard or recreate OTHER's descriptor.
        b.ports[0].admit(OTHER);
        b.ports[1].admit(OTHER);
        let original = std::ptr::from_ref(&*b.ports[0].offer.as_ref().unwrap().0);
        assert!(reply_a.try_send(&mut Some(OLD)).unwrap());
        b.slot = None;
        assert_eq!(system.step(&mut b), Ok(InProgress));
        assert_eq!(b.ports[0].owners, [None, Some(OTHER)]);
        let retained = &*b.ports[0].offer.as_ref().unwrap().0;
        assert_eq!(*retained, OTHER);
        assert!(std::ptr::eq(original, retained));
        assert_eq!(b.slot.take(), Some((1, OTHER)));
        assert_eq!(system.step(&mut b), Ok(InProgress));
        assert_eq!(b.slot.take(), Some((0, OTHER)));
        assert_eq!(system.step(&mut b), Ok(InProgress));
        assert_eq!(b.slot, None);
    }
}
