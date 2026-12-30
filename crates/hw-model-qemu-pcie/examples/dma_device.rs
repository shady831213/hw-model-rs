//! Write a bus address at offset 0. Read status at 8 and the fetched word at 16.
use hw_model_pipeline_ffi::Model;
use hw_model_qemu_pcie::{
    Fault,
    endpoint::{
        Acceptance, Access, Bar, Command, Completion, Device, Endpoint, Function, Resources,
    },
};

const START: Access = Access {
    bar: 0,
    offset: 0,
    size: 8,
};
const STATUS: Access = Access { offset: 8, ..START };
const DATA: Access = Access {
    offset: 16,
    ..START
};

enum State {
    Idle,
    Queued(u64),
    Issued,
    Done(u64),
    Failed,
}

struct Reader<F> {
    state: State,
    notify: F,
}

impl<F: Fn() -> std::io::Result<()>> Function for Reader<F> {
    fn read(&mut self, access: Access) -> Result<u64, Fault> {
        match (access, &self.state) {
            (STATUS, State::Idle) => Ok(0),
            (STATUS, State::Queued(_) | State::Issued) => Ok(1),
            (STATUS, State::Done(_)) => Ok(2),
            (STATUS, State::Failed) => Ok(3),
            (DATA, State::Done(word)) => Ok(*word),
            _ => Err(Fault::Rejected),
        }
    }

    fn write(&mut self, access: Access, address: u64) -> Result<(), Fault> {
        if access != START
            || !address.is_multiple_of(8)
            || matches!(self.state, State::Queued(_) | State::Issued)
        {
            return Err(Fault::Rejected);
        }
        // Publish first. QEMU only polls a parked function after notification.
        self.state = State::Queued(address);
        (self.notify)().map_err(|_| Fault::Fatal)
    }

    fn take_command(&mut self) -> Result<Option<Command>, Fault> {
        let State::Queued(address) = self.state else {
            return Ok(None);
        };
        self.state = State::Issued;
        // A single outstanding operation permits one fixed token.
        Ok(Some(Command::Read {
            token: 1,
            address,
            size: 8,
        }))
    }

    fn complete(&mut self, completion: Completion<'_>) -> Result<Acceptance, Fault> {
        let Completion::Read {
            token: 1,
            size: 8,
            result,
        } = completion
        else {
            return Err(Fault::Fatal);
        };
        if !matches!(self.state, State::Issued) {
            return Err(Fault::Fatal);
        }
        self.state = match result {
            Ok(bytes) => State::Done(u64::from_le_bytes(
                bytes.try_into().map_err(|_| Fault::Fatal)?,
            )),
            Err(_) => State::Failed,
        };
        Ok(Acceptance::Accepted)
    }

    fn reset_idle(&mut self) -> Result<(), Fault> {
        if matches!(self.state, State::Queued(_) | State::Issued) {
            return Err(Fault::Rejected);
        }
        self.state = State::Idle;
        Ok(())
    }
}

fn open(profile: &[u8]) -> Option<Model<Endpoint>> {
    if profile != b"dma" {
        return None;
    }
    let mut device = Device::new().ok()?;
    let resources = Resources::new().bar(Bar::memory32(0, 4096)).dma(8, 0);
    device.add_function(resources, |notifier| Reader {
        state: State::Idle,
        notify: move || notifier.notify(),
    })?;
    device.bind()
}

hw_model_pipeline_ffi::export_model!(Endpoint, open);

#[test]
fn polling_neither_issues_nor_replays_a_read() {
    assert!(open(b"dma").is_some());
    let wakes = std::cell::Cell::new(0);
    let mut reader = Reader {
        state: State::Idle,
        notify: || {
            wakes.set(wakes.get() + 1);
            Ok(())
        },
    };
    reader.write(START, 4096).unwrap();
    assert_eq!(wakes.get(), 1);
    assert_eq!(reader.write(START, 8192), Err(Fault::Rejected));
    assert_eq!(reader.read(STATUS), Ok(1));
    assert_eq!(
        reader.take_command(),
        Ok(Some(Command::Read {
            token: 1,
            address: 4096,
            size: 8
        }))
    );
    assert_eq!(reader.read(STATUS), Ok(1));
    assert_eq!(reader.take_command(), Ok(None));
    assert_eq!(reader.reset_idle(), Err(Fault::Rejected));
    let word = 42_u64.to_le_bytes();
    let result = Completion::Read {
        token: 1,
        size: 8,
        result: Ok(&word),
    };
    assert_eq!(reader.complete(result), Ok(Acceptance::Accepted));
    assert_eq!(reader.read(STATUS), Ok(2));
    assert_eq!(reader.read(DATA), Ok(42));
    assert_eq!(wakes.get(), 1);
    assert_eq!(reader.complete(result), Err(Fault::Fatal));
}

#[test]
fn a_wakeup_failure_ends_the_session() {
    let mut reader = Reader {
        state: State::Idle,
        notify: || Err(std::io::ErrorKind::BrokenPipe.into()),
    };
    assert_eq!(reader.write(START, 4096), Err(Fault::Fatal));
}

#[test]
fn a_bus_fault_reports_failure_and_allows_a_new_request() {
    use hw_model_qemu_pcie::endpoint::MemoryError;

    let mut reader = Reader {
        state: State::Idle,
        notify: || Ok(()),
    };
    reader.write(START, 4096).unwrap();
    assert!(reader.take_command().unwrap().is_some());
    let failed = Completion::Read {
        token: 1,
        size: 8,
        result: Err(MemoryError(1)),
    };
    assert_eq!(reader.complete(failed), Ok(Acceptance::Accepted));
    assert_eq!(reader.read(STATUS), Ok(3));
    assert_eq!(reader.read(DATA), Err(Fault::Rejected));
    assert_eq!(reader.write(START, 8192), Ok(()));
    assert_eq!(reader.read(STATUS), Ok(1));
}
