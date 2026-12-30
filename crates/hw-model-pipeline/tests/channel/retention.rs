use hw_model_pipeline::channel::{LinkError, channel};
use hw_model_pipeline::{
    Operation, Stage, StagePorts,
    StepOutcome::{Complete, InProgress},
};

#[derive(Debug, PartialEq)]
struct Token(u8);

#[test]
fn a_long_local_tail_keeps_running_without_fresh_channel_credit() {
    use hw_model_pipeline::{StepOutcome, Then};

    struct Tail(u8);
    impl StagePorts for Tail {
        type Input = Token;
        type Output = Token;
        type Error = LinkError;
    }

    impl Stage<()> for Tail {
        fn step(
            &mut self,
            (): &mut (),
            input: &mut Option<Token>,
        ) -> StepOutcome<Token, LinkError> {
            if self.0 > 0 {
                self.0 -= 1;
                return InProgress;
            }
            Complete(Ok(input.take().expect("native edge retains the token")))
        }
    }

    let (mut tx, rx) = channel(0);
    let mut chain = Then::new(rx, Tail(32));
    let mut rx = Operation::new(());
    assert_eq!(rx.step(&mut chain, &mut ()), Ok(InProgress)); // post
    assert_eq!(tx.send(&mut Some(Token(7))), Complete(Ok(())));
    assert_eq!(rx.step(&mut chain, &mut ()), Ok(InProgress)); // collect into Then
    let mut next = Some(Token(8));
    for _ in 0..32 {
        assert_eq!(rx.step(&mut chain, &mut ()), Ok(InProgress));
        assert_eq!(tx.send(&mut next), InProgress);
    }
    assert_eq!(rx.step(&mut chain, &mut ()), Ok(Complete(Ok(Token(7)))));
    assert_eq!(next, Some(Token(8)));
    assert!(!tx.receiver_posted().unwrap());
}

#[test]
fn collecting_a_delivery_does_not_post_the_next_credit_or_accept_a_second_send() {
    let (mut tx, mut rx) = channel(0);
    let mut a = Some(Token(1));
    let mut b = Some(Token(2));
    let mut post = Some(());
    assert_eq!(rx.recv(&mut None), InProgress);
    assert_eq!(tx.send(&mut a), InProgress);
    assert_eq!(a, Some(Token(1)));
    assert_eq!(rx.recv(&mut post), InProgress);
    assert!(post.is_none());
    assert_eq!(tx.send(&mut None), InProgress);
    assert_eq!(tx.send(&mut a), Complete(Ok(())));
    assert_eq!(tx.send(&mut b), InProgress);
    let mut next_post = Some(());
    assert_eq!(rx.recv(&mut next_post), Complete(Ok(Token(1))));
    assert_eq!(next_post, Some(())); // Collection cannot post fresh credit.
    assert_eq!(tx.send(&mut b), InProgress);
    assert_eq!(b, Some(Token(2)));
    assert_eq!(rx.recv(&mut next_post), InProgress);
    assert!(next_post.is_none());
    assert_eq!(tx.send(&mut b), Complete(Ok(())));
    assert_eq!(rx.recv(&mut next_post), Complete(Ok(Token(2))));
    assert!(!tx.receiver_posted().unwrap());
}
