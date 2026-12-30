//! A command contains two descriptors. DMA and peer share only the two wires.
use crate::{
    Error,
    protocol::{Initiator, ReplyReceiver, RequestSender, Word},
};
use hw_model_pipeline::{
    Device, Stage,
    StepOutcome::{Complete, InProgress},
    device, stage_fn,
};

/// The command slot stays busy until software collects its completion.
#[derive(Default, Debug)]
pub struct TwoSlotDma {
    command: Option<Command>,
}

// Issue advances in descriptor order. Retirement follows the reply wire.
// Only descriptors[..issued] may retire, each at most once.
#[derive(Debug)]
struct Command {
    descriptors: [Word; 2],
    issued: usize,
    retired: [u64; 2],
    retired_count: usize,
}

impl TwoSlotDma {
    /// Accept both descriptors together. Admission performs no link transfer.
    pub const fn submit(&mut self, descriptors: [Word; 2]) -> Result<(), Error> {
        if self.command.is_some() {
            return Err(Error::Busy);
        }
        if descriptors[0].1 == descriptors[1].1 {
            return Err(Error::Invalid);
        }
        self.command = Some(Command {
            descriptors,
            issued: 0,
            retired: [0; 2],
            retired_count: 0,
        });
        Ok(())
    }

    /// Observe matched tags without consuming the completion or driving the DMA.
    #[expect(
        clippy::indexing_slicing,
        reason = "Retire count advances only after filling a slot"
    )]
    pub fn retired(&self) -> &[u64] {
        self.command
            .as_ref()
            .map_or(&[], |c| &c.retired[..c.retired_count])
    }

    /// Release the command slot only after both replies have been matched.
    pub fn take_completion(&mut self) -> Option<[u64; 2]> {
        let command = self.command.as_ref()?;
        if command.retired_count != command.descriptors.len() {
            return None;
        }
        self.command.take().map(|c| c.retired)
    }

    /// Bind the request and reply lanes once, across successive commands.
    /// Issue runs first. Retire can still collect a reply while issue stalls.
    pub fn hardware(port: Initiator) -> impl Device<Self, Error = Error> {
        let (tx, rx) = port.split();
        device(issue(tx)).and(device(retire(rx)))
    }
}

fn issue(mut tx: RequestSender) -> impl Stage<TwoSlotDma, Input = (), Output = (), Error = Error> {
    stage_fn(move |dma: &mut TwoSlotDma, input: &mut Option<()>| {
        if input.is_none() {
            return InProgress;
        }
        let Some(c) = dma.command.as_mut() else {
            return InProgress;
        };
        let Some(&word) = c.descriptors.get(c.issued) else {
            return InProgress;
        };
        // The command retains its descriptor until the link accepts it.
        let Complete(result) = tx.send(&mut Some(word)) else {
            return InProgress;
        };
        input.take();
        if result.is_ok() {
            c.issued += 1;
        }
        Complete(result)
    })
}

fn retire(mut rx: ReplyReceiver) -> impl Stage<TwoSlotDma, Input = (), Output = (), Error = Error> {
    stage_fn(move |dma: &mut TwoSlotDma, credit: &mut Option<()>| {
        let Some(c) = dma.command.as_mut() else {
            return InProgress;
        };
        if c.retired_count == c.issued {
            return InProgress;
        }
        // On a rendezvous link the receive can consume its credit before delivery.
        let Complete(result) = rx.recv(credit) else {
            return InProgress;
        };
        Complete(result.and_then(|reply| {
            let tag = reply.tag();
            if !c
                .descriptors
                .iter()
                .take(c.issued)
                .any(|word| word.1 == tag)
                || c.retired.iter().take(c.retired_count).any(|&t| t == tag)
            {
                return Err(Error::Internal);
            }
            *c.retired.get_mut(c.retired_count).ok_or(Error::Internal)? = tag;
            c.retired_count += 1;
            Ok(())
        }))
    })
}

#[test]
fn issue_advances_only_on_a_successful_handoff() {
    use crate::{Destination::X, Source::A, protocol::link};

    let (a, peer) = link(1);
    let (tx, _) = Initiator::new(A, a).split();
    let mut issue = issue(tx);
    let mut dma = TwoSlotDma::default();
    dma.submit([(X, 71), (X, 72)]).unwrap();

    assert_eq!(issue.step(&mut dma, &mut None), InProgress);
    let mut input = Some(());
    assert_eq!(issue.step(&mut dma, &mut input), Complete(Ok(())));
    assert_eq!(input, None);
    assert_eq!(dma.command.as_ref().unwrap().issued, 1);

    // The first request still occupies the only FIFO slot.
    input = Some(());
    assert_eq!(issue.step(&mut dma, &mut input), InProgress);
    assert_eq!(input, Some(()));
    drop(peer);
    assert_eq!(
        issue.step(&mut dma, &mut input),
        Complete(Err(Error::Internal))
    );
    assert_eq!(input, None);
    assert_eq!(dma.command.as_ref().unwrap().issued, 1);
}
