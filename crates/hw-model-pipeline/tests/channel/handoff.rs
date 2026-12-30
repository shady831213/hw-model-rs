use hw_model_pipeline::channel::{LinkError::Disconnected, channel};
use hw_model_pipeline::{
    Stage,
    StepOutcome::{Complete, InProgress},
};

#[test]
fn endpoint_debug_does_not_require_or_expose_payload_debug() {
    struct Payload;
    let (mut tx, rx) = channel(1);
    assert_eq!(tx.send(&mut Some(Payload)), Complete(Ok(())));
    assert_eq!(format!("{tx:?} {rx:?}"), "Tx { .. } Rx { .. }");
}

#[test]
fn same_payload_pairs_ignore_unrelated_credit_and_executor_context() {
    let (mut a, mut rx_a) = channel(0);
    let (b, mut rx_b) = channel::<String>(0);
    let mut value = Some(String::from("A"));
    assert_eq!(rx_b.recv(&mut Some(())), InProgress);
    assert_eq!(a.receiver_posted(), Ok(false));
    assert_eq!(b.receiver_posted(), Ok(true));
    assert_eq!(a.send(&mut value), InProgress);
    assert_eq!(value.as_deref(), Some("A"));
    assert_eq!(rx_a.step(&mut 10, &mut Some(())), InProgress);
    assert_eq!(a.step(&mut "another context", &mut value), Complete(Ok(())));
    assert!(value.is_none());
    assert_eq!(rx_b.recv(&mut None), InProgress);
    assert_eq!(rx_a.recv(&mut None), Complete(Ok("A".to_owned())));
    assert_eq!(rx_a.recv(&mut None), InProgress);
}

#[test]
fn simultaneous_zero_one_and_three_slot_links_respect_their_own_capacity() {
    let (mut rendezvous, mut waiting) = channel(0);
    let (mut one, mut single) = channel(1);
    let (mut three, mut fifo) = channel(3);
    let mut narrow = Some(10);
    let mut head = Some(20);
    assert_eq!(rendezvous.send(&mut head), InProgress);
    assert_eq!(one.send(&mut narrow), Complete(Ok(())));
    narrow = Some(11);
    for word in [30, 31, 32] {
        assert_eq!(three.send(&mut Some(word)), Complete(Ok(())));
        assert_eq!(one.send(&mut narrow), InProgress);
        assert_eq!(narrow, Some(11));
    }
    // FIFO space is not a posted rendezvous credit. No receive, no pop.
    assert_eq!(three.receiver_posted(), Ok(false));
    assert_eq!(fifo.recv(&mut None), InProgress);
    let mut overflow = Some(33);
    assert_eq!(three.send(&mut overflow), InProgress);
    assert_eq!(overflow, Some(33));
    assert_eq!(single.recv(&mut Some(())), Complete(Ok(10)));
    assert_eq!(one.send(&mut narrow), Complete(Ok(())));
    assert_eq!(three.send(&mut overflow), InProgress);
    assert_eq!(rendezvous.send(&mut head), InProgress);
    assert_eq!(waiting.recv(&mut Some(())), InProgress);
    assert_eq!(rendezvous.send(&mut head), Complete(Ok(())));
    assert_eq!(waiting.recv(&mut None), Complete(Ok(20)));
    assert_eq!(fifo.recv(&mut Some(())), Complete(Ok(30)));
    assert_eq!(three.send(&mut overflow), Complete(Ok(())));
    for word in [31, 32, 33] {
        assert_eq!(fifo.recv(&mut Some(())), Complete(Ok(word)));
    }
    let mut demand = Some(());
    assert_eq!(fifo.recv(&mut demand), InProgress);
    assert!(demand.is_some());
    assert_eq!(single.recv(&mut Some(())), Complete(Ok(11)));
}

