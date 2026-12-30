//! Direct protocol contracts: no switch, clock, or policy can hide a port error.
#![cfg(test)]
use hw_model_pipeline::{Device, Operation, Stage, StepOutcome};
use transaction_model::{
    Destination::{X, Y},
    Error,
    Source::{A, B},
    pattern::{Bench, TwoSlotDma, responder},
    protocol::{Initiator, Reply, Target, link},
};

fn completed<T>(result: StepOutcome<T, Error>) -> T {
    let StepOutcome::Complete(Ok(value)) = result else {
        panic!("expected immediate acceptance");
    };
    value
}

// A genuine source-correct reply from another link lets us inject a bad tag.
fn foreign_reply(tag: u64) -> Reply {
    let (a, x) = link(1);
    let (mut sender, _) = Initiator::new(A, a).split();
    let (mut peer, _) = Target::new(X, x).split();
    completed(sender.send(&mut Some((X, tag))));
    completed(peer.recv(&mut Some(()))).into_reply()
}

// Directed peer: advance the DMA only while this particular handoff is
// waiting. The bound catches lack of progress, not a required visit count.
fn exchange<S: Stage<(), Error = Error>>(
    stage: &mut S,
    input: S::Input,
    mut advance_dma: impl FnMut(),
) -> S::Output {
    let mut op = Operation::new(input);
    for _ in 0..64 {
        match op.step(stage, &mut ()).unwrap() {
            StepOutcome::Complete(result) => return result.unwrap(),
            StepOutcome::InProgress => advance_dma(),
        }
    }
    panic!("peer handoff did not complete");
}

#[test]
fn a_collects_its_first_reply_while_its_second_send_is_still_blocked() {
    let (a, x) = link(0);
    let (mut send, mut replies) = Initiator::new(A, a).split();
    let (mut requests, mut echo) = Target::new(X, x).split();
    let mut request_credit = Some(());
    assert!(matches!(
        requests.recv(&mut request_credit),
        StepOutcome::InProgress
    ));
    completed(send.send(&mut Some((X, 71))));
    let first = completed(requests.recv(&mut request_credit));
    assert_eq!((first.source(), first.tag()), (A, 71));

    let mut next = Some((X, 72));
    assert_eq!(send.send(&mut next), StepOutcome::InProgress);
    assert_eq!(next, Some((X, 72)));
    let mut reply = Some(first.into_reply());
    assert_eq!(echo.reply(&mut reply), StepOutcome::InProgress);
    assert_eq!(reply.as_ref().unwrap().tag(), 71);
    let mut return_credit = Some(());
    assert!(matches!(
        replies.recv(&mut return_credit),
        StepOutcome::InProgress
    ));
    completed(echo.reply(&mut reply));
    assert!(reply.is_none());
    let done = completed(replies.recv(&mut return_credit));
    assert_eq!((done.source(), done.tag()), (A, 71));
    assert_eq!(send.send(&mut next), StepOutcome::InProgress);
    assert_eq!(next, Some((X, 72)));

    // Only X's next post, not collection on the independent return wire,
    // allows this same offer to leave the source.
    let mut request_credit = Some(());
    assert!(matches!(
        requests.recv(&mut request_credit),
        StepOutcome::InProgress
    ));
    completed(send.send(&mut next));
    assert!(next.is_none());
    let second = completed(requests.recv(&mut request_credit));
    assert_eq!((second.source(), second.tag()), (A, 72));
    let mut return_credit = Some(());
    assert!(matches!(
        replies.recv(&mut return_credit),
        StepOutcome::InProgress
    ));
    completed(echo.reply(&mut Some(second.into_reply())));
    let done = completed(replies.recv(&mut return_credit));
    assert_eq!((done.source(), done.tag()), (A, 72));
}

#[test]
fn blocked_issue_still_retires_and_holds_the_result_for_software() {
    let (a, x) = link(0);
    let mut dma = TwoSlotDma::default();
    let mut hardware = TwoSlotDma::hardware(Initiator::new(A, a));
    let (mut requests, mut replies) = Target::new(X, x).split();
    let words = [(X, 71), (X, 72)];
    assert_eq!(dma.submit([(X, 71), (Y, 71)]), Err(Error::Invalid));
    dma.submit(words).unwrap();
    let mut tick = |dma: &mut TwoSlotDma| {
        assert_eq!(hardware.step(dma), Ok(StepOutcome::InProgress));
    };
    let first = exchange(&mut requests, (), || tick(&mut dma));
    assert_eq!(first.tag(), 71);
    exchange(&mut replies, first.into_reply(), || tick(&mut dma));

    // X withholds all receive credit for 72 until the DMA has matched 71.
    for _ in 0..64 {
        tick(&mut dma);
        if !dma.retired().is_empty() {
            break;
        }
    }
    assert_eq!(dma.retired(), [71]);
    assert_eq!(dma.take_completion(), None);
    assert_eq!(dma.submit(words), Err(Error::Busy));
    let second = exchange(&mut requests, (), || tick(&mut dma));
    assert_eq!(second.tag(), 72);
    exchange(&mut replies, second.into_reply(), || tick(&mut dma));

    // No host polling or job is needed for the DMA to retire the reply.
    for _ in 0..8 {
        tick(&mut dma);
    }
    assert_eq!(dma.retired(), [71, 72]);
    assert_eq!(dma.submit(words), Err(Error::Busy));
    assert_eq!(dma.take_completion(), Some([71, 72]));
    assert_eq!(dma.take_completion(), None);
    dma.submit(words).unwrap();
    assert!(dma.retired().is_empty());
    assert_eq!(exchange(&mut requests, (), || tick(&mut dma)).tag(), 71);
}

