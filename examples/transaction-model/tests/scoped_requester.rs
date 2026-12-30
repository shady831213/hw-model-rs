#![expect(
    clippy::redundant_pub_crate,
    reason = "Expose helpers only to the parent test or executable"
)]
//! External consumers. Only assembly and the independent peer know the wires.
#![cfg(test)]
#![expect(
    clippy::indexing_slicing,
    reason = "Invalid fixture indices must fail the test"
)]
use hw_model_pipeline::{Device, Operation, Stage, StepOutcome, device};
use transaction_model::{
    Destination::{X, Y},
    Error,
    Source::{A, B},
    fabric::Fabric,
    pattern::{Bench, Generator, responder},
    protocol::{Initiator, SendRequest, Target, link},
};

#[test]
fn same_generator_and_program_run_direct_and_switched() {
    let words = vec![(X, 7), (X, 3), (X, 7)];
    let (a, x) = link(0);
    let mut dut = device(responder(Target::new(X, x)));
    let mut generator = Initiator::new(A, a).attach(Generator::default());
    let mut program = Operation::new(words.clone());
    let mut bench = Bench::default();
    for _ in 0..256 {
        let result = program.step(&mut generator, &mut bench).unwrap();
        assert_eq!(dut.step(&mut bench), Ok(StepOutcome::InProgress));
        if let StepOutcome::Complete(result) = result {
            result.unwrap();
            break;
        }
    }
    assert!(program.is_complete());
    let direct = bench.take_report();

    let (mut fabric, [a, b], [x, y]) = Fabric::wire(0);
    let (mut a, mut b) = (
        a.attach(Generator::default()),
        b.attach(Generator::default()),
    );
    let (mut a_run, mut b_run) = (Operation::new(words), Operation::new(vec![(Y, 7), (Y, 4)]));
    let mut x = device(responder(x));
    let mut y = device(responder(y));
    let mut bench = Bench::default();
    for _ in 0..256 {
        if !a_run.is_complete() {
            assert!(matches!(
                a_run.step(&mut a, &mut bench).unwrap(),
                StepOutcome::InProgress | StepOutcome::Complete(Ok(()))
            ));
        }
        if !b_run.is_complete() {
            assert!(!a_run.is_complete(), "A retired with no receive at X");
            assert!(matches!(
                b_run.step(&mut b, &mut bench).unwrap(),
                StepOutcome::InProgress | StepOutcome::Complete(Ok(()))
            ));
        }
        assert_eq!(
            fabric.step(&mut bench, &mut Some(())),
            StepOutcome::Complete(Ok(()))
        );
        assert_eq!(y.step(&mut bench), Ok(StepOutcome::InProgress));
        // No visit can post credit at X until B's entire program has retired.
        if b_run.is_complete() {
            assert_eq!(x.step(&mut bench), Ok(StepOutcome::InProgress));
        }
        if a_run.is_complete() && b_run.is_complete() {
            break;
        }
    }
    assert!(
        a_run.is_complete() && b_run.is_complete(),
        "programs did not drain"
    );
    let switched = bench.take_report();
    for report in [&direct, &switched] {
        let services: Vec<_> = report
            .services
            .iter()
            .filter(|s| s.started.source == A)
            .collect();
        assert_eq!(
            services
                .iter()
                .map(|s| (s.target, s.started.tag))
                .collect::<Vec<_>>(),
            [(X, 7), (X, 3), (X, 7)]
        );
        let replies: Vec<_> = report.collected.iter().filter(|r| r.source == A).collect();
        assert_eq!(replies.iter().map(|r| r.tag).collect::<Vec<_>>(), [7, 3, 7]);
        for (s, r) in services.iter().zip(replies) {
            assert!(s.ready_sequence < r.sequence);
        }
    }
    let first_x = switched.services.iter().find(|s| s.target == X).unwrap();
    let b: Vec<_> = switched
        .collected
        .iter()
        .filter(|r| r.source == B)
        .collect();
    assert_eq!(b.iter().map(|r| r.tag).collect::<Vec<_>>(), [7, 4]);
    assert!(b[1].sequence < first_x.started.sequence);
}

mod external_device {
    use hw_model_pipeline::{Stage, StagePorts, StepOutcome};
    use transaction_model::{
        Error,
        protocol::{InitiatorPort, Word},
    };

    // A different device policy on the same narrow port: issue the entire burst
    // before taking either reply. The device keeps each word until acceptance.
    #[derive(Default)]
    pub(super) struct Burst {
        words: Option<[Option<Word>; 2]>,
        sent: usize,
        first: Option<u64>,
        credit: Option<()>,
    }

    impl StagePorts for Burst {
        type Input = [Word; 2];
        type Output = [u64; 2];
        type Error = Error;
    }

