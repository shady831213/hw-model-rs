#![expect(
    clippy::redundant_pub_crate,
    reason = "Expose helpers only to the parent test or executable"
)]
use transaction_model::{
    Source::{A, B},
    pattern::{Report, fixed_programs},
};

pub(super) fn check(capacity: usize, report: &Report) {
    for (source, words) in [A, B].into_iter().zip(fixed_programs()) {
        let starts: Vec<_> = report
            .services
            .iter()
            .filter(|s| s.started.source == source)
            .map(|s| (s.target, s.started.tag))
            .collect();
        assert_eq!(starts, words);
        let replies: Vec<_> = report
            .collected
            .iter()
            .filter(|r| r.source == source)
            .map(|r| r.tag)
            .collect();
        assert_eq!(
            replies,
            words.iter().map(|&(_, tag)| tag).collect::<Vec<_>>()
        );
        println!("capacity {capacity}, {source:?}: serviced {starts:?}, collected {replies:?}");
    }
}
