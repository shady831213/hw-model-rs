use crate::{Dispatch, Handler, Session};

mod sealed {
    pub trait Bytes {}
    impl<const N: usize> Bytes for [u8; N] {}
    impl Bytes for Vec<u8> {}
    impl Bytes for Box<[u8]> {}
    impl Bytes for &'static [u8] {}
}

/// Standard byte containers only: there must be no plugin-defined destructor
/// that can panic after successful publication into the caller's buffer.
pub trait WireBytes: AsRef<[u8]> + sealed::Bytes {}
impl<T: AsRef<[u8]> + sealed::Bytes> WireBytes for T {}

/// A binding defines the bytes understood by both host and plugin.
///
/// The host reserves the maximum output before dispatch. Actual replies may
/// be smaller. Fixed records can be arrays, with no allocation for encoding.
pub trait Binding: 'static {
    /// NUL-free identifier checked before the factory receives any bytes.
    /// Change this ID for incompatible wire layouts or event semantics.
    const ID: &'static str;
    /// Required capacity in bytes for the open result.
    const MAX_RESOURCES: usize;
    /// Required capacity in bytes for any event result.
    const MAX_REPLY: usize;
    /// Resource description encoded for the host.
    type Resources: WireBytes;
    /// Decoded input to the model.
    type Event;
    /// Typed result of a successful invocation.
    type Reply;
    /// Wire representation copied to the caller on success.
    type EncodedReply: WireBytes;

    /// Malformed input has not reached the model; it can be rejected.
    fn decode(bytes: &[u8]) -> Option<Self::Event>;
    /// A malformed model reply follows dispatch; encoding failure is fatal.
    fn encode(reply: Self::Reply) -> Option<Self::EncodedReply>;
}

/// A factory result. Erasure is only at the host boundary; the model and its
/// executor use the binding's concrete input and output types.
pub struct Model<B: Binding> {
    pub(crate) resources: B::Resources,
    pub(crate) dispatch: Dispatch<B>,
}
impl<B: Binding> std::fmt::Debug for Model<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("binding", &B::ID)
            .finish_non_exhaustive()
    }
}
impl<B: Binding> Model<B> {
    /// Bind the resource description and the live session to one host handle.
    pub fn new<M>(resources: B::Resources, mut session: Session<M>) -> Self
    where
        M: Handler<Event = B::Event, Reply = B::Reply> + 'static,
    {
        Self {
            resources,
            dispatch: Box::new(move |event| session.call(event)),
        }
    }
}
