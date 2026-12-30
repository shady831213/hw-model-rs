//! Collect two independent replies before publishing a result.
//! The host keeps the responders running even when publication is blocked.
use hw_model_pipeline::channel::{LinkError, channel};
use hw_model_pipeline::{
    Device, Operation, Stage,
    StepOutcome::{Complete, InProgress},
    device, then,
};

fn loopback() -> (
    impl Stage<(), Input = u32, Output = u32, Error = LinkError>,
    impl Device<(), Error = LinkError>,
) {
    let (send_request, read_request) = channel(0);
    let (send_reply, read_reply) = channel(0);
    (
        then(send_request, read_reply),
        device(then(read_request, send_reply)),
    )
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (a, echo_a) = loopback();
    let (b, echo_b) = loopback();
    let mut requesters = [a, b];
    let mut hardware = echo_a.and(echo_b);
    let mut programs = [5, 17].map(Operation::new);
    let mut replies = [None, None];

    for _ in 0..64 {
        for ((program, requester), reply) in
            programs.iter_mut().zip(&mut requesters).zip(&mut replies)
        {
            if reply.is_none()
                && let Complete(result) = program.step(requester, &mut ())?
            {
                *reply = Some(result?);
            }
        }
        assert_eq!(hardware.step(&mut ()), Ok(InProgress));
        if replies.iter().all(Option::is_some) {
            break;
        }
    }
    let (mut publish, mut results) = channel(0);
    let [Some(first), Some(second)] = replies else {
        return Err("missing replies".into());
    };
    let mut report = Some([first, second]);
    // The consumer has no credit yet. Keep the single report with its producer.
    assert_eq!(publish.send(&mut report), InProgress);
    assert_eq!(hardware.step(&mut ()), Ok(InProgress));
    assert_eq!(results.recv(&mut Some(())), InProgress);
    assert_eq!(publish.send(&mut report), Complete(Ok(())));
    assert_eq!(results.recv(&mut None), Complete(Ok([5, 17])));
    Ok(())
}

#[test]
fn the_host_publishes_both_replies_once() {
    main().unwrap();
}
