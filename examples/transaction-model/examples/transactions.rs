//! Synchronous execution of two autonomous generators on ordinary bounded links.
mod fixed_pattern;

use hw_model_pipeline::{Device, Operation, StepOutcome};

use transaction_model::pattern::{Bench, fixed_programs, generator_pair, responder};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for capacity in [0, 2] {
        run(capacity)?;
    }
    Ok(())
}

fn run(capacity: usize) -> Result<(), Box<dyn std::error::Error>> {
    let (mut generators, mut hardware) = generator_pair(capacity, responder, responder);
    let mut bench = Bench::default();
    let mut programs = fixed_programs().map(Operation::new);
    for _ in 0..1024 {
        for (program, generator) in programs.iter_mut().zip(&mut generators) {
            if !program.is_complete()
                && let StepOutcome::Complete(result) = program.step(generator, &mut bench)?
            {
                assert_eq!(result, Ok(()));
            }
        }
        assert_eq!(hardware.step(&mut bench), Ok(StepOutcome::InProgress));
        if programs.iter().all(Operation::is_complete) {
            break;
        }
    }
    assert!(programs.iter().all(Operation::is_complete));
    fixed_pattern::check(capacity, &bench.take_report());
    Ok(())
}

#[test]
fn autonomous_sync_pattern() {
    main().unwrap();
}
