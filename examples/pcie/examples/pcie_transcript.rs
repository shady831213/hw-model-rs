//! Replay a real QEMU callback transcript without QEMU, FFI or a C adapter.
use hw_model_pipeline_ffi::Handler;
use hw_model_pipeline_ffi::Session;
use hw_model_qemu_pcie::{DmaFault, Fault, Input};
use pcie::pattern_device::pattern_device;
use std::{env, error::Error, fs};

const HEADER: &str =
    "kind size offset value token dma_failed status read dma_address dma_size dma_token bar";

fn verify(profile: &str, transcript: &str) -> Result<usize, Box<dyn Error>> {
    match profile {
        "pattern" => replay(
            Session::new(
                pattern_device(),
                std::num::NonZeroUsize::new(1024).ok_or("zero step limit")?,
            ),
            transcript,
        ),
        _ => Err("unknown model profile".into()),
    }
}

fn replay<M: Handler<Event = Input, Reply = hw_model_qemu_pcie::Output>>(
    mut session: Session<M>,
    transcript: &str,
) -> Result<usize, Box<dyn Error>> {
    let mut lines = transcript.lines();
    if !lines
        .next()
        .is_some_and(|line| line.split_whitespace().eq(HEADER.split_whitespace()))
    {
        return Err("unexpected transcript header".into());
    }
    let mut count = 0;
    for (i, line) in lines.enumerate() {
        let fields = line
            .split_whitespace()
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()?;
        let &[
            kind,
            size,
            offset,
            value,
            token,
            failed,
            status,
            read,
            address,
            length,
            dma_token,
            bar,
        ] = fields.as_slice()
        else {
            return Err(format!("row {}: expected twelve fields", i + 2).into());
        };
        let size = u32::try_from(size)?;
        let bar = u8::try_from(bar)?;
        if bar >= 6 || (kind > 2 && bar != 0) {
            return Err(format!("row {}: invalid BAR {bar} for event {kind}", i + 2).into());
        }
        let input = match kind {
            1 => Input::Read { bar, offset, size },
            2 => Input::Write {
                bar,
                offset,
                size,
                value,
            },
            3 => Input::DmaDone {
                token,
                result: match failed {
                    0 => Ok(value),
                    1 => Err(DmaFault),
                    _ => return Err("bad DMA result".into()),
                },
            },
            4 => Input::IdleReset,
            _ => return Err("unknown input kind".into()),
        };
        let observed = match session.call(input) {
            Ok(out) => {
                let (address, length, tag) = out
                    .dma
                    .map_or((0, 0, 0), |d| (d.address, u64::from(d.size), d.token));
                [0, out.value, address, length, tag]
            }
            Err(Fault::Rejected) => [1, 0, 0, 0, 0],
            Err(Fault::Fatal) => [2, 0, 0, 0, 0],
        };
        let expected = [status, read, address, length, dma_token];
        if observed != expected {
            return Err(format!(
                "row {}: {input:?}: QEMU {expected:?}, Rust {observed:?}",
                i + 2
            )
            .into());
        }
        count += 1;
    }
    if count == 0 {
        return Err("empty transcript".into());
    }
    Ok(count)
}
fn main() -> Result<(), Box<dyn Error>> {
    let [profile, path] = env::args()
        .skip(1)
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_: Vec<_>| "usage: pcie_transcript PROFILE SESSION.tsv")?;
    let count = verify(&profile, &fs::read_to_string(&path)?)?;
    println!("{profile}: {count} callbacks match ({path})");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_spurious_and_changed_effects_cannot_match() {
        // A single START publishes the first real X read, not a per-tag submit.
        let row = "2 8 0 1 0 0 0 0 1638456 8 1 0";
        let run = |r: &str| verify("pattern", &format!("{HEADER}\n{r}"));
        assert_eq!(run(row).unwrap(), 1);
        assert!(run("").is_err());
        assert!(run(&row.replace("1638456 8 1", "0 0 0")).is_err());
        assert!(run(&row.replace("1638456", "1638464")).is_err());
        assert!(run(&row.replacen("2 8 0", "2 8 8", 1)).is_err());
        let (transaction, _) = row.rsplit_once(' ').unwrap();
        assert!(run(&format!("{transaction} 2")).is_err());
    }
}
