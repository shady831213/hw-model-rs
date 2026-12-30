//! Two input lanes each contribute ONE transfer to a finite operation.
//! Run: `cargo run -p hw-model-pipeline --example finite_batch`
use hw_model_pipeline::channel::{LinkError, channel};
use hw_model_pipeline::{FanPlan, FanPolicy, Operation, StepOutcome, fan};

#[derive(Debug, PartialEq, Eq)]
struct Packet {
    address: usize,
    sequence: u32,
}

struct Decode;
impl FanPolicy<Packet, Packet, LinkError> for Decode {
    fn plan(&mut self, values: &[Option<Packet>], outputs: &[bool]) -> Result<FanPlan, LinkError> {
        let mut plan = FanPlan::default();
        for (i, word) in values.iter().enumerate() {
            if let Some(word) = word {
                let bank = word.address & 1;
                if outputs.get(bank) == Some(&true) && !plan.outputs.contains(&bank) {
                    plan.inputs.push(i);
                    plan.outputs.push(bank);
                }
            }
        }
        Ok(plan)
    }
    fn route(&mut self, words: Vec<Packet>) -> Result<Vec<Packet>, LinkError> {
        Ok(words)
    }
}

fn batch(second_destination: usize) -> Result<(), Box<dyn std::error::Error>> {
    let (mut a, input_a) = channel(0);
    let (mut b, input_b) = channel(0);
    let (output_x, mut x) = channel(0);
    let (output_y, mut y) = channel(0);
    let mut fan = fan([input_a, input_b], Decode, [output_x, output_y]);
    let mut batch = Operation::new(vec![(), ()]);
    let mut a_word = Some(Packet {
        address: 0,
        sequence: 11,
    });
    let mut b_word = Some(Packet {
        address: second_destination,
        sequence: 22,
    });
    let mut next_a = Some(Packet {
        address: 1,
        sequence: 33,
    });
    let mut second_batch = false;
    let mut deliveries = Vec::new();
    for _ in 0..100 {
        // Only peer events control the stimulus. The loop bounds failures.
        if a_word.is_some() {
            if let StepOutcome::Complete(sent) = a.send(&mut a_word) {
                sent?;
            }
        } else if !second_batch {
            // Native Fan does not promise to post A a second time in this batch.
            assert_eq!(a.send(&mut next_a), StepOutcome::InProgress);
        } else if let StepOutcome::Complete(sent) = a.send(&mut next_a) {
            sent?;
        }
        if !batch.is_complete()
            && let StepOutcome::Complete(receipt) = batch.step(&mut fan, &mut ())?
        {
            assert_eq!(receipt?.len(), 2);
        }
        for (i, rx) in [&mut x, &mut y].into_iter().enumerate() {
            if let StepOutcome::Complete(value) = rx.recv(&mut Some(())) {
                let packet = value?;
                assert_eq!(packet.address & 1, i);
                deliveries.push(packet.sequence);
            }
        }
        // Hold B until A has crossed the entire fan on its own.
        if !second_batch && b_word.is_some() && !deliveries.is_empty() {
            assert_eq!(deliveries, [11]);
            assert!(!batch.is_complete());
            assert_eq!(next_a.as_ref().map(|p| p.sequence), Some(33));
        }
        if !deliveries.is_empty()
            && b_word.is_some()
            && let StepOutcome::Complete(sent) = b.send(&mut b_word)
        {
            sent?;
        }
        if !second_batch && batch.is_complete() && deliveries.len() == 2 {
            assert_eq!(deliveries, [11, 22]);
            // Rearm the same Fan, without replaying or rebuilding A's held offer.
            second_batch = true;
            batch = Operation::new(vec![(), ()]);
            b_word = Some(Packet {
                address: 0,
                sequence: 44,
            });
        } else if second_batch && batch.is_complete() && deliveries.len() == 4 {
            let mut second = deliveries.into_iter().skip(2).collect::<Vec<_>>();
            second.sort_unstable(); // different outputs: no relative order contract
            assert_eq!(second, [33, 44]);
            assert!(next_a.is_none());
            return Ok(());
        }
    }
    Err("finite fan did not retire both contributions".into())
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    batch(0)?; // output is reused
    batch(1)?; // a different output
    println!(
        "Finite Fan: A forwarded while B was silent; A's next offer belongs to the next batch."
    );
    Ok(())
}
#[test]
fn sparse_input_delays_batch_completion_not_the_already_ready_value() {
    main().unwrap();
}