#[test]
fn a_full_fifo_preserves_optional_timing_annotations_without_interpreting_them() {
    #[derive(Debug, PartialEq, Eq)]
    struct Packet(String, Option<u64>);

    let (mut tx, mut rx) = channel(1);
    let mut now = 0;
    let mut previous = ("first", Some(900));
    let packet = |(id, stamp): (&str, Option<u64>)| Packet(id.to_owned(), stamp);
    assert_eq!(
        tx.step(&mut now, &mut Some(packet(previous))),
        Complete(Ok(()))
    );

    for next in [("second", Some(2)), ("third", None)] {
        let mut offer = Some(packet(next));
        for edge in [10, 50, 1_000] {
            let mut clock = edge;
            assert_eq!(tx.step(&mut clock, &mut offer), InProgress);
            assert_eq!(offer.as_ref(), Some(&packet(next)));
            assert_eq!(clock, edge);
        }
        // The queued packet is collectable even with 'now' below its stamp.
        assert_eq!(
            rx.step(&mut now, &mut Some(())),
            Complete(Ok(packet(previous)))
        );
        assert_eq!(tx.step(&mut now, &mut offer), Complete(Ok(())));
        assert!(offer.is_none());
        previous = next;
    }
    assert_eq!(
        rx.step(&mut now, &mut Some(())),
        Complete(Ok(packet(previous)))
    );
    assert_eq!(rx.step(&mut now, &mut Some(())), InProgress);
}

#[test]
fn receiver_drop_releases_committed_payloads_and_preserves_rejected_offers() {
    use std::rc::Rc;
    for capacity in [0, 2] {
        let (mut tx, mut rx) = channel(capacity);
        let payload = Rc::new(());
        if capacity == 0 {
            assert_eq!(rx.recv(&mut Some(())), InProgress);
        }
        assert_eq!(tx.send(&mut Some(payload.clone())), Complete(Ok(())));
        assert_eq!(Rc::strong_count(&payload), 2);
        drop(rx);
        assert_eq!(Rc::strong_count(&payload), 1);
        assert_eq!(tx.receiver_posted(), Err(Disconnected));
        let mut next = Some(payload);
        assert_eq!(tx.send(&mut next), Complete(Err(Disconnected)));
        assert!(next.is_some());
        assert_eq!(tx.send(&mut None), InProgress);
    }
}

#[test]
fn sender_drop_drains_fifo_and_terminates_an_unfilled_rendezvous_post() {
    let (mut tx, mut rx) = channel(2);
    for word in [4, 5] {
        assert_eq!(tx.send(&mut Some(word)), Complete(Ok(())));
    }
    drop(tx);
    for word in [4, 5] {
        assert_eq!(rx.recv(&mut Some(())), Complete(Ok(word)));
    }
    assert_eq!(rx.recv(&mut Some(())), Complete(Err(Disconnected)));
    let (tx, mut rx) = channel::<u8>(0);
    let mut credit = Some(());
    assert_eq!(rx.recv(&mut credit), InProgress);
    assert!(credit.is_none());
    drop(tx);
    assert_eq!(rx.recv(&mut credit), Complete(Err(Disconnected)));
    assert_eq!(rx.recv(&mut credit), InProgress);
}

#[test]
fn accepted_rendezvous_delivery_survives_sender_drop_and_does_not_take_a_new_post() {
    let (mut tx, mut rx) = channel(0);
    let mut post = Some(());
    assert_eq!(rx.recv(&mut post), InProgress);
    assert!(post.is_none());
    assert_eq!(tx.send(&mut Some(6)), Complete(Ok(())));
    drop(tx);
    let mut fresh = Some(());
    assert_eq!(rx.recv(&mut fresh), Complete(Ok(6)));
    assert!(fresh.is_some());
    assert_eq!(rx.recv(&mut fresh), Complete(Err(Disconnected)));
    assert!(fresh.is_some());
}

#[test]
fn an_empty_offer_does_not_consume_a_post_and_none_can_be_a_payload() {
    let (mut tx, mut rx) = channel::<Option<u8>>(0);
    assert_eq!(rx.try_recv(), Ok(None));
    assert_eq!(tx.try_send(&mut None), Ok(false));
    assert_eq!(tx.receiver_posted(), Ok(true));
    assert_eq!(tx.try_send(&mut Some(None)), Ok(true));
    assert_eq!(tx.receiver_posted(), Ok(false));
    assert_eq!(rx.try_recv(), Ok(Some(None)));
    assert_eq!(rx.try_recv(), Ok(None));
    let mut next = Some(());
    assert_eq!(rx.recv(&mut next), InProgress);
    assert_eq!(next, Some(()));
    drop(tx);
    assert_eq!(rx.recv(&mut None), Complete(Err(Disconnected)));
    assert_eq!(rx.recv(&mut None), InProgress);
}
