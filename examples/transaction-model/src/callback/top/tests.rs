use super::super::*;
use crate::{
    Destination::{X, Y},
    Source::{A, B},
};
use hw_model_pipeline::{ImmediateExecutor, Operation, StepExecutor};

fn run(m: &mut CallbackModel, call: Call) -> Result<Report, Error> {
    match ImmediateExecutor::new(MAX_CALLBACK_STEPS)
        .run(m, &mut Operation::new(call), &mut ())
        .unwrap()
    {
        StepOutcome::Complete(result) => result,
        StepOutcome::InProgress => panic!("callback exceeded its step limit"),
    }
}

fn dispatch(event: Event) -> Call {
    Call::Dispatch(event)
}

#[test]
fn padding_the_callback_cannot_change_read_reply_or_contended_winner() {
    let (mut normal, mut padded) = (CallbackModel::default(), CallbackModel::default());
    for (event, expected) in [
        (Event::Submit(A, X, 50), Some(50)),
        (Event::Submit(B, X, 80), None),
        (Event::Submit(A, X, 3), None),
        (Event::Submit(B, Y, 1), None),
        (Event::Feedback(50), Some(80)),
        (Event::Feedback(80), Some(3)),
        (Event::Feedback(3), None),
    ] {
        let report = run(&mut normal, dispatch(event)).unwrap();
        assert_eq!(report.read, expected);
        assert_eq!(run(&mut padded, dispatch(event)).unwrap(), report);
        for _ in 0..2 * MAX_CALLBACK_STEPS.get() {
            assert_eq!(padded.tick(), Ok(top::Effects::default()));
        }
        assert_eq!(padded.top.status(), report.status);
    }
    let status = normal.top.status();
    assert_eq!((status.last(A), status.last(B), status.idle), (3, 80, true));
}

#[test]
fn truncating_a_callback_before_delivery_is_not_success() {
    let mut model = CallbackModel::default();
    let mut op = Operation::new(dispatch(Event::Submit(B, Y, 9)));
    assert_eq!(
        StepExecutor.step(&mut model, &mut op, &mut ()),
        Ok(StepOutcome::InProgress)
    );
    assert_eq!(model.top.status().completed(B), 0);
    assert!(model.has_pending_call());
    let result = ImmediateExecutor::new(MAX_CALLBACK_STEPS)
        .run(&mut model, &mut op, &mut ())
        .unwrap();
    let StepOutcome::Complete(Ok(report)) = result else {
        panic!("could not resume the accepted event")
    };
    assert!(!model.has_pending_call());
    assert_eq!(
        (
            report.read,
            report.status.completed(B),
            report.status.last(B),
            report.status.idle
        ),
        (None, 1, 9, true)
    );
}

#[test]
fn short_window_cannot_acknowledge_a_local_request_as_safely_parked() {
    let mut m = CallbackModel::default();
    m.top.accept(Event::Submit(B, Y, 9)).unwrap();
    m.phase = Phase::Applying(Window {
        remaining: 1,
        issued_before: 0,
        read: None,
        awaiting_retirement: None,
    });
    assert_eq!(
        m.step(&mut (), &mut None),
        StepOutcome::Complete(Err(Error::Internal))
    );
    assert_eq!(m.top.status().completed(B), 0);
}

#[test]
fn active_read_cannot_mask_a_runnable_local_reply() {
    for source in [A, B] {
        let mut m = CallbackModel::default();
        assert_eq!(
            run(&mut m, dispatch(Event::Submit(A, X, 50))).unwrap().read,
            Some(50)
        );
        let mut op = Operation::new(dispatch(Event::Submit(source, Y, 9)));
        assert_eq!(
            StepExecutor.step(&mut m, &mut op, &mut ()),
            Ok(StepOutcome::InProgress)
        );
        assert_eq!(m.top.status().completed(source), 0);
        assert!(!m.top.can_return_to_host());
        let StepOutcome::Complete(Ok(r)) = ImmediateExecutor::new(MAX_CALLBACK_STEPS)
            .run(&mut m, &mut op, &mut ())
            .unwrap()
        else {
            panic!("lost local reply")
        };
        assert_eq!((r.status.last(source), m.top.x.active_tag()), (9, Some(50)));
    }
    let mut m = CallbackModel::default();
    for event in [
        Event::Submit(A, X, 50),
        Event::Submit(B, X, 80),
        Event::Submit(B, Y, 9),
    ] {
        run(&mut m, dispatch(event)).unwrap();
    }
    assert_eq!(m.top.status().completed(B), 0);
    let r = run(&mut m, dispatch(Event::Feedback(50))).unwrap();
    assert_eq!(
        (r.read, r.status.completed(B), r.status.last(B)),
        (Some(80), 1, 9)
    );
}

#[test]
fn unmatched_reply_stops_the_combined_driver() {
    let mut m = CallbackModel::default();
    assert_eq!(
        run(&mut m, dispatch(Event::Submit(A, X, 7))).unwrap().read,
        Some(7)
    );
    m.top.requester_mut(A).account = actors::Account::default(); // inject lost custody, then deliver the real reply
    assert_eq!(
        run(&mut m, dispatch(Event::Feedback(7))),
        Err(Error::Internal)
    );
    assert_eq!(run(&mut m, Call::Status), Err(Error::Internal));
    assert_eq!(run(&mut m, Call::Reset), Err(Error::Internal));
    assert_eq!(m.top.status().completed(A), 0);
}

#[test]
fn rejecting_a_callback_does_not_consume_an_independent_x_issue() {
    let (mut m, mut control) = (CallbackModel::default(), CallbackModel::default());
    for model in [&mut m, &mut control] {
        model.top.accept(Event::Submit(A, X, 7)).unwrap();
    }
    let mut reads = Vec::new();
    for i in 0..32 {
        if i == 0 {
            assert_eq!(
                run(&mut m, dispatch(Event::Submit(A, Y, 8))),
                Err(Error::Busy)
            );
        }
        assert_eq!(
            run(&mut m, dispatch(Event::Submit(B, Y, 7))),
            Err(Error::Invalid)
        );
        assert_eq!(run(&mut m, Call::Reset), Err(Error::Busy));
        assert_eq!(
            run(&mut m, Call::Status).unwrap().status,
            control.top.status()
        );
        let read = m.tick().unwrap();
        assert_eq!(read, control.tick().unwrap());
        reads.extend(read.read);
        assert_eq!(m.top.x.active_tag(), reads.last().copied());
        assert_eq!(m.top.status().issued, reads.len() as u64);
    }
    assert_eq!(reads, [7]);
    let status = m.top.status();
    assert_eq!(
        (status.completed(A), status.completed(B), status.idle),
        (0, 0, false)
    );
    let r = run(&mut m, dispatch(Event::Feedback(7))).unwrap();
    assert_eq!(
        (
            r.read,
            r.status.completed(A),
            r.status.last(A),
            r.status.idle
        ),
        (None, 1, 7, true)
    );
}
