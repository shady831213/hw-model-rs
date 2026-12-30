//! A stalled port must let peers that unblock it take their turn.
use hw_model_pipeline::{
    Arbitrate, Arbitration, FanIn, ImmediateExecutor, Operation, Stage, StagePorts, StepOutcome,
};
use std::{convert::Infallible, num::NonZeroUsize};

#[derive(Default)]
struct Context {
    producer_steps: usize,
    accepted: Vec<char>,
}

#[derive(Default)]
struct Port(Option<char>);

impl StagePorts for Port {
    type Input = char;
    type Output = char;
    type Error = Infallible;
}

impl Stage<Context> for Port {
    fn step(
        &mut self,
        ctx: &mut Context,
        input: &mut Option<char>,
    ) -> StepOutcome<char, Infallible> {
        if self.0.is_none() {
            self.0 = input.take();
            ctx.accepted.extend(self.0);
        }
        let Some(job) = self.0 else {
            return StepOutcome::InProgress;
        };
        if job == 'A' {
            ctx.producer_steps += 1;
        }
        if ctx.producer_steps < 2 {
            return StepOutcome::InProgress;
        }
        self.0 = None;
        StepOutcome::Complete(Ok(job))
    }
}

struct First;
impl Arbitration<char, Infallible> for First {
    fn select(&mut self, values: &[Option<char>]) -> Result<Option<usize>, Infallible> {
        Ok(values.iter().position(Option::is_some))
    }
}

struct Sink;
impl StagePorts for Sink {
    type Input = char;
    type Output = char;
    type Error = Infallible;
}

impl Stage<Context> for Sink {
    fn step(&mut self, _: &mut Context, input: &mut Option<char>) -> StepOutcome<char, Infallible> {
        input.take().map_or(StepOutcome::InProgress, |job| {
            StepOutcome::Complete(Ok(job))
        })
    }
}

#[test]
fn a_consumer_waiting_for_the_second_producer_step_cannot_starve_it()
-> Result<(), Box<dyn std::error::Error>> {
    for order in [['A', 'B'], ['B', 'A']] {
        let mut ctx = Context::default();
        let mut fan = FanIn::new(
            vec![Port::default(), Port::default()],
            Arbitrate::new(First),
            Sink,
        );
        let mut op = Operation::new(order.to_vec());
        let executor = ImmediateExecutor::new(NonZeroUsize::new(32).ok_or("invalid budget")?);
        let StepOutcome::Complete(result) = executor.run(&mut fan, &mut op, &mut ctx)? else {
            return Err("batch did not finish".into());
        };
        let mut delivered = result?;
        delivered.sort_unstable();
        assert_eq!(delivered, [(0, 'A'), (0, 'B')]);
        assert_eq!(ctx.accepted, order);
        assert_eq!(ctx.producer_steps, 2);
    }
    Ok(())
}
