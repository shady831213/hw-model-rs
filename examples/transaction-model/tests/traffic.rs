//! Fixed traffic contracts with literal expected observations, independent
//! of both the pipeline model and the queue-machine oracle.
#![cfg(test)]
mod callback_host;
use transaction_model::{
    Destination::*,
    Source::*,
    callback::Event::{Feedback, Submit},
};

#[test]
fn silent_peer_not_required_for_continuous_a_traffic() {
    let mut s = callback_host::Host::default();
    for tag in 1..=128 {
        assert_eq!(s.dispatch(Submit(A, Y, tag), true), Ok(None));
        assert_eq!((s.status().completed(A), s.status().last(A)), (tag, tag));
        assert!(s.status().idle);
    }
    assert_eq!((s.status().completed(B), s.status().issued), (0, 0));
}

#[test]
fn full_a_x_lane_does_not_block_b_y_or_confuse_returns() {
    let mut s = callback_host::Host::default();
    assert_eq!(s.dispatch(Submit(A, X, 1000), true), Ok(Some(1000)));
    assert_eq!(s.dispatch(Submit(A, X, 1001), true), Ok(None));
    for tag in 1..=128 {
        assert_eq!(s.dispatch(Submit(B, Y, tag), true), Ok(None));
        assert_eq!((s.status().completed(B), s.status().last(B)), (tag, tag));
        assert_eq!(
            (s.status().completed(A), s.status().issued, s.status().idle),
            (0, 1, false)
        );
    }
    assert_eq!(s.dispatch(Feedback(1000), true), Ok(Some(1001)));
    assert_eq!((s.status().completed(A), s.status().last(A)), (1, 1000));
    assert_eq!(s.dispatch(Feedback(1001), true), Ok(None));
    assert_eq!((s.status().completed(A), s.status().last(A)), (2, 1001));
    assert!(s.status().idle);
}

#[test]
fn parked_grant_survives_new_arrival_and_contended_handoffs_alternate() {
    let mut s = callback_host::Host::default();
    assert_eq!(s.dispatch(Submit(A, X, 10), true), Ok(Some(10)));
    assert_eq!(s.dispatch(Submit(B, X, 20), true), Ok(None));
    assert_eq!(s.dispatch(Submit(B, X, 21), true), Ok(None));
    assert_eq!(s.dispatch(Submit(A, X, 11), true), Ok(None));
    // B:20 was already waiting. Once it transfers, A:11 beats the
    // older B:21. This distinguishes per-output RR from global FIFO.
    for (done, next, src) in [(10, 20, A), (20, 11, B), (11, 21, A)] {
        assert_eq!(s.dispatch(Feedback(done), true), Ok(Some(next)));
        assert_eq!(s.status().last(src), done);
    }
    assert_eq!(s.dispatch(Feedback(21), true), Ok(None));
    assert_eq!(
        (
            s.status().last(B),
            s.status().issued,
            s.status().completed(A),
            s.status().completed(B)
        ),
        (21, 4, 2, 2)
    );
    assert!(s.status().idle);
}

#[test]
fn blocked_head_orders_its_own_ingress_not_the_other_ingress() {
    let mut s = callback_host::Host::default();
    assert_eq!(s.dispatch(Submit(B, X, 1), true), Ok(Some(1)));
    assert_eq!(s.dispatch(Submit(A, X, 2), true), Ok(None));
    assert_eq!(s.dispatch(Submit(A, Y, 3), true), Ok(None)); // behind A:2, not yet serviced
    assert_eq!(s.dispatch(Submit(B, Y, 4), true), Ok(None));
    assert_eq!((s.status().completed(A), s.status().last(B)), (0, 4));
    assert_eq!(s.dispatch(Feedback(1), true), Ok(Some(2)));
    assert_eq!((s.status().last(A), s.status().last(B)), (3, 1));
    assert_eq!(s.dispatch(Feedback(2), true), Ok(None));
    assert_eq!(
        (
            s.status().last(A),
            s.status().completed(A),
            s.status().completed(B)
        ),
        (2, 2, 2)
    );
}
