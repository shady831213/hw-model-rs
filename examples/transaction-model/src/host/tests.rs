use super::*;
use crate::node::{Frame, Reply, Request};
use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
use tokio::time::timeout;

const LIMIT: Duration = Duration::from_secs(3);

fn memory(backend: Backend) -> MemoryService {
    MemoryService {
        memory: Memory::default(),
        backend,
    }
}

#[tokio::test]
async fn one_byte_stream_and_deferred_service_make_duplex_progress() {
    let (a, b) = duplex(1);
    let (submit_a, jobs_a) = mpsc::channel(1);
    let (submit_b, jobs_b) = mpsc::channel(1);
    let (publish_a, mut view_a) = watch::channel(Snapshot::default());
    let (publish_b, mut view_b) = watch::channel(Snapshot::default());
    let driver_a = tokio::spawn(run(a, jobs_a, publish_a, memory(Backend::Local)));
    let driver_b = tokio::spawn(run(
        b,
        jobs_b,
        publish_b,
        memory(Backend::Deferred(Duration::from_millis(1))),
    ));
    timeout(LIMIT, async {
        submit_a.send(42).await.unwrap();
        submit_b.send(11).await.unwrap();
        for (view, seed, peer) in [(&mut view_a, 42u64, 11u64), (&mut view_b, 11, 42)] {
            let v = *view
                .wait_for(|v| v.completed == 1 && v.served == 1)
                .await
                .unwrap();
            assert_eq!((v.local, v.remote, v.inbox), (seed, !seed, !peer));
        }
        drop(submit_a);
        driver_a.await.unwrap().unwrap();
        driver_b.await.unwrap().unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn truncated_or_unknown_frames_never_publish_a_write() {
    for (bytes, kind) in [
        (
            wire::encode(Frame::Request(Request::Write(9)))[..23].to_vec(),
            io::ErrorKind::UnexpectedEof,
        ),
        (vec![0; wire::SIZE], io::ErrorKind::InvalidData),
    ] {
        let (stream, mut peer) = duplex(64);
        let (_submit, jobs) = mpsc::channel(1);
        let (published, view) = watch::channel(Snapshot::default());
        peer.write_all(&bytes).await.unwrap();
        peer.shutdown().await.unwrap();
        let result = timeout(LIMIT, run(stream, jobs, published, memory(Backend::Local)))
            .await
            .unwrap();
        assert_eq!(result.unwrap_err().kind(), kind);
        assert_eq!(*view.borrow(), Snapshot::default());
    }
}

#[tokio::test]
async fn peer_lost_after_read_publication_is_a_failure() {
    let (stream, mut peer) = duplex(1);
    let (submit, jobs) = mpsc::channel(1);
    let (published, view) = watch::channel(Snapshot::default());
    let driver = tokio::spawn(run(stream, jobs, published, memory(Backend::Local)));
    timeout(LIMIT, async {
        submit.send(52).await.unwrap();
        let mut bytes = [0; wire::SIZE * 2];
        peer.read_exact(&mut bytes).await.unwrap();
        assert_eq!(
            bytes[wire::SIZE..],
            wire::encode(Frame::Request(Request::Read(1)))
        );
        drop(peer);
        assert_eq!(
            driver.await.unwrap().unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(view.borrow().completed, 0);
        assert!(view.has_changed().is_err());
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn injected_service_cannot_complete_an_access_with_a_foreign_ticket() {
    struct WrongTicket;
    impl Service<Access> for WrongTicket {
        type Response = Feedback;
        async fn call(&mut self, request: Access) -> io::Result<Feedback> {
            Ok(Feedback {
                ticket: request.ticket + 1,
                data: None,
            })
        }
    }
    let (stream, _peer) = duplex(64);
    let (submit, jobs) = mpsc::channel(1);
    let (published, view) = watch::channel(Snapshot::default());
    submit.send(42).await.unwrap();
    let error = timeout(LIMIT, run(stream, jobs, published, WrongTicket))
        .await
        .unwrap()
        .unwrap_err();
    assert!(error.to_string().contains("BadFeedback"));
    assert_eq!(view.borrow().completed, 0);
}

#[tokio::test]
async fn eof_after_a_complete_reply_allows_local_retirement() {
    let (stream, mut peer) = duplex(64);
    let (submit, jobs) = mpsc::channel(1);
    let (published, view) = watch::channel(Snapshot::default());
    let driver = tokio::spawn(run(stream, jobs, published, memory(Backend::Local)));

    timeout(LIMIT, async {
        submit.send(52).await.unwrap();
        let mut bytes = [0; wire::SIZE * 2];
        peer.read_exact(&mut bytes).await.unwrap();
        let reply = Reply { tag: 1, value: 99 };
        peer.write_all(&wire::encode(Frame::Reply(reply)))
            .await
            .unwrap();
        peer.shutdown().await.unwrap();
        driver.await.unwrap().unwrap();
        let state = *view.borrow();
        assert_eq!((state.completed, state.local, state.remote), (1, 52, 99));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn half_closed_peer_can_collect_an_accepted_read() {
    let (stream, mut peer) = duplex(1);
    let (_submit, jobs) = mpsc::channel(1);
    let (published, view) = watch::channel(Snapshot::default());
    let driver = tokio::spawn(run(
        stream,
        jobs,
        published,
        memory(Backend::Deferred(Duration::from_millis(2))),
    ));

    timeout(LIMIT, async {
        for op in [Request::Write(77), Request::Read(5)] {
            peer.write_all(&wire::encode(Frame::Request(op)))
                .await
                .unwrap();
        }
        peer.shutdown().await.unwrap();
        let mut bytes = [0; wire::SIZE];
        peer.read_exact(&mut bytes).await.unwrap();
        assert_eq!(
            wire::decode(&bytes).unwrap(),
            Frame::Reply(Reply { tag: 5, value: 77 })
        );
        driver.await.unwrap().unwrap();
        assert_eq!(view.borrow().served, 1);
    })
    .await
    .unwrap();
}
