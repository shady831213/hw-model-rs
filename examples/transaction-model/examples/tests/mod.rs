//! Isolated endpoint-level operations, not the autonomous device scenario.
use super::tokio_backend::Backend;
use hw_model_pipeline::{AsyncExecutor, AsyncRunError, Operation, device};
use std::{
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
    time::Duration,
};
use transaction_model::{
    Destination::{X, Y},
    Error,
    Source::{A, B},
    fabric::Fabric,
    protocol::{Initiator, Target, link},
};

async fn with_fabric(
    exec: &AsyncExecutor<Backend<()>>,
    fabric: Fabric,
    traffic: impl Future<Output = ()>,
) {
    let mut fabric = device(fabric);
    tokio::select! {
        // Start the application on cold wires, before the first fabric visit.
        biased;
        result = tokio::time::timeout(Duration::from_secs(5), traffic) => {
            result.expect("endpoint traffic did not finish");
        }
        result = exec.drive(&mut fabric) => panic!("fabric stopped: {result:?}"),
    }
}

// Drop just the driving future; the caller keeps the endpoint operation.
fn poll_once<F: Future>(future: F) -> Poll<F::Output> {
    pin!(future).poll(&mut Context::from_waker(Waker::noop()))
}

#[tokio::test]
async fn one_buffered_ingress_slot_and_a_fast_peer_that_stays_connected_after_retirement() {
    let (fabric, [a, b], [x, y]) = Fabric::wire(1);
    let (mut x_rx, mut x_tx) = x.split();
    let (mut y_rx, mut y_tx) = y.split();
    let (mut a_tx, mut a_rx) = a.split();
    let (mut b_tx, mut b_rx) = b.split();
    let exec = AsyncExecutor::new(Backend::new(()));

    // No fabric visit yet. The first send has a receipt after its final
    // yield; resuming the second cannot produce one until the FIFO drains.
    let mut first = Operation::new((X, 51));
    assert!(poll_once(exec.run(&mut a_tx, &mut first)).is_pending());
    assert_eq!(
        poll_once(exec.run(&mut a_tx, &mut first)),
        Poll::Ready(Ok(()))
    );
    let mut second = Operation::new((X, 52));
    assert!(poll_once(exec.run(&mut a_tx, &mut second)).is_pending());
    assert!(poll_once(exec.run(&mut a_tx, &mut second)).is_pending());

    with_fabric(&exec, fabric, async {
        let held = exec.run(&mut x_rx, &mut Operation::new(())).await.unwrap();
        assert_eq!((held.source(), held.tag()), (A, 51));
        let fast_dma = async {
            exec.run(&mut b_tx, &mut Operation::new((Y, 51)))
                .await
                .unwrap();
            let reply = exec.run(&mut b_rx, &mut Operation::new(())).await.unwrap();
            assert_eq!((reply.source(), reply.tag()), (B, 51));
        };
        let fast_target = async {
            let request = exec.run(&mut y_rx, &mut Operation::new(())).await.unwrap();
            assert_eq!((request.source(), request.tag()), (B, 51));
            exec.run(&mut y_tx, &mut Operation::new(request.into_reply()))
                .await
                .unwrap();
        };
        tokio::join!(fast_dma, fast_target);

        // Both fast tasks have returned. Their ports stay connected and
        // idle while the fabric carries A's remaining request and two replies.
        exec.run(&mut a_tx, &mut second).await.unwrap();
        let next = exec.run(&mut x_rx, &mut Operation::new(())).await.unwrap();
        assert_eq!((next.source(), next.tag()), (A, 52));
        for request in [held, next] {
            let tag = request.tag();
            exec.run(&mut x_tx, &mut Operation::new(request.into_reply()))
                .await
                .unwrap();
            let reply = exec.run(&mut a_rx, &mut Operation::new(())).await.unwrap();
            assert_eq!((reply.source(), reply.tag()), (A, tag));
        }
    })
    .await;
}