    impl Stage<InitiatorPort<'_>> for Burst {
        fn step(
            &mut self,
            port: &mut InitiatorPort<'_>,
            input: &mut Option<Self::Input>,
        ) -> StepOutcome<Self::Output, Error> {
            if self.words.is_none() {
                self.words = input.take().map(|words| words.map(Some));
            }
            let Some(words) = self.words.as_mut() else {
                return StepOutcome::InProgress;
            };
            if self.sent < 2 {
                match port.send(&mut words[self.sent]) {
                    StepOutcome::Complete(Ok(())) => {
                        self.sent += 1;
                        if self.sent == words.len() {
                            self.credit = Some(());
                        }
                    }
                    StepOutcome::Complete(Err(e)) => return StepOutcome::Complete(Err(e)),
                    StepOutcome::InProgress => (),
                }
            } else {
                match port.recv(&mut self.credit) {
                    StepOutcome::Complete(Ok(r)) => {
                        if let Some(first) = self.first.take() {
                            self.sent = 0;
                            self.words = None;
                            return StepOutcome::Complete(Ok([first, r.tag()]));
                        }
                        self.first = Some(r.tag());
                        self.credit = Some(());
                    }
                    StepOutcome::Complete(Err(e)) => return StepOutcome::Complete(Err(e)),
                    StepOutcome::InProgress => (),
                }
            }
            StepOutcome::InProgress
        }
    }
}

fn peer<S: Stage<(), Error = Error>>(
    stage: &mut S,
    input: S::Input,
    visit: &mut impl FnMut(),
) -> S::Output {
    let mut op = Operation::new(input);
    for _ in 0..64 {
        visit();
        if let StepOutcome::Complete(result) = op.step(stage, &mut ()).unwrap() {
            return result.unwrap();
        }
    }
    panic!("peer transfer did not commit");
}

#[test]
fn second_request_precedes_first_reply_and_reverse_returns_are_not_reordered() {
    for switched in [false, true] {
        let (mut fabric, endpoint, target, _idle_peers) = if switched {
            let (fabric, [a, b], [x, y]) = Fabric::wire(0);
            (Some(fabric), a, x, Some((b, y)))
        } else {
            let (a, x) = link(0);
            (None, Initiator::new(A, a), Target::new(X, x), None)
        };
        let mut device = endpoint.attach(external_device::Burst::default());
        let (mut requests, mut replies) = target.split();
        let mut run = Operation::new([(X, 90), (X, 1)]);
        let mut visit = || {
            if let Some(f) = &mut fabric {
                assert_eq!(
                    f.step(&mut (), &mut Some(())),
                    StepOutcome::Complete(Ok(()))
                );
            }
            run.step(&mut device, &mut ()).unwrap()
        };
        {
            let mut busy = || assert_eq!(visit(), StepOutcome::InProgress);
            let one = peer(&mut requests, (), &mut busy);
            let two = peer(&mut requests, (), &mut busy);
            assert_eq!((one.source(), one.destination(), one.tag()), (A, X, 90));
            assert_eq!((two.source(), two.destination(), two.tag()), (A, X, 1));
            peer(&mut replies, two.into_reply(), &mut busy);
            peer(&mut replies, one.into_reply(), &mut busy);
        }
        assert!(
            (0..64).any(|_| match visit() {
                StepOutcome::Complete(result) => {
                    assert_eq!(result, Ok([1, 90]));
                    true
                }
                StepOutcome::InProgress => false,
            }),
            "both replies must reach the external device"
        );
    }
}

#[test]
fn scoped_send_receipt_requires_real_direct_peer_credit() {
    let (a, x) = link(0);
    let mut send = Initiator::new(A, a).attach(SendRequest);
    let (mut target, _replies) = Target::new(X, x).split();
    let mut op = Operation::new((X, 0));
    assert_eq!(op.step(&mut send, &mut ()), Ok(StepOutcome::InProgress));
    let mut credit = Some(());
    assert!(matches!(target.recv(&mut credit), StepOutcome::InProgress));
    assert!(credit.is_none());
    assert_eq!(
        op.step(&mut send, &mut ()),
        Ok(StepOutcome::Complete(Ok(())))
    );
    let StepOutcome::Complete(Ok(word)) = target.recv(&mut credit) else {
        panic!("no delivery")
    };
    assert_eq!((word.source(), word.tag()), (A, 0));
}

#[test]
fn crossed_reply_identity_fails_even_if_one_field_matches() {
    for (origin, tag) in [(B, 7), (A, 8)] {
        let (p, t) = link(1);
        let (mut other, _) = Initiator::new(origin, p).split();
        let (mut other_target, _) = Target::new(X, t).split();
        assert_eq!(
            other.send(&mut Some((X, tag))),
            StepOutcome::Complete(Ok(()))
        );
        let StepOutcome::Complete(Ok(wrong)) = other_target.recv(&mut Some(())) else {
            panic!("peer did not receive its real request")
        };
        assert_eq!((wrong.source(), wrong.tag()), (origin, tag));

        let (p, t) = link(0);
        let mut a = Initiator::new(A, p).attach(Generator::default());
        let (mut request, mut reply) = Target::new(X, t).split();
        let mut offered = Some(vec![(X, 7)]);
        let mut collected = Vec::new();
        let mut visit = || a.step_observed(&mut offered, |r| collected.push((r.source(), r.tag())));
        let mut busy = || assert_eq!(visit(), StepOutcome::InProgress);
        let correct = peer(&mut request, (), &mut busy);
        assert_eq!((correct.source(), correct.tag()), (A, 7));
        // Faulty target returns a REAL but unrelated request instead.
        peer(&mut reply, wrong.into_reply(), &mut busy);
        assert_eq!(visit(), StepOutcome::Complete(Err(Error::Internal)));
        // A wrong source is rejected at the port; a valid-source wrong tag
        // is observed at the port before the generator rejects it.
        if origin == A {
            assert_eq!(collected, [(A, 8)]);
        } else {
            assert!(collected.is_empty());
        }
    }
}
