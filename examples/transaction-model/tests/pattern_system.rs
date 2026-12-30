//! Check progress and service order with independent target backpressure.
#![cfg(test)]
#![expect(
    clippy::indexing_slicing,
    reason = "Invalid fixture indices must fail the test"
)]
use hw_model_pipeline::{Device, Operation, StepOutcome, device, stage_fn};
use std::cell::Cell;
use transaction_model::{
    Destination::{X, Y},
    Error,
    Source::{A, B},
    fabric::Fabric,
    pattern::{
        Bench, Generator, Report, Word, fabric_with_targets, generator_pair, respond_with,
        responder,
    },
    protocol::{Connected, Request},
};

type Jobs = [Connected<Generator>; 2];
type Program = Operation<Connected<Generator>, Bench>;
fn wire(capacity: usize) -> (Jobs, impl Device<Bench, Error = Error>) {
    generator_pair(capacity, responder, responder)
}

fn advance(
    jobs: &mut [Connected<Generator>],
    programs: &mut [Program],
    hardware: &mut impl Device<Bench, Error = Error>,
    bench: &mut Bench,
    limit: usize,
) -> bool {
    assert_eq!(jobs.len(), programs.len());
    for _ in 0..limit {
        for (job, program) in jobs.iter_mut().zip(&mut *programs) {
            if !program.is_complete()
                && let StepOutcome::Complete(result) = program.step(job, bench).unwrap()
            {
                result.unwrap();
            }
        }
        assert_eq!(hardware.step(bench), Ok(StepOutcome::InProgress));
        if programs.iter().all(Operation::is_complete) {
            return true;
        }
    }
    false
}

fn finish(
    mut jobs: Jobs,
    words: [Vec<Word>; 2],
    mut dut: impl Device<Bench, Error = Error>,
) -> Report {
    let mut bench = Bench::default();
    assert!(advance(
        &mut jobs,
        &mut words.map(Operation::new),
        &mut dut,
        &mut bench,
        2048
    ));
    bench.take_report()
}

#[test]
fn a_single_fabric_serves_different_generators_across_experiments() {
    let (mut hardware, ports) = fabric_with_targets(1, responder, responder);
    let [mut a, mut b] = ports.map(|port| port.attach(Generator::default()));
    let mut bench = Bench::default();
    for (source, job, word) in [(A, &mut a, (X, 7)), (B, &mut b, (Y, 8))] {
        // With neither generator registered, the same fabric still takes ticks.
        assert_eq!(hardware.step(&mut bench), Ok(StepOutcome::InProgress));
        let mut programs = [Operation::new(vec![word])];
        assert!(advance(
            std::slice::from_mut(job),
            &mut programs,
            &mut hardware,
            &mut bench,
            64
        ));
        let report = bench.take_report();
        assert_eq!(report.collected.len(), 1);
        assert_eq!(
            (report.collected[0].source, report.collected[0].tag),
            (source, word.1)
        );
    }
}

#[test]
fn either_target_can_hold_a_request_while_the_other_finishes_both() {
    for (blocked, free) in [(A, B), (B, A)] {
        let (fabric, ports, targets) = Fabric::wire(0);
        let gates = [A, B].map(|source| Cell::new(source != blocked));
        let [x, y] = targets.map(|target| {
            let release = &gates[usize::from(target.destination() == Y)];
            // The target owns the accepted request. Only the test can release it.
            let mut held = None;
            let service = stage_fn(move |(): &mut (), input: &mut Option<Request>| {
                if held.is_none() {
                    held = input.take();
                }
                if release.get()
                    && let Some(request) = held.take()
                {
                    return StepOutcome::Complete(Ok(request.into_reply()));
                }
                StepOutcome::InProgress
            });
            respond_with(target, service)
        });
        let mut dut = device(fabric).and(device(x)).and(device(y));
        let mut jobs = ports.map(|port| port.attach(Generator::default()));
        let mut bench = Bench::default();
        let mut programs = [vec![(X, 1), (X, 2)], vec![(Y, 1), (Y, 2)]].map(Operation::new);
        assert!(!advance(
            &mut jobs,
            &mut programs,
            &mut dut,
            &mut bench,
            128
        ));
        let before = bench.take_report();
        let tags = |r: &Report| {
            r.collected
                .iter()
                .map(|o| (o.source, o.tag))
                .collect::<Vec<_>>()
        };
        assert_eq!(tags(&before), [(free, 1), (free, 2)]);
        assert_eq!(before.services.len(), 2);
        gates[usize::from(blocked == B)].set(true);
        assert!(advance(
            &mut jobs,
            &mut programs,
            &mut dut,
            &mut bench,
            2048
        ));
        let after = bench.take_report();
        assert_eq!(tags(&after), [(blocked, 1), (blocked, 2)]);
        assert_eq!(after.services.len(), 2);
        let first = after.services[0];
        assert_eq!((first.started.source, first.started.tag), (blocked, 1));
        assert!(
            (first.started.sequence..first.ready_sequence).contains(&before.collected[1].sequence)
        );
    }
}

