//! Non-bus binding control: a binary initial value and one-byte increments.
use hw_model_pipeline::{Stage, StagePorts, StepOutcome};
use hw_model_pipeline_ffi::{Binding, Fault, Model, Session};
use std::num::NonZeroUsize;

struct Counter;
impl Binding for Counter {
    const ID: &'static str = "accumulator";
    const MAX_RESOURCES: usize = 1;
    const MAX_REPLY: usize = 2;
    type Resources = [u8; 1];
    type Event = u8;
    type Reply = u16;
    type EncodedReply = Vec<u8>;
    fn decode(bytes: &[u8]) -> Option<u8> {
        let &[n] = bytes else { return None };
        Some(n)
    }
    fn encode(n: u16) -> Option<Vec<u8>> {
        let [lo, hi] = n.to_le_bytes();
        Some(if hi == 0 { vec![lo] } else { vec![lo, hi] })
    }
}
struct Accumulator(u16);
impl StagePorts for Accumulator {
    type Input = u8;
    type Output = u16;
    type Error = Fault;
}

impl Stage<()> for Accumulator {
    fn step(&mut self, (): &mut (), input: &mut Option<u8>) -> StepOutcome<u16, Fault> {
        let Some(n) = input.take() else {
            return StepOutcome::InProgress;
        };
        StepOutcome::Complete(match self.0.checked_add(u16::from(n)) {
            Some(total) => {
                self.0 = total;
                Ok(total)
            }
            None => Err(Fault::Rejected),
        })
    }
}
fn open(config: &[u8]) -> Option<Model<Counter>> {
    let &[init] = config else { return None };
    Some(Model::new(
        [0xa1],
        Session::new(Accumulator(init.into()), NonZeroUsize::MIN),
    ))
}
hw_model_pipeline_ffi::export_model!(Counter, open);
