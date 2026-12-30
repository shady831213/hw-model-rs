use super::MAX_TRANSFER;

/// One memory aperture. A 64-bit BAR also consumes the following slot.
#[derive(Clone, Copy, Debug)]
pub struct Bar {
    index: u8,
    size: u64,
    wide: bool,
    prefetchable: bool,
}

impl Bar {
    /// Describe one 32-bit memory BAR.
    pub const fn memory32(index: u8, size: u64) -> Self {
        Self {
            index,
            size,
            wide: false,
            prefetchable: false,
        }
    }

    /// Describe a 64-bit memory BAR occupying two slots.
    pub const fn memory64(index: u8, size: u64) -> Self {
        Self {
            wide: true,
            ..Self::memory32(index, size)
        }
    }

    /// Mark this memory range as safe to prefetch.
    #[must_use]
    pub const fn prefetchable(mut self) -> Self {
        self.prefetchable = true;
        self
    }
}

/// Static requirements for one PCI function. Zero disables a DMA direction.
/// MSI-X uses its own BAR, including the table and pending-bit array.
#[derive(Default, Debug, Clone)]
pub struct Resources {
    bars: Vec<Bar>,
    msix: Option<(u8, u16)>,
    pub(super) read_max: u32,
    pub(super) write_max: u32,
}

impl Resources {
    /// Start with no BARs, interrupts or DMA access.
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    /// Add an aperture. The device validates the full layout on registration.
    pub fn bar(mut self, bar: Bar) -> Self {
        self.bars.push(bar);
        self
    }

    #[must_use]
    /// Reserve an exclusive BAR for the MSI-X table and pending bits.
    pub const fn msix(mut self, bar: u8, vectors: u16) -> Self {
        self.msix = Some((bar, vectors));
        self
    }

    #[must_use]
    /// Set the maximum transfer length per direction. Zero disables a direction.
    pub const fn dma(mut self, max_read: u32, max_write: u32) -> Self {
        self.read_max = max_read;
        self.write_max = max_write;
        self
    }

    pub(super) fn vectors(&self) -> u16 {
        self.msix.map_or(0, |(_, n)| n)
    }

    pub(super) fn contains(&self, index: u8, offset: u64, size: u32) -> bool {
        self.bars.iter().any(|bar| {
            bar.index == index
                && offset
                    .checked_add(size.into())
                    .is_some_and(|end| end <= bar.size)
        })
    }

    /// Native layout of `HmpPcieResources`. Validate before opening the session.
    pub(super) fn encode(&self) -> Option<[u8; 88]> {
        if self.read_max > MAX_TRANSFER || self.write_max > MAX_TRANSFER {
            return None;
        }
        let mut bytes = [0; 88];
        let mut occupied = [false; 6];
        if let Some((bar, count)) = self.msix {
            if !(1..=2048).contains(&count) {
                return None;
            }
            *occupied.get_mut(usize::from(bar))? = true;
            bytes[72..76].copy_from_slice(&u32::from(bar).to_ne_bytes());
            bytes[76..80].copy_from_slice(&u32::from(count).to_ne_bytes());
        }
        for &Bar {
            index,
            size,
            wide,
            prefetchable,
        } in &self.bars
        {
            let i = usize::from(index);
            let slots = occupied.get_mut(i..=i + usize::from(wide))?;
            if slots.contains(&true)
                || size < 16
                || !size.is_power_of_two()
                || (!wide && size > u64::from(u32::MAX))
            {
                return None;
            }
            slots.fill(true);
            let flags = u32::from(wide) | (u32::from(prefetchable) << 1);
            bytes
                .get_mut(8 * i..8 * i + 8)?
                .copy_from_slice(&size.to_ne_bytes());
            bytes
                .get_mut(48 + 4 * i..52 + 4 * i)?
                .copy_from_slice(&flags.to_ne_bytes());
        }
        bytes[80..84].copy_from_slice(&self.read_max.to_ne_bytes());
        bytes[84..88].copy_from_slice(&self.write_max.to_ne_bytes());
        Some(bytes)
    }
}
