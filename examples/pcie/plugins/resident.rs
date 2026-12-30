//! BAR0 controls a resident node. No callback waits on a remote read.
#![forbid(unsafe_code)]
use hw_model_pipeline::{
    StepOutcome::{Complete, InProgress},
    stage_fn,
};
use hw_model_pipeline_ffi::{Fault, Model, Session};
use hw_model_qemu_pcie::{Input, Output, Pcie};
use std::num::NonZeroUsize;
use transaction_model::host::{Backend, Host};

fn access(host: &mut Host, event: Input) -> Result<u64, Fault> {
    match event {
        Input::Write {
            bar: 0,
            offset: 0,
            size: 8,
            value,
        } => {
            host.start(value).map_err(|_| Fault::Rejected)?;
            Ok(0)
        }
        Input::Read {
            bar: 0,
            size: 8,
            offset,
        } => {
            let v = match host.snapshot() {
                Ok(s) => s,
                Err(_) if offset == 8 => return Ok(3),
                Err(_) => return Err(Fault::Rejected),
            };
            match offset {
                8 => Ok(if v.busy {
                    1
                } else if v.completed > 0 {
                    2
                } else {
                    0
                }),
                16 => Ok(v.completed),
                24 => Ok(v.local),
                32 => Ok(v.remote),
                40 => Ok(v.inbox),
                48 => Ok(v.served),
                _ => Err(Fault::Rejected),
            }
        }
        _ => Err(Fault::Rejected),
    }
}

fn open(profile: &[u8]) -> Option<Model<Pcie>> {
    let mut host = Host::open(std::str::from_utf8(profile).ok()?, Backend::Local).ok()?;
    let bar0 = stage_fn(move |(): &mut (), input: &mut Option<Input>| {
        let Some(event) = input.take() else {
            return InProgress;
        };
        Complete(access(&mut host, event).map(|value| Output { value, dma: None }))
    });
    Some(Model::new(
        Pcie::memory_bars(&[(0, 4096)])?,
        Session::new(bar0, NonZeroUsize::MIN),
    ))
}

hw_model_pipeline_ffi::export_model!(Pcie, open);
