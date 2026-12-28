// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! Tells whether a file is the one that was written with this code.

/// A number that is another for a file with a change in it. It is no protection from somebody
/// who wants to pass one off.
pub(super) const fn sum(text: &[u8]) -> u128 {
    let mut sum = with(0, text.len() as u128);
    let mut rest = text;
    while let Some((word, left)) = rest.split_first_chunk() {
        sum = with(sum, u128::from_le_bytes(*word));
        rest = left;
    }
    while let Some((byte, left)) = rest.split_first() {
        sum = with(sum, *byte as u128);
        rest = left;
    }
    sum
}

const fn with(sum: u128, word: u128) -> u128 {
    (sum ^ word)
        .wrapping_add(1)
        .wrapping_mul(0x9e37_79b9_7f4a_7c15_f39c_c060_5ced_c835)
        .rotate_left(53)
}
