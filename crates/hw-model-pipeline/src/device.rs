//! Static composition of independently running devices.
use crate::{RunError, Stage, StepOutcome, StepResult};
use std::marker::PhantomData;

pub(crate) mod sealed {
    // Only the synchronous entry point and the executor may start a tick.
    #[derive(Debug)]
    pub struct Tick<'a, C>(pub(crate) &'a mut C);

    pub trait Advance<C> {
        fn advance(&mut self, tick: Tick<'_, C>);
    }
}
use sealed::{Advance, Tick};

/// A running component. Implement [`Stage`] for the finite work, then use [`device()`].
///
/// A device itself cannot be placed inside a finite pipeline. A successful
/// invocation leaves the device live and the next tick can start another.
/// Tick timing, arbitration and resets belong to the surrounding model.
///
/// ```compile_fail
/// use hw_model_pipeline::{Stage, device};
/// fn finite<S: Stage<()>>(_: S) {}
/// fn invalid<S: Stage<(),Input=(),Output=()>>(stage:S) { finite(device(stage)); }
/// ```
pub trait Device<C>: Advance<C> {
    /// A fault which permanently stops this device.
    type Error;

    /// No more ticks are possible. A final error may still await delivery.
    fn is_stopped(&self) -> bool;

    /// Collect one retained fault without ticking, in left-to-right order.
    /// Returns `None` when running or after the last fault was delivered.
    fn take_failure(&mut self) -> Option<Self::Error>;

    /// Advance once, returning `InProgress` while live. When stopped, return
    /// one undelivered fault per call without touching the context. After
    /// the last fault, further calls return [`RunError::Exhausted`].
    fn step(&mut self, context: &mut C) -> StepResult<(), Self::Error> {
        if !self.is_stopped() {
            self.advance(Tick(context));
        }
        if self.is_stopped() {
            return self
                .take_failure()
                .map(|e| StepOutcome::Complete(Err(e)))
                .ok_or(RunError::Exhausted);
        }
        Ok(StepOutcome::InProgress)
    }

    /// Visit left then right, including when the left side waits.
    /// Effects are immediately visible. The first fault skips later siblings.
    /// Composing stopped devices keeps the group stopped. Undelivered faults
    /// from earlier ticks remain available in left-to-right order.
    fn and<R>(self, right: R) -> Pair<Self, R>
    where
        Self: Sized,
        R: Device<C, Error = Self::Error>,
    {
        Pair {
            stopped: self.is_stopped() || right.is_stopped(),
            left: self,
            right,
        }
    }

    /// Select a stable child field for the duration of a live tick only.
    fn on<P, F: Fn(&mut P) -> &mut C>(self, select: F) -> Projected<Self, C, F>
    where
        Self: Sized,
    {
        Projected {
            inner: self,
            select,
            context: PhantomData,
        }
    }

    /// Erase the device type for a movable host field.
    fn boxed(self) -> BoxedDevice<C, Self::Error>
    where
        Self: Sized + Send + 'static,
    {
        Box::new(self)
    }
}

/// Type-erased device suitable for a host thread.
pub type BoxedDevice<C, E> = Box<dyn Device<C, Error = E> + Send>;

impl<C, D: Device<C> + ?Sized> Device<C> for &mut D {
    type Error = D::Error;
    fn is_stopped(&self) -> bool {
        (**self).is_stopped()
    }
    fn take_failure(&mut self) -> Option<Self::Error> {
        (**self).take_failure()
    }
}

impl<C, D: Device<C> + ?Sized> Advance<C> for &mut D {
    fn advance(&mut self, tick: Tick<'_, C>) {
        (**self).advance(tick);
    }
}

impl<C, E> Device<C> for BoxedDevice<C, E> {
    type Error = E;
    fn is_stopped(&self) -> bool {
        self.as_ref().is_stopped()
    }
    fn take_failure(&mut self) -> Option<E> {
        self.as_mut().take_failure()
    }
}

