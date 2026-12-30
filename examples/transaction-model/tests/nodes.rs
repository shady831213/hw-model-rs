#![expect(
    clippy::many_single_char_names,
    reason = "Letters identify the ports in the topology"
)]
//! Exercise local and remote programs on paired nodes.
#![cfg(test)]
use hw_model_pipeline::StepOutcome;
use transaction_model::node::{Error, Frame, Memory, Node, Reply, Request};

fn tick(node: &mut Node) {
    assert_eq!(node.step(), Ok(StepOutcome::InProgress));
}

fn service(node: &mut Node, memory: &mut Memory) {
    tick(node);
    if let Some(access) = node.take_access() {
        node.finish(access.ticket, memory.execute(access)).unwrap();
    }
}

fn service_until(node: &mut Node, memory: &mut Memory, done: impl Fn(&Node) -> bool) {
    for _ in 0..100 {
        service(node, memory);
        if done(node) {
            return;
        }
    }
    panic!("condition not reached: {:?}", node.snapshot());
}

fn next<T>(node: &mut Node, port: fn(&mut Node) -> Option<T>) -> T {
    for _ in 0..100 {
        if let Some(value) = port(node) {
            return value;
        }
        tick(node);
    }
    panic!("missing port output: {:?}", node.snapshot());
}

fn deliver(a: &mut Node, b: &mut Node) {
    if b.can_receive()
        && let Some(frame) = a.take_output()
    {
        b.receive(frame).unwrap();
    }
}

#[test]
fn both_directions_reuse_live_devices_with_stalls() {
    let [mut a, mut b] = [Node::default(), Node::default()];
    let [mut ma, mut mb] = [Memory::default(), Memory::default()];
    for round in 1..=64 {
        let x = round * 3;
        let y = x + 1;
        a.start(x).unwrap();
        b.start(y).unwrap();
        assert_eq!(a.start(999), Err(Error::Busy));
        for i in 0..100 {
            service(&mut a, &mut ma);
            service(&mut b, &mut mb);
            if (i + round) % 3 == 0 {
                deliver(&mut a, &mut b);
            }
            if (i + round) % 5 == 0 {
                deliver(&mut b, &mut a);
            }
            if !a.snapshot().busy && !b.snapshot().busy {
                break;
            }
        }
        for (node, seed, peer) in [(&a, x, y), (&b, y, x)] {
            let v = node.snapshot();
            assert_eq!((v.completed, v.served), (round, round));
            assert_eq!((v.local, v.remote, v.inbox), (seed, !seed, !peer));
        }
    }
}

#[test]
fn passive_target_serves_without_a_start_and_never_acknowledges_a_write() {
    let mut b = Node::default();
    let mut memory = Memory::default();
    b.receive(Frame::Request(Request::Write(31))).unwrap();
    assert_eq!(
        b.receive(Frame::Request(Request::Read(8))),
        Err(Error::Busy)
    );
    service_until(&mut b, &mut memory, Node::drained);
    assert_eq!(b.take_output(), None);
    b.receive(Frame::Request(Request::Read(8))).unwrap();
    service_until(&mut b, &mut memory, |b| b.snapshot().served == 1);
    assert_eq!(
        next(&mut b, Node::take_output),
        Frame::Reply(Reply { tag: 8, value: 31 })
    );
    assert_eq!(b.snapshot().completed, 0);
    assert_eq!(b.snapshot().served, 1);
}

#[test]
fn transmit_stall_does_not_stop_target_or_replay_writes() {
    let mut node = Node::default();
    node.start(99).unwrap();
    let mut mem = Memory::default();
    service_until(&mut node, &mut mem, |n| n.snapshot().local == 99);
    // Leave the first TX offer in place. RX must keep servicing memory.
    node.receive(Frame::Request(Request::Write(14))).unwrap();
    service_until(&mut node, &mut mem, |n| n.snapshot().inbox == 14);
    node.receive(Frame::Request(Request::Read(7))).unwrap();
    service_until(&mut node, &mut mem, |n| n.snapshot().served == 1);
    assert_eq!(node.snapshot().served, 1);
    assert_eq!(
        node.take_output(),
        Some(Frame::Request(Request::Write(!99)))
    );
    tick(&mut node);
    assert_eq!(
        node.take_output(),
        Some(Frame::Reply(Reply { tag: 7, value: 14 }))
    );
    tick(&mut node);
    assert_eq!(node.take_output(), Some(Frame::Request(Request::Read(1))));
    tick(&mut node);
    assert_eq!(node.take_output(), None);
}

#[test]
fn external_feedback_and_replies_can_arrive_independently() {
    let mut a = Node::default();
    let mut mem = Memory::default();
    let reply = Frame::Reply(Reply { tag: 1, value: 43 });
    a.start(22).unwrap();
    let write = next(&mut a, Node::take_access);
    assert_eq!(a.finish(write.ticket + 1, None), Err(Error::BadFeedback));
    assert_eq!(a.finish(write.ticket, Some(0)), Err(Error::BadFeedback));
    assert_eq!(a.receive(reply), Err(Error::BadReply));
    assert_eq!(
        next(&mut a, Node::take_output),
        Frame::Request(Request::Write(!22))
    );
    assert_eq!(
        next(&mut a, Node::take_output),
        Frame::Request(Request::Read(1))
    );
    assert_eq!(
        a.receive(Frame::Reply(Reply { tag: 3, value: 0 })),
        Err(Error::BadReply)
    );
    a.receive(reply).unwrap();
    tick(&mut a); // Ingress forwards after the generator has had its turn.
    assert_eq!(a.snapshot().remote, 0);
    tick(&mut a);
    assert_eq!(a.receive(reply), Err(Error::BadReply));
    assert!(a.snapshot().busy);
    assert_eq!(a.snapshot().remote, 43);
    a.finish(write.ticket, mem.execute(write)).unwrap();
    assert_eq!(a.finish(write.ticket, None), Err(Error::BadFeedback));
    service_until(&mut a, &mut mem, |a| a.snapshot().completed == 1);
    assert_eq!(a.snapshot().completed, 1);
    assert_eq!(a.snapshot().local, 22);
    a.start(41).unwrap();
    assert_eq!(
        next(&mut a, Node::take_output),
        Frame::Request(Request::Write(!41))
    );
    assert_eq!(
        next(&mut a, Node::take_output),
        Frame::Request(Request::Read(3))
    );
    assert_eq!(a.receive(reply), Err(Error::BadReply));
}

#[test]
fn ticks_do_not_retire_a_pending_access_or_a_queued_reply() {
    let mut node = Node::default();
    assert!(node.drained());
    node.receive(Frame::Request(Request::Read(9))).unwrap();
    assert!(!node.drained());
    let read = next(&mut node, Node::take_access);
    for _ in 0..100 {
        tick(&mut node);
        assert!(!node.drained());
        assert_eq!(node.take_access(), None);
        assert_eq!(node.take_output(), None);
    }
    node.finish(read.ticket, Some(25)).unwrap();
    for _ in 0..100 {
        tick(&mut node);
        assert!(!node.drained());
        assert_eq!(node.snapshot().served, 1);
    }
    assert_eq!(
        node.take_output(),
        Some(Frame::Reply(Reply { tag: 9, value: 25 }))
    );
    assert!(node.drained());
}
