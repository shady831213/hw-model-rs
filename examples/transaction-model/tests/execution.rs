//! Drive finite operations beside resident hardware and check result ownership.
#![cfg(test)]
use hw_model_pipeline::{
    Device, RunError, Stage, StagePorts,
    StepOutcome::{self, Complete, InProgress},
    device,
};

#[derive(Default)]
struct Log {
    service_visits: usize,
    accepted: Vec<(usize, char)>,
    visited: Vec<(usize, char)>,
}

struct VisitCounter;
impl StagePorts for VisitCounter {
    type Input = ();
    type Output = ();
    type Error = char;
}

impl Stage<Log> for VisitCounter {
    fn step(&mut self, log: &mut Log, unit: &mut Option<()>) -> StepOutcome<(), char> {
        match unit.take() {
            Some(()) => {
                log.service_visits += 1;
                Complete(Ok(()))
            }
            None => InProgress,
        }
    }
}

struct Probe {
    name: char,
    duration: usize,
    remaining: usize,
    fail: bool,
}

impl Probe {
    const fn new(name: char, duration: usize) -> Self {
        Self {
            name,
            duration,
            remaining: 0,
            fail: false,
        }
    }
}

impl StagePorts for Probe {
    type Input = ();
    type Output = ();
    type Error = char;
}

impl Stage<Log> for Probe {
    fn step(&mut self, log: &mut Log, offer: &mut Option<()>) -> StepOutcome<(), char> {
        if self.remaining == 0 {
            let Some(()) = offer.take() else {
                return InProgress;
            };
            log.accepted.push((log.service_visits, self.name));
            self.remaining = self.duration;
        } else {
            assert!(offer.is_none(), "accepted input was offered twice");
        }
        log.visited.push((log.service_visits, self.name));
        self.remaining -= 1;
        if self.remaining != 0 {
            InProgress
        } else if std::mem::take(&mut self.fail) {
            Complete(Err(self.name))
        } else {
            Complete(Ok(()))
        }
    }
}

#[test]
fn first_fault_stops_the_tick_and_cannot_be_hidden_by_regrouping() {
    for (first, second) in [('A', 'B'), ('B', 'A')] {
        let fault = |name| Probe {
            fail: true,
            ..Probe::new(name, 1)
        };
        let mut group = device(fault(first)).and(device(fault(second)));
        let mut log = Log::default();
        assert_eq!(group.step(&mut log), Ok(Complete(Err(first))));
        let mut new_group = device(VisitCounter).and(group);
        assert!(new_group.is_stopped());
        assert_eq!(new_group.step(&mut log), Err(RunError::Exhausted));
        assert_eq!(log.service_visits, 0);
        assert_eq!(log.accepted, [(0, first)]);
    }
}

#[test]
fn nested_borrowed_devices_keep_an_accepted_input_across_ticks() {
    #[derive(Default)]
    struct Board {
        log: Log,
    }
    let mut board = Board::default();
    let mut slow = Probe::new('S', 3);
    let mut dut = device(&mut slow)
        .and(device(VisitCounter))
        .on(|b: &mut Board| &mut b.log);
    for _ in 0..3 {
        assert_eq!(dut.step(&mut board), Ok(InProgress));
    }
    assert_eq!(board.log.accepted, [(0, 'S')]);
    assert_eq!(board.log.visited, [(0, 'S'), (1, 'S'), (2, 'S')]);
    assert_eq!(board.log.service_visits, 3);
}

#[test]
fn waiting_for_a_sibling_makes_progress_in_either_order() {
    use hw_model_pipeline::{ImmediateExecutor, Operation, arbitrate_snapshots, fan_in};

    struct Port(char, bool);
    impl StagePorts for Port {
        type Input = ();
        type Output = ();
        type Error = char;
    }

    impl Stage<Log> for Port {
        fn step(&mut self, log: &mut Log, input: &mut Option<()>) -> StepOutcome<(), char> {
            if !self.1 {
                let Some(()) = input.take() else {
                    return InProgress;
                };
                log.accepted.push((0, self.0));
                self.1 = true;
            }
            log.visited.push((0, self.0));
            if log.visited.iter().filter(|(_, name)| *name == 'A').count() < 2 {
                return InProgress;
            }
            self.1 = false;
            Complete(Ok(()))
        }
    }

    for order in [['A', 'B'], ['B', 'A']] {
        let ports = order.map(|name| Port(name, false));
        let mut fan = fan_in(
            ports,
            arbitrate_snapshots(|values| Ok(values.iter().position(Option::is_some))),
            VisitCounter,
        );
        let mut log = Log::default();
        let exec = ImmediateExecutor::new(8.try_into().unwrap());
        let result = exec.run(&mut fan, &mut Operation::new(vec![(); 2]), &mut log);
        assert_eq!(result, Ok(Complete(Ok(vec![(0, ())]))));
        assert_eq!(log.accepted, order.map(|name| (0, name)));
        let trace: String = log.visited.iter().map(|(_, name)| name).collect();
        assert_eq!(trace, if order[0] == 'A' { "ABAB" } else { "BABAB" });
    }
}
