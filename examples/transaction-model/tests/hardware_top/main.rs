//! Check both traversal orders across hardware and executor boundaries.
#![cfg(test)]
#![forbid(unsafe_code)]
mod model;

use hw_model_pipeline::{
    AsyncExecutor, AsyncInteractionBackend, AsyncRunError, Device, Stage, StepOutcome, StepResult,
    device,
};
use model::{Effects, Hardware, Notice, Ports, Request, VisitOrder};
use std::sync::Mutex;

const ORDERS: [VisitOrder; 2] = [VisitOrder::InitiatorFirst, VisitOrder::TargetFirst];
const A: u32 = 11;
const B: u32 = 22;

// A visit is not a clock edge. Send and collection can coincide when the
// producer is visited first. Check custody, order and progress, not visit numbers.
const VISITS: usize = 32;

#[derive(Default)]
struct Bench {
    ports: Ports,
    visits: usize,
    packet_sends: usize,
    notice_sends: usize,
    packets: Vec<u32>,
    notices: Vec<u32>,
}

#[derive(Debug, PartialEq, Eq)]
struct EndOfScript;

impl Bench {
    fn interact<R>(&mut self, f: impl FnOnce(&mut Ports) -> R) -> Result<R, EndOfScript> {
        if self.visits == VISITS {
            self.check_drained();
            return Err(EndOfScript);
        }
        let p = &mut self.ports;
        match self.visits {
            0 => {
                p.request = Some(Request(A));
                p.notice = Some(Notice(70));
            }
            1 => assert!(p.request.replace(Request(B)).is_none()),
            _ => (),
        }
        if self.notices == [70] && self.notice_sends == 1 && p.notice.is_none() {
            p.notice = Some(Notice(77));
        }
        // Let both reverse messages progress while A's encoded offer is held
        // and B still belongs to its caller. Only their return opens the target.
        p.enable_receive = self.notices == [70, 77];
        let old_notice = p.notice.as_ref().map(|n| n.0);
        let had_packet_send = self.packet_sends != 0;
        let result = f(p);
        self.visits += 1;
        let e = &p.effects;
        self.notice_sends += usize::from(e.notice_sent);
        self.packet_sends += usize::from(e.packet_sent);
        if e.notice_sent {
            assert!(old_notice.is_some() && p.notice.is_none());
        } else {
            assert_eq!(p.notice.as_ref().map(|n| n.0), old_notice);
        }
        if !p.enable_receive {
            assert_eq!(self.packet_sends, 0);
        }
        if self.visits > 1 && !had_packet_send {
            assert_eq!(
                p.request,
                Some(Request(B)),
                "B cannot replace A's held offer"
            );
        }
        if let Some(notice) = &e.notice_received {
            assert_eq!(Some(&notice.0), [70, 77].get(self.notices.len()));
            self.notices.push(notice.0);
        }
        if let Some(packet) = &e.packet_received {
            assert_eq!(Some(&packet.0), [A, B].get(self.packets.len()));
            self.packets.push(packet.0);
        }
        assert!(self.packets.len() <= self.packet_sends && self.packet_sends <= 2);
        assert!(self.notices.len() <= self.notice_sends && self.notice_sends <= 2);
        Ok(result)
    }

    fn check_drained(&self) {
        assert_eq!((self.packet_sends, self.notice_sends), (2, 2));
        assert_eq!(self.packets, [A, B]);
        assert_eq!(self.notices, [70, 77]);
        assert!(self.ports.request.is_none() && self.ports.notice.is_none());
        assert_eq!(self.ports.effects, Effects::default());
    }
}

#[test]
fn stepped_device_preserves_custody_in_both_visit_orders() {
    for order in ORDERS {
        let mut hardware = device(Hardware::new(order));
        let mut bench = Bench::default();
        for _ in 0..VISITS {
            assert_eq!(
                bench.interact(|p| hardware.step(p)),
                Ok(Ok(StepOutcome::InProgress))
            );
        }
        bench.check_drained();
        assert!(!hardware.is_stopped());
    }
}

struct Backend(Mutex<Bench>);

impl AsyncInteractionBackend<Ports> for Backend {
    type Error = EndOfScript;

