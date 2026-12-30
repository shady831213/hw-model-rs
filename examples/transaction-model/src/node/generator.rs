//! A finite traffic generator and its BAR-controlled command port.
use super::{
    Bank, Error, Request, Snapshot, State,
    devices::{Initiator, Routed},
};
use hw_model_pipeline::{
    Stage, StagePorts,
    StepOutcome::{self, Complete, InProgress},
};
use std::collections::VecDeque;

/// The command port translates a START write into one finite operation.
pub(super) struct CommandPort {
    generator: Generator,
    // The finite invocation starts at START and spans all its replies.
    busy: bool,
    program: Option<Program>,
}

impl CommandPort {
    pub(super) const fn new(port: Initiator) -> Self {
        Self {
            generator: Generator::new(port),
            busy: false,
            program: None,
        }
    }
}

impl StagePorts for CommandPort {
    type Input = ();
    type Output = ();
    type Error = Error;
}

impl Stage<State> for CommandPort {
    fn step(&mut self, s: &mut State, input: &mut Option<()>) -> StepOutcome<(), Error> {
        if !self.busy {
            if input.is_none() {
                return InProgress;
            }
            let Some(seed) = s.start.take() else {
                return InProgress;
            };
            input.take();
            self.program = Some(Program {
                seed,
                round: s.view.completed,
            });
            self.busy = true;
        }
        let result = self.generator.step(s, &mut self.program);
        if let Complete(receipt) = result {
            self.busy = false;
            if receipt.is_ok() {
                s.view.busy = false;
                s.view.completed += 1;
            }
        }
        result
    }
}

struct Program {
    seed: u64,
    round: u64,
}

struct Generator {
    port: Initiator,
    program: VecDeque<Routed>,
    waiting: [Option<u64>; 2],
}

impl Generator {
    const fn new(port: Initiator) -> Self {
        Self {
            port,
            program: VecDeque::new(),
            waiting: [None; 2],
        }
    }

    fn advance(&mut self, view: &mut Snapshot) -> Result<(), Error> {
        if let Some(&op) = self.program.front()
            && self.port.issue.try_send(&mut Some(op))?
        {
            if let (bank, Request::Read(tag)) = op {
                match bank {
                    Bank::Local => self.waiting[0] = Some(tag),
                    Bank::Inbox => self.waiting[1] = Some(tag),
                }
            }
            self.program.pop_front();
        }
        // Retirement proceeds even when the next issue is blocked.
        for (i, (port, waiting)) in self
            .port
            .results
            .iter_mut()
            .zip(&mut self.waiting)
            .enumerate()
        {
            if let Some(reply) = port.try_recv()? {
                if waiting.take() != Some(reply.tag) {
                    return Err(Error::BadReply);
                }
                if i == 0 {
                    view.local = reply.value;
                } else {
                    view.remote = reply.value;
                }
            }
        }
        Ok(())
    }
}

impl StagePorts for Generator {
    type Input = Program;
    type Output = ();
    type Error = Error;
}

impl Stage<State> for Generator {
    fn step(&mut self, s: &mut State, input: &mut Option<Program>) -> StepOutcome<(), Error> {
        if self.program.is_empty() && self.waiting == [None; 2] {
            let Some(Program { seed, round }) = input.take() else {
                return InProgress;
            };
            let Some(tag) = round.checked_mul(2) else {
                return Complete(Err(Error::TagOverflow));
            };
            self.program.extend([
                (Bank::Local, Request::Write(seed)),
                (Bank::Local, Request::Read(tag)),
                (Bank::Inbox, Request::Write(!seed)),
                (Bank::Inbox, Request::Read(tag + 1)),
            ]);
        }
        if let Err(e) = self.advance(&mut s.view) {
            return Complete(Err(e));
        }
        if !self.program.is_empty() || self.waiting != [None; 2] {
            return InProgress;
        }
        Complete(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::{Frame, Memory, MemorySlot, Reply, devices};
    use hw_model_pipeline::{Device, Operation};

    #[test]
    fn the_same_dut_accepts_a_finite_program_without_a_command_port() {
        let (mut hardware, port) = devices::wire();
        let mut generator = Generator::new(port);
        let mut s = State::default();
        let mut memory = Memory::default();
        for round in 0..2 {
            let seed = 42 + round;
            let mut program = Operation::new(Program { seed, round });
            let mut remote = None;
            for _ in 0..64 {
                let result = program.step(&mut generator, &mut s).unwrap();
                assert_eq!(hardware.step(&mut s), Ok(InProgress));
                match result {
                    Complete(Ok(())) => break,
                    Complete(Err(e)) => panic!("{e:?}"),
                    InProgress => {}
                }
                if let MemorySlot::Offered(access) = s.memory {
                    s.memory = MemorySlot::Returned(access, memory.execute(access));
                }
                // Emulate the other end of the link with a single word.
                match s.outgoing.take() {
                    Some(Frame::Request(Request::Write(value))) => remote = Some(value),
                    Some(Frame::Request(Request::Read(tag))) => {
                        assert_eq!(tag, 2 * round + 1);
                        s.incoming = Some(Frame::Reply(Reply {
                            tag,
                            value: remote.unwrap(),
                        }));
                    }
                    Some(Frame::Reply(_)) => panic!("unexpected inbound request"),
                    None => {}
                }
            }
            assert!(program.is_complete());
            assert_eq!((s.view.local, s.view.remote), (seed, !seed));
            assert_eq!(s.view.completed, 0); // no BAR commands submitted
        }
    }
}
