//! A typed duplex link over a byte stream. The peer and codec are selected
//! during assembly. Each half retains at most one frame across select calls.
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf, split};

/// Retains a partially received frame across calls to [`Reader::recv`].
pub struct Reader<R, T, const N: usize> {
    inner: R,
    decode: fn(&[u8; N]) -> io::Result<T>,
    bytes: [u8; N],
    used: usize,
}

/// Holds one outgoing frame until [`Writer::flush`] finishes.
pub struct Writer<W, T, const N: usize> {
    inner: W,
    encode: fn(T) -> [u8; N],
    bytes: [u8; N],
    cursor: Option<usize>,
}

impl<R, T, const N: usize> std::fmt::Debug for Reader<R, T, N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reader")
            .field("used", &self.used)
            .finish_non_exhaustive()
    }
}
impl<W, T, const N: usize> std::fmt::Debug for Writer<W, T, N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Writer")
            .field("cursor", &self.cursor)
            .finish_non_exhaustive()
    }
}

/// Split a duplex stream using the caller's codec for nonempty, fixed-size frames.
///
/// # Panics
/// Panics for zero-length frames.
pub fn framed<S: AsyncRead + AsyncWrite, T, const N: usize>(
    stream: S,
    encode: fn(T) -> [u8; N],
    decode: fn(&[u8; N]) -> io::Result<T>,
) -> (Reader<ReadHalf<S>, T, N>, Writer<WriteHalf<S>, T, N>) {
    assert!(N > 0);
    let (rx, tx) = split(stream);
    (
        Reader {
            inner: rx,
            decode,
            bytes: [0; N],
            used: 0,
        },
        Writer {
            inner: tx,
            encode,
            bytes: [0; N],
            cursor: None,
        },
    )
}

impl<R: AsyncRead + Unpin, T, const N: usize> Reader<R, T, N> {
    /// Cancellation safe. EOF between frames is distinct from a torn frame.
    pub async fn recv(&mut self) -> io::Result<Option<T>> {
        while self.used < N {
            let n = self.inner.read(&mut self.bytes[self.used..]).await?;
            if n == 0 {
                return if self.used == 0 {
                    Ok(None)
                } else {
                    Err(io::ErrorKind::UnexpectedEof.into())
                };
            }
            self.used += n;
        }
        self.used = 0;
        (self.decode)(&self.bytes).map(Some)
    }
}

impl<W: AsyncWrite + Unpin, T, const N: usize> Writer<W, T, N> {
    /// Whether a new frame can be submitted without losing buffered bytes.
    pub const fn ready(&self) -> bool {
        self.cursor.is_none()
    }

    /// Returns true only when a frame was taken. The peer may not have
    /// received it yet. Leave the model's output untouched while full.
    pub fn submit(&mut self, take: impl FnOnce() -> Option<T>) -> bool {
        if self.ready()
            && let Some(item) = take()
        {
            self.bytes = (self.encode)(item);
            self.cursor = Some(0);
            return true;
        }
        false
    }

    /// Retain the write cursor if another event wins the host select.
    pub async fn flush(&mut self) -> io::Result<()> {
        let Some(sent) = &mut self.cursor else {
            return Ok(());
        };
        while *sent < N {
            let n = self.inner.write(&self.bytes[*sent..]).await?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            *sent += n;
        }
        // A buffered writer can still be blocked after accepting all bytes.
        self.inner.flush().await?;
        self.cursor = None;
        Ok(())
    }
}
