//! Fixed-size little-endian frames. The stream itself identifies the peer.
use crate::node::{Frame, Reply, Request};
use std::io;

pub(super) const SIZE: usize = 24;

pub(super) fn encode(frame: Frame) -> [u8; SIZE] {
    let fields = match frame {
        Frame::Request(Request::Write(value)) => [1u64, 0, value],
        Frame::Request(Request::Read(tag)) => [2, tag, 0],
        Frame::Reply(Reply { tag, value }) => [3, tag, value],
    };
    let mut bytes = [0; SIZE];
    for (dst, value) in bytes.chunks_exact_mut(8).zip(fields) {
        dst.copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

pub(super) fn decode(bytes: &[u8; SIZE]) -> io::Result<Frame> {
    let (&[kind, tag, data], []) = bytes.as_chunks::<8>() else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    Ok(match [kind, tag, data].map(u64::from_le_bytes) {
        [1, 0, value] => Frame::Request(Request::Write(value)),
        [2, tag, 0] => Frame::Request(Request::Read(tag)),
        [3, tag, value] => Frame::Reply(Reply { tag, value }),
        _ => return Err(io::ErrorKind::InvalidData.into()),
    })
}
