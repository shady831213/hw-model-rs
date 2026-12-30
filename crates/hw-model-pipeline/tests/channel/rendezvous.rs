use hw_model_pipeline::channel::{LinkError, channel};
use hw_model_pipeline::{Operation, Stage, StagePorts, StepExecutor, StepOutcome, Then};

struct Word(u64); // Deliberately not Clone.
struct MakeWord;
impl StagePorts for MakeWord {
    type Input = u64;
    type Output = Word;
    type Error = LinkError;
}

impl Stage<()> for MakeWord {
    fn step(&mut self, (): &mut (), i: &mut Option<u64>) -> StepOutcome<Word, LinkError> {
        i.take().map_or(StepOutcome::InProgress, |v| {
            StepOutcome::Complete(Ok(Word(v)))
        })
    }
}

#[test]
fn immediate_budget_is_not_peer_readiness() {
    use hw_model_pipeline::{ImmediateExecutor, RunError};
    let executor = ImmediateExecutor::new(3.try_into().unwrap());
    let (mut sender, mut receiver) = channel(0);
    let mut offer = Operation::new(17_u32);
    assert_eq!(
        executor.run(&mut sender, &mut offer, &mut ()),
        Err(RunError::BudgetExhausted)
    );
    let mut demand = Operation::new(());
    assert_eq!(
        StepExecutor.step(&mut receiver, &mut demand, &mut ()),
        Ok(StepOutcome::InProgress)
    );
    assert_eq!(
        executor.run(&mut sender, &mut offer, &mut ()),
        Ok(StepOutcome::Complete(Ok(())))
    );
    assert_eq!(
        executor.run(&mut receiver, &mut demand, &mut ()),
        Ok(StepOutcome::Complete(Ok(17)))
    );
}

#[test]
fn one_post_neither_consumes_another_post_nor_accepts_two_offers() {
    let (mut sender, mut receiver) = channel(0);
    let mut a = Operation::new(Word(1));
    let mut b = Operation::new(Word(2));
    let mut next_post = Some(());
    assert!(matches!(
        a.step(&mut sender, &mut ()).unwrap(),
        StepOutcome::InProgress
    ));
    assert!(matches!(
        receiver.step(&mut (), &mut Some(())),
        StepOutcome::InProgress
    ));
    assert!(matches!(
        receiver.step(&mut (), &mut next_post),
        StepOutcome::InProgress
    ));
    assert!(next_post.is_some());
    assert_eq!(
        a.step(&mut sender, &mut ()).unwrap(),
        StepOutcome::Complete(Ok(()))
    );
    assert_eq!(
        b.step(&mut sender, &mut ()).unwrap(),
        StepOutcome::InProgress
    );
    assert!(matches!(
        receiver.step(&mut (), &mut None),
        StepOutcome::Complete(Ok(Word(1)))
    ));
    assert!(matches!(
        receiver.step(&mut (), &mut next_post),
        StepOutcome::InProgress
    ));
    assert!(next_post.is_none());
    assert_eq!(
        b.step(&mut sender, &mut ()).unwrap(),
        StepOutcome::Complete(Ok(()))
    );
    assert!(matches!(
        receiver.step(&mut (), &mut None),
        StepOutcome::Complete(Ok(Word(2)))
    ));
}
#[test]
fn blocked_then_retains_move_only_value_until_receiver_posts() {
    let (sender, mut rx) = channel(0);
    let mut tx = Then::new(MakeWord, sender);
    let mut sending = Operation::new(41);
    let mut receive = Operation::new(());
    for _ in 0..3 {
        assert!(matches!(
            StepExecutor.step(&mut tx, &mut sending, &mut ()).unwrap(),
            StepOutcome::InProgress
        ));
    }
    assert!(matches!(
        StepExecutor.step(&mut rx, &mut receive, &mut ()).unwrap(),
        StepOutcome::InProgress
    ));
    assert_eq!(
        StepExecutor.step(&mut tx, &mut sending, &mut ()).unwrap(),
        StepOutcome::Complete(Ok(()))
    );
    assert!(matches!(
        StepExecutor.step(&mut rx, &mut receive, &mut ()).unwrap(),
        StepOutcome::Complete(Ok(Word(41)))
    ));
}
