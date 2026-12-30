//! A bounded point-to-point channel with one producer and one consumer.
//!
//! Move-only endpoints own a single connection. No endpoint consults its
//! stage context for wires, identity or capacity. A successful transition is
//! immediately visible to the next call, including within the same component
//! visit. There is no external clock or sampled grant.
mod wire;

use crate::{Stage, StagePorts, StepOutcome};
use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use wire::Wire;

// The wire never calls user code or drops a payload under this lock.
// In particular, closing an endpoint must not panic during unwinding.
fn lock<T>(wire: &Mutex<Wire<T>>) -> MutexGuard<'_, Wire<T>> {
    wire.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A handoff cannot complete because the opposite endpoint was dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkError {
    /// The opposite endpoint has been dropped.
    Disconnected,
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("channel peer disconnected")
    }
}

impl std::error::Error for LinkError {}

/// Zero capacity requires a posted receiver. Positive capacity permits up
/// to N accepted, uncollected words without a receiver post. Commits are
/// visible immediately to the paired endpoint in both modes.
///
/// # Panics
///
/// Panics if the requested FIFO allocation exceeds the platform size limit.
///
/// # Examples
///
/// ```
/// use hw_model_pipeline::channel::channel;
/// use hw_model_pipeline::StepOutcome::{Complete, InProgress};
///
/// let (mut tx, mut rx) = channel(0);
/// let mut request = Some(42);
/// assert_eq!(tx.send(&mut request), InProgress); // sender still owns 42
/// assert_eq!(rx.recv(&mut Some(())), InProgress); // post a receive
/// assert_eq!(tx.send(&mut request), Complete(Ok(())));
/// assert!(request.is_none());
/// assert_eq!(rx.recv(&mut None), Complete(Ok(42))); // collect the posted receive
/// ```
pub fn channel<T>(capacity: usize) -> (Tx<T>, Rx<T>) {
    let link = Arc::new(Mutex::new(Wire::new(capacity)));
    (Tx(Arc::clone(&link)), Rx(link))
}

/// Unique producer. A full or disconnected channel leaves the offer intact.
///
/// ```compile_fail,E0382
/// use hw_model_pipeline::channel::{channel, Tx};
/// struct Producer(Tx<u32>);
/// let (tx, _rx) = channel(0);
/// let first = Producer(tx);
/// let second = Producer(tx);
/// ```
///
/// ```compile_fail,E0599
/// use hw_model_pipeline::channel::channel;
/// let (tx, _rx) = channel::<u32>(1);
/// let duplicate = tx.clone();
/// ```
pub struct Tx<T>(Arc<Mutex<Wire<T>>>);

/// Unique consumer. Dropping it releases queued/delivered payloads; dropping
/// the sender leaves accepted data available for draining.
///
/// ```compile_fail,E0599
/// use hw_model_pipeline::channel::channel;
/// let (_tx, rx) = channel::<u32>(1);
/// let second_reader = rx.clone();
/// ```
pub struct Rx<T>(Arc<Mutex<Wire<T>>>);

// An endpoint's Debug output must not inspect its peer's data or invoke a
// payload's formatter under the wire lock.
impl<T> fmt::Debug for Tx<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tx").finish_non_exhaustive()
    }
}

impl<T> fmt::Debug for Rx<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rx").finish_non_exhaustive()
    }
}

impl<T> Drop for Tx<T> {
    fn drop(&mut self) {
        lock(&self.0).close_sender();
    }
}

impl<T> Drop for Rx<T> {
    fn drop(&mut self) {
        // Payload destructors can run arbitrary code. Release the lock first.
        let discarded = lock(&self.0).close_receiver();
        drop(discarded);
    }
}

impl<T> Tx<T> {
    /// Attempt one handoff. Only success takes the caller's offer. There
    /// is no retained send operation or extra mailbox inside the endpoint.
    pub fn send(&mut self, offer: &mut Option<T>) -> StepOutcome<(), LinkError> {
        lock(&self.0).send(offer)
    }

    /// Return true only when ownership moved. A blocked offer stays intact.
    pub fn try_send(&mut self, offer: &mut Option<T>) -> Result<bool, LinkError> {
        match self.send(offer) {
            StepOutcome::InProgress => Ok(false),
            StepOutcome::Complete(result) => result.map(|()| true),
        }
    }

    /// Inspect a rendezvous post, not a reservation. Buffered channels do
    /// not use receiver posts; this is always false for a live FIFO.
    pub fn receiver_posted(&self) -> Result<bool, LinkError> {
        lock(&self.0).receiver_posted()
    }
}

impl<T> Rx<T> {
    /// Post or collect once. An outstanding rendezvous post is retained.
    pub fn try_recv(&mut self) -> Result<Option<T>, LinkError> {
        match self.recv(&mut Some(())) {
            StepOutcome::InProgress => Ok(None),
            StepOutcome::Complete(result) => result.map(Some),
        }
    }

    /// On a rendezvous, posting takes the unit and collection completes that
    /// post. A fresh unit offered during collection remains available. On a
    /// FIFO, the unit is taken only when a queued word is returned.
    pub fn recv(&mut self, request: &mut Option<()>) -> StepOutcome<T, LinkError> {
        lock(&self.0).receive(request)
    }
}

impl<T> StagePorts for Tx<T> {
    type Input = T;
    type Output = ();
    type Error = LinkError;
}

impl<C, T> Stage<C> for Tx<T> {
    fn step(&mut self, _: &mut C, offer: &mut Option<T>) -> StepOutcome<(), LinkError> {
        self.send(offer)
    }
}

impl<T> StagePorts for Rx<T> {
    type Input = ();
    type Output = T;
    type Error = LinkError;
}

impl<C, T> Stage<C> for Rx<T> {
    fn step(&mut self, _: &mut C, offer: &mut Option<()>) -> StepOutcome<T, LinkError> {
        self.recv(offer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    struct OnDrop(Box<dyn Fn()>);
    impl Drop for OnDrop {
        fn drop(&mut self) {
            self.0();
        }
    }

    #[test]
    fn receiver_close_is_visible_and_unlocked_before_payload_destruction() {
        for capacity in [0, 1] {
            let (mut tx, mut rx) = channel(capacity);
            if capacity == 0 {
                assert!(matches!(rx.recv(&mut Some(())), StepOutcome::InProgress));
            }
            let wire = Arc::downgrade(&tx.0);
            let observed = Rc::new(Cell::new(false));
            let saw_close = Rc::clone(&observed);
            let payload = OnDrop(Box::new(move || {
                let wire = wire.upgrade().expect("sender remains alive");
                // Nonblocking even if a regression holds the lock during drop.
                saw_close.set(
                    wire.try_lock()
                        .is_ok_and(|wire| wire.receiver_posted() == Err(LinkError::Disconnected)),
                );
            }));
            assert_eq!(tx.send(&mut Some(payload)), StepOutcome::Complete(Ok(())));
            drop(rx);
            assert!(observed.get());
        }
    }
}
