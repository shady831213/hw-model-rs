//! Two DMA engines continue running between submission and completion collection.
mod tokio_backend;

#[cfg(test)]
use hw_model_pipeline::StepOutcome::InProgress;
use hw_model_pipeline::{AsyncExecutor, Device};
use transaction_model::{
    Destination::{X, Y},
    Echo, Error,
    pattern::{ReversePairResponder, TwoSlotDma, fabric_with_targets},
    protocol::Word,
};

type Programs = [[Word; 2]; 2];
type Receipts = [[u64; 2]; 2];
type Board = [TwoSlotDma; 2];

fn system(capacity: usize) -> impl Device<Board, Error = Error> {
    let (fabric, [a, b]) =
        fabric_with_targets(capacity, |x| x.serve(Echo), ReversePairResponder::new);
    let a = TwoSlotDma::hardware(a).on(|board: &mut Board| &mut board[0]);
    let b = TwoSlotDma::hardware(b).on(|board: &mut Board| &mut board[1]);
    a.and(b).and(fabric)
}

// X echoes each request; Y accepts both before returning the younger first.
// Swap destinations on reuse: either DMA must handle either completion order.
const CASES: [(Programs, Receipts); 2] = [
    (
        [[(X, 17), (X, 18)], [(Y, 17), (Y, 18)]],
        [[17, 18], [18, 17]],
    ),
    ([[(Y, 90), (Y, 3)], [(X, 90), (X, 3)]], [[3, 90], [90, 3]]),
];

// Software submits both commands and polls the completion slots. Only the
// hardware driver advances the two DMA engines and their shared fabric.
async fn software(capacity: usize, backend: &tokio_backend::Backend<Board>) {
    for (programs, expected) in CASES {
        for (dma, words) in backend.context().iter_mut().zip(programs) {
            assert_eq!(dma.submit(words), Ok(()));
        }
        let mut replies = [None, None];
        while replies.iter().any(Option::is_none) {
            tokio::task::yield_now().await;
            for (dma, reply) in backend.context().iter_mut().zip(&mut replies) {
                if reply.is_none() {
                    *reply = dma.take_completion();
                }
            }
        }
        let tags = replies.map(Option::unwrap);
        assert_eq!(tags, expected);
        println!("capacity {capacity}: A/B retired {tags:?}");
    }
}

async fn run_duplex() {
    for capacity in [0, 1, 2] {
        let mut hardware = system(capacity);
        let exec = AsyncExecutor::new(tokio_backend::Backend::new(Board::default()));
        tokio::select! {
            biased;
            status = exec.drive(&mut hardware) => panic!("hardware stopped: {status:?}"),
            () = software(capacity, exec.backend()) => assert!(!hardware.is_stopped()),
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    run_duplex().await;
}

#[tokio::test]
async fn software_observes_both_duplex_rounds() {
    tokio::time::timeout(std::time::Duration::from_secs(5), run_duplex())
        .await
        .expect("duplex commands did not complete");
}

#[test]
fn plain_rust_drives_the_same_board() {
    for capacity in [0, 1, 2] {
        let mut hardware = system(capacity);
        let mut board = Board::default();
        for (programs, expected) in CASES {
            for (dma, words) in board.iter_mut().zip(programs) {
                assert_eq!(dma.submit(words), Ok(()));
            }
            for _ in 0..1024 {
                assert_eq!(hardware.step(&mut board), Ok(InProgress));
                if board.iter().all(|dma| dma.retired().len() == 2) {
                    break;
                }
            }
            assert_eq!(
                board.each_mut().map(TwoSlotDma::take_completion),
                expected.map(Some)
            );
        }
    }
}

#[test]
fn an_unread_completion_does_not_hold_up_the_other_dma() {
    for capacity in [0, 1, 2] {
        let mut hardware = system(capacity);
        let mut board = Board::default();
        board[0].submit([(X, 0), (X, 1)]).unwrap();
        for _ in 0..128 {
            assert_eq!(hardware.step(&mut board), Ok(InProgress));
            if board[0].retired() == [0, 1] {
                break;
            }
        }
        assert_eq!(board[0].retired(), [0, 1]);
        for _ in 0..2 {
            board[1].submit([(Y, 0), (Y, 1)]).unwrap();
            for _ in 0..128 {
                assert_eq!(hardware.step(&mut board), Ok(InProgress));
                if board[1].retired() == [1, 0] {
                    break;
                }
            }
            assert_eq!(board[1].take_completion(), Some([1, 0]));
        }
        assert_eq!(board[0].take_completion(), Some([0, 1]));
    }
}
