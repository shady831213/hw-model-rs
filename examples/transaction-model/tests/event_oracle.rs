//! A transaction-level machine, not another wiring of the DUT. Only source
//! FIFOs, an X reservation and a delayed read exist here. No channel, stage,
//! switch, pipeline register, tick count or DUT progress witness is shared.
#![cfg(test)]
#![expect(
    clippy::indexing_slicing,
    reason = "Invalid fixture indices must fail the test"
)]
mod callback_host;
use std::collections::VecDeque;
use transaction_model::{
    Destination::{self, X, Y},
    Error,
    Source::{self, A, B},
    callback::{Event as DeviceEvent, bounded::CallError},
};

#[derive(Copy, Clone, Debug)]
struct Job(Source, Destination, u64);

#[derive(Copy, Clone, Debug)]
enum Event {
    Submit(Job),
    Feedback(u64),
}

const fn index(s: Source) -> usize {
    match s {
        A => 0,
        B => 1,
    }
}

#[derive(Default)]
struct Oracle {
    queued: [VecDeque<Job>; 2],
    active: Option<Job>,
    reserved: Option<usize>,
    turn: usize,
    reads: Vec<u64>,
    replies: [Vec<u64>; 2],
}

impl Oracle {
    fn apply(&mut self, event: Event) -> Result<Option<u64>, Error> {
        match event {
            Event::Submit(job @ Job(src, _, tag)) => {
                if self
                    .active
                    .iter()
                    .chain(self.queued.iter().flatten())
                    .any(|j| j.2 == tag)
                {
                    return Err(Error::Invalid);
                }
                let outstanding = self.queued[index(src)].len()
                    + usize::from(self.active.is_some_and(|j| j.0 == src));
                if outstanding == 2 {
                    return Err(Error::Busy);
                }
                self.queued[index(src)].push_back(job);
            }
            Event::Feedback(tag) => {
                let Some(Job(src, X, active)) = self.active else {
                    return Err(Error::Invalid);
                };
                if active != tag {
                    return Err(Error::Invalid);
                }
                self.active = None;
                self.replies[index(src)].push(tag);
            }
        }
        let mut effect = None;
        loop {
            for (i, queue) in self.queued.iter_mut().enumerate() {
                while queue.front().is_some_and(|j| j.1 == Y) {
                    self.replies[i].push(queue.pop_front().unwrap().2);
                }
            }
            // All nonempty heads now want X. An existing reservation wins
            // over later arrivals; a fresh tie goes to the next source.
            if self.reserved.is_none() {
                self.reserved = [self.turn, 1 - self.turn]
                    .into_iter()
                    .find(|&i| !self.queued[i].is_empty());
            }
            if self.active.is_some() || self.reserved.is_none() {
                return Ok(effect);
            }
            let winner = self.reserved.take().unwrap();
            let job = self.queued[winner].pop_front().unwrap();
            self.active = Some(job);
            self.turn = 1 - winner;
            self.reads.push(job.2);
            effect = Some(job.2);
        }
    }
}

#[derive(Default)]
struct Pair {
    dut: callback_host::Host,
    model: Oracle,
}

impl Pair {
    fn check_registers(&mut self) {
        let observed = self.dut.status();
        assert_eq!(observed.issued, self.model.reads.len() as u64);
        for src in [A, B] {
            let replies = &self.model.replies[index(src)];
            assert_eq!(observed.completed(src), replies.len() as u64);
            assert_eq!(observed.last(src), replies.last().copied().unwrap_or(0));
        }
        assert_eq!(
            observed.idle,
            self.model.active.is_none() && self.model.queued.iter().all(VecDeque::is_empty)
        );
    }

