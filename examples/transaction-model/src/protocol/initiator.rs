use super::{Reply, Request, RequesterLink, Word, checked};
use crate::{Error, Source};
use hw_model_pipeline::channel::{Rx, Tx};
use hw_model_pipeline::{Stage, StagePorts, StepOutcome};

/// A pair of directional ports with a fixed source identity.
#[derive(Debug)]
pub struct Initiator {
    requests: RequestSender,
    replies: ReplyReceiver,
}

impl Initiator {
    /// Bind both directions to one source.
    pub fn new(source: Source, (tx, rx): RequesterLink) -> Self {
        Self {
            requests: RequestSender { source, tx },
            replies: ReplyReceiver { source, rx },
        }
    }

    /// Move each direction to its owner. A pending issue cannot borrow the
    /// return lane; neither direction can be cloned to make a second driver.
    pub fn split(self) -> (RequestSender, ReplyReceiver) {
        (self.requests, self.replies)
    }
}

/// Outbound half of an initiator.
#[derive(Debug)]
pub struct RequestSender {
    source: Source,
    tx: Tx<Request>,
}

impl RequestSender {
    /// Take a word only when the outgoing wire accepts it.
    pub fn send(&mut self, word: &mut Option<Word>) -> StepOutcome<(), Error> {
        // Formatting the offered bits is combinational. Only a wire transfer
        // consumes the producer's word; this direction owns no extra mailbox.
        let mut offer = word.map(|(destination, tag)| Request {
            source: self.source,
            destination,
            tag,
        });
        let result = checked(self.tx.send(&mut offer), |()| true);
        if matches!(result, StepOutcome::Complete(Ok(()))) {
            word.take();
        }
        result
    }
}

impl StagePorts for RequestSender {
    type Input = Word;
    type Output = ();
    type Error = Error;
}

impl<C> Stage<C> for RequestSender {
    fn step(&mut self, _: &mut C, word: &mut Option<Word>) -> StepOutcome<(), Error> {
        self.send(word)
    }
}

/// Inbound half of an initiator.
#[derive(Debug)]
pub struct ReplyReceiver {
    source: Source,
    rx: Rx<Reply>,
}

impl ReplyReceiver {
    /// Post a credit and check the source of any delivered reply.
    pub fn recv(&mut self, credit: &mut Option<()>) -> StepOutcome<Reply, Error> {
        checked(self.rx.recv(credit), |reply| reply.source == self.source)
    }
}

impl StagePorts for ReplyReceiver {
    type Input = ();
    type Output = Reply;
    type Error = Error;
}

impl<C> Stage<C> for ReplyReceiver {
    fn step(&mut self, _: &mut C, credit: &mut Option<()>) -> StepOutcome<Reply, Error> {
        self.recv(credit)
    }
}

/// The complete authority lent to a requester during its visit. No bank,
/// peer, clock, observer or user-selectable source is accessible.
///
/// ```compile_fail,E0616
/// use transaction_model::protocol::InitiatorPort;
/// fn rewire_device(port: &mut InitiatorPort<'_>) { let _ = &mut port.endpoint; }
/// ```
pub struct InitiatorPort<'a> {
    endpoint: &'a mut Initiator,
    on_reply: &'a mut dyn FnMut(&Reply),
}

impl std::fmt::Debug for InitiatorPort<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InitiatorPort")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

impl InitiatorPort<'_> {
    /// Offer a word through the borrowed port.
    pub fn send(&mut self, word: &mut Option<Word>) -> StepOutcome<(), Error> {
        self.endpoint.requests.send(word)
    }
    /// Collect one reply through the borrowed port.
    pub fn recv(&mut self, credit: &mut Option<()>) -> StepOutcome<Reply, Error> {
        let result = self.endpoint.replies.recv(credit);
        if let StepOutcome::Complete(Ok(ref reply)) = result {
            (self.on_reply)(reply);
        }
        result
    }
}

/// Native combinator operand for the same port operation used imperatively.
#[derive(Debug)]
pub struct SendRequest;
impl StagePorts for SendRequest {
    type Input = Word;
    type Output = ();
    type Error = Error;
}

impl Stage<InitiatorPort<'_>> for SendRequest {
    fn step(
        &mut self,
        port: &mut InitiatorPort<'_>,
        input: &mut Option<Word>,
    ) -> StepOutcome<(), Error> {
        port.send(input)
    }
}

/// Post one receive and collect the actual reply from this initiator's wire.
/// Completion of a send does not implicitly invoke this stage.
#[derive(Debug)]
pub struct ReceiveReply;
impl StagePorts for ReceiveReply {
    type Input = ();
    type Output = Reply;
    type Error = Error;
}

impl Stage<InitiatorPort<'_>> for ReceiveReply {
    fn step(
        &mut self,
        port: &mut InitiatorPort<'_>,
        credit: &mut Option<()>,
    ) -> StepOutcome<Reply, Error> {
        port.recv(credit)
    }
}

impl Initiator {
    /// Move this endpoint into the connection. The model receives only the
    /// scoped request/reply API, not the assembly interface.
    ///
    /// The attached model must accept a fresh [`InitiatorPort`] on every step.
    /// A stage that only supports a unit context cannot use this connection.
    ///
    /// ```compile_fail,E0277
    /// use hw_model_pipeline::Stage;
    /// use transaction_model::{Error, protocol::Initiator};
    /// fn invalid(port: Initiator, model: impl Stage<(), Error = Error>) {
    ///     let _ = port.attach(model);
    /// }
    /// ```
    pub const fn attach<M>(self, model: M) -> Connected<M>
    where
        M: for<'p> Stage<InitiatorPort<'p>, Error = Error>,
    {
        Connected {
            model,
            endpoint: self,
        }
    }
}

/// An initiator model bound to both halves of its port.
#[derive(Debug)]
pub struct Connected<M> {
    model: M,
    endpoint: Initiator,
}

impl<M> Connected<M> {
    /// Instrument actual reply collection, not target readiness or a
    /// generator's prediction. Projection and observation take no extra visit.
    pub fn step_observed(
        &mut self,
        input: &mut Option<M::Input>,
        mut on_reply: impl FnMut(&Reply),
    ) -> StepOutcome<M::Output, Error>
    where
        M: for<'p> Stage<InitiatorPort<'p>, Error = Error>,
    {
        self.model.step(
            &mut InitiatorPort {
                endpoint: &mut self.endpoint,
                on_reply: &mut on_reply,
            },
            input,
        )
    }
}

impl<M: StagePorts> StagePorts for Connected<M> {
    type Input = M::Input;
    type Output = M::Output;
    type Error = M::Error;
}

impl<M> Stage<()> for Connected<M>
where
    M: for<'p> Stage<InitiatorPort<'p>, Error = Error>,
{
    fn step(&mut self, (): &mut (), input: &mut Option<M::Input>) -> StepOutcome<M::Output, Error> {
        self.step_observed(input, |_| {})
    }
}
