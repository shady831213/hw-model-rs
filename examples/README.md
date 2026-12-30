# Runnable examples

Use a Linux checkout of this repository and run the commands from its root.
Rust 1.96.0 runs all of the following examples and tests without a simulator.
The two packages in this directory are unpublished workspace members.

## Start with one device

```sh
cargo run --locked -p hw-model-pipeline --example channel
```

[The accumulator](../crates/hw-model-pipeline/examples/channel.rs) accepts
two additions, 3 and 4. Each send is a finite operation. The same device
lives through both calls. These rows show the first call.

| Tick | Sender | Receiver and adder | Observed sum |
| --- | --- | --- | --- |
| 1 | Still owns 3 | Posts a receive credit | 0 |
| 2 | Transfers 3 and finishes | Collects 3 into the edge inside `then` | 0 |
| 3 | Already finished | Consumes the saved 3 | 3 |

Repeat with 4 and the visible sum progresses through 3, 3, 7. A receiver
can consume its credit and return `InProgress`. Keep the resident device
across ticks to retain that state. Each `on` projection borrows just the
accumulator for the visit. The observer runs second in `and`, so it sees the
addition in the same tick. Rebuilding the temporary wiring preserves both devices.

## Choose the next example

| Question | Source | Command after `cargo run --locked` |
| --- | --- | --- |
| Who holds a value between two steps? | [Two stages](../crates/hw-model-pipeline/examples/two_stage.rs) | `-p hw-model-pipeline --example two_stage` |
| Can a ready lane move before a slow lane contributes? | [Finite fan](../crates/hw-model-pipeline/examples/finite_batch.rs) | `-p hw-model-pipeline --example finite_batch` |
| How can a host join two replies under backpressure? | [Join and publish](../crates/hw-model-pipeline/examples/group_then.rs) | `-p hw-model-pipeline --example group_then` |
| When may a worker take the next request? | [Service](../crates/hw-model-host-io/examples/service.rs) | `-p hw-model-host-io --example service` |
| What if a frame exceeds the pipe capacity? | [Framing](../crates/hw-model-host-io/examples/framed.rs) | `-p hw-model-host-io --example framed` |
| How does the same fabric run under two executors? | [Sync](transaction-model/examples/transactions.rs) and [async](transaction-model/examples/transactions_async.rs) | `-p transaction-model --example transactions` or `-p transaction-model --example transactions_async` |
| How does a DMA engine retire a reply while blocked on send? | [Duplex DMA](transaction-model/examples/duplex.rs) | `-p transaction-model --example duplex` |
| Can an idle peer still serve a remote read? | [Two nodes](transaction-model/examples/dual_node.rs) | `-p transaction-model --example dual_node` |

[Transaction models](transaction-model/) explains the hardware, the host
termination conditions and the tests that check backpressure and cancellation.

## Cross the host boundary

Start with the [accumulator plugin](../crates/hw-model-pipeline-ffi/examples/accumulator.rs)
and its C loader. Then build a [register](../crates/hw-model-qemu-pcie/examples/register_device.rs)
and a [DMA reader](../crates/hw-model-qemu-pcie/examples/dma_device.rs).
The [system plugins](pcie/) reuse the transaction models across callbacks.

```sh
bash crates/hw-model-pipeline-ffi/tests/c/run.sh
cargo test --locked -p hw-model-qemu-pcie --examples
cargo build --locked --examples -p hw-model-qemu-pcie -p pcie
```

The first command needs a C11 compiler and libdl. To load a plugin in QEMU,
follow the [adapter build instructions](../crates/hw-model-qemu-pcie/#build-the-host).
Use `--profile plugin-release` for optimized plugins so the FFI boundary can
catch unwinding panics.
