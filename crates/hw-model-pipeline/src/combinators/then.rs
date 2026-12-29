use crate::{MapError, Stage, StepOutcome};

/// Connect two stages using the same edge buffer as [`Then::new`].
/// Unlike [`PipelineExt::then`], this can defer choosing a context until use.
pub const fn then<A, B, V>(upstream: A, downstream: B) -> Then<A, B, V> {
    Then::new(upstream, downstream)
}

/// Connects two stages and owns their intermediate value and progress.
///
/// Drive both children through the composed stage. Use the step context for
/// external signals such as readiness and reset.
///
/// ```compile_fail,E0616
/// use hw_model_pipeline::Then;
/// fn upstream<A, B, V>(pipeline: &mut Then<A, B, V>) -> &mut A {
///     &mut pipeline.upstream
/// }
/// ```
///
/// ```compile_fail,E0616
/// use hw_model_pipeline::Then;
/// fn downstream<A, B, V>(pipeline: &mut Then<A, B, V>) -> &mut B {
///     &mut pipeline.downstream
/// }
/// ```
#[derive(Debug)]
pub struct Then<A, B, V> {
    upstream: A,
    downstream: B,
    edge: Option<V>,
    phase: Phase,
}

#[derive(Debug)]
enum Phase {
    Idle,
    Upstream,
    Downstream,
}

impl<A, B, V> Then<A, B, V> {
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

impl<C, A, B, V> Stage<C> for Then<A, B, V>
where
    A: Stage<C, Output = V>,
    B: Stage<C, Input = V, Error = A::Error>,
{
    type Input = A::Input;
    type Output = B::Output;
    type Error = A::Error;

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
pub trait PipelineExt<C>: Stage<C> + Sized {
    /// Connects a downstream stage with matching value and error types.
    fn then<B>(self, downstream: B) -> Then<Self, B, Self::Output>
    where
        B: Stage<C, Input = Self::Output, Error = Self::Error>,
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
impl<C, S: Stage<C>> PipelineExt<C> for S {}
