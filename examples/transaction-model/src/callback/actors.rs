#[cfg(test)]
mod tests;

use crate::{
    CREDITS_PER_SOURCE, Destination, Error,
    protocol::{Initiator, Reply, Request, Target, Word},
};
use hw_model_pipeline::{
    Device,
    StepOutcome::{Complete, InProgress},
    device, stage_fn,
};

/// Source credit records survive wire transfer until the *reply* is collected.
/// They identify returns and reserve effects; they cannot issue a request.
#[derive(Default)]
pub(super) struct Account {
    live: [Option<Word>; CREDITS_PER_SOURCE],
    pub completed: u64,
    pub last: u64,
}

impl Account {
    pub(super) fn empty(&self) -> bool {
        self.live.iter().all(Option::is_none)
    }

    pub(super) fn full(&self) -> bool {
        self.live.iter().all(Option::is_some)
    }

    pub(super) fn contains(&self, tag: u64) -> bool {
        self.live.iter().flatten().any(|&(_, live)| live == tag)
    }

    pub(super) fn other_x(&self, tag: u64) -> bool {
        self.live
            .iter()
            .flatten()
            .any(|&(dest, live)| dest == Destination::X && live != tag)
    }

    pub(super) fn no_work_except(&self, active: Option<u64>) -> bool {
        self.live
            .iter()
            .flatten()
            .all(|&(dest, tag)| dest == Destination::X && Some(tag) == active)
    }

    /// At a settled callback boundary Y has no external dependency of its
    /// own. With two source credits its only legitimate blocker is the other
    /// word: an X still queued on this source, not the X already at its target.
    pub(super) fn can_wait_for_read(&self, active: Option<u64>) -> bool {
        let Some(tag) = active else {
            return self.empty();
        };
        !self
            .live
            .iter()
            .flatten()
            .any(|&(dest, _)| dest == Destination::Y)
            || self.other_x(tag)
    }

    fn reserve(&mut self, word: Word) -> Result<(), Error> {
        *self
            .live
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(Error::Internal)? = Some(word);
        Ok(())
    }

    fn collect(&mut self, reply: &Reply) -> Result<(), Error> {
        let slot = self
            .live
            .iter_mut()
            .find(|s| s.is_some_and(|(_, tag)| tag == reply.tag()));
        *slot.ok_or(Error::Internal)? = None;
        self.completed += 1;
        self.last = reply.tag();
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct CallbackRequester {
    command: Option<Word>,
    pub account: Account,
    pub retired: Option<u64>,
}

impl CallbackRequester {
    pub(super) const fn mailbox_free(&self) -> bool {
        self.command.is_none()
    }

    pub(super) fn submit(&mut self, word: Word) -> Result<(), Error> {
        if self.command.is_some() {
            return Err(Error::Internal);
        }
        self.account.reserve(word)?;
        self.command = Some(word);
        Ok(())
    }

    pub(super) fn hardware(port: Initiator) -> impl Device<Self, Error = Error> {
        let (mut tx, mut rx) = port.split();
        let issue = stage_fn(move |r: &mut Self, input: &mut Option<()>| {
            if input.is_none() {
                return InProgress;
            }
            // The port takes the command on acceptance. Its credit stays live until retirement.
            let Complete(result) = tx.send(&mut r.command) else {
                return InProgress;
            };
            input.take();
            Complete(result)
        });
        let retire = stage_fn(move |r: &mut Self, credit: &mut Option<()>| {
            let Complete(reply) = rx.recv(credit) else {
                return InProgress;
            };
            Complete(reply.and_then(|reply| {
                let tag = reply.tag();
                if r.command.is_some_and(|word| word.1 == tag) {
                    return Err(Error::Internal);
                }
                r.account.collect(&reply)?;
                r.retired = Some(tag);
                Ok(())
            }))
        });
        device(issue).and(device(retire))
    }
}

#[derive(Default)]
pub(super) struct DmaTarget {
    active: Option<Request>,
    returning: Option<Reply>,
    pub read_effect: Option<u64>,
    pub issued: u64,
}

impl DmaTarget {
    pub(super) fn hardware(port: Target) -> impl Device<Self, Error = Error> {
        let (mut rx, mut tx) = port.split();
        let send_reply = stage_fn(move |x: &mut Self, input: &mut Option<()>| {
            if input.is_none() {
                return InProgress;
            }
            let Complete(result) = tx.reply(&mut x.returning) else {
                return InProgress;
            };
            input.take();
            Complete(result)
        });
        let start_read = stage_fn(move |x: &mut Self, credit: &mut Option<()>| {
            if x.active.is_some() || x.returning.is_some() {
                return InProgress;
            }
            let Complete(request) = rx.recv(credit) else {
                return InProgress;
            };
            Complete(request.map(|request| {
                x.read_effect = Some(request.tag());
                x.active = Some(request);
                x.issued += 1;
            }))
        });
        // A successful reply frees the slot for a new read in this tick.
        device(send_reply).and(device(start_read))
    }

    pub(super) fn active_tag(&self) -> Option<u64> {
        self.active.as_ref().map(Request::tag)
    }

    pub(super) fn finish_read(&mut self) -> Result<(), Error> {
        if self.returning.is_some() {
            return Err(Error::Internal);
        }
        let request = self.active.take().ok_or(Error::Internal)?;
        self.returning = Some(request.into_reply());
        Ok(())
    }
}