    async fn interact<O: Send, E: Send, F>(&self, f: F) -> Result<StepResult<O, E>, EndOfScript>
    where
        F: FnOnce(&mut Ports) -> StepResult<O, E> + Send,
    {
        self.0.lock().unwrap().interact(f)
    }

    async fn yield_now(&self) {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn native_drive_preserves_the_same_causal_order_in_both_visit_orders() {
    for order in ORDERS {
        let mut hardware = device(Hardware::new(order));
        let exec = AsyncExecutor::new(Backend(Mutex::new(Bench::default())));
        assert_eq!(
            exec.drive(&mut hardware).await,
            Err(AsyncRunError::BackendInteraction(EndOfScript))
        );
        assert_eq!(exec.backend().0.lock().unwrap().visits, VISITS);
        assert!(!hardware.is_stopped());
    }
}

#[test]
fn steps_with_empty_ports_can_post_but_cannot_make_traffic() {
    for order in ORDERS {
        let mut hardware = device(Hardware::new(order));
        let mut ports = Ports {
            enable_receive: true,
            ..Ports::default()
        };
        for _ in 0..4 {
            assert_eq!(hardware.step(&mut ports), Ok(StepOutcome::InProgress));
            assert_eq!(ports.effects, Effects::default());
            assert_eq!((&ports.request, &ports.notice), (&None, &None));
        }
        // Only the later real notice can use the reverse receive posted while idle.
        ports.notice = Some(Notice(90));
        assert_eq!(hardware.step(&mut ports), Ok(StepOutcome::InProgress));
        assert!(ports.effects.notice_sent);
        assert!(!ports.effects.packet_sent && ports.effects.packet_received.is_none());
        // A delivery is visible to a later call, not retroactively to a peer
        // that has already run. The two orders need not have identical pulses.
        assert_eq!(
            ports.effects.notice_received.as_ref().map(|n| n.0),
            match order {
                VisitOrder::TargetFirst => Some(90),
                VisitOrder::InitiatorFirst => None,
            }
        );
        let mut notices = Vec::new();
        notices.extend(ports.effects.notice_received.take().map(|n| n.0));
        assert_eq!(hardware.step(&mut ports), Ok(StepOutcome::InProgress));
        assert!(!ports.effects.notice_sent);
        notices.extend(ports.effects.notice_received.take().map(|n| n.0));
        assert_eq!(notices, [90]);
    }
}

#[test]
fn no_unit_input_is_inert_even_with_offers_or_owned_deliveries() {
    for order in ORDERS {
        let (mut hw, mut control) = (Hardware::new(order), Hardware::new(order));
        let ports = || Ports {
            request: Some(Request(A)),
            notice: Some(Notice(77)),
            enable_receive: true,
            ..Ports::default()
        };
        let (mut observed, mut expected) = (ports(), ports());
        let (mut packets, mut notices) = (Vec::new(), Vec::new());
        let (mut sent_packets, mut sent_notices) = (0, 0);
        for visit in 0..8 {
            // Withhold all new forward posts once the first one is in place.
            // An idle service must not consume an existing grant or delivery.
            expected.enable_receive = visit == 0;
            observed.enable_receive = expected.enable_receive;
            assert_eq!(hw.step(&mut observed, &mut None), StepOutcome::InProgress);
            assert_eq!(observed, expected);
            assert_eq!(
                hw.step(&mut observed, &mut Some(())),
                StepOutcome::Complete(Ok(()))
            );
            assert_eq!(
                control.step(&mut expected, &mut Some(())),
                StepOutcome::Complete(Ok(()))
            );
            assert_eq!(observed, expected);
            sent_packets += usize::from(observed.effects.packet_sent);
            sent_notices += usize::from(observed.effects.notice_sent);
            packets.extend(observed.effects.packet_received.as_ref().map(|p| p.0));
            notices.extend(observed.effects.notice_received.as_ref().map(|p| p.0));
            assert!(packets.len() <= sent_packets && notices.len() <= sent_notices);
        }
        assert_eq!((sent_packets, sent_notices), (1, 1));
        assert_eq!(packets, [A]);
        assert_eq!(notices, [77]);
        assert!(observed.request.is_none() && observed.notice.is_none());
    }
}
