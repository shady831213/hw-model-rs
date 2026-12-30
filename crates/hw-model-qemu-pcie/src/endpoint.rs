//! One PCI device with independent MMIO and requester ports per function.
//!
//! Implement [`Function`], declare [`Resources`], bind a [Device], then export [`Endpoint`]
//! with [`hw_model_pipeline_ffi::export_model!`]. All callbacks must return
//! without waiting for future QEMU work. The adapter never clocks the model.

mod device;
mod resources;
#[cfg(test)]
mod tests;
mod wire;
use super::Fault;
pub use device::{Device, Notifier};
pub use resources::{Bar, Resources};

/// Maximum bytes per host access. The function can set lower limits.
pub const MAX_TRANSFER: u32 = 4096;

/// A BAR-relative memory access. Size is in bytes, data is little-endian.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Access {
    /// Starting BAR slot number.
    pub bar: u8,
    /// Byte offset within the BAR.
    pub offset: u64,
    /// Transfer length in bytes.
    pub size: u32,
}

/// DMA addresses are untranslated addresses in this function's bus-master
/// address space. A token belongs to the issuing model.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// Request a host memory read.
    Read {
        /// Opaque identifier chosen by the issuing function.
        token: u64,
        /// Bus-master address for this function.
        address: u64,
        /// Transfer length in bytes.
        size: u32,
    },
    /// Write bytes to host memory.
    Write {
        /// Opaque identifier chosen by the issuing function.
        token: u64,
        /// Bus-master address for this function.
        address: u64,
        /// Bytes in increasing address order.
        data: Vec<u8>,
    },
    /// Signal one interrupt vector.
    Msix {
        /// MSI-X vector index.
        vector: u16,
    },
}

/// The original nonzero QEMU `MemTxResult` bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryError(pub u32);

/// A host operation has finished. Write feedback carries no `PCIe` ordering
/// or visibility guarantee. Only successful reads carry data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completion<'a> {
    /// Report a read result.
    Read {
        /// Opaque identifier chosen by the issuing function.
        token: u64,
        /// Transfer length in bytes.
        size: u32,
        /// Returned bytes or the original memory error.
        result: Result<&'a [u8], MemoryError>,
    },
    /// Report a write result.
    Write {
        /// Opaque identifier chosen by the issuing function.
        token: u64,
        /// Transfer length in bytes.
        size: u32,
        /// Host write status. Success alone does not establish remote visibility.
        result: Result<(), MemoryError>,
    },
}

/// Retry retains the exact result at the host. No bus operation is repeated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Acceptance {
    /// The model consumed the result.
    Accepted,
    /// The host must retain the result until notified.
    Retry,
}

/// Optional synchronous Function Level Reset (FLR). Both callbacks run
/// with this function closed to MMIO and requester traffic.
pub trait FunctionReset {
    /// Quiesce producers, cancel unissued work and retire any already
    /// executed bus operation. Its original result is delivered here once,
    /// even if normal completion previously returned Retry. Suppress old
    /// interrupts. Return only when controller cleanup can proceed.
    fn reset(&mut self, issued: Option<Completion<'_>>) -> Result<(), Fault>;

    /// The controller has cleared PCI configuration and MSI-X state.
    /// Restart producers here if needed. Guest-owned mappings must be
    /// registered again before the model can reuse them.
    fn release(&mut self) -> Result<(), Fault> {
        Ok(())
    }
}

/// Device-facing contract. MMIO is synchronous. A target-only function can
/// leave the requester methods at their defaults. No internal queue is required.
pub trait Function {
    /// Complete one synchronous BAR read.
    fn read(&mut self, access: Access) -> Result<u64, Fault>;
    /// Apply one synchronous BAR write.
    fn write(&mut self, access: Access, value: u64) -> Result<(), Fault>;

    /// Transfer execution rights once. After None the host parks this
    /// function. Publish new work before calling [`Notifier::notify`].
    fn take_command(&mut self) -> Result<Option<Command>, Fault> {
        Ok(None)
    }

    /// Retry only before accepting this result. Its acceptance must not
    /// depend on the next command being collected. After Retry, call
    /// [`Notifier::notify`] when the result can be accepted.
    fn complete(&mut self, _completion: Completion<'_>) -> Result<Acceptance, Fault> {
        Err(Fault::Fatal)
    }

    /// Opt in to FLR by returning Some(self) for the session lifetime.
    /// Capability discovery must be side-effect free.
    fn flr(&mut self) -> Option<&mut dyn FunctionReset> {
        None
    }

