#![expect(
    clippy::many_single_char_names,
    reason = "Letters identify the ports in the topology"
)]
use super::{Switch, SwitchError};
use hw_model_pipeline::channel::channel;
use hw_model_pipeline::{Stage, StepOutcome};
use std::rc::Rc;

#[derive(Debug, PartialEq)]
struct Word {
    dest: usize,
    seq: u32,
}

#[test]
fn an_unroutable_word_is_a_terminal_configuration_error_not_a_retry() {
    let (mut tx, input) = channel(0);
    let (output, mut rx) = channel(0);
    let mut switch = Switch::new([input], [output], |w: &Rc<Word>| w.dest);
    let witness = Rc::new(Word { dest: 1, seq: 42 });
    let mut original = Some(Rc::clone(&witness));
    for _ in 0..3 {
        let result = switch.step(&mut (), &mut Some(()));
        if result == StepOutcome::Complete(Err(SwitchError::InvalidDestination(1))) {
            assert!(original.is_none(), "custody already transferred");
            assert_eq!(rx.recv(&mut None), StepOutcome::InProgress);
            assert_eq!(Rc::strong_count(&witness), 2);
            drop(switch);
            assert_eq!(Rc::strong_count(&witness), 1);
            return;
        }
        assert!(matches!(result, StepOutcome::Complete(Ok(()))));
        if let StepOutcome::Complete(result) = tx.send(&mut original) {
            result.unwrap();
        }
        assert_eq!(rx.recv(&mut Some(())), StepOutcome::InProgress);
    }
    panic!("invalid route was never reported");
}

// Input 1 first claims X while it is closed. Input 0 then competes for X;
// input 2 sends to Y and subsequently also competes for X. The output never
// saw a speculative word and closing X must have no global effect on Y.
#[test]
fn locked_grant_and_round_robin_rotation_are_per_output() {
    for interconnect_first in [false, true] {
        let (mut a, in_a) = channel(0);
        let (mut b, in_b) = channel(0);
        let (mut c, in_c) = channel(0);
        let (out_x, mut x) = channel(0);
        let (out_y, mut y) = channel(0);
        let mut fabric = Switch::new([in_a, in_b, in_c], [out_x, out_y], |w: &Word| w.dest);
        // C's first Y round trip lets B acquire the closed X output before A competes.
        let (mut wa, mut wb, mut wc) = (
            None,
            Some(Word { dest: 0, seq: 11 }),
            Some(Word { dest: 1, seq: 1 }),
        );
        let (mut injected_a, mut injected_c) = (false, false);
        let (mut xs, mut ys) = (vec![], vec![]);
        for _ in 0..80 {
            if !injected_a && ys == [1] {
                assert!(wb.is_none() && wc.is_none() && xs.is_empty());
                injected_a = true;
                wa = Some(Word { dest: 0, seq: 12 });
                wc = Some(Word { dest: 1, seq: 13 });
            }
            if !injected_c && ys == [1, 13] {
                injected_c = true;
                assert!(xs.is_empty() && wc.is_none());
                wc = Some(Word { dest: 0, seq: 14 });
            }
            let open_x = injected_c && wc.is_none();
            if interconnect_first {
                assert_eq!(
                    fabric.step(&mut (), &mut Some(())),
                    StepOutcome::Complete(Ok(()))
                );
            }
            for (tx, offered) in [(&mut a, &mut wa), (&mut b, &mut wb), (&mut c, &mut wc)] {
                if let StepOutcome::Complete(sent) = tx.send(offered) {
                    sent.unwrap();
                }
            }
            if let StepOutcome::Complete(w) = x.recv(&mut open_x.then_some(())) {
                xs.push(w.unwrap().seq);
            }
            if let StepOutcome::Complete(w) = y.recv(&mut Some(())) {
                ys.push(w.unwrap().seq);
            }
            if !interconnect_first {
                assert_eq!(
                    fabric.step(&mut (), &mut Some(())),
                    StepOutcome::Complete(Ok(()))
                );
            }
        }
        assert_eq!(xs, [11, 14, 12]);
        assert_eq!(ys, [1, 13]);
        assert!(wa.is_none() && wb.is_none() && wc.is_none());
        for producer in [&a, &b, &c] {
            assert_eq!(producer.receiver_posted(), Ok(true));
        }
    }
}

