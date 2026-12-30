//! Address and contents of the shared pattern fixture in guest RAM.

/// Map a tag to a word in the test memory page.
pub const fn guest_word_address(tag: u64) -> u64 {
    0x0019_0000 + (tag % 32) * 8
}
/// Deterministic test data for a given byte address.
pub const fn expected_word(address: u64) -> u64 {
    0x1032_5476_98ba_dcfe ^ address
}
