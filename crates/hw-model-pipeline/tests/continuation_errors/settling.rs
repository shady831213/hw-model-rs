use crate::{Child, RejectPlan};
use hw_model_pipeline::{BranchError, Fan, Stage, StepOutcome};

#[test]
fn first_domain_error_survives_settlement_failures_and_preserves_replacement_offer() {
    // Given: planning will fail while two sources still own accepted work.
    let mut graph = Fan::new(
        vec![
            Child {
                immediate: true,
                ..Child::default()
            },
            Child {
                stall_once: true,
                finish_error: Some(23),
                ..Child::default()
            },
            Child::default(),
        ],
        RejectPlan,
        Vec::<Child>::new(),
    );
    let mut effects = Vec::new();
    let mut offer = Some(vec![1, 7, 5]);
    assert_eq!(
        graph.step(&mut effects, &mut offer),
        StepOutcome::InProgress
    );
    assert_eq!(
        graph.step(&mut effects, &mut offer),
        StepOutcome::InProgress
    );
    offer = Some(vec![8, 9, 10]);
    // When: the accepted peer stalls before reporting a second domain error.
    assert_eq!(
        graph.step(&mut effects, &mut offer),
        StepOutcome::InProgress
    );
    assert_eq!(offer, Some(vec![8, 9, 10]));
    assert_eq!(effects, [1, 5]);
    let result = graph.step(&mut effects, &mut offer);
    // Then: the first error survives, the peer finishes, and the new offer is untouched.
    assert_eq!(
        result,
        StepOutcome::Complete(Err(BranchError::Application(42)))
    );
    assert_eq!(effects, [1, 5, 7]);
    assert_eq!(offer, Some(vec![8, 9, 10]));
}