#[test]
fn a_disconnected_egress_reports_its_stage_error_without_discarding_the_head() {
    use hw_model_pipeline::channel::LinkError;
    let (mut tx, input) = channel(0);
    let (output, sink) = channel(0);
    let mut fabric = Switch::new([input], [output], |w: &Rc<Word>| w.dest);
    let witness = Rc::new(Word { dest: 0, seq: 42 });
    let mut offer = Some(Rc::clone(&witness));
    assert_eq!(fabric.step(&mut (), &mut None), StepOutcome::InProgress);
    assert_eq!(tx.receiver_posted(), Ok(false));
    drop(sink);
    assert_eq!(tx.send(&mut offer), StepOutcome::InProgress);
    assert_eq!(
        fabric.step(&mut (), &mut Some(())),
        StepOutcome::Complete(Ok(()))
    );
    assert_eq!(tx.send(&mut offer), StepOutcome::Complete(Ok(())));
    assert_eq!(
        fabric.step(&mut (), &mut Some(())),
        StepOutcome::Complete(Ok(()))
    );
    assert_eq!(
        fabric.step(&mut (), &mut Some(())),
        StepOutcome::Complete(Err(SwitchError::Link(LinkError::Disconnected)))
    );
    assert!(offer.is_none());
    assert_eq!(Rc::strong_count(&witness), 2);
    drop(fabric);
    assert_eq!(Rc::strong_count(&witness), 1);
}

#[test]
fn a_parked_head_rearms_its_ingress_on_output_transfer_not_downstream_collection() {
    use StepOutcome::{Complete, InProgress};
    let (mut a, from_a) = channel(0);
    let (mut b, from_b) = channel(0);
    let (to_x, mut x) = channel(0);
    let (to_y, mut y) = channel(0);
    let mut fabric = Switch::new([from_a, from_b], [to_x, to_y], |w: &Word| w.dest);
    let mut visit = || assert_eq!(fabric.step(&mut (), &mut Some(())), Complete(Ok(())));
    visit(); // Post ingress credit. X has not posted any output credit.
    assert_eq!(
        a.send(&mut Some(Word { dest: 0, seq: 1 })),
        Complete(Ok(()))
    );
    assert_eq!(
        b.send(&mut Some(Word { dest: 1, seq: 9 })),
        Complete(Ok(()))
    );
    assert_eq!(y.recv(&mut Some(())), InProgress);
    let mut younger = Some(Word { dest: 1, seq: 2 });
    let mut independent = Vec::new();
    for _ in 0..8 {
        visit();
        assert_eq!(a.send(&mut younger), InProgress);
        assert_eq!(younger, Some(Word { dest: 1, seq: 2 }));
        if let Complete(result) = y.recv(&mut Some(())) {
            independent.push(result.unwrap().seq);
        }
    }
    assert_eq!(independent, [9]); // B can use the same Y that A's second word wants.

    assert_eq!(x.recv(&mut Some(())), InProgress);
    visit();
    assert_eq!(a.send(&mut younger), Complete(Ok(()))); // X has not collected word 1.
    let mut follows = Vec::new();
    for _ in 0..8 {
        visit();
        if let Complete(result) = y.recv(&mut Some(())) {
            follows.push(result.unwrap().seq);
        }
    }
    assert_eq!(follows, [2]);
    assert_eq!(x.recv(&mut None), Complete(Ok(Word { dest: 0, seq: 1 })));
    assert_eq!(x.recv(&mut None), InProgress);
}
