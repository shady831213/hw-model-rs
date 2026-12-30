//! Move a four-byte word across a one-byte in-memory pipe.
use hw_model_host_io::framed;
use std::io;
use tokio::io::duplex;

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let (left, right) = duplex(1);
    let decode = |bytes: &[u8; 4]| Ok(u32::from_le_bytes(*bytes));
    let (_, mut tx) = framed(left, u32::to_le_bytes, decode);
    let (mut rx, _) = framed(right, u32::to_le_bytes, decode);
    let word = 0x1122_3344;
    assert!(tx.submit(|| Some(word)));
    assert!(!tx.ready());
    // Waiting for the sender first would fill the pipe and stall.
    let ((), received) = tokio::try_join!(tx.flush(), rx.recv())?;
    assert_eq!(received, Some(word));
    assert!(tx.ready());
    println!("Received {word:#x} across four partial writes");
    Ok(())
}

#[test]
fn partial_writes_form_one_frame() -> io::Result<()> {
    main()
}
