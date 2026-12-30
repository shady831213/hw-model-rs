//! A standalone plugin that exposes a one-byte counter to a C host.
use hw_model_pipeline::{StepOutcome, stage_fn};
use hw_model_pipeline_ffi::{Binding, Fault, Model, Session, export_model};
use std::num::NonZeroUsize;

struct Byte;

impl Binding for Byte {
    const ID: &'static str = "counter-v1";
    const MAX_RESOURCES: usize = 0;
    const MAX_REPLY: usize = 1;
    type Resources = [u8; 0];
    type Event = u8;
    type Reply = u8;
    type EncodedReply = [u8; 1];

    fn decode(bytes: &[u8]) -> Option<u8> {
        let &[word] = bytes else { return None };
        Some(word)
    }

    fn encode(word: u8) -> Option<[u8; 1]> {
        Some([word])
    }
}

fn open(config: &[u8]) -> Option<Model<Byte>> {
    let &[mut total] = config else { return None };
    let add = stage_fn(move |(): &mut (), input: &mut Option<u8>| {
        let Some(delta) = input.take() else {
            return StepOutcome::InProgress;
        };
        let Some(next) = total.checked_add(delta) else {
            return StepOutcome::Complete(Err(Fault::Fatal));
        };
        total = next;
        StepOutcome::Complete(Ok(total))
    });
    Some(Model::new([], Session::new(add, NonZeroUsize::MIN)))
}

export_model!(Byte, open);
