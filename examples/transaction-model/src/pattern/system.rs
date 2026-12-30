//! One physical topology; host integration replaces targets, not generators.
use super::{Generator, Word};
use crate::{
    Destination::{X, Y},
    Error,
    fabric::Fabric,
    protocol::{Connected, Initiator, Target},
};
use hw_model_pipeline::{Device, Stage, device};

/// Programs shared by the synchronous and asynchronous hosts.
pub fn fixed_programs() -> [Vec<Word>; 2] {
    [vec![(X, 7), (Y, 8), (X, 9)], vec![(Y, 7), (Y, 20), (X, 21)]]
}

/// Wire the fabric and its targets. The caller owns both initiator ports.
pub fn fabric_with_targets<C, XS, YS>(
    capacity: usize,
    target_x: impl FnOnce(Target) -> XS,
    target_y: impl FnOnce(Target) -> YS,
) -> (impl Device<C, Error = Error>, [Initiator; 2])
where
    XS: Stage<C, Input = (), Output = (), Error = Error>,
    YS: Stage<C, Input = (), Output = (), Error = Error>,
{
    let (fabric, ports, [x, y]) = Fabric::wire(capacity);
    let dut = device(fabric)
        .and(device(target_x(x)))
        .and(device(target_y(y)));
    (dut, ports)
}

/// Wire both generators without tying their lifetime to the targets.
pub fn generator_pair<C, XS, YS>(
    capacity: usize,
    target_x: impl FnOnce(Target) -> XS,
    target_y: impl FnOnce(Target) -> YS,
) -> ([Connected<Generator>; 2], impl Device<C, Error = Error>)
where
    XS: Stage<C, Input = (), Output = (), Error = Error>,
    YS: Stage<C, Input = (), Output = (), Error = Error>,
{
    let (dut, ports) = fabric_with_targets(capacity, target_x, target_y);
    let generators = ports.map(|port| port.attach(Generator::default()));
    (generators, dut)
}