    fn event(&mut self, e: Event) -> Result<Option<u64>, Error> {
        let wanted = self.model.apply(e);
        let device_event = match e {
            Event::Submit(Job(src, dst, tag)) => DeviceEvent::Submit(src, dst, tag),
            Event::Feedback(tag) => DeviceEvent::Feedback(tag),
        };
        let before = self.dut.status();
        // Offer every event without a command slot. It either commits without
        // a read, rejects unchanged, or requires an unchanged exact retry.
        let attempt = self.dut.dispatch(device_event, false);
        let observed = if matches!(wanted, Ok(Some(_))) {
            assert_eq!(attempt, Err(CallError::NoReadSlot), "capacity for {e:?}");
            assert_eq!(self.dut.status(), before);
            self.dut.dispatch(device_event, true)
        } else {
            attempt
        };
        assert_eq!(
            observed,
            wanted.map_err(CallError::Device),
            "effect for {e:?}"
        );
        self.check_registers();
        observed.map_err(|fault| match fault {
            CallError::Device(e) => e,
            CallError::NoReadSlot => panic!("unexpected command-space retry"),
        })
    }

    fn drain(&mut self) {
        while let Some(Job(_, _, tag)) = self.model.active {
            self.event(Event::Feedback(tag)).unwrap();
        }
        self.check_registers();
        assert!(self.dut.status().idle);
    }
}

#[test]
fn exhaustive_short_event_histories_match_queue_machine() {
    // Every six-event history from four real submissions and one feedback
    // action; invalid early feedback and credit exhaustion remain in the set.
    for mut code in 0..5u32.pow(6) {
        let mut pair = Pair::default();
        for tag in [90, 1, 0, u64::MAX - 1, 17, 3] {
            let event = match code % 5 {
                0 => Event::Submit(Job(A, X, tag)),
                1 => Event::Submit(Job(A, Y, tag)),
                2 => Event::Submit(Job(B, X, tag)),
                3 => Event::Submit(Job(B, Y, tag)),
                _ => Event::Feedback(pair.model.active.map_or(u64::MAX, |j| j.2)),
            };
            code /= 5;
            let _ = pair.event(event);
        }
        pair.drain();
    }
}

#[test]
fn full_sources_wrong_feedback_duplicate_and_reuse() {
    let mut p = Pair::default();
    assert_eq!(p.event(Event::Submit(Job(A, X, 0))), Ok(Some(0)));
    assert_eq!(p.event(Event::Submit(Job(B, Y, 0))), Err(Error::Invalid));
    assert_eq!(p.event(Event::Submit(Job(A, X, u64::MAX))), Ok(None));
    assert_eq!(p.event(Event::Submit(Job(A, Y, 1))), Err(Error::Busy));
    assert_eq!(p.event(Event::Feedback(u64::MAX)), Err(Error::Invalid));
    assert_eq!(p.event(Event::Feedback(0)), Ok(Some(u64::MAX)));
    assert_eq!(p.event(Event::Feedback(0)), Err(Error::Invalid));
    assert_eq!(p.event(Event::Submit(Job(B, Y, 0))), Ok(None));
    p.drain();
    assert_eq!(p.dut.status().last(A), u64::MAX);
    assert_eq!(p.dut.status().last(B), 0);
}

#[test]
fn both_sources_full_preflight_predicts_every_reordered_read() {
    let mut p = Pair::default();
    // Two live A:X plus B:X and B:Y. B owns the X reservation before the
    // second A:X arrives. Its younger local reply cannot pass its parked X,
    // but can retire before the delayed B:X reply once that request issues.
    for (src, dest, tag, effect) in [
        (A, X, 50, Some(50)),
        (B, X, 80, None),
        (A, X, 3, None),
        (B, Y, 1, None),
    ] {
        assert_eq!(p.event(Event::Submit(Job(src, dest, tag))), Ok(effect));
    }
    assert_eq!(p.event(Event::Submit(Job(B, Y, 2))), Err(Error::Busy));
    assert_eq!(p.event(Event::Submit(Job(A, Y, 2))), Err(Error::Busy));
    assert_eq!(p.event(Event::Feedback(50)), Ok(Some(80)));
    assert_eq!((p.dut.status().last(A), p.dut.status().last(B)), (50, 1));
    assert_eq!(p.event(Event::Feedback(80)), Ok(Some(3)));
    assert_eq!(p.event(Event::Feedback(3)), Ok(None));
    assert_eq!((p.dut.status().last(A), p.dut.status().last(B)), (3, 80));
    assert!(p.dut.status().idle);
}
