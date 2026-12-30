//! Export the fixed pattern as a scalar MMIO and DMA plugin.
use hw_model_pipeline_ffi::{Model, Session};
use hw_model_qemu_pcie::Pcie;
use pcie::pattern_device::{BAR_BYTES, pattern_device};
use std::num::NonZeroUsize;

fn open(profile: &[u8]) -> Option<Model<Pcie>> {
    // Maximum internal visits per call, not simulated hardware time.
    if profile != b"pattern" {
        return None;
    }
    Some(Model::new(
        Pcie::memory_bars(&[(0, BAR_BYTES)])?,
        Session::new(pattern_device(), NonZeroUsize::new(1024)?),
    ))
}

hw_model_pipeline_ffi::export_model!(Pcie, open);
