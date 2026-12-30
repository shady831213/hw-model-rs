use super::{Bench, Observation, Service};
use crate::{
    Error,
    echo::Echo,
    protocol::{Reply, Request, Target},
};
use hw_model_pipeline::{Stage, StepOutcome, stage_fn};

/// A native receive -> service -> reply pipeline. The peer does not rearm it.
pub fn responder(port: Target) -> impl Stage<Bench, Input = (), Output = (), Error = Error> {
    respond_with(port, Echo)
}

/// Record acceptance and reply construction around a custom service stage.
pub fn respond_with(
    port: Target,
    mut service: impl Stage<(), Input = Request, Output = Reply, Error = Error>,
) -> impl Stage<Bench, Input = (), Output = (), Error = Error> {
    let target = port.destination();

    // Observe the actual input take and reply, even if they occur on different ticks.
    let mut started = None;
    let measured = stage_fn(move |bench: &mut Bench, input: &mut Option<Request>| {
        let offered = input.as_ref().map(|r| (r.source(), r.tag()));
        let result = service.step(&mut (), input);
        if let Some((source, tag)) = offered
            && input.is_none()
        {
            started = Some(Observation {
                sequence: bench.next_sequence(),
                source,
                tag,
            });
        }
        if let StepOutcome::Complete(ref reply) = result {
            let start = started.take();
            if reply.is_ok() {
                let Some(started) = start else {
                    return StepOutcome::Complete(Err(Error::Internal));
                };
                let ready_sequence = bench.next_sequence();
                bench.report.services.push(Service {
                    target,
                    started,
                    ready_sequence,
                });
            }
        }
        result
    });
    port.serve(measured)
}
