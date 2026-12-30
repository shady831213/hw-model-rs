//! API litmus, not a `PCIe` simulator. Drive precise boundaries that a normal
//! workload does not control: lookup, backpressure, revoke, accept, collect.
#![cfg(test)]
use hw_model_pipeline::channel::{LinkError, Tx, channel};
use hw_model_pipeline::{Operation, Stage, StagePorts, StepOutcome, Then};

// Every offer targets the same address. Numbers identify particular grants
// to the test oracle; they do not prescribe a fabric field or an RTL epoch.
#[derive(Debug, PartialEq, Eq)]
struct Grant(u64);

struct DeviceIo {
    current_grant: u64,
}

struct Lookup;
impl StagePorts for Lookup {
    type Input = ();
    type Output = Grant;
    type Error = LinkError;
}

impl Stage<DeviceIo> for Lookup {
    fn step(&mut self, io: &mut DeviceIo, start: &mut Option<()>) -> StepOutcome<Grant, LinkError> {
        match start.take() {
            Some(()) => StepOutcome::Complete(Ok(Grant(io.current_grant))),
            None => StepOutcome::InProgress,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Handoff {
    Published,
    NeedsNewGrant,
}

struct Publish(Tx<Grant>);
impl StagePorts for Publish {
    type Input = Grant;
    type Output = Handoff;
    type Error = LinkError;
}

impl Stage<DeviceIo> for Publish {
    fn step(
        &mut self,
        io: &mut DeviceIo,
        offer: &mut Option<Grant>,
    ) -> StepOutcome<Handoff, LinkError> {
        if offer.as_ref().is_some_and(|g| g.0 != io.current_grant) {
            offer.take();
            return StepOutcome::Complete(Ok(Handoff::NeedsNewGrant));
        }
        match self.0.send(offer) {
            StepOutcome::InProgress => StepOutcome::InProgress,
            StepOutcome::Complete(result) => {
                StepOutcome::Complete(result.map(|()| Handoff::Published))
            }
        }
    }
}

#[test]
fn lookup_then_plain_send_can_deliver_old_grant_after_remap() {
    let mut io = DeviceIo { current_grant: 7 };
    let (tx, mut rx) = channel(0);
    let mut bad = Then::new(Lookup, tx);
    let mut op = Operation::new(());
    assert_eq!(op.step(&mut bad, &mut io), Ok(StepOutcome::InProgress)); // lookup
    assert_eq!(op.step(&mut bad, &mut io), Ok(StepOutcome::InProgress)); // no credit
    io.current_grant = 8;
    let mut credit = Some(());
    assert_eq!(rx.recv(&mut credit), StepOutcome::InProgress);
    assert_eq!(
        op.step(&mut bad, &mut io),
        Ok(StepOutcome::Complete(Ok(())))
    );
    // Deliberately *witness* the wrong architectural outcome in this negative
    // control: neither a reliable channel nor Then silently refreshes grants.
    assert_eq!(rx.recv(&mut credit), StepOutcome::Complete(Ok(Grant(7))));
}

#[test]
fn revoke_before_handoff_retries_but_revoke_after_handoff_cannot_retract() {
    let mut io = DeviceIo { current_grant: 7 };
    let (tx, mut rx) = channel(0);
    let mut device = Then::new(Lookup, Publish(tx));
    let mut old = Operation::new(());
    assert_eq!(old.step(&mut device, &mut io), Ok(StepOutcome::InProgress));
    assert_eq!(old.step(&mut device, &mut io), Ok(StepOutcome::InProgress));
    io.current_grant = 8;
    let mut credit = Some(());
    assert_eq!(rx.recv(&mut credit), StepOutcome::InProgress);
    assert_eq!(
        old.step(&mut device, &mut io),
        Ok(StepOutcome::Complete(Ok(Handoff::NeedsNewGrant)))
    );
    assert_eq!(rx.recv(&mut credit), StepOutcome::InProgress); // credit still posted

    let mut retry = Operation::new(());
    assert_eq!(
        retry.step(&mut device, &mut io),
        Ok(StepOutcome::InProgress)
    );
    assert_eq!(
        retry.step(&mut device, &mut io),
        Ok(StepOutcome::Complete(Ok(Handoff::Published)))
    );
    io.current_grant = 9; // already accepted, not yet collected
    assert_eq!(
        Lookup.step(&mut io, &mut Some(())),
        StepOutcome::Complete(Ok(Grant(9)))
    );
    assert_eq!(rx.recv(&mut credit), StepOutcome::Complete(Ok(Grant(8))));
}