impl<C, E> Advance<C> for BoxedDevice<C, E> {
    fn advance(&mut self, tick: Tick<'_, C>) {
        self.as_mut().advance(tick);
    }
}

/// Bind one stage to its invocation state. Keep the binding when suspending.
/// A borrowed stage abandoned mid-invocation must be reset or discarded.
pub const fn device<C, S: Stage<C, Input = (), Output = ()>>(stage: S) -> Resident<S, C> {
    Resident {
        stage,
        state: Invocation::Running(Some(())),
        context: PhantomData,
    }
}

/// A finite stage and its retained invocation state. The context remains external.
#[derive(Debug)]
pub struct Resident<S: Stage<C, Input = (), Output = ()>, C> {
    stage: S,
    state: Invocation<S::Error>,
    context: PhantomData<fn(&mut C)>,
}

impl<S: Stage<C, Input = (), Output = ()>, C> Resident<S, C> {
    /// Inspect the bound stage without detaching it or advancing time.
    pub const fn stage(&self) -> &S {
        &self.stage
    }
}

#[derive(Debug)]
enum Invocation<E> {
    Running(Option<()>),
    Stopped(Option<E>),
}

impl<S: Stage<C, Input = (), Output = ()>, C> Device<C> for Resident<S, C> {
    type Error = S::Error;

    fn is_stopped(&self) -> bool {
        matches!(self.state, Invocation::Stopped(_))
    }

    fn take_failure(&mut self) -> Option<S::Error> {
        match &mut self.state {
            Invocation::Stopped(error) => error.take(),
            Invocation::Running(_) => None,
        }
    }
}

impl<S: Stage<C, Input = (), Output = ()>, C> Advance<C> for Resident<S, C> {
    fn advance(&mut self, tick: Tick<'_, C>) {
        let Invocation::Running(input) = &mut self.state else {
            return;
        };
        match self.stage.step(tick.0, input) {
            StepOutcome::InProgress => {}
            StepOutcome::Complete(Ok(())) => *input = Some(()),
            StepOutcome::Complete(Err(error)) => self.state = Invocation::Stopped(Some(error)),
        }
    }
}

/// Ordered device pair built by [`Device::and`].
#[derive(Debug)]
pub struct Pair<L, R> {
    left: L,
    right: R,
    stopped: bool,
}

impl<C, L: Device<C>, R: Device<C, Error = L::Error>> Device<C> for Pair<L, R> {
    type Error = L::Error;
    fn is_stopped(&self) -> bool {
        self.stopped
    }
    fn take_failure(&mut self) -> Option<Self::Error> {
        if !self.stopped {
            return None;
        }
        self.left
            .take_failure()
            .or_else(|| self.right.take_failure())
    }
}

impl<C, L: Device<C>, R: Device<C, Error = L::Error>> Advance<C> for Pair<L, R> {
    fn advance(&mut self, tick: Tick<'_, C>) {
        self.left.advance(Tick(tick.0));
        if self.left.is_stopped() {
            self.stopped = true;
        } else {
            self.right.advance(tick);
            self.stopped = self.right.is_stopped();
        }
    }
}

/// A child with context selected by [`Device::on`].
#[derive(Debug)]
pub struct Projected<D, C, F> {
    inner: D,
    select: F,
    context: PhantomData<fn(&mut C)>,
}

impl<P, C, D: Device<C>, F: Fn(&mut P) -> &mut C> Device<P> for Projected<D, C, F> {
    type Error = D::Error;
    fn is_stopped(&self) -> bool {
        self.inner.is_stopped()
    }
    fn take_failure(&mut self) -> Option<D::Error> {
        self.inner.take_failure()
    }
}

impl<P, C, D: Device<C>, F: Fn(&mut P) -> &mut C> Advance<P> for Projected<D, C, F> {
    fn advance(&mut self, tick: Tick<'_, P>) {
        self.inner.advance(Tick((self.select)(tick.0)));
    }
}