#[tokio::test]
async fn backpressured_a_does_not_block_b_and_tags_are_source_local() {
    let (fabric, [a, b], [x, y]) = Fabric::wire(0);
    let (mut x_rx, mut x_tx) = x.split();
    let (mut y_rx, mut y_tx) = y.split();
    let (mut a_tx, mut a_rx) = a.split();
    let (mut b_tx, mut b_rx) = b.split();
    let exec = AsyncExecutor::new(Backend::new(()));

    with_fabric(&exec, fabric, async {
        exec.run(&mut a_tx, &mut Operation::new((X, 7))).await.unwrap();
        // X hasn't posted. The request switch retains A:7 in A's ingress,
        // so A's next offer must stay pending even though it addresses Y.
        let first = {
            let mut next = Operation::new((Y, 8));
            let mut blocked = pin!(exec.run(&mut a_tx, &mut next));
            tokio::select! {
                biased;
                result = &mut blocked => panic!("busy A ingress accepted another offer: {result:?}"),
                () = async {
                    for tag in [7, 8] {
                        exec.run(&mut b_tx, &mut Operation::new((Y, tag))).await.unwrap();
                        let request = exec.run(&mut y_rx, &mut Operation::new(())).await.unwrap();
                        assert_eq!((request.source(), request.tag()), (B, tag));
                        exec.run(&mut y_tx, &mut Operation::new(request.into_reply())).await.unwrap();
                        let reply = exec.run(&mut b_rx, &mut Operation::new(())).await.unwrap();
                        assert_eq!((reply.source(), reply.tag()), (B, tag));
                    }
                } => {}
            }
            let first = exec.run(&mut x_rx, &mut Operation::new(())).await.unwrap();
            assert_eq!((first.source(), first.tag()), (A, 7));
            blocked.await.unwrap();
            first
        };
        let second = exec.run(&mut y_rx, &mut Operation::new(())).await.unwrap();
        assert_eq!((second.source(), second.tag()), (A, 8));
        exec.run(&mut x_tx, &mut Operation::new(first.into_reply())).await.unwrap();
        let reply = exec.run(&mut a_rx, &mut Operation::new(())).await.unwrap();
        assert_eq!((reply.source(), reply.tag()), (A, 7));
        exec.run(&mut y_tx, &mut Operation::new(second.into_reply())).await.unwrap();
        let reply = exec.run(&mut a_rx, &mut Operation::new(())).await.unwrap();
        assert_eq!((reply.source(), reply.tag()), (A, 8));
    }).await;
}

#[tokio::test]
async fn uncollected_a_reply_does_not_stall_independent_b_and_y() {
    let (fabric, [a, b], [x, y]) = Fabric::wire(0);
    let (mut x_rx, mut x_tx) = x.split();
    let (mut y_rx, mut y_tx) = y.split();
    let (mut a_tx, mut a_rx) = a.split();
    let (mut b_tx, mut b_rx) = b.split();
    let exec = AsyncExecutor::new(Backend::new(()));

    with_fabric(&exec, fabric, async {
        exec.run(&mut a_tx, &mut Operation::new((X, 10)))
            .await
            .unwrap();
        let first = exec.run(&mut x_rx, &mut Operation::new(())).await.unwrap();
        assert_eq!((first.source(), first.tag()), (A, 10));
        exec.run(&mut x_tx, &mut Operation::new(first.into_reply()))
            .await
            .unwrap();
        exec.run(&mut a_tx, &mut Operation::new((X, 11)))
            .await
            .unwrap();
        let next = exec.run(&mut x_rx, &mut Operation::new(())).await.unwrap();
        assert_eq!((next.source(), next.tag()), (A, 11));

        // A hasn't posted a receive for the first reply. The next X reply
        // must wait, but neither the other return lane nor Y needs A.
        let mut second = Operation::new(next.into_reply());
        let mut blocked = pin!(exec.run(&mut x_tx, &mut second));
        let peer = async {
            exec.run(&mut b_tx, &mut Operation::new((Y, 10)))
                .await
                .unwrap();
            let reply = exec.run(&mut b_rx, &mut Operation::new(())).await.unwrap();
            assert_eq!((reply.source(), reply.tag()), (B, 10));
        };
        let responder = async {
            let request = exec.run(&mut y_rx, &mut Operation::new(())).await.unwrap();
            assert_eq!((request.source(), request.tag()), (B, 10));
            exec.run(&mut y_tx, &mut Operation::new(request.into_reply()))
                .await
                .unwrap();
        };
        tokio::select! {
            biased;
            result = &mut blocked => panic!("busy X return ingress accepted a reply: {result:?}"),
            ((), ()) = async { tokio::join!(peer, responder) } => {}
        }
        let first = exec.run(&mut a_rx, &mut Operation::new(())).await.unwrap();
        assert_eq!((first.source(), first.tag()), (A, 10));
        blocked.await.unwrap();
        let second = exec.run(&mut a_rx, &mut Operation::new(())).await.unwrap();
        assert_eq!((second.source(), second.tag()), (A, 11));
    })
    .await;
}

