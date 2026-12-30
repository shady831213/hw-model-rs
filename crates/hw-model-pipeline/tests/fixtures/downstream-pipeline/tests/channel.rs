//! A downstream relay combines the registry channel with the device driver.
use hip::{
    Device, PipelineExt, StepOutcome,
    channel::{LinkError, channel},
    device,
};

#[test]
fn relay_retains_one_word_until_the_consumer_posts() -> Result<(), LinkError> {
    let (mut source, input) = channel(1);
    let (output, mut sink) = channel(0);
    let mut relay = device(input.then(output));
    assert!(source.try_send(&mut Some(Box::new(31)))?);
    for _ in 0..2 {
        assert_eq!(relay.step(&mut ()), Ok(StepOutcome::InProgress));
    }
    assert_eq!(sink.try_recv()?, None);
    assert_eq!(relay.step(&mut ()), Ok(StepOutcome::InProgress));
    assert_eq!(sink.try_recv()?.as_deref(), Some(&31));
    Ok(())
}
