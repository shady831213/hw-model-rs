//! One doorbell starts both autonomous devices. A host call runs up to the
//! next external DMA effect or the terminal receipt of both generators.
mod dma;

use dma::{DmaPort, DmaService};
use hw_model_pipeline::Operation;
use hw_model_pipeline::{Device, Stage, StepOutcome};
use hw_model_pipeline_ffi::Handler;
use hw_model_qemu_pcie::{Fault, Input, Output};
use std::num::NonZeroUsize;
use transaction_model::{
    Echo, Error,
    pattern::{Generator, Word, fixed_programs, generator_pair},
    protocol::Connected,
};

/// Size of the register page exposed through BAR 0.
pub const BAR_BYTES: u64 = 4096;
const START: u64 = 0;
const STATUS: u64 = 8;
const COMPLETED_RUNS: u64 = 16;

const RETIRED_A: u64 = 24;
const RETIRED_B: u64 = 32;

#[derive(Default)]
struct Ports {
    dma: DmaPort,
    retired: [u64; 2],
}

impl Stage<Ports> for Connected<Generator> {
    #[expect(clippy::indexing_slicing, reason = "Source::lane selects A or B")]
    fn step(&mut self, ports: &mut Ports, input: &mut Option<Vec<Word>>) -> StepOutcome<(), Error> {
        self.step_observed(input, |r| ports.retired[r.source().lane()] += 1)
    }
}

/// Bind the two generators to an external DMA reader and a local echo target.
pub fn pattern_device() -> impl Handler<Event = Input, Reply = Output> {
    let (jobs, dut) = generator_pair(0, |x| x.serve(DmaService::default()), |y| y.serve(Echo));
    PatternDevice {
        generators: jobs,
        hardware: dut,
        state: State::Idle,
        ports: Ports::default(),
        completed: 0,
    }
}

enum State {
    Idle,
    Waiting([Operation<Connected<Generator>, Ports>; 2]),
    Failed,
}
struct PatternDevice<D> {
    generators: [Connected<Generator>; 2],
    hardware: D,
    state: State,
    ports: Ports,
    completed: u64,
}

impl<D: Device<Ports, Error = Error>> Handler for PatternDevice<D> {
    type Event = Input;
    type Reply = Output;

    fn handle(&mut self, event: Input, budget: NonZeroUsize) -> Result<Output, Fault> {
        if matches!(self.state, State::Failed) {
            return Err(Fault::Fatal);
        }
        match event {
            Input::Read {
                bar: 0,
                offset,
                size: 8,
            } => {
                let value = match offset {
                    STATUS if matches!(self.state, State::Waiting(_)) => 1,
                    STATUS if self.completed != 0 => 2,
                    STATUS => 0,
                    COMPLETED_RUNS => self.completed,
                    RETIRED_A => self.ports.retired[0],
                    RETIRED_B => self.ports.retired[1],
                    _ => return Err(Fault::Rejected),
                };
                return Ok(Output { value, dma: None });
            }
            Input::IdleReset if matches!(self.state, State::Idle) => {
                self.completed = 0;
                self.ports.retired = [0; 2];
                return Ok(Output::default());
            }
            _ => {}
        }

        let mut programs = match (std::mem::replace(&mut self.state, State::Failed), event) {
            (
                State::Idle,
                Input::Write {
                    bar: 0,
                    offset: START,
                    size: 8,
                    value: 1,
                },
            ) => {
                self.ports.retired = [0; 2];
                fixed_programs().map(Operation::new)
            }
            (State::Waiting(programs), Input::DmaDone { token, result }) => {
                if let Err(error) = self.ports.dma.finish(token, result) {
                    if error == Fault::Rejected {
                        self.state = State::Waiting(programs);
                    }
                    return Err(error);
                }
                programs
            }
            (old, _) => {
                self.state = old;
                return Err(Fault::Rejected);
            }
        };
        for _ in 0..budget.get() {
            for (program, generator) in programs.iter_mut().zip(&mut self.generators) {
                if program.is_complete() {
                    continue;
                }
                match program.step(generator, &mut self.ports) {
                    Ok(StepOutcome::InProgress | StepOutcome::Complete(Ok(()))) => {}
                    _ => return Err(Fault::Fatal),
                }
            }
            if !matches!(
                self.hardware.step(&mut self.ports),
                Ok(StepOutcome::InProgress)
            ) {
                return Err(Fault::Fatal);
            }
            if let Some(read) = self.ports.dma.publish() {
                self.state = State::Waiting(programs);
                return Ok(Output {
                    value: 0,
                    dma: Some(read),
                });
            }
            if programs.iter().all(Operation::is_complete) {
                self.completed += 1;
                self.state = State::Idle;
                return Ok(Output::default());
            }
        }
        Err(Fault::Fatal)
    }
}
