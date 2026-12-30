# PCIe system plugins

Each plugin exports a single shared library. Run from the workspace root.
The Rust tests drive the pattern directly and also check transcript replay.

```sh
cargo test --locked -p pcie
cargo build --locked -p pcie --examples
cargo build --locked -p transaction-model --features host --bin resident-host
```

Libraries appear in `target/debug/examples/`. For optimized plugins add
`--profile plugin-release` and look in `target/plugin-release/examples/`.
Use the [QEMU adapter](../../crates/hw-model-qemu-pcie/) from this checkout.
For a smaller first example, see the [register](../../crates/hw-model-qemu-pcie/examples/register_device.rs).

| Library | Binding | Profile | What to observe |
| --- | --- | --- | --- |
| [libpattern_model.so](plugins/pattern.rs) | `pcie-mmio-dma-read` | `pattern` | One doorbell starts both generators. Each external read returns control to the host. |
| [libresident_qemu.so](plugins/resident.rs) | `pcie-mmio-dma-read` | `listen:PATH` or `connect:PATH` | A worker continues serving the peer between MMIO calls. |
| [libinbox_qemu.so](plugins/inbox.rs) | `pcie-endpoint-v2` | One socket profile per function, separated by a vertical bar | A remote write reaches guest memory and raises MSI-X. |

## Follow a pattern through DMA

Populate each [guest word](../transaction-model/src/pattern/memory.rs) for
tags 7, 9 and 21 with `expected_word(address)`. Enable PCI memory space
and bus mastering. Write 1 to BAR 0 offset 0 using an eight-byte access.
[X](src/pattern_device/dma.rs) issues a tagged DMA read and waits for feedback.
Y replies locally. Read offset 8 for status. The [controller](src/pattern_device.rs)
reports 2 once both generators have collected all replies. Offsets 16, 24 and
32 then report one run and three retirements per source.

[The tests](tests/pcie_pattern.rs) supply feedback directly. To compare with
an observed event log, run `cargo run --locked -p pcie --example pcie_transcript -- pattern SESSION.tsv`.
The [replayer](examples/pcie_transcript.rs) defines the header and checks each
callback result and DMA request.

## Connect a resident peer

Start a listener before the matching connector. Give each pair its own Unix
socket path. The [native host](../transaction-model/src/bin/resident-host.rs)
can serve either role. The resident plugin uses BAR 0 offset 0 for the seed
and offset 8 for status. The [node](../transaction-model/src/node/mod.rs)
can service its peer even when the guest has never written a seed.

For the inbox plugin, register an aligned guest bus address with an eight-byte
write at BAR 5 offset 0 before the peer sends traffic. The worker publishes
memory requests and signals its function's notifier. QEMU drains commands
and returns completions. A function reset invalidates the registration.
The `hold:` prefix deliberately delays completion acceptance for retry tests.
