use crate::{
    Error,
    protocol::{InitiatorPort, ReceiveReply, SendRequest, Word},
};
use hw_model_pipeline::{Stage, StagePorts, StepOutcome, Then, then};

/// This device chooses single-flight, in-order retirement. The two protocol
/// stages are independent; only this Then requires a reply after each send.
#[derive(Debug)]
pub struct Generator {
    exchange: Then<SendRequest, ReceiveReply>,
    words: Option<std::vec::IntoIter<Word>>,
    current: Option<(u64, Option<Word>)>,
}

impl Default for Generator {
    fn default() -> Self {
        Self {
            exchange: then(SendRequest, ReceiveReply),
            words: None,
            current: None,
        }
    }
}

impl StagePorts for Generator {
    type Input = Vec<Word>;
    type Output = ();
    type Error = Error;
}

impl Stage<InitiatorPort<'_>> for Generator {
    fn step(
        &mut self,
        port: &mut InitiatorPort<'_>,
        input: &mut Option<Vec<Word>>,
    ) -> StepOutcome<(), Error> {
        if self.words.is_none() {
            self.words = input.take().map(Vec::into_iter);
        }
        let Some(words) = &mut self.words else {
            return StepOutcome::InProgress;
        };

        if self.current.is_none() {
            self.current = words.next().map(|word| (word.1, Some(word)));
        }
        if let Some((tag, offer)) = &mut self.current {
            match self.exchange.step(port, offer) {
                StepOutcome::InProgress => return StepOutcome::InProgress,
                StepOutcome::Complete(Ok(reply)) if reply.tag() == *tag => self.current = None,
                StepOutcome::Complete(_) => {
                    self.words = None;
                    self.current = None;
                    return StepOutcome::Complete(Err(Error::Internal));
                }
            }
        }
        if words.len() == 0 {
            self.words = None;
            StepOutcome::Complete(Ok(()))
        } else {
            StepOutcome::InProgress
        }
    }
}
