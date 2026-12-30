# hw-model-pipeline-ffi

A trusted C host can load Rust models from shared libraries, submit bounded
events and collect replies. This experimental crate is available from Git.
Keep the loader, header and plugin on the same revision.

## Plugin

Build a `cdylib` that implements [Binding](src/binding.rs). Give each wire
format a distinct ID and declare the maximum resource and reply sizes.
Return a `Model` with a `Session` from the factory and invoke `export_model!`.
An ordinary `Stage<(), Error = Fault>` runs one operation per callback.
Implement `Handler` to retain work across calls. Return control to the host
before waiting for an external action. See the [counter](examples/accumulator.rs).

## Host

Compile the [loader](c/hw_model_pipeline_loader.c) with the headers in
`include/` and `c/`, using C11 and POSIX libdl. The loader checks the three
entry points. The plugin checks the binding ID and output capacity before
calling the factory or processing a request. Follow the buffer ownership
rules in [hw_model_pipeline.h](include/hw_model_pipeline.h).

Keep open, calls and close on one thread. The host must serialize access and
close exactly once outside a call. Reentry on the same handle is rejected.
Only success publishes output. A rejected call has not committed and may
be tried again. After a fatal error, including budget exhaustion or encoding
failure after dispatch, close the session. Never replay a committed event.

## Panic policy

Build the final plugin with `panic = "unwind"` for the boundary to catch
unwinding panics. The workspace provides `--profile plugin-release` for this
purpose. Ordinary release builds abort on panic. A native plugin runs inside
the host process without isolation or a timeout.

Run `bash crates/hw-model-pipeline-ffi/tests/c/run.sh` on Linux to exercise
the C loader, a mismatched plugin, output capacity checks and variable replies.

## Runnable example

From the repository root, run `bash crates/hw-model-pipeline-ffi/tests/c/run.sh`
to build and load the [accumulator](examples/accumulator.rs) and check how
the C host rejects an incompatible plugin.
