use super::actors::{CallbackRequester, DmaTarget};
use super::{Event, Status};
use crate::{Destination, Echo, Error, Source, fabric::Fabric};
use hw_model_pipeline::{Device, device};
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Top {
    requesters: [CallbackRequester; 2],
    x: DmaTarget,
}

#[derive(Default, Debug, PartialEq)]
pub(super) struct Effects {
    pub read: Option<u64>,
    pub retired: [Option<u64>; 2],
}

impl Top {
    pub(super) fn hardware() -> impl Device<Self, Error = Error> {
        let (fabric, [a, b], [x, y]) = Fabric::wire(0);
        let a = CallbackRequester::hardware(a).on(|s: &mut Self| &mut s.requesters[0]);
        let b = CallbackRequester::hardware(b).on(|s: &mut Self| &mut s.requesters[1]);
        let x = DmaTarget::hardware(x).on(|s: &mut Self| &mut s.x);
        a.and(b)
            .and(device(fabric))
            .and(x)
            .and(device(y.serve(Echo)))
    }

    pub(super) fn take_effects(&mut self) -> Effects {
        Effects {
            read: self.x.read_effect.take(),
            retired: self.requesters.each_mut().map(|r| r.retired.take()),
        }
    }

    #[expect(clippy::indexing_slicing, reason = "Source::lane selects A or B")]
    const fn requester(&self, s: Source) -> &CallbackRequester {
        &self.requesters[s.lane()]
    }

    #[expect(clippy::indexing_slicing, reason = "Source::lane selects A or B")]
    const fn requester_mut(&mut self, s: Source) -> &mut CallbackRequester {
        &mut self.requesters[s.lane()]
    }

    pub(super) fn validate(&self, event: Event) -> Result<(), Error> {
        let sources = [Source::A, Source::B];
        match event {
            Event::Submit(s, _, tag) => {
                if sources
                    .iter()
                    .any(|&s| self.requester(s).account.contains(tag))
                {
                    return Err(Error::Invalid);
                }
                let r = self.requester(s);
                if !r.mailbox_free() || r.account.full() {
                    return Err(Error::Busy);
                }
            }
            Event::Feedback(tag) => {
                if self.x.active_tag() != Some(tag) {
                    return Err(Error::Invalid);
                }
            }
        }
        Ok(())
    }

    pub(super) fn requires_read_slot(&self, event: Event) -> bool {
        match event {
            Event::Submit(_, dest, _) => dest == Destination::X && self.x.active_tag().is_none(),
            Event::Feedback(tag) => [Source::A, Source::B]
                .iter()
                .any(|&s| self.requester(s).account.other_x(tag)),
        }
    }

    pub(super) fn accept(&mut self, event: Event) -> Result<(), Error> {
        match event {
            Event::Submit(s, dest, tag) => self.requester_mut(s).submit((dest, tag)),
            Event::Feedback(_) => self.x.finish_read(),
        }
    }

    pub(super) fn status(&self) -> Status {
        let sources = [Source::A, Source::B];
        Status {
            issued: self.x.issued,
            idle: sources.iter().all(|&s| self.requester(s).account.empty()),
            sources: sources.map(|s| {
                let a = &self.requester(s).account;
                (a.completed, a.last)
            }),
        }
    }

    pub(super) fn only_external_read_remains(&self) -> bool {
        [Source::A, Source::B].iter().all(|&s| {
            self.requester(s)
                .account
                .no_work_except(self.x.active_tag())
        })
    }

    pub(super) fn can_return_to_host(&self) -> bool {
        [Source::A, Source::B].iter().all(|&s| {
            self.requester(s)
                .account
                .can_wait_for_read(self.x.active_tag())
        })
    }
}