#[test]
fn duplex_dma_rejects_a_reply_for_a_descriptor_not_yet_issued() {
    let (a, x) = link(0);
    let mut dma = TwoSlotDma::default();
    dma.submit([(X, 71), (X, 72)]).unwrap();
    let mut hardware = TwoSlotDma::hardware(Initiator::new(A, a));
    let (mut requests, mut replies) = Target::new(X, x).split();
    let mut busy = || assert_eq!(hardware.step(&mut dma), Ok(StepOutcome::InProgress));
    assert_eq!(exchange(&mut requests, (), &mut busy).tag(), 71);

    // Tag 72 is in the command but still lacks receive credit at X.
    exchange(&mut replies, foreign_reply(72), busy);
    assert_eq!(
        hardware.step(&mut dma),
        Ok(StepOutcome::Complete(Err(Error::Internal)))
    );
    assert!(hardware.is_stopped());
    assert!(dma.retired().is_empty());
}

#[test]
fn a_duplicate_cannot_complete_the_other_outstanding_descriptor() {
    let (a, x) = link(2);
    let mut dma = TwoSlotDma::default();
    let mut hardware = TwoSlotDma::hardware(Initiator::new(A, a));
    let (mut requests, mut replies) = Target::new(X, x).split();
    dma.submit([(X, 0), (X, u64::MAX)]).unwrap();
    for _ in 0..2 {
        assert_eq!(hardware.step(&mut dma), Ok(StepOutcome::InProgress));
    }
    let first = completed(requests.recv(&mut Some(())));
    let second = completed(requests.recv(&mut Some(())));
    assert_eq!((first.tag(), second.tag()), (0, u64::MAX));
    completed(replies.reply(&mut Some(second.into_reply())));
    assert_eq!(hardware.step(&mut dma), Ok(StepOutcome::InProgress));
    assert_eq!(dma.retired(), [u64::MAX]);

    completed(replies.reply(&mut Some(foreign_reply(u64::MAX))));
    assert_eq!(
        hardware.step(&mut dma),
        Ok(StepOutcome::Complete(Err(Error::Internal)))
    );
    assert_eq!(dma.retired(), [u64::MAX]);
    assert_eq!(dma.take_completion(), None);
}

#[test]
fn direct_a_receive_rejects_a_real_b_reply_with_the_same_tag() {
    let (a, x) = link(1);
    let (b, y) = link(1);
    let (mut a_send, mut a_replies) = Initiator::new(A, a).split();
    let (mut b_send, _) = Initiator::new(B, b).split();
    let (mut at_x, mut from_x) = Target::new(X, x).split();
    let (mut at_y, _) = Target::new(Y, y).split();
    completed(a_send.send(&mut Some((X, 7))));
    completed(b_send.send(&mut Some((Y, 7))));
    let expected = completed(at_x.recv(&mut Some(())));
    let wrong = completed(at_y.recv(&mut Some(())));
    assert_eq!((expected.source(), expected.tag()), (A, 7));
    assert_eq!((wrong.source(), wrong.tag()), (B, 7));
    completed(from_x.reply(&mut Some(wrong.into_reply())));
    assert!(matches!(
        a_replies.recv(&mut Some(())),
        StepOutcome::Complete(Err(Error::Internal))
    ));
    completed(from_x.reply(&mut Some(expected.into_reply())));
    let right = completed(a_replies.recv(&mut Some(())));
    assert_eq!((right.source(), right.tag()), (A, 7));
}

#[test]
fn direct_target_receive_rejects_requests_for_the_other_destination() {
    for (bound, addressed) in [(X, Y), (Y, X)] {
        let (a, peer) = link(1);
        let (mut send, _) = Initiator::new(A, a).split();
        let (mut requests, _) = Target::new(bound, peer).split();
        completed(send.send(&mut Some((addressed, 81))));
        assert!(matches!(
            requests.recv(&mut Some(())),
            StepOutcome::Complete(Err(Error::Internal))
        ));
    }
}

#[test]
fn composed_responder_rejects_misdirection_before_servicing_the_request() {
    let (a, y) = link(1);
    let (mut send, _) = Initiator::new(A, a).split();
    let (mut requests, _) = Target::new(Y, y).split();
    completed(send.send(&mut Some((Y, 81))));
    let request = completed(requests.recv(&mut Some(())));
    assert_eq!(
        (request.source(), request.destination(), request.tag()),
        (A, Y, 81)
    );

    // A faulty forwarder drives Y's unmodified request on X's physical wire.
    let ((mut forward, _), x) = link(0);
    let mut bench = Bench::default();
    let mut target = responder(Target::new(X, x));
    let mut word = Some(request);
    let mut service = Some(());
    assert_eq!(forward.step(&mut (), &mut word), StepOutcome::InProgress);
    assert_eq!(
        target.step(&mut bench, &mut service),
        StepOutcome::InProgress
    );
    assert_eq!(
        forward.step(&mut (), &mut word),
        StepOutcome::Complete(Ok(()))
    );
    assert!(word.is_none());
    assert_eq!(
        target.step(&mut bench, &mut service),
        StepOutcome::Complete(Err(Error::Internal))
    );
    let report = bench.take_report();
    assert!(report.services.is_empty());
    assert!(report.collected.is_empty());
}
