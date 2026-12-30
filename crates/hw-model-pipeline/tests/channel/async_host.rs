//! A host permit admits one executor interaction, not a unit of modeled time.
//! Posting a receive does not grant a permit to the sender.
//! The driver retains its native operation and resumes it on the same endpoint.
//! Cancelling a driving future does not retract a post, transfer or receipt.
use hw_model_pipeline::channel::{LinkError, Rx, Tx, channel};
use hw_model_pipeline::{
    AsyncExecutor, AsyncInteractionBackend, AsyncRunError, Device, Operation, Stage, StagePorts,
    StepOutcome, StepResult, Then, device,
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};
use tokio::sync::Semaphore;

struct Host {
    permits: Semaphore,
    visits: AtomicUsize,
}

impl Host {
    fn new() -> Self {
        Self {
            permits: Semaphore::new(0),
            visits: AtomicUsize::new(0),
        }
    }
    fn allow_visit(&self) {
        self.permits.add_permits(1);
    }
}
type Driven<S> = (AsyncExecutor<Host>, S);
fn pair() -> (Driven<Tx<u64>>, Driven<Rx<u64>>) {
    let (tx, rx) = channel(0);
    (
        (AsyncExecutor::new(Host::new()), tx),
        (AsyncExecutor::new(Host::new()), rx),
    )
}

impl AsyncInteractionBackend<()> for Host {
    type Error = &'static str;
    async fn interact<O: Send, E: Send, F>(&self, f: F) -> Result<StepResult<O, E>, &'static str>
    where
        F: FnOnce(&mut ()) -> StepResult<O, E> + Send,
    {
        self.permits
            .acquire()
            .await
            .map_err(|_| "host closed")?
            .forget();
        self.visits.fetch_add(1, SeqCst);
        Ok(f(&mut ()))
    }
    async fn yield_now(&self) {
        tokio::task::yield_now().await;
    }
}
fn once<F: Future>(f: Pin<&mut F>) -> Poll<F::Output> {
    f.poll(&mut Context::from_waker(Waker::noop()))
}
#[derive(Default)]
struct Signal(AtomicBool);
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.0.store(true, SeqCst);
    }
}

#[test]
fn blocked_sender_resumes_on_host_permit_not_peer_post() {
    let ((tx, mut send), (rx, mut recv)) = pair();
    let (mut offer, mut demand) = (Operation::new(81), Operation::new(()));
    let mut sender = Box::pin(tx.run(&mut send, &mut offer));
    let mut receiver = Box::pin(rx.run(&mut recv, &mut demand));
    let signal = Arc::new(Signal::default());
    let waker = Waker::from(signal.clone());
    let mut cx = Context::from_waker(&waker);
    tx.backend().allow_visit();
    assert!(sender.as_mut().poll(&mut cx).is_pending()); // no posted credit; yield
    assert!(signal.0.swap(false, SeqCst));
    assert!(sender.as_mut().poll(&mut cx).is_pending()); // await a host permit
    assert!(!signal.0.load(SeqCst));
    rx.backend().allow_visit();
    assert!(once(receiver.as_mut()).is_pending()); // actual peer posts
    assert!(!signal.0.load(SeqCst));
    assert_eq!(tx.backend().visits.load(SeqCst), 1);
    tx.backend().allow_visit();
    assert!(signal.0.swap(false, SeqCst));
    assert!(sender.as_mut().poll(&mut cx).is_pending()); // send; final yield
    assert_eq!(sender.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
    rx.backend().allow_visit();
    assert!(once(receiver.as_mut()).is_pending());
    assert_eq!(once(receiver.as_mut()), Poll::Ready(Ok(81)));
}

#[test]
fn cancellation_before_acceptance_and_at_both_final_yields() {
    let ((tx, mut send), (rx, mut recv)) = pair();
    let (mut offer, mut demand) = (Operation::new(42), Operation::new(()));
    tx.backend().allow_visit();
    {
        let mut future = Box::pin(tx.run(&mut send, &mut offer));
        assert!(once(future.as_mut()).is_pending()); // offer still in Operation
        assert!(once(future.as_mut()).is_pending()); // cancel permit acquisition
    }
    rx.backend().allow_visit();
    assert!(once(Box::pin(rx.run(&mut recv, &mut demand)).as_mut()).is_pending());
    tx.backend().allow_visit();
    assert!(once(Box::pin(tx.run(&mut send, &mut offer)).as_mut()).is_pending());
    rx.backend().allow_visit();
    assert!(once(Box::pin(rx.run(&mut recv, &mut demand)).as_mut()).is_pending());
    // No further permit on either host: both receipts must already be committed.
    assert_eq!(
        once(Box::pin(tx.run(&mut send, &mut offer)).as_mut()),
        Poll::Ready(Ok(()))
    );
    assert_eq!(
        once(Box::pin(rx.run(&mut recv, &mut demand)).as_mut()),
        Poll::Ready(Ok(42))
    );
    assert_eq!(
        (
            tx.backend().visits.load(SeqCst),
            rx.backend().visits.load(SeqCst)
        ),
        (2, 2)
    );
}

struct Tail;
impl StagePorts for Tail {
    type Input = ();
    type Output = u8;
    type Error = LinkError;
}

impl Stage<()> for Tail {
    fn step(&mut self, (): &mut (), input: &mut Option<()>) -> StepOutcome<u8, LinkError> {
        input
            .take()
            .map_or(StepOutcome::InProgress, |()| StepOutcome::Complete(Ok(7)))
    }
}

#[tokio::test]
async fn independently_driven_operations_complete_on_host_permits() {
    let ((tx, send), (rx, mut recv)) = pair();
    let mut chain = Then::new(send, Tail);
    let (mut offer, mut demand) = (Operation::new(31), Operation::new(()));
    let ((), receipt, received) = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        tokio::join!(
            async {
                for _ in 0..8 {
                    tx.backend().allow_visit();
                    rx.backend().allow_visit();
                    tokio::task::yield_now().await;
                }
            },
            tx.run(&mut chain, &mut offer),
            rx.run(&mut recv, &mut demand)
        )
    })
    .await
    .expect("the two real operations must finish within the offered visits");
    assert_eq!((receipt.unwrap(), received.unwrap()), (7, 31));
}

