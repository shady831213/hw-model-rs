use super::*;
use hw_model_pipeline_ffi::{Binding, Handler, Session};
use std::{cell::RefCell, num::NonZeroUsize, rc::Rc};
use wire::{Event, Reply, Request};

#[test]
fn sparse_layout_reserves_upper_slots_and_the_entire_msix_bar() {
    let resources = Resources::new()
        .bar(Bar::memory32(5, 4096))
        .msix(2, 32)
        .bar(Bar::memory64(0, 8 << 30).prefetchable());
    let encoded = resources.encode().unwrap();
    assert_eq!(&encoded[..8], &(8u64 << 30).to_ne_bytes());
    assert_eq!(&encoded[48..52], &3u32.to_ne_bytes());
    for slot in [0, 1, 2, 5, 6] {
        assert!(
            resources
                .clone()
                .bar(Bar::memory32(slot, 16))
                .encode()
                .is_none()
        );
    }
    assert!(
        resources
            .clone()
            .bar(Bar::memory64(3, 16))
            .encode()
            .is_some()
    );
    for bar in [
        Bar::memory32(3, 1 << 32),
        Bar::memory64(5, 1024),
        Bar::memory64(4, 1024),
        Bar::memory32(4, 24),
        Bar::memory32(4, 8),
    ] {
        assert!(resources.clone().bar(bar).encode().is_none());
    }
    assert!(Resources::new().msix(0, 2049).encode().is_none());
    assert!(Resources::new().msix(6, 1).encode().is_none());
    assert!(
        resources
            .dma(MAX_TRANSFER, MAX_TRANSFER + 1)
            .encode()
            .is_none()
    );
}

type Terminals = Rc<RefCell<Vec<Result<Vec<u8>, MemoryError>>>>;

#[derive(Default)]
struct Probe {
    command: Option<Command>,
    terminals: Terminals,
}

impl Function for Probe {
    fn read(&mut self, access: Access) -> Result<u64, Fault> {
        Ok(access.offset)
    }
    fn write(&mut self, _: Access, _: u64) -> Result<(), Fault> {
        Err(Fault::Rejected)
    }
    fn take_command(&mut self) -> Result<Option<Command>, Fault> {
        Ok(self.command.take())
    }
    fn reset_idle(&mut self) -> Result<(), Fault> {
        if self.command.is_some() {
            Err(Fault::Rejected)
        } else {
            Ok(())
        }
    }
    fn complete(&mut self, c: Completion<'_>) -> Result<Acceptance, Fault> {
        self.terminals.borrow_mut().push(match c {
            Completion::Read { result, .. } => result.map(<[u8]>::to_vec),
            Completion::Write { result, .. } => result.map(|()| Vec::new()),
        });
        Ok(if self.terminals.borrow().len() == 1 {
            Acceptance::Retry
        } else {
            Acceptance::Accepted
        })
    }
}

fn probe(command: Command) -> (Device, Terminals) {
    let mut device = Device::new().unwrap();
    let terminals = Terminals::default();
    let resources = Resources::new()
        .bar(Bar::memory64(2, 1 << 34))
        .dma(4096, 32)
        .msix(0, 2);
    device
        .add_function(resources, |_| Probe {
            command: Some(command),
            terminals: terminals.clone(),
        })
        .unwrap();
    (device, terminals)
}

fn request(event: Event) -> Request {
    Request::Function {
        index: 0,
        generation: 0,
        event,
    }
}

fn read_done(token: u64, size: u32) -> Event {
    Event::Done {
        token,
        size,
        write: false,
        status: 0,
        data: vec![0x81; size as usize],
    }
}

