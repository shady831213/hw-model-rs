//! Native composition with borrowed closures and named stages.
use hw_model_pipeline::{
    BranchError, Device, MapError, Operation, PipelineExt, Stage, StagePorts,
    StepOutcome::{self, Complete, InProgress},
    Then, arbitrate, arbitrate_snapshots, device, dispatch, fan, fan_in, fan_out, map_error,
    stage_fn, then,
};
use std::{cell::Cell, rc::Rc};

#[test]
fn a_stage_owns_only_accepted_work_and_can_borrow_non_send_state() {
    #[derive(Debug, PartialEq)]
    struct Token(u8);
    let calls = Rc::new(Cell::new(0));
    let mut held = None;
    let mut port = stage_fn(|ready: &mut bool, offer: &mut Option<Token>| {
        calls.set(calls.get() + 1);
        if let Some(word) = held.take() {
            return Complete(Ok::<_, ()>(word));
        }
        if *ready {
            held = offer.take();
        }
        InProgress
    });
    let mut offer = Some(Token(1));
    assert_eq!(port.step(&mut false, &mut offer), InProgress);
    assert_eq!(offer, Some(Token(1)));
    assert_eq!(port.step(&mut true, &mut offer), InProgress);
    assert!(offer.is_none());
    let mut next = Some(Token(2));
    assert_eq!(port.step(&mut true, &mut next), Complete(Ok(Token(1))));
    assert_eq!(next, Some(Token(2)));
    assert_eq!(port.step(&mut true, &mut next), InProgress);
    assert!(next.is_none());
    assert_eq!(port.step(&mut false, &mut None), Complete(Ok(Token(2))));
    assert_eq!(calls.get(), 5);
}

#[test]
fn every_tick_can_borrow_a_different_context() {
    struct Port<'a>(&'a mut usize);
    fn tick<S>(stage: &mut S, n: &mut usize)
    where
        S: for<'a> Stage<Port<'a>, Input = Option<u8>, Output = (), Error = ()>,
    {
        assert_eq!(stage.step(&mut Port(n), &mut None), InProgress);
        assert_eq!(stage.step(&mut Port(n), &mut Some(None)), Complete(Ok(())));
    }
    let mut port = stage_fn(|ctx: &mut Port<'_>, input: &mut Option<Option<u8>>| {
        let Some(value) = input.take() else {
            return InProgress;
        };
        assert!(value.is_none());
        *ctx.0 += 1;
        Complete(Ok(()))
    });
    let mut a = 0;
    let mut b = 5;
    tick(&mut port, &mut a);
    tick(&mut port, &mut b);
    assert_eq!((a, b), (1, 6));
}

struct Pass;
impl StagePorts for Pass {
    type Input = u8;
    type Output = u8;
    type Error = u8;
}

impl<C> Stage<C> for Pass {
    fn step(&mut self, _: &mut C, input: &mut Option<u8>) -> StepOutcome<u8, u8> {
        input.take().map_or(InProgress, |v| Complete(Ok(v)))
    }
}

#[test]
fn free_functions_defer_context_selection_and_keep_the_original_edge() {
    let mut link: Then<Pass, Pass> = then(Pass, Pass);
    let mut input = Some(9);
    assert_eq!(link.step(&mut (), &mut input), InProgress);
    assert_eq!(input, None);
    input = Some(10);
    assert_eq!(link.step(&mut (), &mut input), Complete(Ok(9)));
    assert_eq!(input, Some(10));
}

#[test]
fn mixing_constructors_maps_a_terminal_failure_only_once() {
    let mappings = Cell::new(0);
    let tail = stage_fn(|fail: &mut bool, slot: &mut Option<u8>| {
        let Some(x) = slot.take() else {
            return InProgress;
        };
        Complete(if *fail { Err(x) } else { Ok(x) })
    });
    let mut pass = Pass;
    let upstream: MapError<_, _> = map_error(&mut pass, std::convert::identity);
    let mut path = upstream.then(tail).map_err(|v| {
        mappings.set(mappings.get() + 1);
        u16::from(v)
    });
    for mut fail in [false, true] {
        let mut op = Operation::new(7);
        assert_eq!(op.step(&mut path, &mut false), Ok(InProgress));
        assert_eq!(mappings.get(), 0);
        let expected = if fail { Err(7_u16) } else { Ok(7) };
        assert_eq!(op.step(&mut path, &mut fail), Ok(Complete(expected)));
    }
    assert_eq!(mappings.get(), 1);
}

