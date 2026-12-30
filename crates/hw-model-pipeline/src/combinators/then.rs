use crate::{MapError, Stage, StagePorts, StepOutcome};

/// Connect two stages using the same edge buffer as [`Then::new`].
/// The context can be chosen at use. Incompatible ports fail at assembly.
///
/// ```compile_fail,E0271
/// use hw_model_pipeline::{StagePorts, then};
/// fn invalid<A, B>(a: A, b: B)
/// where
///     A: StagePorts<Output = u8, Error = ()>,
///     B: StagePorts<Input = u16, Error = ()>,
/// {
///     let _ = then(a, b);
/// }
/// ```
pub const fn then<A, B>(upstream: A, downstream: B) -> Then<A, B>
where
    A: StagePorts,
    B: StagePorts<Input = A::Output, Error = A::Error>,
{
    Then::new(upstream, downstream)
}

/// Connects two stages and owns their intermediate value and progress.
///
/// Drive both children through the composed stage. Use the step context for
/// external signals such as readiness and reset.
///
/// ```compile_fail,E0616
/// use hw_model_pipeline::{Then, StagePorts};
/// fn upstream<A: StagePorts, B>(pipeline: &mut Then<A, B>) -> &mut A {
///     &mut pipeline.upstream
/// }
/// ```
///
/// ```compile_fail,E0616
/// use hw_model_pipeline::{Then, StagePorts};
/// fn downstream<A: StagePorts, B>(pipeline: &mut Then<A, B>) -> &mut B {
///     &mut pipeline.downstream
/// }
/// ```
#[derive(Debug)]
pub struct Then<A: StagePorts, B> {
    upstream: A,
    downstream: B,
    edge: Option<A::Output>,
    phase: Phase,
}

#[derive(Debug)]
enum Phase {
    Idle,
    Upstream,
    Downstream,
}

impl<A, B> StagePorts for Then<A, B>
where
    A: StagePorts,
    B: StagePorts<Input = A::Output, Error = A::Error>,
{
    type Input = A::Input;
    type Output = B::Output;
    type Error = A::Error;
}

impl<A, B> Then<A, B>
where
    A: StagePorts,
    B: StagePorts<Input = A::Output, Error = A::Error>,
{
    /// Connects reusable hardware without starting work.
    pub const fn new(upstream: A, downstream: B) -> Self {
        Self {
            upstream,
            downstream,
            edge: None,
            phase: Phase::Idle,
        }
    }
}

impl<C, A, B> Stage<C> for Then<A, B>
where
    A: Stage<C>,
    B: Stage<C, Input = A::Output, Error = A::Error>,
{
    fn step(
        &mut self,
        context: &mut C,
        input: &mut Option<Self::Input>,
    ) -> StepOutcome<Self::Output, Self::Error> {
        let outcome = match self.phase {
            Phase::Idle if input.is_none() => return StepOutcome::InProgress,
            Phase::Idle | Phase::Upstream => {
                let mut no_offer = None;
                let offered = match self.phase {
                    Phase::Idle => input,
                    Phase::Upstream | Phase::Downstream => &mut no_offer,
                };
                match self.upstream.step(context, offered) {
                    StepOutcome::InProgress => {
                        if offered.is_none() {
                            self.phase = Phase::Upstream;
                        }
                        return StepOutcome::InProgress;
                    }
                    StepOutcome::Complete(Ok(output)) => {
                        self.edge = Some(output);
                        self.phase = Phase::Downstream;
                        return StepOutcome::InProgress;
                    }
                    StepOutcome::Complete(Err(error)) => StepOutcome::Complete(Err(error)),
                }
            }
            Phase::Downstream => self.downstream.step(context, &mut self.edge),
        };
        if matches!(outcome, StepOutcome::Complete(_)) {
            self.edge = None;
            self.phase = Phase::Idle;
        }
        outcome
    }
}

/// Static composition for reusable stages.
pub trait PipelineExt: StagePorts + Sized {
    /// Connects a downstream stage with matching value and error types.
    fn then<B>(self, downstream: B) -> Then<Self, B>
    where
        B: StagePorts<Input = Self::Output, Error = Self::Error>,
    {
        Then::new(self, downstream)
    }

    /// Convert a terminal stage error without introducing another step.
    fn map_err<E, F>(self, map: F) -> MapError<Self, F>
    where
        F: FnMut(Self::Error) -> E,
    {
        MapError::new(self, map)
    }
}

impl<S: StagePorts> PipelineExt for S {}