#[test]
fn reversing_actor_visits_preserves_per_source_delivery_and_causality() {
    let words = || [vec![(X, 1), (Y, 2), (X, 3)], vec![(Y, 1), (X, 2)]];
    for capacity in [0, 2] {
        let (standard, hardware) = wire(capacity);
        let forward = finish(standard, words(), hardware);
        let (fabric, [a, b], [x, y]) = Fabric::wire(capacity);
        let dut = device(responder(y))
            .and(device(responder(x)))
            .and(device(fabric));
        let reversed = [
            b.attach(Generator::default()),
            a.attach(Generator::default()),
        ];
        let [a_words, b_words] = words();
        let actual = finish(reversed, [b_words, a_words], dut);
        // There is no shared clock. Both orders must implement the program, not
        // agree on the visit ordinal at which two independent actors make progress.
        for report in [forward, actual] {
            for (source, program) in [A, B].into_iter().zip(words()) {
                let served = report
                    .services
                    .iter()
                    .filter(|s| s.started.source == source);
                let collected = report.collected.iter().filter(|r| r.source == source);
                assert_eq!(served.clone().count(), program.len());
                assert_eq!(collected.clone().count(), program.len());
                let mut last_reply = 0;
                for ((service, reply), (target, tag)) in served.zip(collected).zip(program) {
                    assert_eq!(
                        (service.target, service.started.tag, reply.tag),
                        (target, tag, tag)
                    );
                    let start = service.started.sequence;
                    let ready = service.ready_sequence;
                    let retired = reply.sequence;
                    assert!(last_reply < start && start < ready && ready < retired);
                    last_reply = retired;
                }
            }
        }
    }
}

#[test]
fn budget_pause_does_not_change_the_trace_or_replay_a_word() {
    let pattern = || [vec![(X, 7), (Y, 8), (X, 7)], vec![(X, 7), (Y, 9)]];
    let (jobs, dut) = wire(0);
    let expected = finish(jobs, pattern(), dut);
    let (mut jobs, mut dut) = wire(0);
    let mut wires = Bench::default();
    let mut programs = pattern().map(Operation::new);
    assert!(!advance(&mut jobs, &mut programs, &mut dut, &mut wires, 13));
    assert!(advance(
        &mut jobs,
        &mut programs,
        &mut dut,
        &mut wires,
        2048
    ));
    assert_eq!(wires.take_report(), expected);
}

#[test]
fn empty_programs_and_back_to_back_runs_do_not_need_manual_reset() {
    let (mut jobs, mut dut) = wire(0);
    let mut wires = Bench::default();
    for (words, expected) in [
        ([vec![], vec![]], vec![]),
        ([vec![], vec![(X, 0), (Y, 0)]], vec![(B, 0), (B, 0)]),
        ([vec![(Y, 0)], vec![]], vec![(A, 0)]),
    ] {
        assert!(advance(
            &mut jobs,
            &mut words.map(Operation::new),
            &mut dut,
            &mut wires,
            2048
        ));
        let report = wires.take_report();
        assert_eq!(report.services.len(), expected.len());
        assert_eq!(
            report
                .collected
                .iter()
                .map(|r| (r.source, r.tag))
                .collect::<Vec<_>>(),
            expected
        );
    }
}