#[test]
fn resident_closure_keeps_its_own_state() {
    let mut count = 0;
    let mut dut = device(stage_fn(|last: &mut u32, offer: &mut Option<()>| {
        let Some(()) = offer.take() else {
            return InProgress;
        };
        count += 1;
        *last = count;
        Complete(Ok::<_, ()>(()))
    }));
    let mut last = 0;
    for n in 1..=3 {
        assert_eq!(dut.step(&mut last), Ok(InProgress));
        assert_eq!(last, n);
    }
}

type Delivery = Result<Vec<(usize, u8)>, BranchError<u8>>;

fn assert_delivery<I>(
    mut graph: impl Stage<(), Input = I, Output = Vec<(usize, u8)>, Error = BranchError<u8>>,
    input: I,
    expected: Delivery,
) {
    let budget = const { std::num::NonZeroUsize::new(32).unwrap() };
    let executor = hw_model_pipeline::ImmediateExecutor::new(budget);
    let mut op = Operation::new(input);
    assert_eq!(
        executor.run(&mut graph, &mut op, &mut ()),
        Ok(Complete(expected))
    );
}

#[test]
fn retry_selection_preserves_owned_values_and_snapshots_discard_unselected_values() {
    let mut attempts = 0;
    let choose = arbitrate(|values| {
        attempts += 1;
        if attempts == 1 {
            return Ok(None);
        }
        Ok(values.iter().rposition(Option::is_some))
    });
    let owned = fan_in([Pass, Pass], choose, Pass);
    assert_delivery(owned, vec![1, 2], Ok(vec![(0, 2), (0, 1)]));
    assert_eq!(attempts, 3);
    let invalid = fan_in([Pass], arbitrate(|_| Ok(Some(2))), Pass);
    assert_delivery(
        invalid,
        vec![7],
        Err(BranchError::InvalidIndex { index: 2, ports: 1 }),
    );
    let snapshots = fan_in(
        (0..2).map(|_| Pass),
        arbitrate_snapshots(|_| Ok(Some(1))),
        Pass,
    );
    assert_delivery(snapshots, vec![1, 2], Ok(vec![(0, 2)]));
    let idle = fan([Pass, Pass], arbitrate_snapshots(|_| Ok(None)), [Pass]);
    assert_delivery(idle, vec![1, 2], Ok(vec![]));
}

#[test]
fn dispatch_validates_before_delivery_and_keeps_policy_errors() {
    let graph = || {
        fan_out(
            Pass,
            dispatch(|v: &u8| match v {
                0..=2 => Ok(usize::from(*v)),
                _ => Err(*v),
            }),
            [Pass, Pass],
        )
    };
    assert_delivery(graph(), 1, Ok(vec![(1, 1)]));
    assert_delivery(
        graph(),
        2,
        Err(BranchError::InvalidIndex { index: 2, ports: 2 }),
    );
    assert_delivery(graph(), 3, Err(BranchError::Application(3)));
}

#[test]
fn a_blocked_destination_receives_the_original_value_once() {
    let mut plans = 0;
    let mut visits = 0;
    let sink = stage_fn(|(): &mut (), slot: &mut Option<u8>| {
        visits += 1;
        if visits == 1 {
            assert_eq!(*slot, Some(7));
            return InProgress;
        }
        slot.take().map_or(InProgress, |v| Complete(Ok(v)))
    });
    let graph = fan_out(
        Pass,
        dispatch(|_| {
            plans += 1;
            Ok(0)
        }),
        [sink],
    );
    assert_delivery(graph, 7, Ok(vec![(0, 7)]));
    assert_eq!((plans, visits), (1, 2));
}

#[test]
fn assemble_before_choosing_a_context() {
    let mut path = Pass.then(Pass);
    for v in [7, 9] {
        let mut input = Some(v);
        assert_eq!(path.step(&mut (), &mut input), InProgress);
        assert_eq!(path.step(&mut (), &mut input), Complete(Ok(v)));
    }
    let mut input = Some(3);
    assert_eq!(path.step(&mut 88u16, &mut input), InProgress);
    assert_eq!(path.step(&mut 88u16, &mut input), Complete(Ok(3)));
}

#[test]
fn stage_fn_checks_the_signature_and_keeps_each_view_short() {
    struct View<'a>(&'a mut u8);
    fn fill() -> impl for<'a> Stage<View<'a>, Input = u8, Output = u8, Error = ()> {
        stage_fn(|v: &mut View<'_>, input: &mut Option<u8>| {
            let Some(x) = input.take() else {
                return InProgress;
            };
            *v.0 = x;
            Complete(Ok(x))
        })
    }
    let mut path = fill().then(fill());
    let (mut left, mut right) = (0, 1);
    assert_eq!(path.step(&mut View(&mut left), &mut Some(5)), InProgress);
    assert_eq!(path.step(&mut View(&mut right), &mut None), Complete(Ok(5)));
    assert_eq!((left, right), (5, 5));
}
