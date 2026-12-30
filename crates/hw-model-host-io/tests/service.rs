//! Check cancellation and ownership at the service boundary.
use hw_model_host_io::{Port, Service};
use std::io;

struct Counter(u64);
impl Service<u64> for Counter {
    type Response = u64;
    async fn call(&mut self, value: u64) -> io::Result<u64> {
        tokio::task::yield_now().await;
        self.0 += value;
        Ok(self.0)
    }
}

#[tokio::test]
async fn cancelled_receive_neither_reexecutes_nor_releases_the_call() {
    let mut port = Port::spawn(Counter(0));
    port.submit(|| Some(3)).unwrap();
    tokio::select! {
        biased;
        _ = port.recv() => panic!("should wait for the worker"),
        () = std::future::ready(()) => {}
    }
    port.submit(|| panic!("still busy")).unwrap();
    assert_eq!(port.recv().await.unwrap(), 3);
    assert!(port.ready());
    port.submit(|| Some(4)).unwrap();
    assert_eq!(port.recv().await.unwrap(), 7);
}

#[tokio::test]
async fn a_failed_worker_rejects_new_work_without_taking_the_offer() {
    struct Failing;
    impl Service<()> for Failing {
        type Response = ();
        async fn call(&mut self, (): ()) -> io::Result<()> {
            Err(io::ErrorKind::InvalidData.into())
        }
    }

    let mut port = Port::spawn(Failing);
    port.submit(|| Some(())).unwrap();
    assert_eq!(
        port.recv().await.unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(!port.ready());
    let mut offer = Some(());
    let err = port.submit(|| offer.take()).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    assert_eq!(offer, Some(()));
}

#[tokio::test]
async fn an_empty_offer_does_not_reserve_the_only_slot() {
    let mut port = Port::spawn(Counter(0));
    port.submit(|| None).unwrap();
    assert!(port.ready());
    port.submit(|| Some(7)).unwrap();
    assert!(!port.ready());
    assert_eq!(port.recv().await.unwrap(), 7);
    assert!(port.ready());
}
