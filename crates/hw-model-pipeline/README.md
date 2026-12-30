# hw-model-pipeline

**Active development.** The public API is unstable. Breaking changes may be
frequent during the 0.x series. Pin a tested version and review migration
notes before upgrading.

`hw-model-pipeline` supplies statically composed, deterministic hardware
value flow. It has no normal dependency on a device model, storage backend, locks,
or async runtime.

`StagePorts` defines the input, output and error types. `Stage<C>` implements
the step for a particular context. Its transient processing
state lives inside the stage instance; there is no public State type or start method.
A bounded `step(context, &mut input_slot)` returns `StepOutcome<O, E>`.
`InProgress` covers both active processing and backpressure. It lets the other
ports in a fan advance even when a stage is waiting for one of them.
`Complete(Result<O, E>)` transfers the result and releases the invocation.
Only an external driver returns `StepResult<O, E>`, which adds `RunError` for
budget exhaustion or attempts to drive a finished operation.

The input slot is the ownership handshake. Taking its value accepts the request;
a busy stage leaves a new offer untouched. It can continue accepted work with an
empty slot, and does not accept a replacement on the step completing that work.
An idle stage with no offer returns `InProgress` without effects. For a stage whose
Input is `Option<T>`, outer `None` means no offer and `Some(None)` is an offered domain
bubble. Completion leaves the stage ready for a subsequent request.

The stage instance is the continuation. Only `step` advances it; the framework
exposes neither its private processing state nor an external cleanup hook.
Domain reset requests belong to context. A stage observes them while stepping,
releases its own unfinished work according to the domain protocol, and completes.
Combinators cannot force an unfinished child to become complete.

`Operation<S,C>` retains only the unaccepted input and terminal result, not a child
continuation. Accepted intermediate state stays in the hardware even when an
asynchronous driving future is canceled. Resuming uses the same hardware and
operation, including any result retained across the mandatory terminal yield.
If the backend fails after running the interaction, resume with that same pair.
A committed result is delivered once without another hardware interaction. Dropping a driving future is
not a domain reset or a permission to reuse resources held by unfinished work.

`Then<A,B>` buffers the upstream result `A::Output` for downstream and returns `InProgress`.
Downstream runs on a later step. While downstream is active, the upstream input
slot is backpressured. A child returning `InProgress` retains its own state.
After composition, drive the pipeline as a unit. Supply changing readiness or
reset through the step context. Construction checks that `A::Output` matches `B::Input` and
that both stages use the same error type.
`MapError` converts the terminal error of its child.
Independent hardware units belong in the application's top-level assembly and
advance from the external tick. Their progress must not depend on how many
internal steps another pipeline takes. The framework has no per-child-step
maintenance wrapper or feedback combinator.

Stage invocation lifetime need not equal application task lifetime. A hardware
task may persist in explicitly owned context while successive finite passes
advance it. Application occupancy and readiness state supplies backpressure;
the top-level hardware assembly and external driver provide subsequent inputs.
No separate producer trait or command-lifetime streaming combinator is required.

## Composing stages with functions

Use `impl StagePorts` and `impl Stage<C>` for a reusable component. For a local step,
`stage_fn` forwards the context and the original input slot to an `FnMut`.
The closure chooses when to take the input. It may borrow local state or
retain an accepted value until a later step. Keep the same stage while it
has work in flight.

```rust
use hw_model_pipeline::{Operation, PipelineExt, StepOutcome::*, stage_fn};

let widen = stage_fn(|ready: &mut bool, slot: &mut Option<u8>| {
    if !*ready { return InProgress; }
    let Some(value) = slot.take() else { return InProgress };
    Complete(Ok::<_, ()>(u16::from(value)))
});
let encode = stage_fn(|_: &mut bool, slot: &mut Option<u16>| {
    let Some(value) = slot.take() else { return InProgress };
    Complete(Ok(value.to_le_bytes()))
});
let mut path = widen.then(encode).map_err(|()| "encode failed");
let mut op = Operation::new(42);
let mut ready = false;
assert_eq!(op.step(&mut path, &mut ready), Ok(InProgress));
ready = true;
assert_eq!(op.step(&mut path, &mut ready), Ok(InProgress));
assert_eq!(op.step(&mut path, &mut ready), Ok(Complete(Ok([42, 0]))));
```

