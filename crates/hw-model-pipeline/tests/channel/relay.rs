//! Two differently typed links without wire access in the context, one native Then chain.
use StepOutcome::{Complete, InProgress};
use hw_model_pipeline::channel::{LinkError, channel};
use hw_model_pipeline::{Operation, Stage, StagePorts, StepOutcome, Then};

#[derive(Debug, PartialEq)]
struct Work(u32);
#[derive(Debug, PartialEq)]
struct Packet(u64);
struct World {
    encodings: usize,
}
struct Encode;
impl StagePorts for Encode {
    type Input = Work;
    type Output = Packet;
    type Error = LinkError;
}

impl Stage<World> for Encode {
    fn step(&mut self, w: &mut World, input: &mut Option<Work>) -> StepOutcome<Packet, LinkError> {
        input.take().map_or(InProgress, |Work(id)| {
            w.encodings += 1;
            Complete(Ok(Packet(0x1000 + u64::from(id) * 8)))
        })
    }
}

#[test]
fn blocked_egress_retains_encoded_word_and_does_not_replay_ingress() {
    let mut w = World { encodings: 0 };
    let (mut submit, input) = channel(0);
    let (output, mut collect) = channel(0);
    let mut relay = Then::new(Then::new(input, Encode), output);
    let mut a = Operation::new(());
    assert_eq!(a.step(&mut relay, &mut w).unwrap(), InProgress);
    assert_eq!(submit.step(&mut w, &mut Some(Work(11))), Complete(Ok(())));
    let mut b = Some(Work(22));
    for _ in 0..8 {
        assert_eq!(a.step(&mut relay, &mut w).unwrap(), InProgress);
        assert_eq!(submit.step(&mut w, &mut b), InProgress);
    }
    assert_eq!(w.encodings, 1);
    assert_eq!(b, Some(Work(22)));
    assert_eq!(collect.step(&mut w, &mut Some(())), InProgress);
    assert_eq!(a.step(&mut relay, &mut w).unwrap(), Complete(Ok(())));
    assert_eq!(
        collect.step(&mut w, &mut None),
        Complete(Ok(Packet(0x1058)))
    );
    let mut next = Operation::new(());
    assert_eq!(next.step(&mut relay, &mut w).unwrap(), InProgress);
    assert_eq!(submit.step(&mut w, &mut b), Complete(Ok(())));
    assert_eq!(collect.step(&mut w, &mut Some(())), InProgress);
    assert_eq!(next.step(&mut relay, &mut w).unwrap(), InProgress);
    assert_eq!(next.step(&mut relay, &mut w).unwrap(), InProgress);
    assert_eq!(next.step(&mut relay, &mut w).unwrap(), Complete(Ok(())));
    assert_eq!(
        collect.step(&mut w, &mut None),
        Complete(Ok(Packet(0x10b0)))
    );
    assert_eq!(w.encodings, 2);
}