#[test]
fn retry_preserves_the_issued_read_and_allows_independent_bar_traffic() {
    let (mut device, terminals) = probe(Command::Read {
        token: 73,
        address: 32,
        size: 4096,
    });
    let budget = NonZeroUsize::MIN;
    assert!(matches!(
        device.handle(request(Event::Reset), budget),
        Err(Fault::Rejected)
    ));
    assert!(matches!(
        device.handle(request(Event::Take), budget),
        Ok(Reply::Command(_))
    ));
    for other in [
        Event::Reset,
        Event::Take,
        read_done(74, 4096),
        read_done(73, 8),
        Event::Done {
            token: 73,
            size: 4096,
            write: true,
            status: 0,
            data: vec![],
        },
    ] {
        assert!(matches!(
            device.handle(request(other), budget),
            Err(Fault::Rejected)
        ));
    }
    assert!(terminals.borrow().is_empty());
    assert!(matches!(
        device.handle(request(read_done(73, 4096)), budget),
        Ok(Reply::Retry)
    ));
    let last = Access {
        bar: 2,
        offset: (1 << 34) - 8,
        size: 8,
    };
    for access in [
        Access { bar: 3, ..last },
        Access {
            offset: u64::MAX,
            ..last
        },
    ] {
        assert!(matches!(
            device.handle(request(Event::Access(access, None)), budget),
            Err(Fault::Rejected)
        ));
    }
    assert!(
        matches!(device.handle(request(Event::Access(last, None)), budget), Ok(Reply::Value(v)) if v == last.offset)
    );
    assert!(matches!(
        device.handle(request(Event::Take), budget),
        Err(Fault::Rejected)
    ));
    assert!(matches!(
        device.handle(request(read_done(73, 4096)), budget),
        Ok(Reply::Ack)
    ));
    assert!(matches!(
        device.handle(request(read_done(73, 4096)), budget),
        Err(Fault::Rejected)
    ));
    assert_eq!(*terminals.borrow(), vec![Ok(vec![0x81; 4096]); 2]);
    assert!(matches!(
        device.handle(request(Event::Reset), budget),
        Ok(Reply::Ack)
    ));
}

