# hw-model-pipeline-ffi

Load a trusted Rust hardware model from a C host and exchange bounded
events. The Rust API is evolving and future minor versions may introduce
breaking changes. The crate includes the C header, loader and an example
plugin. The example runs on Linux with a C11 compiler and libdl.

## Build a plugin

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
hw-model-pipeline = "0.5.1"
hw-model-pipeline-ffi = "0.1.0"
```

Implement `Binding` for your byte format. Choose a unique ID, declare the
maximum resource and reply sizes, and implement decoding and encoding.
Return a `Model` with a `Session` from the factory and invoke `export_model!`.
The [counter example](examples/accumulator.rs) shows the complete factory.

A `Stage<(), Error = Fault>` runs one operation per callback. A custom
`Handler` can retain work across calls and must enforce the step budget
itself. Return control to the host before waiting for external feedback.
Use one compatible pipeline 0.5.x release across the plugin so that
the model and FFI adapter share the same Rust traits.

## Use the C loader

Use the files shipped in the same crate archive or check out
[hw-model-pipeline-ffi-v0.1.0](https://github.com/shady831213/hw-model-rs/tree/hw-model-pipeline-ffi-v0.1.0/crates/hw-model-pipeline-ffi).
From the package directory, compile your host against the loader.

```sh
cc -std=c11 -Iinclude -Ic host.c c/hw_model_pipeline_loader.c -ldl -o host
```

Include `hw_model_pipeline_loader.h`. Initialize each `HmpOutput`, including
`written`. Reserve the binding's maximum before opening or calling. Keep
all descriptors and buffers live and disjoint until return. The plugin
borrows the inputs only for that call.

Open, call and close a handle on the same thread. Serialize access and
close exactly once outside a call. The host owns a handle only after a
successful open. A nested call on the same handle is rejected.

| Result | Host action |
| --- | --- |
| `HMP_SUCCESS` | Consume the first `written` bytes. |
| `HMP_REJECTED` | Correct the request or capacity and retry. The model must leave effects uncommitted. |
| `HMP_FATAL` | Close a live handle. Do not replay the event. Work may already have committed. |

Only success publishes outputs. Budget exhaustion in the stage adapter
and encoding failure after dispatch are fatal.

## Compatibility and panic policy

The native C ABI consists of the structures, status codes and three
`hmp_plugin_*` entry points in `include/hw_model_pipeline.h`. Incompatible
calling conventions require new symbol names. The loader resolves all
three names before open. A binding ID selects the message format only
after symbol resolution. Give incompatible formats distinct IDs.

Build the final plugin with `panic = "unwind"` for the C boundary to catch
unwinding panics. This repository provides `--profile plugin-release` for
optimized plugins. External workspaces choose their own profile. Aborting
panics end the host process. A loaded plugin has no isolation or timeout.

## Verify the installation

From the unpacked crate run `bash tests/c/run.sh`. This builds and loads the
accumulator, checks a mismatched plugin and exercises output capacity and
variable reply sizes. From the repository root run
`bash crates/hw-model-pipeline-ffi/tests/c/run.sh`.