#[tokio::test]
async fn cancelled_endpoint_runs_resume_before_and_after_commit_without_replay() {
    let (fabric, [a, b], [x, y]) = Fabric::wire(0);
    let (mut x_rx, mut x_tx) = x.split();
    let (mut y_rx, mut y_tx) = y.split();
    let (mut a_tx, mut a_rx) = a.split();
    let (mut b_tx, mut b_rx) = b.split();
    let exec = AsyncExecutor::new(Backend::new(()));
    with_fabric(&exec, fabric, async {
        let mut send = Operation::new((X, 41));
        // No fabric visit yet: no receiver credit, no send commit.
        assert!(poll_once(exec.run(&mut a_tx, &mut send)).is_pending());
        // Leave the A operation unpolled while the worker posts ingress credit.
        exec.run(&mut b_tx, &mut Operation::new((Y, 41)))
            .await
            .unwrap();
        let req = exec.run(&mut y_rx, &mut Operation::new(())).await.unwrap();
        assert_eq!((req.source(), req.tag()), (B, 41));
        exec.run(&mut y_tx, &mut Operation::new(req.into_reply()))
            .await
            .unwrap();
        let reply = exec.run(&mut b_rx, &mut Operation::new(())).await.unwrap();
        assert_eq!((reply.source(), reply.tag()), (B, 41));

        assert!(poll_once(exec.run(&mut a_tx, &mut send)).is_pending());
        let first = exec.run(&mut x_rx, &mut Operation::new(())).await.unwrap();
        assert_eq!((first.source(), first.tag()), (A, 41));
        // X already has the request. Resumption returns the retained receipt
        // without even yielding for another interaction.
        assert_eq!(
            poll_once(exec.run(&mut a_tx, &mut send)),
            Poll::Ready(Ok(()))
        );

        let mut receive = Operation::new(());
        assert!(poll_once(exec.run(&mut a_rx, &mut receive)).is_pending()); // post return credit
        exec.run(&mut x_tx, &mut Operation::new(first.into_reply()))
            .await
            .unwrap();
        exec.run(&mut b_tx, &mut Operation::new((X, 42)))
            .await
            .unwrap();
        let next = exec.run(&mut x_rx, &mut Operation::new(())).await.unwrap();
        assert_eq!((next.source(), next.tag()), (B, 42));
        // The second reply can't enter X's switch ingress until A:41 has
        // left it. A can collect now, even though its run was cancelled.
        exec.run(&mut x_tx, &mut Operation::new(next.into_reply()))
            .await
            .unwrap();
        assert!(poll_once(exec.run(&mut a_rx, &mut receive)).is_pending()); // collect, final yield
        let Poll::Ready(Ok(reply)) = poll_once(exec.run(&mut a_rx, &mut receive)) else {
            panic!("lost the collected reply on cancellation");
        };
        assert_eq!((reply.source(), reply.tag()), (A, 41));
        let reply = exec.run(&mut b_rx, &mut Operation::new(())).await.unwrap();
        assert_eq!((reply.source(), reply.tag()), (B, 42));
    })
    .await;
}