Use `a.then(b)` and `stage.map_err(f)` for chains. The functions
`then(a,b)`, `map_error(stage, f)` and their `::new` equivalents check
the same port signatures. The step or driver requires all stages in the
path to support the chosen context. Error mapping runs once on a terminal
stage failure. Driver and backend errors stay with their respective drivers.

`fan`, `fan_in` and `fan_out` collect their ports from arrays, vectors or
iterators in order at construction. They accept existing `FanPolicy`
implementations, including policies that change the payload type.

```rust
use hw_model_pipeline::{Operation, StepOutcome::*, arbitrate, fan_in, stage_fn};
let pass = || stage_fn(|(): &mut (), slot: &mut Option<u8>| {
    let Some(value) = slot.take() else { return InProgress };
    Complete(Ok::<_, ()>(value))
});
let first = arbitrate(|values| Ok(values.iter().position(Option::is_some)));
let mut path = fan_in([pass(), pass()], first, pass());
let mut op = Operation::new(vec![7, 9]);
let mut result = InProgress;
for _ in 0..16 {
    result = op.step(&mut path, &mut ()).unwrap();
    if matches!(result, Complete(_)) { break; }
}
assert_eq!(result, Complete(Ok(vec![(0, 7), (0, 9)])));
```

- `arbitrate(select)` retains unselected work. `Ok(None)` lets it retry.
- `arbitrate_snapshots(select)` waits for all observations and discards
  every unselected value. `Ok(None)` discards the whole round.
- `dispatch(target)` selects an output by index. A busy port can cause
  another planning attempt with the same value.

Selection happens before output acceptance. Keep any bookkeeping that
depends on a successful transfer at the stage that observes acceptance.

## Connecting devices with channels

Create a single producer and a single consumer with `channel(capacity)`.
Both endpoints implement `Stage` for any context. A sender takes its input
only when a transfer succeeds. A positive capacity bounds the FIFO. With
zero capacity the receiver must first post a receive. A successful send
satisfies that post even if the receiver collects the value on a later tick.

A local closure can sit between two endpoints. Each stage advances on
its own tick, and the output keeps the transformed value under pressure.

```
use hw_model_pipeline::channel::channel;
use hw_model_pipeline::{Device, PipelineExt, StepOutcome, device, stage_fn};

let (mut submit, input) = channel(1);
let (output, mut collect) = channel(1);
let double = stage_fn(|(): &mut (), input: &mut Option<u32>| {
    let Some(x) = input.take() else { return StepOutcome::InProgress };
    StepOutcome::Complete(Ok(x * 2))
});
let mut relay = device(input.then(double).then(output));

assert!(submit.try_send(&mut Some(21)).unwrap());
for _ in 0..3 { // receive, double, send
    assert_eq!(relay.step(&mut ()), Ok(StepOutcome::InProgress));
}
assert_eq!(collect.try_recv(), Ok(Some(42)));
```

Each change is immediately visible to the next call. Device order can affect
the number of ticks a transfer takes. A channel does not advance a clock or
wake a peer. Dropping the sender lets the receiver drain accepted data.
Dropping the receiver discards pending deliveries and disconnects the sender.

## Driving independent devices

Use `device(stage)` at an assembly boundary to keep one unit-input,
unit-output stage paired with its restart state. A `Resident<S, C>` owns
the stage or borrows it for the lifetime of the binding. Keep the same
binding across ticks, suspensions and experiments. The context stays external.

```rust
use hw_model_pipeline::{Device, Stage, StagePorts, StepOutcome, device};

struct Count;
impl StagePorts for Count {
    type Input = ();
    type Output = ();
    type Error = ();
}
impl Stage<u32> for Count {
    fn step(&mut self, value: &mut u32, input: &mut Option<()>) -> StepOutcome<(), ()> {
        let Some(()) = input.take() else { return StepOutcome::InProgress };
        *value += 1;
        StepOutcome::Complete(Ok(()))
    }
}

let left = device(Count).on(|p: &mut (u32, u32)| &mut p.0);
let right = device(Count).on(|p: &mut (u32, u32)| &mut p.1);
let mut board = left.and(right);
let mut state = (0, 0);
assert_eq!(board.step(&mut state), Ok(StepOutcome::InProgress));
assert_eq!(state, (1, 1));
```

