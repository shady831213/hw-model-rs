# hw-model-rs

Rust libraries for writing hardware models and the software that drives them.
Each library has its own crates.io release and can be used independently.

| Crate | Use it to |
| --- | --- |
| [hw-model-pipeline](crates/hw-model-pipeline) | Compose hardware stages and drive their execution. |
| [hw-model-io](crates/hw-model-io) | Model memory and register access, shared byte storage and allocation. |
| [hw-model-irq](crates/hw-model-irq) | Deliver and claim interrupts, with optional Tokio integration. |
| [hw-model-swenv](crates/hw-model-swenv) | Run software programs and interrupt handlers against modeled hardware. |
| [hw-model-schema](crates/hw-model-schema) | Declare records and register maps, and generate C, Veryl, SystemVerilog and UVM interfaces. |
| [hw-model-schema-macros](crates/hw-model-schema-macros) | Implement the procedural macros re-exported by the schema library. |

The individual READMEs include usage examples. The libraries originated in
[PDMA](https://github.com/shady831213/pdma). Sources through the
[migration checkpoint](https://github.com/shady831213/pdma/tree/3b6aa98f8a2e8eab39a024344178b93fd5fa687a/model/modeling/crates)
and [earlier release records](https://github.com/shady831213/pdma/blob/3b6aa98f8a2e8eab39a024344178b93fd5fa687a/model/modeling/docs/publishing.md)
remain available there.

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
cargo +1.96.0 clippy --workspace --all-targets --all-features --locked -- -D warnings
RUSTDOCFLAGS='-D warnings -D missing_docs' cargo +1.96.0 doc --workspace --all-features --locked --no-deps
```

Workspace libraries use versioned sibling paths so a checkout tests its own
sources together. Cargo packages resolve siblings through crates.io. The
standalone consumers under each crate's `tests/fixtures` have their own manifests
and lockfiles and exercise the registry releases. Run
`RUSTUP_TOOLCHAIN=1.96.0 python3 tools/test-consumers.py` to verify their package
sources, run their tests and execute the release-mode binaries.

## Publishing

Review and test a clean commit. Use `cargo +1.96.0 package --workspace --locked --all-features` to verify the
release archives, and inspect the normalized manifests and included files.
Publish changed prerequisites before dependents. The schema library pins its
macro crate exactly, and the software environment depends on IO and IRQ.
Compare uploaded checksums with the reviewed archives, update the downstream
fixture lockfiles and exercise them against the published releases.

## License

MIT OR Apache-2.0. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
