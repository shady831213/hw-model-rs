//! Public callback admission, including a command-space retry with no replay.
#![cfg(test)]
mod callback_host;
use hw_model_pipeline::{
    ImmediateExecutor, Operation, Stage,
    StepOutcome::{Complete, InProgress},
};
use transaction_model::{
    Destination::{X, Y},
    Error,
    Source::{A, B},
    callback::{
        Call, CallbackModel,
        Event::{Feedback, Submit},
        MAX_CALLBACK_STEPS,
        bounded::{self, BoundedModel, CallError},
    },
};

#[test]
fn an_offered_status_waits_for_the_original_dispatch_receipt() {
    let mut model = CallbackModel::default();
    let mut dispatch = Some(Call::Dispatch(Submit(A, X, 7)));
    assert_eq!(model.step(&mut (), &mut dispatch), InProgress);
    assert!(dispatch.is_none());

    let mut next = Some(Call::Status);
    for _ in 0..MAX_CALLBACK_STEPS.get() {
        let result = model.step(&mut (), &mut next);
        assert!(matches!(next, Some(Call::Status)));
        if let Complete(result) = result {
            let issued = result.unwrap();
            assert_eq!(issued.read, Some(7));
            let Complete(Ok(status)) = model.step(&mut (), &mut next) else {
                panic!("status should complete without a hardware step");
            };
            assert!(next.is_none());
            assert_eq!(status.read, None);
            assert_eq!(status.status, issued.status);
            return;
        }
    }
    panic!("queued status prevented dispatch from completing");
}

#[test]
fn bounded_preflight_waits_until_the_next_call_can_be_accepted() {
    let mut model = BoundedModel::default();
    let mut dispatch = Some(bounded::Call::Dispatch {
        event: Submit(B, Y, 9),
        read_slot: false,
    });
    assert_eq!(model.step(&mut (), &mut dispatch), InProgress);
    assert!(dispatch.is_none());
    let mut next = Some(bounded::Call::Dispatch {
        event: Submit(A, X, 7),
        read_slot: false,
    });
    for _ in 0..MAX_CALLBACK_STEPS.get() {
        let result = model.step(&mut (), &mut next);
        assert!(next.is_some());
        if let Complete(result) = result {
            assert_eq!(result.unwrap().status.last(B), 9);
            assert_eq!(
                model.step(&mut (), &mut next),
                Complete(Err(CallError::NoReadSlot))
            );
            assert!(next.is_none());
            let mut retry = Operation::new(bounded::Call::Dispatch {
                event: Submit(A, X, 7),
                read_slot: true,
            });
            let Ok(Complete(Ok(report))) =
                ImmediateExecutor::new(MAX_CALLBACK_STEPS).run(&mut model, &mut retry, &mut ())
            else {
                panic!("retry with available space did not complete");
            };
            assert_eq!(report.read, Some(7));
            assert_eq!(report.status.issued, 1);
            return;
        }
    }
    panic!("queued dispatch prevented the original reply from retiring");
}

#[test]
fn refusals_preserve_the_active_dma_and_do_not_block_an_independent_local_reply() {
    let mut s = callback_host::Host::default();
    assert_eq!(s.dispatch(Submit(A, X, 7), true), Ok(Some(7)));
    assert_eq!(s.dispatch(Submit(A, X, 9), true), Ok(None));
    // Duplicate wins over source-full; a live tag is also invalid on the other source.
    for (src, tag, error) in [
        (A, 7, Error::Invalid),
        (A, 8, Error::Busy),
        (B, 7, Error::Invalid),
    ] {
        assert_eq!(s.dispatch(Submit(src, Y, tag), false), Err(error.into()));
        assert_eq!(s.dispatch(Submit(src, Y, tag), true), Err(error.into()));
    }
    assert_eq!(s.dispatch(Feedback(9), true), Err(Error::Invalid.into()));
    assert_eq!(
        (
            s.status().issued,
            s.status().completed(A),
            s.status().completed(B)
        ),
        (1, 0, 0)
    );

    assert_eq!(s.dispatch(Submit(B, Y, 8), true), Ok(None));
    assert_eq!(
        (s.status().completed(B), s.status().last(B), s.status().idle),
        (1, 8, false)
    );
    assert_eq!(s.dispatch(Feedback(7), false), Err(CallError::NoReadSlot));
    assert_eq!(s.dispatch(Feedback(7), true), Ok(Some(9)));
    assert_eq!(
        (
            s.status().issued,
            s.status().completed(A),
            s.status().last(A)
        ),
        (2, 1, 7)
    );
    assert_eq!(s.dispatch(Feedback(7), true), Err(Error::Invalid.into()));
    assert_eq!(s.dispatch(Feedback(9), false), Ok(None));
    assert_eq!(
        (s.status().completed(A), s.status().last(A), s.status().idle),
        (2, 9, true)
    );
    assert_eq!(s.dispatch(Feedback(9), true), Err(Error::Invalid.into()));
}
