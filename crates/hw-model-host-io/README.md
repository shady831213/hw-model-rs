# hw-model-host-io

Connect a hardware model to a service or duplex stream on Tokio. The host
selects the protocol, task scheduling and model clock. This crate has no
pipeline dependency. The API is evolving and future minor versions may
introduce breaking changes.

```toml
[dependencies]
hw-model-host-io = "0.1.0"
tokio = { version = "1.49", features = ["rt", "macros"] }
```

## Service requests

Implement `Service<I>` and call `Port::spawn` inside a Tokio runtime.
A port owns at most one request until the host collects its reply.
While busy it skips the closure passed to `submit`. An empty offer leaves
the port ready. Check ownership before waiting for a reply.

```rust
// Given a ready counter port starting at zero, inside an async function.
let mut request = Some(3);
port.submit(|| request.take())?;
if request.is_none() {
    let response = port.recv().await?;
    assert_eq!(response, 3);
}
```

Cancelling a pending receive keeps the request or reply with that same
port. A service failure closes admission and the host can still collect
the original error. Dropping the port requests cancellation of its worker.

## Fixed-size frames

Call `framed` with a nonzero frame length and the chosen encoder and decoder.
Retain both halves across cancellation. The reader resumes a partial frame,
returns `Ok(None)` at a clean boundary and reports `UnexpectedEof` inside a
frame. A successful writer submission occupies the slot until `flush()`
finishes. The peer protocol determines when the remote side has processed
the frame.

## Runnable examples

From the repository or unpacked crate, run
`cargo run --locked -p hw-model-host-io --example service` to see who retains
a pending request. Run `cargo run --locked -p hw-model-host-io --example framed`
to move a four-byte word through a one-byte stream. Run
`cargo test --locked -p hw-model-host-io` for cancellation and framing checks.
