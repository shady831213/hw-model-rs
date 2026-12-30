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

#[derive(Default)]
enum Reader {
    #[default]
    Idle,
    Queued(u64),
    Issued,
    Done(u64),
    Failed,
}

impl Function for Reader {
    fn read(&mut self, access: Access) -> Result<u64, Fault> {
        match (access, &*self) {
            (STATUS, Self::Idle) => Ok(0),
            (STATUS, Self::Queued(_) | Self::Issued) => Ok(1),
            (STATUS, Self::Done(_)) => Ok(2),
            (STATUS, Self::Failed) => Ok(3),
            (DATA, Self::Done(word)) => Ok(*word),
            _ => Err(Fault::Rejected),
        }
    }

    fn write(&mut self, access: Access, address: u64) -> Result<(), Fault> {
        if access != START
            || !address.is_multiple_of(8)
            || matches!(self, Self::Queued(_) | Self::Issued)
        {
            return Err(Fault::Rejected);
        }
        *self = Self::Queued(address);
        Ok(())
    }

    fn take_command(&mut self) -> Result<Option<Command>, Fault> {
        let Self::Queued(address) = *self else {
            return Ok(None);
        };
        *self = Self::Issued;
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
        if !matches!(self, Self::Issued) {
            return Err(Fault::Fatal);
        }
        *self = match result {
            Ok(bytes) => Self::Done(u64::from_le_bytes(
                bytes.try_into().map_err(|_| Fault::Fatal)?,
            )),
            Err(_) => Self::Failed,
        };
        Ok(Acceptance::Accepted)
    }

    fn reset_idle(&mut self) -> Result<(), Fault> {
        if matches!(self, Self::Queued(_) | Self::Issued) {
            return Err(Fault::Rejected);
        }
        *self = Self::Idle;
        Ok(())
    }
}

fn open(profile: &[u8]) -> Option<Model<Endpoint>> {
    if profile != b"dma" {
        return None;
    }
    let mut device = Device::new().ok()?;
    let resources = Resources::new().bar(Bar::memory32(0, 4096)).dma(8, 0);
    device.add_function(resources, |_| Reader::Idle)?;
    device.bind()
}

hw_model_pipeline_ffi::export_model!(Endpoint, open);

#[test]
fn polling_neither_issues_nor_replays_a_read() {
    assert!(open(b"dma").is_some());
    let mut reader = Reader::Idle;
    reader.write(START, 4096).unwrap();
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
    assert_eq!(reader.complete(result), Err(Fault::Fatal));
}
