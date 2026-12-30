//! One synchronous 32-bit register at BAR 0 offset 0.
use hw_model_pipeline_ffi::Model;
use hw_model_qemu_pcie::{
    Fault,
    endpoint::{Access, Bar, Device, Endpoint, Function, Resources},
};

const DATA: Access = Access {
    bar: 0,
    offset: 0,
    size: 4,
};

#[derive(Default)]
struct Register(u32);

impl Function for Register {
    fn read(&mut self, access: Access) -> Result<u64, Fault> {
        if access != DATA {
            return Err(Fault::Rejected);
        }
        Ok(self.0.into())
    }

    fn write(&mut self, access: Access, value: u64) -> Result<(), Fault> {
        if access != DATA {
            return Err(Fault::Rejected);
        }
        self.0 = value.try_into().map_err(|_| Fault::Rejected)?;
        Ok(())
    }

    fn reset_idle(&mut self) -> Result<(), Fault> {
        self.0 = 0;
        Ok(())
    }
}

fn open(profile: &[u8]) -> Option<Model<Endpoint>> {
    if profile != b"register" {
        return None;
    }
    let mut device = Device::new().ok()?;
    let resources = Resources::new().bar(Bar::memory32(0, 4096));
    device.add_function(resources, |_| Register::default())?;
    device.bind()
}

hw_model_pipeline_ffi::export_model!(Endpoint, open);

#[test]
fn only_the_declared_register_changes_state() {
    assert!(open(b"register").is_some());
    let mut reg = Register::default();
    reg.write(DATA, 7).unwrap();
    assert_eq!(
        reg.write(Access { offset: 4, ..DATA }, 8),
        Err(Fault::Rejected)
    );
    assert_eq!(reg.read(DATA), Ok(7));
    reg.reset_idle().unwrap();
    assert_eq!(reg.read(DATA), Ok(0));
}
