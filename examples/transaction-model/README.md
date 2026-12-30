# Transaction models

The library contains a 2×2 request/reply fabric and a [peer node](src/node/mod.rs)
with posted writes and tagged reads. Both use the same assembly and driving
interfaces. The optional [host](src/host/mod.rs) feature adds Tokio, a memory
service and a socket link. PCIe bindings live in [a separate package](../pcie/).

Run the examples from the workspace root.

```sh
cargo run -p transaction-model --example transactions
cargo run -p transaction-model --example transactions_async
cargo run -p transaction-model --example duplex
cargo run -p transaction-model --example dual_node
cargo test -p transaction-model --examples
```

[dual_node](examples/dual_node.rs) connects two nodes in one process and starts
only A. B services a write and read without a local program. The [native host](src/bin/resident-host.rs) runs the same node across processes.

## Peer node

The [wiring](src/node/devices.rs) creates three paths. Each internal channel
has a one-entry FIFO. Polling an empty FIFO leaves the receive credit available.

* `router` sends local requests to the memory arbiter and remote requests to `egress`.
* `Arbiter` alternates between local and incoming requests on successful dequeues.
  `MemoryPort` keeps one ticket through external feedback and reply backpressure.
* `ingress` directs incoming requests to the arbiter and replies to the initiator.
  `egress` fills an empty frame slot, giving replies priority over new requests.

The three functions use `stage_fn` to capture their ports and return an
`impl Stage`. The arbiter and memory port implement `Stage` directly so the
priority and the memory transaction lifecycle are easy to inspect.

The [stage tests](src/node/devices/tests.rs) hold both inputs ready across
successive grants and check who retains each request while a port is blocked.

## Two initiators, two targets

Start with the [sync scenario](examples/transactions.rs). The [async scenario](examples/transactions_async.rs)
runs the **same device assembly and patterns** using the native async executor.
Their application code only wires devices, loads programs, runs the system and
checks the report. Neither program sends or receives individual transactions.

```text
A: pattern -> stamp A -> Tx -> request switch -> Rx -> echo         -> Tx :X
B: pattern -> stamp B -> Tx ->   (by X/Y)     -> Rx -> local echo   -> Tx :Y
A/B: retire <- Rx          <- return switch (by A/B)               <- X/Y
```

The [generator](src/pattern/generator.rs) declares its input, output and error in `StagePorts`.
It implements `Stage<InitiatorPort<'_>>`,
not `Stage<Bench>`. Its actual send/receive policy is a native composition:

```rust
let exchange = then(SendRequest, ReceiveReply);
```

The device retains its program cursor, the offered word and its expected tag.
The native stages retain the in-flight exchange: the bound source formats the
offered word, but only Tx acceptance consumes it. A rendezvous requires a
posted receive; a bounded FIFO requires a free entry. Neither condition is a
reply or an end-to-end credit. Reply
collection completes this generator's round trip. No source ID, bench, fabric,
bank, sampling function or observation hook is passed to the generator.
It neither advances a peer nor reconstructs an operation on a retry.

The [protocol](src/protocol/mod.rs) defines endpoint wiring separately from
[the switches](src/fabric/mod.rs). A direct connection and its switched counterpart
use the same generator constructor; only assembly changes:

```rust
let (a, x) = protocol::link(0); // one request channel and one return channel
let generator = Initiator::new(A, a).attach(Generator::default());
let memory = Target::new(X, x);
```

For 2x2, four duplex links instead connect the two initiators and two targets
to the two switches. Attachment moves the endpoint once and projects a scoped
borrow on each model visit. It adds no FIFO, service invocation, thread or
clock edge. The [requester](src/protocol/initiator.rs) and [target](src/protocol/target.rs)
each have two independent directions. One active
send and one active receive on a given endpoint can progress independently;
single-flight is **generator policy**, not a protocol requirement. Do not
overlap two receive invocations on one SPSC credit or move an in-flight
operation to another endpoint. Neither out-of-order matching nor arbitration
between several issuers on the same endpoint is supplied by the port.

The [external consumer tests](tests/scoped_requester.rs) connect the same
program directly to a target withholding receive credit, then through the 2x2
with independent B traffic. A separate two-word client sends twice before any
reply and collects the two returns in reverse order, with either wiring.
The early-send and wrong-source/wrong-tag controls distinguish send acceptance,
port collection and the device's own tag check.

Each [responder](src/pattern/responder.rs) runs a receive/service/send pipeline;
an ordinary echo does no modeled timed work. It can still stall at either port.
[fabric_with_targets](src/pattern/system.rs) assembles the fabric and both targets
with `device(fabric).and(device(x)).and(device(y))`. The result can take
ticks immediately. The caller also owns two independent initiator ports.
The [peer bridge](src/node/devices.rs) uses `on` to borrow just the frame slot
each direction needs. The [shared service tests](tests/shared_service.rs)
exercise both traversal orders with one contested slot.
The sync, async and PCIe versions use `generator_pair` to attach one finite generator
per port. Each generator accepts a whole program and completes after its final reply.

