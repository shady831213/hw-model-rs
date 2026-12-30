use crate::{BranchError, Stage, StagePorts, StepOutcome};
use std::fmt;
mod plan;
mod state;
pub use plan::{FanPlan, FanPolicy};
use state::{FanState, Phase};

/// Finite N-to-M value flow with independent child progress and bounded buffering.
///
/// Each input is invoked once; output slots may be reused after completion.
/// Planning consumes selected completed values only after validating the full plan.
/// Failure stops admission and routing, then steps every accepted child once per
/// call until all have completed before delivering the first error.
pub struct Fan<S: StagePorts, P, T: StagePorts> {
    inputs: Vec<S>,
    policy: P,
    outputs: Vec<T>,
    batch: Option<FanState<S, T>>,
}

impl<S, P, T> Fan<S, P, T>
where
    S: StagePorts,
    T: StagePorts<Error = S::Error>,
    P: FanPolicy<S::Output, T::Input, S::Error>,
{
    pub(super) const fn is_active(&self) -> bool {
        self.batch.is_some()
    }

    /// Owns input stages, value-selection policy, and output stages.
    pub const fn new(inputs: Vec<S>, policy: P, outputs: Vec<T>) -> Self {
        Self {
            inputs,
            policy,
            outputs,
            batch: None,
        }
    }
}

impl<S, P, T> StagePorts for Fan<S, P, T>
where
    S: StagePorts,
    T: StagePorts<Error = S::Error>,
    P: FanPolicy<S::Output, T::Input, S::Error>,
{
    type Input = Vec<S::Input>;
    type Output = Vec<(usize, T::Output)>;
    type Error = BranchError<S::Error>;
}

impl<C, S, P, T> Stage<C> for Fan<S, P, T>
where
    S: Stage<C>,
    T: Stage<C, Error = S::Error>,
    P: FanPolicy<S::Output, T::Input, S::Error>,
{
    fn step(
        &mut self,
        context: &mut C,
        input: &mut Option<Self::Input>,
    ) -> StepOutcome<Self::Output, Self::Error> {
        let Some(mut batch) = self
            .batch
            .take()
            .or_else(|| input.take().map(FanState::new))
        else {
            return StepOutcome::InProgress;
        };
        if batch.failure.is_some() {
            settle_ports(&mut self.inputs, &mut batch.input_active, context);
            settle_ports(&mut self.outputs, &mut batch.output_active, context);
        } else if let Err(error) = self.advance(context, &mut batch) {
            batch.fail(error);
        }
        if batch.ready_phase().is_some() {
            self.batch = Some(batch);
            StepOutcome::InProgress
        } else {
            StepOutcome::Complete(match batch.failure {
                Some(error) => Err(error),
                None => Ok(batch.receipts),
            })
        }
    }
}

impl<S, P, T> Fan<S, P, T>
where
    S: StagePorts,
    T: StagePorts<Error = S::Error>,
    P: FanPolicy<S::Output, T::Input, S::Error>,
{
    fn advance<C>(
        &mut self,
        context: &mut C,
        batch: &mut FanState<S, T>,
    ) -> Result<(), BranchError<S::Error>>
    where
        S: Stage<C>,
        T: Stage<C>,
    {
        if batch.inputs.len() != self.inputs.len() {
            return Err(BranchError::InputCount {
                expected: self.inputs.len(),
                actual: batch.inputs.len(),
            });
        }
        batch.prepare_outputs(self.outputs.len());
        match batch.ready_phase() {
            None => return Ok(()),
            Some(Phase::Inputs) => {
                for (((port, input), value), active) in self
                    .inputs
                    .iter_mut()
                    .zip(&mut batch.inputs)
                    .zip(&mut batch.values)
                    .zip(&mut batch.input_active)
                {
                    if *active && let StepOutcome::Complete(result) = port.step(context, input) {
                        *active = false;
                        *value = Some(result.map_err(BranchError::Application)?);
                    }
                }
                batch.phase = Phase::Plan;
            }
            Some(Phase::Plan) => {
                let available: Vec<_> = batch.output_active.iter().map(|active| !active).collect();
                let plan = self
                    .policy
                    .plan(&batch.values, &available)
                    .map_err(BranchError::Application)?
                    .validate(&batch.values, &available)?;
                if !plan.inputs.is_empty() {
                    let mut selected = Vec::with_capacity(plan.inputs.len());
                    for index in plan.inputs {
                        let value = batch
                            .values
                            .get_mut(index)
                            .and_then(Option::take)
                            .ok_or(BranchError::Unavailable { index })?;
                        selected.push(value);
                    }
                    let routed = self
                        .policy
                        .route(selected)
                        .map_err(BranchError::Application)?;
                    if routed.len() != plan.outputs.len() {
                        return Err(BranchError::OutputCount {
                            expected: plan.outputs.len(),
                            actual: routed.len(),
                        });
                    }
                    for (index, input) in plan.outputs.into_iter().zip(routed) {
                        let (output, active) = batch
                            .outputs
                            .get_mut(index)
                            .zip(batch.output_active.get_mut(index))
                            .ok_or(BranchError::InvalidIndex {
                                index,
                                ports: self.outputs.len(),
                            })?;
                        *output = Some(input);
                        *active = true;
                    }
                }
                batch.phase = Phase::Outputs;
            }
            Some(Phase::Outputs) => {
                for (index, ((port, output), active)) in self
                    .outputs
                    .iter_mut()
                    .zip(&mut batch.outputs)
                    .zip(&mut batch.output_active)
                    .enumerate()
                {
                    if *active && let StepOutcome::Complete(result) = port.step(context, output) {
                        *active = false;
                        batch
                            .receipts
                            .push((index, result.map_err(BranchError::Application)?));
                    }
                }
                batch.phase = Phase::Inputs;
            }
        }
        Ok(())
    }
}

fn settle_ports<C, S: Stage<C>>(ports: &mut [S], active: &mut [bool], context: &mut C) {
    for (port, active) in ports.iter_mut().zip(active) {
        if *active && matches!(port.step(context, &mut None), StepOutcome::Complete(_)) {
            *active = false;
        }
    }
}

impl<S, P, T> fmt::Debug for Fan<S, P, T>
where
    S: StagePorts + fmt::Debug,
    P: fmt::Debug,
    T: StagePorts + fmt::Debug,
    FanState<S, T>: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fan")
            .field("inputs", &self.inputs)
            .field("policy", &self.policy)
            .field("outputs", &self.outputs)
            .field("batch", &self.batch)
            .finish()
    }
}
