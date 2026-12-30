#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
pub mod endpoint;
mod wire;
pub use hw_model_pipeline_ffi::Fault;
pub use wire::Pcie;

/// Host event in the basic MMIO and DMA-read binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// Read a BAR register.
    Read {
        /// Starting BAR slot number.
        bar: u8,
        /// Byte offset within the BAR.
        offset: u64,
        /// Transfer length in bytes.
        size: u32,
    },
    /// Write a BAR register.
    Write {
        /// Starting BAR slot number.
        bar: u8,
        /// Byte offset within the BAR.
        offset: u64,
        /// Transfer length in bytes.
        size: u32,
        /// Little-endian MMIO value.
        value: u64,
    },
    /// Deliver one outstanding DMA read result.
    DmaDone {
        /// Opaque identifier chosen by the issuing function.
        token: u64,
        /// Value read or a host memory fault.
        result: Result<u64, DmaFault>,
    },
    /// Reset the device only when idle.
    IdleReset,
}

/// The requested scalar DMA read failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaFault;

/// A scalar bus-master read in the basic binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaRead {
    /// Opaque identifier chosen by the issuing function.
    pub token: u64,
    /// Bus-master address for this function.
    pub address: u64,
    /// Transfer length in bytes.
    pub size: u32,
}

/// Synchronous reply in the basic binding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// Little-endian MMIO value.
    pub value: u64,
    /// Optional DMA read for the host to execute.
    pub dma: Option<DmaRead>,
}

/// Read an unaligned native-endian header field without assuming C alignment.
fn field<const N: usize>(record: &[u8], offset: usize) -> Option<[u8; N]> {
    record.get(offset..)?.first_chunk().copied()
}
