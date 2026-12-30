//! Continuous 2x2 fabric on immediate links. Only peer actions create credit.
#![cfg(test)]
use hw_model_pipeline::{Operation, Stage, StepOutcome};
use transaction_model::{
    Destination::{X, Y},
    Error,
    Source::{A, B},
    fabric::Fabric,
};

fn visit(fabric: &mut Fabric) {
    assert_eq!(
        fabric.step(&mut (), &mut Some(())),
        StepOutcome::Complete(Ok(()))
    );
}

// The peer controls which operation is offered. The fabric keeps running;
// only that operation's own receipt succeeds, never hitting the watchdog.
fn finish<S: Stage<(), Error = Error>>(
    fabric: &mut Fabric,
    stage: &mut S,
    input: S::Input,
) -> S::Output {
    let mut pending = Operation::new(input);
    for _ in 0..64 {
        visit(fabric);
        if let StepOutcome::Complete(result) = pending.step(stage, &mut ()).unwrap() {
            return result.unwrap();
        }
    }
    panic!("peer operation did not complete");
}

#[test]
fn both_ingresses_need_credit_and_a_blocked_target_does_not_block_its_peer() {
    let (mut fabric, [a, b], [x, y]) = Fabric::wire(0);
    let (mut issue_a, mut returns_a) = a.split();
    let (mut issue_b, mut returns_b) = b.split();
    let (mut at_x, mut from_x) = x.split();
    let (mut at_y, mut from_y) = y.split();

    // No ingress receiver has run. Both real offers stay with their sources.
    let mut a = Some((X, 7));
    let mut b = Some((Y, 7));
    assert_eq!(issue_a.send(&mut a), StepOutcome::InProgress);
    assert_eq!(issue_b.send(&mut b), StepOutcome::InProgress);
    assert_eq!((a, b), (Some((X, 7)), Some((Y, 7))));
    visit(&mut fabric); // empty fabric posts both ingress receives
    assert_eq!(issue_a.send(&mut a), StepOutcome::Complete(Ok(())));
    assert_eq!(issue_b.send(&mut b), StepOutcome::Complete(Ok(())));
    assert_eq!((a, b), (None, None));

    let mut next = Some((Y, 8));
    assert_eq!(issue_a.send(&mut next), StepOutcome::InProgress);
    let req = finish(&mut fabric, &mut at_y, ());
    assert_eq!((req.source(), req.tag()), (B, 7));
    finish(&mut fabric, &mut from_y, req.into_reply());
    let reply = finish(&mut fabric, &mut returns_b, ());
    assert_eq!((reply.source(), reply.tag()), (B, 7));
    assert_eq!(issue_a.send(&mut next), StepOutcome::InProgress);
    assert_eq!(next, Some((Y, 8)));

    // Only now can X receive A:7 and thereby free A's ingress for A:8.
    let req = finish(&mut fabric, &mut at_x, ());
    assert_eq!((req.source(), req.tag()), (A, 7));
    finish(&mut fabric, &mut from_x, req.into_reply());
    let reply = finish(&mut fabric, &mut returns_a, ());
    assert_eq!((reply.source(), reply.tag()), (A, 7));
    assert_eq!(issue_a.send(&mut next), StepOutcome::Complete(Ok(())));
    assert!(next.is_none());
    let req = finish(&mut fabric, &mut at_y, ());
    assert_eq!((req.source(), req.tag()), (A, 8));
    finish(&mut fabric, &mut from_y, req.into_reply());
    let reply = finish(&mut fabric, &mut returns_a, ());
    assert_eq!((reply.source(), reply.tag()), (A, 8));
}

#[test]
fn crossed_routes_and_two_sources_contending_for_one_target() {
    let (mut fabric, [a, b], [x, y]) = Fabric::wire(0);
    let (mut issue_a, mut returns_a) = a.split();
    let (mut issue_b, mut returns_b) = b.split();
    let (mut at_x, mut from_x) = x.split();
    let (mut at_y, mut from_y) = y.split();
    finish(&mut fabric, &mut issue_a, (Y, 11));
    finish(&mut fabric, &mut issue_b, (X, 22));
    let x = finish(&mut fabric, &mut at_x, ());
    let y = finish(&mut fabric, &mut at_y, ());
    assert_eq!((x.source(), x.tag()), (B, 22));
    assert_eq!((y.source(), y.tag()), (A, 11));
    finish(&mut fabric, &mut from_x, x.into_reply());
    finish(&mut fabric, &mut from_y, y.into_reply());
    assert_eq!(finish(&mut fabric, &mut returns_a, ()).tag(), 11);
    assert_eq!(finish(&mut fabric, &mut returns_b, ()).tag(), 22);

    finish(&mut fabric, &mut issue_a, (Y, 30));
    finish(&mut fabric, &mut issue_b, (Y, 30));
    let first = finish(&mut fabric, &mut at_y, ());
    let second = finish(&mut fabric, &mut at_y, ());
    assert_ne!(first.source(), second.source());
    for request in [second, first] {
        let source = request.source();
        finish(&mut fabric, &mut from_y, request.into_reply());
        let returns = match source {
            A => &mut returns_a,
            B => &mut returns_b,
        };
        let reply = finish(&mut fabric, returns, ());
        assert_eq!((reply.source(), reply.tag()), (source, 30));
    }
}
