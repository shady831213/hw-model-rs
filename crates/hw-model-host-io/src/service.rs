//! A worker handles one request at a time and retains its reply for the host.
use std::io;
use tokio::{sync::mpsc, task::JoinHandle};

/// A replaceable backend. A call owns its request until one terminal result.
/// No model state or device locks are borrowed across the await.
pub trait Service<I>: Send + 'static {
    /// One successful reply to an accepted request.
    type Response: Send + 'static;
    /// Process one request. An error permanently closes admission.
    fn call(&mut self, request: I) -> impl Future<Output = io::Result<Self::Response>> + Send;
}

/// A bounded request/response port. An accepted request survives cancellation
/// of a receive future. Dropping the whole port aborts the worker.
pub struct Port<I, O> {
    requests: mpsc::Sender<I>,
    replies: mpsc::Receiver<io::Result<O>>,
    worker: JoinHandle<()>,
    busy: bool,
}

impl<I, O> std::fmt::Debug for Port<I, O> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Port")
            .field("busy", &self.busy)
            .finish_non_exhaustive()
    }
}

impl<I: Send + 'static, O: Send + 'static> Port<I, O> {
    /// Start a worker on the current Tokio runtime. A service error stops it.
    ///
    /// # Panics
    /// Panics outside a Tokio runtime.
    pub fn spawn(mut service: impl Service<I, Response = O>) -> Self {
        let (requests, mut inbox) = mpsc::channel(1);
        let (results, replies) = mpsc::channel(1);
        let worker = tokio::spawn(async move {
            while let Some(request) = inbox.recv().await {
                let result = service.call(request).await;
                if result.is_err() {
                    // Close admission before another thread can observe the fault.
                    inbox.close();
                }
                if results.send(result).await.is_err() {
                    break;
                }
            }
        });
        Self {
            requests,
            replies,
            worker,
            busy: false,
        }
    }

    /// The worker is accepting requests and the previous result was collected.
    pub fn ready(&self) -> bool {
        !self.busy && !self.requests.is_closed()
    }

    /// Call `take` only after reserving space. While busy, skip the offer.
    /// `Ok(())` also covers a skipped or empty offer. Check whether the
    /// closure took the request before waiting for its reply.
    /// Once a terminal error has been collected, return [`io::ErrorKind::BrokenPipe`].
    pub fn submit(&mut self, take: impl FnOnce() -> Option<I>) -> io::Result<()> {
        if !self.busy {
            let permit = self
                .requests
                .try_reserve()
                .map_err(|_| io::ErrorKind::BrokenPipe)?;
            if let Some(request) = take() {
                self.busy = true;
                permit.send(request);
            }
        }
        Ok(())
    }

    /// Collect the outstanding result. Cancelling this wait leaves it pending.
    /// Call only after a submission took a request. With an idle worker and
    /// no outstanding request this wait cannot complete.
    pub async fn recv(&mut self) -> io::Result<O> {
        let result = self.replies.recv().await.ok_or(io::ErrorKind::BrokenPipe)?;
        self.busy = false;
        result
    }
}

impl<I, O> Drop for Port<I, O> {
    fn drop(&mut self) {
        self.worker.abort();
    }
}
