# hw-model-host-io

Use a Tokio runtime to connect a model host to a service or duplex stream.
The host selects the protocol, task scheduling and model clock. This crate
has no pipeline dependency. It is available from a Git checkout only.

## Service requests

Implement `Service<I>` and call `Port::spawn` inside the runtime. A port
holds at most one request until the host collects its reply. Use
`port.submit(|| request.take())` to retain the value when the port is busy.
Cancelling `recv()` keeps the request or reply with that same port. A service
failure closes admission and the host can still collect the original error.
Dropping the port aborts its worker.

## Fixed-size frames

Call `framed` with a nonzero frame length and the chosen encoder and decoder.
Retain both halves across cancellation. The reader resumes a partial frame,
returns `Ok(None)` at a clean boundary and reports `UnexpectedEof` inside a
frame. A successful writer submission occupies the slot until `flush()`
finishes. The peer protocol determines when the remote side has processed
the frame.

Run `cargo test --locked -p hw-model-host-io` for the backpressure, cancellation
and framing checks.

## Runnable examples

Run `cargo run --locked -p hw-model-host-io --example service` to see who
retains a pending request. The [framing example](examples/framed.rs) moves
a word through a one-byte stream. Run it with
`cargo run --locked -p hw-model-host-io --example framed`.
