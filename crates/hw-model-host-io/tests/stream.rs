//! Check cancellation and ownership at the stream boundary.
use hw_model_host_io::framed;
use std::io;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufWriter, duplex};

const DECODE: fn(&[u8; 4]) -> io::Result<u32> = |bytes| Ok(u32::from_le_bytes(*bytes));

#[tokio::test]
async fn a_cancelled_buffer_flush_does_not_release_the_send_slot() {
    let (stream, mut peer) = duplex(1);
    let (_, mut tx) = framed(BufWriter::new(stream), u32::to_le_bytes, DECODE);
    assert!(tx.submit(|| Some(0x1122_3344)));
    // The buffered stream accepts the whole frame, but the underlying
    // one-byte pipe cannot flush it until the peer starts collecting.
    tokio::select! {
        biased;
        _ = tx.flush() => panic!("flush should stall"),
        () = std::future::ready(()) => {}
    }
    assert!(!tx.ready());
    assert!(!tx.submit(|| panic!("must reserve before taking a second frame")));
    let mut bytes = [0; 4];
    let (sent, received) = tokio::join!(tx.flush(), peer.read_exact(&mut bytes));
    sent.unwrap();
    received.unwrap();
    assert_eq!(DECODE(&bytes).unwrap(), 0x1122_3344);
    assert!(tx.ready());
}

#[tokio::test]
async fn cancelled_receive_keeps_its_partial_input() {
    let (stream, mut peer) = duplex(8);
    let (mut rx, _) = framed(stream, u32::to_le_bytes, DECODE);
    peer.write_all(&[1, 2, 3]).await.unwrap();
    tokio::select! {
        biased;
        _ = rx.recv() => panic!("truncated"),
        () = std::future::ready(()) => {}
    }
    peer.write_all(&[4, 5, 6, 7, 8]).await.unwrap();
    peer.shutdown().await.unwrap();
    assert_eq!(rx.recv().await.unwrap(), Some(0x0403_0201));
    assert_eq!(rx.recv().await.unwrap(), Some(0x0807_0605));
    assert_eq!(rx.recv().await.unwrap(), None);
}

#[tokio::test]
async fn eof_inside_a_frame_reports_truncation() {
    let (stream, mut peer) = duplex(4);
    let (mut rx, _) = framed(stream, u32::to_le_bytes, DECODE);
    peer.write_all(&[1, 2, 3]).await.unwrap();
    peer.shutdown().await.unwrap();
    assert_eq!(
        rx.recv().await.unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
}
