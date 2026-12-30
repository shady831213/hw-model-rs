use super::{DmaFault, Input, Output, field};
use hw_model_pipeline_ffi::Binding;

/// Same-process C records. Decode bytes instead of borrowing an aligned C
/// struct; callers need not align the byte buffers. Integers use native order.
#[derive(Debug)]
pub struct Pcie;

const BARS: usize = 6;
impl Pcie {
    /// Declare (BAR number, aperture bytes) pairs. Omitted slots stay absent.
    /// The host independently validates these resources before registering BARs.
    pub fn memory_bars(bars: &[(u8, u64)]) -> Option<[u8; 8 * BARS]> {
        if bars.is_empty() {
            return None;
        }
        let mut sizes = [0u64; BARS];
        for &(number, bytes) in bars {
            let slot = sizes.get_mut(usize::from(number))?;
            if *slot != 0
                || !(16..=u64::from(u32::MAX)).contains(&bytes)
                || !bytes.is_power_of_two()
            {
                return None;
            }
            *slot = bytes;
        }
        let mut encoded = [0; 8 * BARS];
        for (out, size) in encoded.chunks_exact_mut(8).zip(sizes) {
            out.copy_from_slice(&size.to_ne_bytes());
        }
        Some(encoded)
    }
}
impl Binding for Pcie {
    const ID: &'static str = "pcie-mmio-dma-read";
    const MAX_RESOURCES: usize = 8 * BARS;
    const MAX_REPLY: usize = 32;
    type Resources = [u8; 8 * BARS];
    type Event = Input;
    type Reply = Output;
    type EncodedReply = [u8; 32];
    fn decode(bytes: &[u8]) -> Option<Input> {
        let record: &[u8; 40] = bytes.try_into().ok()?;
        let bar = u8::try_from(u32::from_ne_bytes(field(record, 36)?)).ok()?;
        Some(match (u32::from_ne_bytes(field(record, 0)?), bar) {
            (1, 0..=5) => Input::Read {
                bar,
                offset: u64::from_ne_bytes(field(record, 8)?),
                size: u32::from_ne_bytes(field(record, 4)?),
            },
            (2, 0..=5) => Input::Write {
                bar,
                offset: u64::from_ne_bytes(field(record, 8)?),
                size: u32::from_ne_bytes(field(record, 4)?),
                value: u64::from_ne_bytes(field(record, 16)?),
            },
            (3, 0) => Input::DmaDone {
                token: u64::from_ne_bytes(field(record, 24)?),
                result: match u32::from_ne_bytes(field(record, 32)?) {
                    0 => Ok(u64::from_ne_bytes(field(record, 16)?)),
                    1 => Err(DmaFault),
                    _ => return None,
                },
            },
            (4, 0) => Input::IdleReset,
            _ => return None,
        })
    }

    fn encode(reply: Output) -> Option<Self::EncodedReply> {
        let mut out = [0; 32];
        out[..8].copy_from_slice(&reply.value.to_ne_bytes());
        if let Some(read) = reply.dma {
            if !(1..=8).contains(&read.size) {
                return None;
            }
            out[8..16].copy_from_slice(&read.address.to_ne_bytes());
            out[16..24].copy_from_slice(&read.token.to_ne_bytes());
            out[24..28].copy_from_slice(&read.size.to_ne_bytes());
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DmaRead;
    #[test]
    fn sparse_bar_declarations_keep_slot_numbers_and_reject_invalid_layouts() {
        let layout = Pcie::memory_bars(&[(5, 1 << 31), (0, 16), (2, 8192)]).unwrap();
        let slots = layout
            .chunks_exact(8)
            .map(|v| u64::from_ne_bytes(v.try_into().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(slots, [16, 0, 8192, 0, 0, 1 << 31]);
        for invalid in [
            &[][..],
            &[(6, 4096)],
            &[(1, 0)],
            &[(1, 8)],
            &[(1, 24)],
            &[(2, 1 << 32)],
            &[(1, 16), (1, 32)],
        ] {
            assert!(Pcie::memory_bars(invalid).is_none());
        }
    }

    #[test]
    fn mmio_preserves_bar_identity_and_dma_cannot_claim_a_bar() {
        let mut e = [0; 40];
        for kind in [1u32, 2] {
            e[..4].copy_from_slice(&kind.to_ne_bytes());
            for bar in [0u32, 2, 5, 6, 256] {
                e[36..].copy_from_slice(&bar.to_ne_bytes());
                let got = match Pcie::decode(&e) {
                    Some(Input::Read { bar, .. } | Input::Write { bar, .. }) => {
                        Some(u32::from(bar))
                    }
                    None => None,
                    other => panic!("expected MMIO: {other:?}"),
                };
                assert_eq!(got, (bar < 6).then_some(bar));
            }
        }
        for kind in [3u32, 4] {
            e[..4].copy_from_slice(&kind.to_ne_bytes());
            e[36..].copy_from_slice(&1u32.to_ne_bytes());
            assert!(Pcie::decode(&e).is_none());
        }
    }
    #[test]
    fn reserved_fields_lengths_and_dma_encoding_are_checked() {
        let mut e = [0; 40];
        e[..4].copy_from_slice(&4u32.to_ne_bytes());
        assert_eq!(Pcie::decode(&e), Some(Input::IdleReset));
        assert_eq!(Pcie::decode(&e[..39]), None);
        e[39] = 1;
        assert_eq!(Pcie::decode(&e), None);
        for size in [0, 1, 8, 9] {
            assert_eq!(
                Pcie::encode(Output {
                    value: 42,
                    dma: Some(DmaRead {
                        address: 88,
                        token: 7,
                        size
                    })
                })
                .is_some(),
                (1..=8).contains(&size)
            );
        }
    }
}
