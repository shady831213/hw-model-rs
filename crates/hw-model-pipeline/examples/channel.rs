//! Two finite sends into one resident accumulator. Each row is a host tick.
use hw_model_pipeline::{
    Device, Operation,
    StepOutcome::{Complete, InProgress},
    channel::{LinkError, channel},
    device, stage_fn, then,
};

#[derive(Default)]
struct Board {
    total: u32,
    visible: u32,
}

fn main() {
    let (mut sender, receiver) = channel(0);
    let add = stage_fn(|total: &mut u32, input: &mut Option<u32>| {
        let Some(word) = input.take() else {
            return InProgress;
        };
        *total += word;
        Complete(Ok::<_, LinkError>(()))
    });
    let mut accumulator = device(then(receiver, add));
    let mut sample = device(stage_fn(|board: &mut Board, tick: &mut Option<()>| {
        tick.take();
        board.visible = board.total;
        Complete(Ok::<_, LinkError>(()))
    }));
    let mut board = Board::default();

    for (word, before, after) in [(3, 0, 3), (4, 3, 7)] {
        let mut send = Operation::new(word);
        for tick in 1..=3 {
            // 1. No credit yet. 2. The posted receive accepts the word.
            // 3. The send is finished. Only the hardware still has work.
            match tick {
                1 => assert_eq!(send.step(&mut sender, &mut ()), Ok(InProgress)),
                2 => assert_eq!(send.step(&mut sender, &mut ()), Ok(Complete(Ok(())))),
                _ => assert!(send.is_complete()),
            }
            // Rebuild the wiring, keeping both resident devices alive.
            // The observer runs second and sees this tick's addition.
            let mut hardware = (&mut accumulator)
                .on(|b: &mut Board| &mut b.total)
                .and(&mut sample);
            assert_eq!(hardware.step(&mut board), Ok(InProgress));
            assert_eq!(board.visible, if tick == 3 { after } else { before });
            println!(
                "word={word} tick={tick} sent={} visible={}",
                send.is_complete(),
                board.visible
            );
        }
    }
}

#[test]
fn two_calls_share_one_accumulator() {
    main();
}
