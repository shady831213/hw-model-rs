use super::*;
use Bank::{Inbox, Local};
use Request::{Read, Write};

#[test]
fn arbiter_alternates_when_both_fifos_stay_ready() {
    let (mut local, requests) = channel(1);
    let (mut peer, inbound) = channel(1);
    let mut arbiter = Arbiter::new(requests, inbound);
    let mut state = State::default();
    assert!(local.try_send(&mut Some(Read(0))).unwrap());
    assert!(peer.try_send(&mut Some(Read(1))).unwrap());

    for (tag, winner) in [Local, Inbox, Local, Inbox].into_iter().enumerate() {
        let tag = tag as u64;
        assert_eq!(arbiter.step(&mut state, &mut None), InProgress);
        let mut credit = Some(());
        assert_eq!(
            arbiter.step(&mut state, &mut credit),
            Complete(Ok((winner, Read(tag))))
        );
        assert_eq!(credit, None);
        // Refill the winner so the next grant must choose between two requests.
        let tx = if winner == Local {
            &mut local
        } else {
            &mut peer
        };
        assert!(tx.try_send(&mut Some(Read(tag + 2))).unwrap());
    }
}

#[test]
fn arbiter_skips_empty_inputs_without_spending_the_next_turn() {
    let (mut local, requests) = channel(1);
    let (mut peer, inbound) = channel(1);
    let mut arbiter = Arbiter::new(requests, inbound);
    let mut state = State::default();
    for tag in [0, 1] {
        assert!(local.try_send(&mut Some(Read(tag))).unwrap());
        assert_eq!(
            arbiter.step(&mut state, &mut Some(())),
            Complete(Ok((Local, Read(tag))))
        );
    }
    let mut credit = Some(());
    assert_eq!(arbiter.step(&mut state, &mut credit), InProgress);
    assert_eq!(credit, Some(()));
    assert!(local.try_send(&mut Some(Read(2))).unwrap());
    assert!(peer.try_send(&mut Some(Read(3))).unwrap());
    assert_eq!(
        arbiter.step(&mut state, &mut credit),
        Complete(Ok((Inbox, Read(3))))
    );
}

#[test]
fn stalled_router_keeps_the_routed_request() {
    let (local, mut local_rx) = channel(1);
    let (remote, mut remote_rx) = channel(1);
    let mut router = router(local, remote);
    let mut state = State::default();
    let mut first = Some((Inbox, Write(7)));
    assert_eq!(router.step(&mut state, &mut first), Complete(Ok(())));
    assert_eq!(first, None);
    let mut next = Some((Inbox, Read(8)));
    assert_eq!(router.step(&mut state, &mut next), InProgress);
    assert_eq!(next, Some((Inbox, Read(8))));
    assert_eq!(remote_rx.try_recv(), Ok(Some(Write(7))));
    assert_eq!(router.step(&mut state, &mut next), Complete(Ok(())));
    assert_eq!(next, None);
    assert_eq!(remote_rx.try_recv(), Ok(Some(Read(8))));
    assert_eq!(local_rx.try_recv(), Ok(None));
}

#[test]
fn memory_keeps_the_next_offer_through_feedback_and_reply_backpressure() {
    let (mut to_initiator, mut replies) = channel(1);
    let (to_peer, _peer) = channel(1);
    let earlier = Reply { tag: 1, value: 10 };
    assert!(to_initiator.try_send(&mut Some(earlier)).unwrap());
    let mut port = MemoryPort {
        to_initiator,
        to_peer,
    };
    let mut state = State::default();
    let mut read = Some((Local, Read(2)));
    assert_eq!(port.step(&mut state, &mut read), InProgress);
    assert!(read.is_none());
    let MemorySlot::Offered(access) = state.memory else {
        panic!("missing first access")
    };
    let mut next = Some((Local, Write(3)));
    state.memory = MemorySlot::Issued(access);
    assert_eq!(port.step(&mut state, &mut next), InProgress);
    state.memory = MemorySlot::Returned(access, Some(20));
    assert_eq!(port.step(&mut state, &mut next), InProgress);
    assert_eq!(replies.try_recv(), Ok(Some(earlier)));
    assert_eq!(port.step(&mut state, &mut next), Complete(Ok(())));
    assert_eq!(replies.try_recv(), Ok(Some(Reply { tag: 2, value: 20 })));
    assert_eq!(next, Some((Local, Write(3))));
    assert_eq!(state.ticket, 1);
    assert_eq!(port.step(&mut state, &mut next), InProgress);
    assert!(next.is_none());
    assert_eq!(state.ticket, 2);
    assert_eq!(replies.try_recv(), Ok(None));
}

#[test]
fn stalled_ingress_keeps_the_input_frame() {
    let (mut to_fabric, mut requests) = channel(1);
    let (returning, mut replies) = channel(1);
    assert!(to_fabric.try_send(&mut Some(Write(7))).unwrap());
    let mut bridge = ingress(to_fabric, returning);
    let mut slot = Some(Frame::Request(Read(8)));
    let mut credit = Some(());
    assert_eq!(bridge.step(&mut slot, &mut credit), InProgress);
    assert_eq!((slot, credit), (Some(Frame::Request(Read(8))), Some(())));
    assert_eq!(requests.try_recv(), Ok(Some(Write(7))));
    assert_eq!(bridge.step(&mut slot, &mut None), InProgress);
    assert_eq!(bridge.step(&mut slot, &mut credit), Complete(Ok(())));
    assert_eq!((slot, credit), (None, None));
    assert_eq!(requests.try_recv(), Ok(Some(Read(8))));
    assert_eq!(replies.try_recv(), Ok(None));
}

#[test]
fn egress_preserves_a_blocked_frame_then_prefers_replies() {
    let (mut tx, replies) = channel(1);
    let (mut issue, requests) = channel(1);
    let mut bridge = egress(replies, requests);
    let reply = Reply { tag: 7, value: 42 };
    assert!(tx.try_send(&mut Some(reply)).unwrap());
    assert!(issue.try_send(&mut Some(Read(2))).unwrap());
    let mut slot = Some(Frame::Request(Write(1)));
    let mut credit = Some(());
    assert_eq!(bridge.step(&mut slot, &mut credit), InProgress);
    assert_eq!(slot.take(), Some(Frame::Request(Write(1))));
    assert_eq!(credit, Some(()));
    assert_eq!(bridge.step(&mut slot, &mut None), InProgress);
    assert_eq!(slot, None);
    assert_eq!(bridge.step(&mut slot, &mut credit), Complete(Ok(())));
    assert_eq!(credit, None);
    assert_eq!(slot.take(), Some(Frame::Reply(reply)));
    assert_eq!(bridge.step(&mut slot, &mut Some(())), Complete(Ok(())));
    assert_eq!(slot.take(), Some(Frame::Request(Read(2))));
    assert_eq!(bridge.step(&mut slot, &mut Some(())), InProgress);
}
