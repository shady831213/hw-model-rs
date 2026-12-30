use super::{Access, Command, Endpoint, MAX_TRANSFER};
use crate::field;
use hw_model_pipeline_ffi::Binding;

// Same-process native-endian header followed by the exact DMA payload.
// The C peer is qemu/endpoint-protocol.h.
const HEADER: usize = 40;
const BAR_READ: u32 = 1;
const BAR_WRITE: u32 = 2;
const TAKE: u32 = 3;
const READ_DONE: u32 = 4;
const WRITE_DONE: u32 = 5;
const RESET: u32 = 6;
const READY: u32 = 7;
const FLR_MASK: u32 = 8;
const FLR_BEGIN: u32 = 9;
const FLR_RELEASE: u32 = 10;

#[derive(Debug)]
pub enum Request {
    Ready,
    FlrMask,
    Function {
        index: u32,
        generation: u32,
        event: Event,
    },
}

#[derive(Debug)]
pub enum Event {
    Access(Access, Option<u64>),
    Take,
    Done {
        token: u64,
        size: u32,
        write: bool,
        status: u32,
        data: Vec<u8>,
    },
    Reset,
    FlrBegin,
    FlrRelease,
}

#[derive(Debug)]
pub enum Reply {
    Mask(u32),
    Drain,
    Ack,
    Value(u64),
    Empty,
    Command(Command),
    Retry,
}

impl Binding for Endpoint {
    const ID: &'static str = "pcie-endpoint-v2";
    const MAX_RESOURCES: usize = super::device::LAYOUT;
    const MAX_REPLY: usize = HEADER + MAX_TRANSFER as usize;
    type Resources = [u8; Self::MAX_RESOURCES];
    type Event = Request;
    type Reply = Reply;
    type EncodedReply = Vec<u8>;

    fn decode(bytes: &[u8]) -> Option<Request> {
        let (header, data) = bytes.split_first_chunk::<HEADER>()?;
        let (kind, size, bar, status) = (
            u32::from_ne_bytes(field(header, 0)?),
            u32::from_ne_bytes(field(header, 4)?),
            u32::from_ne_bytes(field(header, 8)?),
            u32::from_ne_bytes(field(header, 12)?),
        );
        let (offset, arg) = (
            u64::from_ne_bytes(field(header, 16)?),
            u64::from_ne_bytes(field(header, 24)?),
        );
        if matches!(kind, READY | FLR_MASK) {
            return (data.is_empty() && header[4..].iter().all(|&b| b == 0)).then_some(
                match kind {
                    READY => Request::Ready,
                    _ => Request::FlrMask,
                },
            );
        }
        let event = match kind {
            BAR_READ | BAR_WRITE
                if (1..=8).contains(&size)
                    && bar < 6
                    && status == 0
                    && data.is_empty()
                    && (kind == BAR_WRITE || arg == 0)
                    && arg.checked_shr(size * 8).unwrap_or(0) == 0 =>
            {
                Some(Event::Access(
                    Access {
                        bar: u8::try_from(bar).ok()?,
                        size,
                        offset,
                    },
                    (kind == BAR_WRITE).then_some(arg),
                ))
            }
            TAKE | RESET | FLR_BEGIN | FLR_RELEASE
                if header[4..32].iter().all(|&b| b == 0) && data.is_empty() =>
            {
                Some(match kind {
                    TAKE => Event::Take,
                    RESET => Event::Reset,
                    FLR_BEGIN => Event::FlrBegin,
                    _ => Event::FlrRelease,
                })
            }
            READ_DONE | WRITE_DONE
                if (1..=MAX_TRANSFER).contains(&size) && bar == 0 && offset == 0 =>
            {
                let write = kind == WRITE_DONE;
                let expected = if !write && status == 0 {
                    size as usize
                } else {
                    0
                };
                if data.len() != expected {
                    return None;
                }
                Some(Event::Done {
                    token: arg,
                    size,
                    write,
                    status,
                    data: data.to_vec(),
                })
            }
            _ => None,
        }?;
        Some(Request::Function {
            index: u32::from_ne_bytes(field(header, 32)?),
            generation: u32::from_ne_bytes(field(header, 36)?),
            event,
        })
    }

    fn encode(reply: Reply) -> Option<Vec<u8>> {
        let mut bytes = [0; HEADER];
        let mut payload = Vec::new();
        let (kind, size, address, arg): (u32, u32, u64, u64) = match reply {
            Reply::Ack => (0, 0, 0, 0),
            Reply::Value(value) => (1, 0, 0, value),
            Reply::Empty => (2, 0, 0, 0),
            Reply::Command(Command::Read {
                token,
                address,
                size,
            }) => (3, size, address, token),
            Reply::Command(Command::Write {
                token,
                address,
                data,
            }) => {
                payload = data;
                (4, u32::try_from(payload.len()).ok()?, address, token)
            }
            Reply::Command(Command::Msix { vector }) => (5, 0, 0, u64::from(vector)),
            Reply::Retry => (6, 0, 0, 0),
            Reply::Mask(mask) => (7, 0, 0, u64::from(mask)),
            Reply::Drain => (8, 0, 0, 0),
        };
        bytes[0..4].copy_from_slice(&kind.to_ne_bytes());
        bytes[4..8].copy_from_slice(&size.to_ne_bytes());
        bytes[16..24].copy_from_slice(&address.to_ne_bytes());
        bytes[24..32].copy_from_slice(&arg.to_ne_bytes());
        let mut record = Vec::with_capacity(HEADER + payload.len());
        record.extend_from_slice(&bytes);
        record.extend_from_slice(&payload);
        Some(record)
    }
}