Each tick advances the left device and then the right. A wait allows the
next device to run. The first fault stops the group and preserves earlier
effects. Grant shared resources through explicit arbitration. Select stable
context fields with `on` and keep side effects out of the selector.

`AsyncExecutor::drive(&mut board)` uses one backend interaction per
tick. Resume with the same device after cancellation or backend failure.
A saved fault can be collected with `take_failure()` without another tick.

### Upgrading from 0.4

A stage type has one set of ports. It can implement `Stage<C>` for multiple
contexts. This lets you build a graph before choosing the context that drives it.

- Move `Input`, `Output` and `Error` to one `impl StagePorts` per stage type.
  Keep `step` in `impl Stage<C>`. See `Count` above. Write `S::Input` or
  `<S as StagePorts>::Input` for a fully qualified projection.
- If a port used to depend on `C`, put that parameter on the stage, for example
  `Forward<T>`. To share state between different typed adapters, borrow the
  state from a common owner. Finish accepted work before switching adapters.
- Replace `Then<A,B,V>` with `Then<A,B>` and keep only the first three
  parameters of `Fan`, `FanIn` and `FanOut`. Use `PipelineExt` without `C`.
  Constructors now check port compatibility, policy and error conversions.
  Driving a graph still requires a common `Stage<C>` implementation.
- Let `stage_fn` infer its parameters. Explicit adapter types now use
  `StageFn<F,I,O,E>`. The closure may borrow a fresh view on each step.
- Keep `Operation<S,C>` and `Resident<S,C>` bound to the same hardware and
  resources across calls. Their type parameters and driving semantics are unchanged.

### Upgrading from 0.3

- Replace the separate `HardwareDriver` and stage with one persistent
  `let mut dut = device(stage);`. Use `device(&mut stage)` to keep ownership
  elsewhere. Retain the same binding across calls and cancellations.
- Import `Device`. Call `dut.step(&mut context)` or
  `executor.drive(&mut dut).await`. The two-argument drive API was removed.
- Use `dut.is_stopped()` to check for termination. A fault committed before
  cancellation remains available through `take_failure()`, `step` or `drive`.
  Each fault is delivered once.
- Finite invocations still use `Stage`, `Operation` and `AsyncExecutor::run`.

## Dependency

```toml
[dependencies]
hw-model-pipeline = "=0.5.1"
```

Requires Rust 1.96 or later. The library uses `std` without third-party normal dependencies.

### Stage changes from 0.2 to 0.3

