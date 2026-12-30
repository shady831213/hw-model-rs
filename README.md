# hw-model-rs

Rust libraries for writing hardware models and the software that drives them.
The following crates have independent crates.io releases.

| Crate | Use it to |
| --- | --- |
| [hw-model-pipeline](crates/hw-model-pipeline) | Connect stages with channels and drive hardware models. |
| [hw-model-io](crates/hw-model-io) | Model memory and register access, shared byte storage and allocation. |
| [hw-model-irq](crates/hw-model-irq) | Deliver and claim interrupts, with optional Tokio integration. |
| [hw-model-swenv](crates/hw-model-swenv) | Run software programs and interrupt handlers against modeled hardware. |
| [hw-model-schema](crates/hw-model-schema) | Declare records and register maps, and generate C, Veryl, SystemVerilog and UVM interfaces. |
| [hw-model-schema-macros](crates/hw-model-schema-macros) | Implement the procedural macros re-exported by the schema library. |

## Experimental host libraries

These three workspace members have `publish = false`. Pin one Git revision
for all three and use matching C headers and sources.

| Crate | Use it to |
| --- | --- |
| [hw-model-host-io](crates/hw-model-host-io) | Keep pending requests and partial frames across cancelled Tokio waits. |
| [hw-model-pipeline-ffi](crates/hw-model-pipeline-ffi) | Load a trusted Rust plugin from a C host and dispatch bounded events. |
| [hw-model-qemu-pcie](crates/hw-model-qemu-pcie) | Bind a plugin to a Linux QEMU PCI endpoint. |

When a consumer already uses the registry release of pipeline, put the
following patch in the consumer workspace root. This ensures its stages
and the Git FFI adapter use the same trait definitions.

```toml
[patch."https://github.com/shady831213/hw-model-rs"]
hw-model-pipeline = "=0.5.1"
```

The individual READMEs include usage examples. The libraries originated in
[PDMA](https://github.com/shady831213/pdma). Sources through the
[migration checkpoint](https://github.com/shady831213/pdma/tree/3b6aa98f8a2e8eab39a024344178b93fd5fa687a/model/modeling/crates)
and [earlier release records](https://github.com/shady831213/pdma/blob/3b6aa98f8a2e8eab39a024344178b93fd5fa687a/model/modeling/docs/publishing.md)
remain available there.

## Examples

Run `cargo run --locked -p hw-model-pipeline --example channel` to see each
send complete before the accumulator changes. The [example guide](examples/)
traces the ticks and links to the sync and async transaction models, host
I/O, C loader and PCIe plugins. The two system examples stay unpublished.

## Development

The workspace uses Rust 2024 and supports Rust 1.96. Run the compile-fail suite
on 1.96.0 with the standard-library sources installed because its fixtures
compare compiler diagnostics, including excerpts from those sources.

```sh
rustup component add --toolchain 1.96.0 rust-src
RUSTUP_TOOLCHAIN=1.96.0 python3 tools/check-dependencies.py
cargo +1.96.0 fmt --all -- --check
cargo +1.96.0 test --workspace --locked
cargo +1.96.0 test --workspace --all-features --locked
bash crates/hw-model-pipeline-ffi/tests/c/run.sh
cargo +1.96.0 clippy --workspace --all-targets --all-features --locked -- -D warnings
RUSTDOCFLAGS='-D warnings -D missing_docs' cargo +1.96.0 doc --workspace --all-features --locked --no-deps
```

The FFI member permits unsafe code only inside its C boundary. Other members
retain the workspace prohibition. The Linux C smoke test requires a C11
compiler and libdl. Running the Rust tests does not require a QEMU build.

Workspace libraries use versioned sibling paths so a checkout tests its own
sources together. Cargo packages resolve siblings through crates.io. The
standalone consumers under each crate's `tests/fixtures` have their own manifests
and lockfiles and exercise the registry releases. Run
`RUSTUP_TOOLCHAIN=1.96.0 python3 tools/test-consumers.py` to verify their package
sources, run their tests and execute the release-mode binaries.

## Publishing

Review and test a clean commit. Use `cargo +1.96.0 package --workspace --exclude hw-model-host-io --exclude hw-model-pipeline-ffi --exclude hw-model-qemu-pcie --exclude transaction-model --exclude pcie --locked --all-features` to verify the
release archives, and inspect the normalized manifests and included files.
Publish changed prerequisites before dependents. The schema library pins its
macro crate exactly, and the software environment depends on IO and IRQ.
Compare uploaded checksums with the reviewed archives, update the downstream
fixture lockfiles and exercise them against the published releases.

## License

MIT OR Apache-2.0. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