#[test]
fn async_drive_retains_services_and_faults_across_cancelled_ticks() {
    let (mut submit, input) = channel(1);
    let (output, mut collect) = channel(1);
    let mut relay = device(Then::new(input, output));
    let executor = AsyncExecutor::new(Host::new());
    assert!(submit.try_send(&mut Some(19)).unwrap());

    // Cancel at each yield. Receive, send and stall on separate permits.
    for expected in [None, Some(19), None] {
        executor.backend().allow_visit();
        let mut run = Box::pin(executor.drive(&mut relay));
        assert!(once(run.as_mut()).is_pending());
        assert_eq!(collect.try_recv(), Ok(expected));
    }
    drop(submit);
    executor.backend().allow_visit();
    assert!(once(Box::pin(executor.drive(&mut relay)).as_mut()).is_pending());
    assert!(relay.is_stopped());
    // The fault is already committed. No extra permit is required to collect it.
    let mut resume = Box::pin(executor.drive(&mut relay));
    assert_eq!(
        once(resume.as_mut()),
        Poll::Ready(Err(AsyncRunError::Stage(LinkError::Disconnected)))
    );
    assert_eq!(executor.backend().visits.load(SeqCst), 4);
}

#[test]
fn cancel_after_transfer_then_resume_only_the_native_tail() {
    let ((tx, send), (rx, mut recv)) = pair();
    let mut chain = Then::new(send, Tail);
    let (mut offer, mut demand) = (Operation::new(19), Operation::new(()));
    rx.backend().allow_visit();
    assert!(once(Box::pin(rx.run(&mut recv, &mut demand)).as_mut()).is_pending());
    tx.backend().allow_visit();
    assert!(once(Box::pin(tx.run(&mut chain, &mut offer)).as_mut()).is_pending());
    assert!(!offer.is_complete());
    rx.backend().allow_visit();
    let mut receiving = Box::pin(rx.run(&mut recv, &mut demand));
    assert!(once(receiving.as_mut()).is_pending());
    assert_eq!(once(receiving.as_mut()), Poll::Ready(Ok(19)));
    // No further peer post. The host grants another visit to Tail.
    tx.backend().allow_visit();
    let mut sending = Box::pin(tx.run(&mut chain, &mut offer));
    assert!(once(sending.as_mut()).is_pending());
    assert_eq!(once(sending.as_mut()), Poll::Ready(Ok(7)));
    assert_eq!(tx.backend().visits.load(SeqCst), 2);
}

struct FailAfterCommit(AtomicUsize);
impl AsyncInteractionBackend<()> for FailAfterCommit {
    type Error = &'static str;
    async fn interact<O: Send, E: Send, F>(&self, f: F) -> Result<StepResult<O, E>, Self::Error>
    where
        F: FnOnce(&mut ()) -> StepResult<O, E> + Send,
    {
        self.0.fetch_add(1, SeqCst);
        let _ = f(&mut ());
        Err("lost acknowledgment")
    }
    async fn yield_now(&self) {
        self.0.fetch_add(1, SeqCst); // Count any unexpected yield as an extra visit.
    }
}

#[tokio::test]
async fn committed_result_survives_a_backend_failure_without_reentry() {
    let exec = AsyncExecutor::new(FailAfterCommit(AtomicUsize::new(0)));
    let mut stage = Tail;
    let mut op = Operation::new(());
    assert_eq!(
        exec.run(&mut stage, &mut op).await,
        Err(AsyncRunError::BackendInteraction("lost acknowledgment"))
    );
    assert_eq!(exec.run(&mut stage, &mut op).await, Ok(7));
    assert_eq!(
        exec.run(&mut stage, &mut op).await,
        Err(AsyncRunError::Run(hw_model_pipeline::RunError::Exhausted))
    );
    assert_eq!(exec.backend().0.load(SeqCst), 1);
}