Change the return type of `Stage::step` from `StepResult<O, E>` to
`StepOutcome<O, E>` and drop the outer `Ok(...)`. Return `InProgress` while
waiting. Keep an unaccepted offer in the input slot or retain accepted work
inside the stage. Use `Complete(Err(error))` when the invocation terminates.
If downstream logic must handle a fault, pass it in the output value.
The finite `Operation` API and `AsyncInteractionBackend` remain unchanged.
When moving directly to 0.4, also migrate continuous driving as described
in [Upgrading from 0.3](#upgrading-from-03).

### Upgrading from 0.1

`Then::upstream` and `Then::downstream` are now private. Configure child stages
before calling `then` or `Then::new`. During execution, drive the composed
stage and use its context for external signals and observable effects.
Keep the same operation paired with the stage until its terminal result has
been delivered, including when resuming after cancellation.

## Fan value flow

`Fan::new(inputs, policy, outputs)` connects N input stages to M output
stages. One invocation accepts `Vec<S::Input>` matching the input population and
returns `Vec<(usize,T::Output)>` in output-completion order. Output sweeps use
ascending port order. Each source receives one input per batch and may take
multiple steps to complete it.

A batch rotates through three bounded steps, skipping phases with no work:

1. Advance every unfinished input at most once. Completed values enter distinct
   buffer slots; finished sources are not stepped again.
2. Ask `FanPolicy::plan` to observe the buffered `&[Option<Value>]` and idle-output
   bitmap. Validate its complete `FanPlan { inputs, outputs }` before consuming
   selected values, then call `route` with their ownership.
3. Advance every active output at most once, retaining input offers and completed
   receipts in the fan. Accepted progress remains in each child. Output slots become
   reusable after completion.

Planning runs only when completed values are buffered, including retained values
when all outputs are busy (a policy may discard them). Each tick performs at most
one meaningful phase. With only active outputs left, successive ticks advance
those outputs directly; running inputs and outputs retain their rotation order.

An incomplete input never prevents peers from finishing or active outputs from
advancing. Unselected completed values remain buffered. Completion requires every
source to finish, every buffered value to be consumed, and every active output to
finish. A policy that permanently retains a value deliberately keeps its batch
in progress; synchronous callers can bound this with the immediate executor.

The policy receives values, never source stage objects or an execution context.
A source can emit a non-consuming readiness snapshot; an output accepting real
work must revalidate stale snapshots when its domain requires it. Policy-owned
round-robin position may persist with the hardware. Buffered edge values belong
to the fan; unfinished child work belongs to its respective stage instance.

Plan indices must exist and be unique within their axis. Selected inputs must
have completed values and selected outputs must be idle. A nonempty output plan
must consume at least one input; an empty output plan may explicitly discard
selected inputs. `route` must return exactly one owned input per selected output.
The framework never clones payloads. Application splitting, reduction, sharing,
or cloning is explicit in `route`. One value/state slot per input, one active
state per output, and at most N*M receipts bound buffering for a finite batch.
On plan or child failure, the fan retains the first error, stops admitting new
work and discards only its own unaccepted offers and buffered values. Already
accepted children continue stepping until they complete. Only then does the fan
return the retained error. This neither cancels those children nor rolls back
their effects. A blocked child can delay error delivery until it completes.

`FanIn::new(inputs, policy, output)` and
`FanOut::new(input, policy, outputs)` are singleton-axis wrappers over
that same mechanism. Fan-in accepts a vector of source inputs; fan-out accepts
its single source input directly. Both return indexed receipt vectors.

Use `Fan<S,P,T>`, `FanIn<S,P,T>` and `FanOut<S,P,T>` to store a graph.
The source and target port types determine the buffers. The policy may
convert `S::Output` to a different `T::Input`. No context lifetime enters
the stored graph through the combinator.

`Arbitrate<A>` adapts `Arbitration<Value,Error>::select` into a singleton-output
value-selection policy. `Arbitrate::new` retains unselected owned values until
later selections. `Arbitrate::snapshots` waits for every input and an available
output, asks the same selector for one winner, and consumes the entire snapshot
round. Only the winner reaches the output; the remaining snapshots are discarded.
No winner completes the round without invoking the output. This constructor is
for observations that can be sampled again, not independently owned work that
must all execute. Both constructors use the same fan lifecycle and plan validation.
`Dispatch<R>` adapts `Route<Value,Error>::target` into singleton-input routing.
Neither adapter executes child hardware or owns another engine. Application
reducers after receipt collection compose as ordinary downstream stages.

## Drivers

- `StepExecutor` advances one bounded step.
- A `Resident` starts the next invocation on the tick after a success.
  A fault stops the device. Once all faults are delivered, another step
  returns `RunError::Exhausted`.
- `ImmediateExecutor` advances steps until completion or its nonzero budget,
  returning `RunError::BudgetExhausted` without discarding unfinished work.
- `AsyncExecutor` obtains closure-scoped context access from
  `AsyncInteractionBackend<C>::interact`, performs one bounded step, and yields
  cooperatively after every interaction, including incomplete and terminal steps.
  The backend's `yield_now` uses its scheduler's cooperative yield; Tokio adapters
  use `tokio::task::yield_now`. The backend has no hardware-wait protocol.
  `run` drives one retained operation; `drive` ticks a caller-owned `Device`
  until it stops. Cancellation preserves unfinished work,
  completed effects, and terminal errors awaiting delivery after a yield.

Context guards never escape synchronous interaction closures. Software interrupts,
device wakeup policy, memory ownership, lifecycle rules, and application scheduling
remain with their existing owners. Infinite hardware activity is driven externally
through finite services; fan itself is a finite invocation mechanism.

## Standalone examples

Run `cargo run --example two_stage -p hw-model-pipeline` to compose a
byte-widening stage with a little-endian encoder. The first external step accepts
the value; the second delivers the encoded bytes. Both stages use only the public
pipeline API and the standard library.

Run `cargo run --locked -p hw-model-pipeline --example channel` to observe a
zero-capacity channel and a resident accumulator over six ticks. Substitute
`finite_batch` to compare per-lane progress with whole-batch completion or
`group_then` to join two finite replies before publishing a report.

Licensed under MIT OR Apache-2.0, at your option; see LICENSE-MIT and LICENSE-APACHE.
