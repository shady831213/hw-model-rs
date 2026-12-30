//! Keep the next request with the caller while a worker owns the first.
use hw_model_host_io::{Port, Service};
use std::io;

struct Counter(u32);

impl Service<u32> for Counter {
    type Response = u32;

    async fn call(&mut self, delta: u32) -> io::Result<u32> {
        self.0 += delta;
        Ok(self.0)
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let mut port = Port::spawn(Counter(0));
    port.submit(|| Some(3))?;
    let mut next = Some(4);
    port.submit(|| next.take())?;
    assert_eq!(next, Some(4));
    assert_eq!(port.recv().await?, 3);
    port.submit(|| next.take())?;
    assert_eq!(next, None);
    let total = port.recv().await?;
    assert_eq!(total, 7);
    println!("Collected both replies. Counter = {total}");
    Ok(())
}

#[test]
fn an_unaccepted_request_stays_with_the_host() -> io::Result<()> {
    main()
}
