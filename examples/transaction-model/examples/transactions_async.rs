//! Same bounded links, hardware, and workload, driven by the native async executor.
mod fixed_pattern;
#[cfg(test)]
mod tests;
mod tokio_backend;

use hw_model_pipeline::{AsyncExecutor, Device, Operation};
use transaction_model::pattern::{Bench, fixed_programs, generator_pair, responder};

async fn run(capacity: usize) {
    let ([mut a, mut b], mut hardware) = generator_pair(capacity, responder, responder);
    let [mut left, mut right] = fixed_programs().map(Operation::new);
    let exec = AsyncExecutor::new(tokio_backend::Backend::new(Bench::default()));
    let programs =
        async { tokio::try_join!(exec.run(&mut a, &mut left), exec.run(&mut b, &mut right)) };
    tokio::select! {
        biased;
        status = exec.drive(&mut hardware) => panic!("hardware stopped: {status:?}"),
        result = programs => { assert_eq!(result, Ok(((), ()))); }
    }
    assert!(!hardware.is_stopped(), "hardware failed on the final visit");
    fixed_pattern::check(capacity, &exec.backend().context().take_report());
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    for capacity in [0, 2] {
        run(capacity).await;
    }
}

#[tokio::test]
async fn autonomous_async_pattern() {
    for capacity in [0, 2] {
        tokio::time::timeout(std::time::Duration::from_secs(5), run(capacity))
            .await
            .unwrap();
    }
}