    /// Reset only if all model-owned work is idle, otherwise reject.
    /// A system reset cannot be deferred by the QEMU adapter.
    fn reset_idle(&mut self) -> Result<(), Fault>;
}

/// The `pcie-endpoint-v2` binding. One host memory operation per function
/// may be outstanding. Construct the model with [`Device::bind`].
#[derive(Debug)]
pub struct Endpoint;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pending {
    /// Opaque identifier chosen by the issuing function.
    token: u64,
    /// Transfer length in bytes.
    size: u32,
    write: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Idle,
    Issued(Pending),
    // Only the exact saved result may cross this boundary.
    Draining(Pending),
    // Application cleanup finished. Wait for controller release.
    Held,
}

struct Adapter {
    generation: u32,
    function: Box<dyn Function>,
    resources: Resources,
    state: State,
}

impl Adapter {
    fn take(&mut self) -> Result<wire::Reply, Fault> {
        let Some(command) = self.function.take_command()? else {
            return Ok(wire::Reply::Empty);
        };
        // The model has handed off the command. A contract violation is fatal.
        let (token, address, size, write) = match &command {
            Command::Read {
                token,
                address,
                size,
            } => (*token, *address, *size, false),
            Command::Write {
                token,
                address,
                data,
            } => (
                *token,
                *address,
                u32::try_from(data.len()).map_err(|_| Fault::Fatal)?,
                true,
            ),
            Command::Msix { vector } => {
                return if *vector < self.resources.vectors() {
                    Ok(wire::Reply::Command(command))
                } else {
                    Err(Fault::Fatal)
                };
            }
        };
        let limit = if write {
            self.resources.write_max
        } else {
            self.resources.read_max
        };
        if size == 0 || size > limit || address.checked_add(u64::from(size - 1)).is_none() {
            return Err(Fault::Fatal);
        }
        self.state = State::Issued(Pending { token, size, write });
        Ok(wire::Reply::Command(command))
    }

    fn finish_reset(&mut self, issued: Option<Completion<'_>>) -> Result<(), Fault> {
        self.function.flr().ok_or(Fault::Rejected)?.reset(issued)?;
        self.state = State::Held;
        Ok(())
    }

    fn handle(&mut self, event: wire::Event) -> Result<wire::Reply, Fault> {
        use State::{Draining, Held, Idle, Issued};
        use wire::{Event, Reply};

        match (self.state, event) {
            (Idle | Issued(_), Event::Access(a, value)) => {
                if !self.resources.contains(a.bar, a.offset, a.size) {
                    return Err(Fault::Rejected);
                }
                if let Some(value) = value {
                    self.function.write(a, value)?;
                } else {
                    return self.function.read(a).map(Reply::Value);
                }
            }
            (Idle, Event::Take) => return self.take(),
            (
                Issued(expected) | Draining(expected),
                Event::Done {
                    token,
                    size,
                    write,
                    status,
                    data,
                },
            ) if expected == (Pending { token, size, write }) => {
                let result = if status == 0 {
                    Ok(())
                } else {
                    Err(MemoryError(status))
                };
                let completion = if write {
                    Completion::Write {
                        token,
                        size,
                        result,
                    }
                } else {
                    Completion::Read {
                        token,
                        size,
                        result: result.map(|()| data.as_slice()),
                    }
                };
                if matches!(self.state, Draining(_)) {
                    self.finish_reset(Some(completion))?;
                } else {
                    if self.function.complete(completion)? == Acceptance::Retry {
                        return Ok(Reply::Retry);
                    }
                    self.state = Idle;
                }
            }
            (Idle, Event::Reset) => {
                let next = self.generation.checked_add(1).ok_or(Fault::Fatal)?;
                self.function.reset_idle()?;
                self.generation = next;
            }
            (Idle, Event::FlrBegin) => self.finish_reset(None)?,
            (Issued(pending), Event::FlrBegin) if self.function.flr().is_some() => {
                self.state = Draining(pending);
                return Ok(Reply::Drain);
            }
            (Held, Event::FlrRelease) => {
                let next = self.generation.checked_add(1).ok_or(Fault::Fatal)?;
                self.function.flr().ok_or(Fault::Fatal)?.release()?;
                self.generation = next;
                self.state = Idle;
            }
            _ => return Err(Fault::Rejected),
        }
        Ok(Reply::Ack)
    }
}