#[test]
fn wire_keeps_exact_payload_length_and_raw_faults() {
    let (mut device, terminals) = probe(Command::Write {
        token: 5,
        address: 0x127,
        data: vec![0xaf; 32],
    });
    let bytes = Endpoint::encode(
        device
            .handle(request(Event::Take), NonZeroUsize::MIN)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(bytes.get(40..).unwrap(), &[0xaf; 32]);
    assert_eq!(bytes.get(16..24).unwrap(), &0x127u64.to_ne_bytes());
    let mut input = [0u8; 40];
    input[..4].copy_from_slice(&5u32.to_ne_bytes());
    input[4..8].copy_from_slice(&32u32.to_ne_bytes());
    input[12..16].copy_from_slice(&6u32.to_ne_bytes());
    input[24..32].copy_from_slice(&5u64.to_ne_bytes());
    assert!(Endpoint::decode(&input[..39]).is_none());
    for _ in 0..2 {
        device
            .handle(Endpoint::decode(&input).unwrap(), NonZeroUsize::MIN)
            .unwrap();
    }
    assert_eq!(*terminals.borrow(), vec![Err(MemoryError(6)); 2]);
    input[..4].copy_from_slice(&4u32.to_ne_bytes());
    let payload = [input.as_slice(), &[0xaa; 32]].concat();
    assert!(Endpoint::decode(&payload).is_none());
    input[12..16].fill(0);
    assert!(Endpoint::decode(&input).is_none());
    assert!(Endpoint::decode(&[input.as_slice(), &[0xaa; 32]].concat()).is_some());
}

#[test]
fn invalid_handoff_is_terminal_and_never_turns_into_an_empty_poll() {
    for cmd in [
        Command::Read {
            token: 1,
            address: u64::MAX,
            size: 2,
        },
        Command::Write {
            token: 1,
            address: 0,
            data: vec![],
        },
        Command::Write {
            token: 1,
            address: 0,
            data: vec![42; 33],
        },
        Command::Msix { vector: 2 },
    ] {
        let mut session = Session::new(probe(cmd).0, NonZeroUsize::MIN);
        for _ in 0..2 {
            assert!(matches!(
                session.call(request(Event::Take)),
                Err(Fault::Fatal)
            ));
        }
    }
}

#[test]
fn function_scope_and_generation_protect_reused_tokens() {
    struct Reader;
    impl Function for Reader {
        fn read(&mut self, _: Access) -> Result<u64, Fault> {
            Err(Fault::Rejected)
        }
        fn write(&mut self, _: Access, _: u64) -> Result<(), Fault> {
            Err(Fault::Rejected)
        }
        fn reset_idle(&mut self) -> Result<(), Fault> {
            Ok(())
        }
        fn take_command(&mut self) -> Result<Option<Command>, Fault> {
            Ok(Some(Command::Read {
                token: 7,
                address: 0,
                size: 8,
            }))
        }
        fn complete(&mut self, _: Completion<'_>) -> Result<Acceptance, Fault> {
            Ok(Acceptance::Accepted)
        }
    }

    let mut device = Device::new().unwrap();
    for _ in 0..2 {
        device
            .add_function(Resources::new().dma(8, 0), |_| Reader)
            .unwrap();
    }
    let mut call = |index, generation, event| {
        device.handle(
            Request::Function {
                index,
                generation,
                event,
            },
            NonZeroUsize::MIN,
        )
    };
    assert!(matches!(call(2, 0, Event::Take), Err(Fault::Rejected)));
    assert!(matches!(call(1, 0, Event::Take), Ok(Reply::Command(_))));
    assert!(matches!(call(0, 0, read_done(7, 8)), Err(Fault::Rejected)));
    assert!(matches!(call(0, 0, Event::Take), Ok(Reply::Command(_))));
    assert!(matches!(call(0, 0, read_done(7, 8)), Ok(Reply::Ack)));
    assert!(matches!(call(0, 0, Event::Reset), Ok(Reply::Ack)));
    assert!(matches!(call(0, 1, Event::Take), Ok(Reply::Command(_))));
    assert!(matches!(call(0, 0, read_done(7, 8)), Err(Fault::Rejected)));
    assert!(matches!(call(1, 0, read_done(7, 8)), Ok(Reply::Ack)));
    assert!(matches!(call(0, 1, read_done(7, 8)), Ok(Reply::Ack)));
}

#[test]
fn empty_and_oversized_devices_are_rejected_before_publication() {
    assert!(Device::new().unwrap().bind().is_none());
    let mut device = Device::new().unwrap();
    for i in 0..9 {
        let result = device.add_function(Resources::new(), |_| {
            assert!(i < 8);
            Probe::default()
        });
        assert_eq!(result.is_some(), i < 8);
    }
    assert!(device.bind().is_some());
}

#[derive(Default)]
struct ResetPort {
    log: Rc<RefCell<Vec<&'static str>>>,
}

impl Function for ResetPort {
    fn read(&mut self, _: Access) -> Result<u64, Fault> {
        Ok(42)
    }
    fn write(&mut self, _: Access, _: u64) -> Result<(), Fault> {
        Ok(())
    }
    fn take_command(&mut self) -> Result<Option<Command>, Fault> {
        Ok(Some(Command::Read {
            address: 8,
            token: 7,
            size: 8,
        }))
    }
    fn complete(&mut self, _: Completion<'_>) -> Result<Acceptance, Fault> {
        self.log.borrow_mut().push("retry");
        Ok(Acceptance::Retry)
    }
    fn flr(&mut self) -> Option<&mut dyn FunctionReset> {
        Some(self)
    }
    fn reset_idle(&mut self) -> Result<(), Fault> {
        panic!("FLR must not fall through to system reset")
    }
}

impl FunctionReset for ResetPort {
    fn reset(&mut self, saved: Option<Completion<'_>>) -> Result<(), Fault> {
        self.log.borrow_mut().push(match saved {
            None => "idle",
            Some(Completion::Read {
                token: 7,
                size: 8,
                result: Ok(data),
            }) if data == [0x81; 8] => "read",
            Some(Completion::Read {
                token: 7,
                size: 8,
                result: Err(MemoryError(2)),
            }) => "error",
            other => panic!("unexpected saved result {other:?}"),
        });
        Ok(())
    }

    fn release(&mut self) -> Result<(), Fault> {
        self.log.borrow_mut().push("release");
        Ok(())
    }
}

#[test]
fn flr_quarantines_only_its_own_generation_until_controller_release() {
    let mut device = Device::new().unwrap();
    let resources = Resources::new().bar(Bar::memory32(0, 4096)).dma(8, 0);
    let log = Rc::new(RefCell::new(Vec::new()));
    for _ in 0..2 {
        device
            .add_function(resources.clone(), |_| ResetPort { log: log.clone() })
            .unwrap();
    }
    device
        .add_function(resources, |_| Probe::default())
        .unwrap();
    let mut session = Session::new(device, NonZeroUsize::MIN);
    assert!(matches!(session.call(Request::FlrMask), Ok(Reply::Mask(3))));
    let mut call = |index, generation, event| {
        session.call(Request::Function {
            index,
            generation,
            event,
        })
    };
    let read = || {
        Event::Access(
            Access {
                bar: 0,
                offset: 0,
                size: 8,
            },
            None,
        )
    };
    assert!(matches!(call(2, 0, Event::FlrBegin), Err(Fault::Rejected)));
    assert!(matches!(call(0, 0, Event::Take), Ok(Reply::Command(_))));
    assert!(matches!(call(0, 0, read_done(7, 8)), Ok(Reply::Retry)));
    assert!(matches!(call(0, 0, Event::FlrBegin), Ok(Reply::Drain)));
    for bad in [
        Event::FlrRelease,
        Event::FlrBegin,
        read(),
        Event::Take,
        Event::Reset,
        read_done(8, 8),
    ] {
        assert!(matches!(call(0, 0, bad), Err(Fault::Rejected)));
    }
    assert!(matches!(call(1, 0, read()), Ok(Reply::Value(42))));
    assert!(matches!(call(0, 0, read_done(7, 8)), Ok(Reply::Ack)));
    assert_eq!(*log.borrow(), ["retry", "read"]);
    for bad in [
        Event::FlrBegin,
        read(),
        Event::Take,
        Event::Reset,
        read_done(7, 8),
    ] {
        assert!(matches!(call(0, 0, bad), Err(Fault::Rejected)));
    }
    assert!(matches!(
        call(1, 0, Event::FlrRelease),
        Err(Fault::Rejected)
    ));
    assert!(matches!(
        call(0, 1, Event::FlrRelease),
        Err(Fault::Rejected)
    ));
    assert!(matches!(call(1, 0, Event::FlrBegin), Ok(Reply::Ack)));
    assert!(matches!(call(0, 0, Event::FlrRelease), Ok(Reply::Ack)));
    assert!(matches!(call(1, 0, read()), Err(Fault::Rejected)));
    assert!(matches!(
        call(0, 0, Event::FlrRelease),
        Err(Fault::Rejected)
    ));
    assert!(matches!(
        call(0, 1, Event::FlrRelease),
        Err(Fault::Rejected)
    ));
    assert!(matches!(call(0, 1, Event::Take), Ok(Reply::Command(_))));
    assert!(matches!(call(0, 0, read_done(7, 8)), Err(Fault::Rejected)));
    assert!(matches!(call(1, 0, Event::FlrRelease), Ok(Reply::Ack)));
    assert!(matches!(call(0, 1, Event::FlrBegin), Ok(Reply::Drain)));
    let failure = Event::Done {
        token: 7,
        size: 8,
        write: false,
        status: 2,
        data: vec![],
    };
    assert!(matches!(call(0, 1, failure), Ok(Reply::Ack)));
    assert!(matches!(call(0, 1, Event::FlrRelease), Ok(Reply::Ack)));
    assert_eq!(
        *log.borrow(),
        [
            "retry", "read", "idle", "release", "release", "error", "release"
        ]
    );
}

#[test]
fn flr_wire_rejects_payloads_and_ambiguous_scope() {
    let mut frame = [0u8; 40];
    for kind in [7u32, 8, 9, 10] {
        frame[..4].copy_from_slice(&kind.to_ne_bytes());
        assert!(Endpoint::decode(&frame).is_some());
        frame[4] = 1;
        assert!(Endpoint::decode(&frame).is_none());
        frame[4] = 0;
        frame[32] = 1;
        assert_eq!(Endpoint::decode(&frame).is_some(), kind > 8);
        frame[32] = 0;
        assert!(Endpoint::decode(&[frame.as_slice(), &[0]].concat()).is_none());
    }
}
