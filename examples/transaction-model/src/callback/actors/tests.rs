use super::{CallbackRequester, DmaTarget};
use crate::{
    Destination::X,
    Error,
    Source::A,
    protocol::{Initiator, Target, link},
};
use hw_model_pipeline::{
    Device,
    StepOutcome::{Complete, InProgress},
};

#[test]
fn a_blocked_requester_retires_the_earlier_reply_without_losing_its_command() {
    let (a, x) = link(0);
    let mut hardware = CallbackRequester::hardware(Initiator::new(A, a));
    let mut source = CallbackRequester::default();
    let (mut requests, mut replies) = Target::new(X, x).split();
    source.submit((X, 7)).unwrap();
    assert!(matches!(requests.recv(&mut Some(())), InProgress));
    assert_eq!(hardware.step(&mut source), Ok(InProgress));
    let Complete(Ok(first)) = requests.recv(&mut None) else {
        panic!("missing first request");
    };
    assert_eq!(first.tag(), 7);
    assert_eq!(
        replies.reply(&mut Some(first.into_reply())),
        Complete(Ok(()))
    );

    // No second receive has been posted. Only the return lane can progress.
    source.submit((X, 8)).unwrap();
    assert_eq!(hardware.step(&mut source), Ok(InProgress));
    assert_eq!(source.retired.take(), Some(7));
    assert!(source.account.contains(8));
    assert!(!source.mailbox_free());
    assert!(matches!(requests.recv(&mut Some(())), InProgress));
    assert_eq!(hardware.step(&mut source), Ok(InProgress));
    let Complete(Ok(second)) = requests.recv(&mut None) else {
        panic!("lost blocked command");
    };
    assert_eq!(second.tag(), 8);
    assert!(source.mailbox_free());
    assert_eq!(source.retired, None);
}

#[test]
fn a_blocked_reply_holds_the_target_until_the_handoff_tick() {
    let (a, x) = link(1);
    let (mut requests, mut replies) = Initiator::new(A, a).split();
    let mut hardware = DmaTarget::hardware(Target::new(X, x));
    let mut target = DmaTarget::default();
    for tag in [7, 8] {
        assert_eq!(requests.send(&mut Some((X, tag))), Complete(Ok(())));
        assert_eq!(hardware.step(&mut target), Ok(InProgress));
        assert_eq!(target.read_effect.take(), Some(tag));
        target.finish_read().unwrap();
    }
    // Reply 7 fills the FIFO. Reply 8 blocks the next read.
    assert_eq!(requests.send(&mut Some((X, 9))), Complete(Ok(())));
    assert_eq!(hardware.step(&mut target), Ok(InProgress));
    assert_eq!(target.read_effect, None);
    let Complete(Ok(first)) = replies.recv(&mut Some(())) else {
        panic!("missing first reply");
    };
    assert_eq!(first.tag(), 7);
    assert_eq!(hardware.step(&mut target), Ok(InProgress));
    assert_eq!(target.read_effect.take(), Some(9));
    assert_eq!(target.issued, 3);
    let Complete(Ok(second)) = replies.recv(&mut Some(())) else {
        panic!("lost blocked reply");
    };
    assert_eq!(second.tag(), 8);
}

#[test]
fn a_reserved_source_credit_does_not_authorize_an_unissued_reply() {
    // Obtain a real A:7 reply from an independent connection.
    let (a, x) = link(1);
    let (mut tx, _) = Initiator::new(A, a).split();
    let (mut rx, _) = Target::new(X, x).split();
    assert_eq!(tx.send(&mut Some((X, 7))), Complete(Ok(())));
    let Complete(Ok(request)) = rx.recv(&mut Some(())) else {
        panic!("expected a request");
    };

    // The actual target never posts request credit. The send cannot have left A.
    let (a, x) = link(0);
    let mut hardware = CallbackRequester::hardware(Initiator::new(A, a));
    let (_requests, mut replies) = Target::new(X, x).split();
    let mut source = CallbackRequester::default();
    source.submit((X, 7)).unwrap();
    assert_eq!(hardware.step(&mut source), Ok(InProgress));
    assert_eq!(
        replies.reply(&mut Some(request.into_reply())),
        Complete(Ok(()))
    );
    assert_eq!(
        hardware.step(&mut source),
        Ok(Complete(Err(Error::Internal)))
    );
    assert!(source.account.contains(7));
    assert_eq!(source.retired, None);
    assert!(!source.mailbox_free());
}
