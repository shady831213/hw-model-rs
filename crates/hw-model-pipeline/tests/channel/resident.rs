use hw_model_pipeline::channel::{LinkError, channel};
use hw_model_pipeline::{
    Device, PipelineExt, RunError, Stage, StagePorts, StepOutcome,
    StepOutcome::{Complete, InProgress},
    device, stage_fn, then,
};

#[test]
fn one_tick_visits_each_service_once_even_when_one_is_blocked() {
    let blocked = stage_fn(|log: &mut String, slot: &mut Option<()>| {
        let Some(()) = *slot else { return InProgress };
        log.push('A');
        StepOutcome::<(), ()>::InProgress
    });
    let ready = stage_fn(|log: &mut String, slot: &mut Option<()>| {
        let Some(()) = *slot else { return InProgress };
        slot.take();
        log.push('B');
        Complete(Ok(()))
    });
    let mut hardware = device(blocked).and(device(ready));
    let mut log = String::new();
    assert!(log.is_empty());
    for expected in ["AB", "ABAB", "ABABAB"] {
        assert_eq!(hardware.step(&mut log), Ok(InProgress));
        assert_eq!(log, expected);
    }
}

#[test]
fn a_private_countdown_runs_to_completion_without_io_or_notifications() {
    struct Delay(usize);
    impl StagePorts for Delay {
        type Input = ();
        type Output = ();
        type Error = ();
    }

    impl Stage<usize> for Delay {
        fn step(&mut self, completions: &mut usize, input: &mut Option<()>) -> StepOutcome<(), ()> {
            if self.0 == 0 {
                let Some(()) = input.take() else {
                    return InProgress;
                };
                self.0 = 100;
            }
            self.0 -= 1;
            if self.0 == 0 {
                *completions += 1;
                return Complete(Ok(()));
            }
            InProgress
        }
    }

    let mut hardware = device(Delay(0));
    let mut completions = 0;
    for tick in 1..=300 {
        assert_eq!(hardware.step(&mut completions), Ok(InProgress));
        assert_eq!(completions, tick / 100);
    }
}

#[test]
fn a_stalled_output_keeps_the_intermediate_value_across_ticks() {
    let (mut send, input) = channel(2);
    let (output, mut recv) = channel(1);
    let mut hardware = device(then(input, output));
    for word in ["one", "two"] {
        assert!(send.try_send(&mut Some(String::from(word))).unwrap());
    }
    for _ in 0..100 {
        assert_eq!(hardware.step(&mut ()), Ok(InProgress));
    }
    assert_eq!(recv.try_recv().unwrap().as_deref(), Some("one"));
    assert_eq!(hardware.step(&mut ()), Ok(InProgress));
    assert_eq!(recv.try_recv().unwrap().as_deref(), Some("two"));
    assert_eq!(recv.try_recv(), Ok(None));
}

#[test]
fn earlier_sender_sees_a_later_rendezvous_post_on_the_next_tick() {
    let (mut tx, rx) = channel(0);
    let send = stage_fn(move |offer: &mut Option<u32>, tick: &mut Option<()>| {
        let Some(()) = *tick else { return InProgress };
        let outcome = tx.send(offer);
        if matches!(outcome, Complete(_)) {
            tick.take();
        }
        outcome
    });
    let (publish, mut results) = channel(1);
    let mut hardware = device(send).and(device(then(rx, publish)));
    let mut offer = Some(8);
    assert_eq!(hardware.step(&mut offer), Ok(InProgress));
    assert_eq!(offer, Some(8));
    assert_eq!(hardware.step(&mut offer), Ok(InProgress));
    assert_eq!(offer, None);
    // The native Rx took the credit on tick one and collected on tick two.
    assert_eq!(results.try_recv(), Ok(None));
    assert_eq!(hardware.step(&mut offer), Ok(InProgress));
    assert_eq!(results.try_recv(), Ok(Some(8)));
}

#[test]
fn each_then_edge_waits_for_a_new_tick() {
    let (mut tx, rx) = channel(1);
    let (out, mut result) = channel(1);
    let add = stage_fn(|count: &mut usize, input: &mut Option<u32>| {
        let Some(n) = input.take() else {
            return InProgress;
        };
        *count += 1;
        Complete(Ok(n + 1))
    });
    let double = stage_fn(|_: &mut usize, input: &mut Option<u32>| {
        input.take().map_or(InProgress, |n| Complete(Ok(n * 2)))
    });
    let mut hardware = device(then(rx, add).then(double).then(out));
    let mut count = 0;
    assert!(tx.try_send(&mut Some(20)).unwrap());
    for (calls, expected) in [(0, None), (1, None), (1, None), (1, Some(42)), (1, None)] {
        assert_eq!(hardware.step(&mut count), Ok(InProgress));
        assert_eq!(count, calls);
        assert_eq!(result.try_recv(), Ok(expected));
    }
}

#[test]
fn service_failure_terminates_the_tick_and_rejects_new_work() {
    let (tx, rx) = channel::<u32>(1);
    let (out, _recv) = channel(1);
    let mut broken = device(then(rx, out));
    drop(tx);
    assert_eq!(
        broken.step(&mut ()),
        Ok(Complete(Err(LinkError::Disconnected)))
    );
    assert!(broken.is_stopped());
    assert_eq!(broken.step(&mut ()), Err(RunError::Exhausted));
}

#[test]
fn send_acceptance_can_precede_delivery_to_the_sink() {
    let (mut job, input) = channel(1);
    let (output, mut sink) = channel(1);
    let mut dut = device(then(input, output));
    for word in [17, 42] {
        assert!(job.try_send(&mut Some(word)).unwrap());
        assert_eq!(dut.step(&mut ()), Ok(InProgress));
        // The first half of Then still owns the word.
        assert_eq!(sink.try_recv(), Ok(None));
        assert_eq!(dut.step(&mut ()), Ok(InProgress));
        assert_eq!(sink.try_recv(), Ok(Some(word)));
        assert_eq!(sink.try_recv(), Ok(None));
    }
}