#[tokio::test]
async fn split_sender_stays_backpressured_while_older_reply_is_collected() {
    tokio::time::timeout(Duration::from_secs(5), async {
        let (a, x) = link(0);
        let (mut tx, mut rx) = Initiator::new(A, a).split();
        let (mut x_rx, mut x_tx) = Target::new(X, x).split();
        let exec = AsyncExecutor::new(Backend::new(()));

        let mut issue = Operation::new((X, 17));
        let mut accept = Operation::new(());
        let (sent, old) = tokio::join!(exec.run(&mut tx, &mut issue), exec.run(&mut x_rx, &mut accept));
        sent.unwrap();
        let old = old.unwrap();
        assert_eq!((old.source(), old.tag()), (A, 17));

        let mut next = Operation::new((X, 18));
        let mut sending = pin!(exec.run(&mut tx, &mut next));
        {
            let mut receive = Operation::new(());
            let mut respond = Operation::new(old.into_reply());
            // Poll the new offer first. Until this scope exits X cannot post
            // a credit for it, so pending here cannot be just a final yield.
            let (collected, sent) = tokio::select! {
                biased;
                result = &mut sending => panic!("second send finished without receive credit: {result:?}"),
                pair = async { tokio::join!(exec.run(&mut rx, &mut receive), exec.run(&mut x_tx, &mut respond)) } => pair,
            };
            sent.unwrap();
            let reply = collected.unwrap();
            assert_eq!((reply.source(), reply.tag()), (A, 17));
        }
        let mut accept = Operation::new(());
        let (sent, next) = tokio::join!(sending, exec.run(&mut x_rx, &mut accept));
        sent.unwrap();
        let next = next.unwrap();
        assert_eq!((next.source(), next.tag()), (A, 18));
        let mut respond = Operation::new(next.into_reply());
        let mut receive = Operation::new(());
        let (sent, reply) = tokio::join!(exec.run(&mut x_tx, &mut respond), exec.run(&mut rx, &mut receive));
        sent.unwrap();
        assert_eq!(reply.unwrap().tag(), 18);
    }).await.expect("direct split traffic did not finish");
}

#[tokio::test]
async fn split_receiver_rejects_a_genuine_same_tag_foreign_reply() {
    tokio::time::timeout(Duration::from_secs(5), async {
        let (a, x) = link(0);
        let (b, y) = link(0);
        let (mut a_tx, mut a_rx) = Initiator::new(A, a).split();
        let (mut b_tx, _) = Initiator::new(B, b).split();
        let (mut x_rx, mut x_tx) = Target::new(X, x).split();
        let (mut y_rx, _) = Target::new(Y, y).split();
        let exec = AsyncExecutor::new(Backend::new(()));

        let mut local_issue = Operation::new((X, 17));
        let mut local_accept = Operation::new(());
        let (sent, local) = tokio::join!(
            exec.run(&mut a_tx, &mut local_issue),
            exec.run(&mut x_rx, &mut local_accept)
        );
        sent.unwrap();
        let local = local.unwrap();
        assert_eq!((local.source(), local.tag()), (A, 17));
        let mut remote_issue = Operation::new((Y, 17));
        let mut remote_accept = Operation::new(());
        let (sent, remote) = tokio::join!(
            exec.run(&mut b_tx, &mut remote_issue),
            exec.run(&mut y_rx, &mut remote_accept)
        );
        sent.unwrap();
        let remote = remote.unwrap();
        assert_eq!((remote.source(), remote.tag()), (B, 17));

        // A faulty target sends B's real request back to A. A tag-only
        // oracle would accept it. The return transfer still commits at X.
        let mut wrong = Operation::new(remote.into_reply());
        let mut collect = Operation::new(());
        let (sent, rejected) = tokio::join!(
            exec.run(&mut x_tx, &mut wrong),
            exec.run(&mut a_rx, &mut collect)
        );
        sent.unwrap();
        assert!(matches!(
            rejected,
            Err(AsyncRunError::Stage(Error::Internal))
        ));

        let mut correct = Operation::new(local.into_reply());
        let mut collect = Operation::new(());
        let (sent, accepted) = tokio::join!(
            exec.run(&mut x_tx, &mut correct),
            exec.run(&mut a_rx, &mut collect)
        );
        sent.unwrap();
        let reply = accepted.unwrap();
        assert_eq!((reply.source(), reply.tag()), (A, 17));
    })
    .await
    .expect("crossed-reply control did not finish");
}