The [synchronous host](examples/transactions.rs) keeps one native `Operation`
per generator. Each iteration steps unfinished programs and then ticks
the hardware. The [async host](examples/transactions_async.rs) runs the
two operations concurrently while `AsyncExecutor::drive` advances the device.
Both check each source's replies in order. No common tick count is assumed.

The report is observational: a wrapper measures the echo's input take and reply
construction, not return transfer. The bench observes a source-checked reply
as it crosses the port (`Report::collected`). Collection is not proof that
the reply passed the generator's subsequent tag check. Neither
model writes the report. A plain bus connection needs no observer. Idle receive
credits are not outstanding work.

The [worked pattern](examples/fixed_pattern/mod.rs) sends three words from A and
three from B. It deliberately reuses tag 7 on both sources, visits both targets,
and checks each source's destinations and retirement order. A controlled
[peer](tests/pattern_system.rs) holds an accepted request until explicitly
released. Its peer must retire both requests before this happens, even if
the driver keeps visiting the blocked target. Swapping the blocked peer
reverses which stream completes first without changing the traffic. A
separate test reverses service and generator visit order for capacities zero and two.
It checks each program's destination/tag sequence and that service precedes reply
collection, without demanding equal visit counts.
The generator is a fixed transaction source, **not a DMA or memory
data-path model**; driver visits are not PCIe or RTL performance estimates.

## Two DMA engines on the same fabric

The [duplex example](examples/duplex.rs) replaces the finite generators with
two [resident DMA engines](src/pattern/duplex_dma.rs). Each engine has one
command slot containing two descriptors. This limit is local to the example.

| Boundary | Contract |
| --- | --- |
| Host → DMA | `submit` accepts both descriptors together. A busy slot or duplicate tag leaves the DMA unchanged. |
| DMA → fabric | The next descriptor stays in the command until the request lane accepts it. The DMA can then issue the second descriptor. |
| Fabric → DMA | The reply lane validates the source. The DMA retires each issued tag once in reply order. An unexpected tag is a device fault. |
| DMA → host | `retired()` observes progress. `take_completion()` releases the slot and returns both tags exactly once. |

Software calls `submit` once for each engine. It then collects the
completion of each engine as it becomes available. The synchronous test
explicitly ticks the board. The async example drives the board separately
from the software task. The two hardware
stages `issue` and `retire` each capture one port and share the DMA's command state.
The assembly `device(issue(tx)).and(device(retire(rx)))` lets retirement proceed even
when issue stalls. Each stage updates the command on the tick of its handoff.
Only the external request and reply lanes use channels. Each DMA keeps its
own state. The second round reuses the same hardware.

The peers exercise two ways a serial implementation could stall.

* X [echoes](src/protocol/target.rs) one request at a time. On a direct
  zero-capacity link, waiting to send both before receiving can prevent X
  from returning the first reply. The [direct test](tests/duplex_contract.rs)
  withholds credit for 72 until the DMA retires 71.
* Y [collects both requests](src/pattern/reverse_pair.rs) before replying
  in reverse order. Waiting for the first reply before issuing the second
  leaves both endpoints waiting.

The second round swaps X and Y. Both sources use the same tags on independent
links. The example tests also leave A's completion unread while B reuses its
slot. The [endpoint tests](tests/fabric_endpoints.rs) and [async tests](examples/tests/mod.rs)
cover link pressure and operation cancellation separately.

The [bounded callback model](src/callback/top.rs) uses the same split endpoints
with a different admission policy. A [requester](src/callback/actors.rs) has
two individual credits. Its hardware runs beside the fabric and both targets
during a dispatch. Only successfully matched replies produce retirement
effects. The host returns on the external DMA boundary and resumes on feedback.

## Scope of the composition

The fixed programs stop once both generators have received all matching
replies. An idle receiver can still be armed for the next request. A host
that waits for all resident devices to finish would never terminate.
For independent producers, explicitly define how to detect quiescence.

The [pattern tests](tests/pattern_system.rs) pause and resume with the
same operations, then check that no word was sent twice. The [PCIe example](../pcie/src/pattern_device.rs)
also keeps both operations when handing an external DMA read to the host.
A stale token leaves the pending request in place. A fatal callback failure
ends the session without replaying any committed transfer.

## Bound a synchronous callback

One call can take several internal steps. [CallbackModel](src/callback.rs)
owns the current call until its report is ready. An external read in the
report returns control to the host. Feedback starts another call.
Status only samples the counters. The host can reset an idle model.

[BoundedModel](src/callback/bounded.rs) adds one constraint for callers
with a fixed output buffer. If an event needs a read slot and none is
available, the host receives `NoReadSlot` and retries the same event.
[Admission tests](tests/callback_admission.rs) verify that the next event
cannot steal the current call's report. The [reference model](tests/event_oracle.rs)
checks the effects independently of traversal counts.
