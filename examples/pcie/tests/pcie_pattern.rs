//! Check the callback contract without a dynamic loader or a simulator.
use hw_model_pipeline_ffi::Session;
use hw_model_qemu_pcie::{DmaFault, DmaRead, Fault, Input, Output};
use pcie::pattern_device::pattern_device;
use std::num::NonZeroUsize;

const START: Input = Input::Write {
    bar: 0,
    offset: 0,
    size: 8,
    value: 1,
};
const fn read(offset: u64) -> Input {
    Input::Read {
        bar: 0,
        offset,
        size: 8,
    }
}
const fn reply(read: DmaRead) -> Input {
    Input::DmaDone {
        token: read.token,
        result: Ok(0x1032_5476_98ba_dcfe ^ read.address),
    }
}

#[test]
fn repeated_doorbells_run_both_programs_without_polling_or_aliasing_old_feedback() {
    let mut session = Session::new(pattern_device(), NonZeroUsize::new(1024).unwrap());
    assert_eq!(session.call(read(8)), Ok(Output::default()));
    assert_eq!(
        session.call(Input::Write {
            bar: 0,
            offset: 0,
            size: 4,
            value: 1
        }),
        Err(Fault::Rejected)
    );
    let mut stale = None;
    for run in 0..2 {
        let mut effect = session.call(START).unwrap().dma;
        assert_eq!(session.call(START), Err(Fault::Rejected));
        assert_eq!(session.call(Input::IdleReset), Err(Fault::Rejected));
        let mut addresses = Vec::new();
        while let Some(r) = effect {
            assert!(addresses.len() < 3);
            assert_eq!(r.size, 8);
            assert_eq!(r.token, 1 + run * 3 + addresses.len() as u64);
            if let Some(old) = stale {
                assert_eq!(session.call(reply(old)), Err(Fault::Rejected));
            }
            addresses.push(r.address);
            effect = session.call(reply(r)).unwrap().dma;
            stale = Some(r);
        }
        addresses.sort_unstable();
        assert_eq!(addresses, [0x0019_0038, 0x0019_0048, 0x0019_00a8]);
        // STATUS=Done requires both generator receipts, not just the third DMA reply.
        for (offset, value) in [(8, 2), (16, run + 1), (24, 3), (32, 3)] {
            assert_eq!(session.call(read(offset)), Ok(Output { value, dma: None }));
        }
    }
    assert_eq!(session.call(Input::IdleReset), Ok(Output::default()));
    for offset in [8, 16, 24, 32] {
        assert_eq!(session.call(read(offset)), Ok(Output::default()));
    }
}

#[test]
fn bad_bytes_or_failed_dma_poison_only_the_matching_live_transfer() {
    for result in [Ok(0), Err(DmaFault)] {
        let mut session = Session::new(pattern_device(), NonZeroUsize::new(1024).unwrap());
        let read_req = session.call(START).unwrap().dma.unwrap();
        assert_eq!(
            session.call(Input::DmaDone {
                token: read_req.token + 1,
                result
            }),
            Err(Fault::Rejected)
        );
        assert_eq!(
            session.call(read(8)).unwrap(),
            Output {
                value: 1,
                dma: None
            }
        );
        assert_eq!(
            session.call(Input::DmaDone {
                token: read_req.token,
                result
            }),
            Err(Fault::Fatal)
        );
        assert_eq!(session.call(START), Err(Fault::Fatal));
    }
}

#[test]
fn exhausted_callback_budget_cannot_replay_a_partly_accepted_start() {
    let mut session = Session::new(pattern_device(), NonZeroUsize::MIN);
    assert_eq!(session.call(read(8)), Ok(Output::default()));
    assert_eq!(session.call(START), Err(Fault::Fatal));
    assert_eq!(session.call(START), Err(Fault::Fatal));
    assert_eq!(session.call(read(8)), Err(Fault::Fatal));
}
