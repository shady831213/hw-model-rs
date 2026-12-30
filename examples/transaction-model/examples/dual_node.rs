//! One START on A. B serves the request without a local command.
use hw_model_pipeline::StepOutcome;
use transaction_model::node::{Memory, Node};

fn deliver(from: &mut Node, to: &mut Node) {
    if to.can_receive()
        && let Some(frame) = from.take_output()
    {
        assert_eq!(to.receive(frame), Ok(()));
    }
}

fn main() -> Result<(), &'static str> {
    let [mut a, mut b] = [Node::default(), Node::default()];
    let mut memory = [Memory::default(), Memory::default()];
    let seed = 42;
    assert_eq!(a.start(seed), Ok(()));
    for _ in 0..128 {
        for (node, bank) in [&mut a, &mut b].into_iter().zip(&mut memory) {
            assert_eq!(node.step(), Ok(StepOutcome::InProgress));
            if let Some(access) = node.take_access() {
                assert_eq!(node.finish(access.ticket, bank.execute(access)), Ok(()));
            }
        }
        deliver(&mut a, &mut b);
        deliver(&mut b, &mut a);
        if a.snapshot().completed == 1 {
            let (a, b) = (a.snapshot(), b.snapshot());
            assert_eq!((a.local, a.remote), (seed, !seed));
            assert_eq!((b.completed, b.served, b.inbox), (0, 1, !seed));
            println!(
                "A read {:#x} from B. B served one read with zero starts.",
                a.remote
            );
            return Ok(());
        }
    }
    Err("A did not finish within the test budget")
}

#[test]
fn passive_peer_needs_no_start() {
    main().unwrap();
}
