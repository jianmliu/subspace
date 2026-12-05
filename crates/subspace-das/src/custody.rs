//! Strata and custody keys (AIP-7 Section 5).
//!
//! Encodings (pinned here; AIP-7 leaves `H` and the byte layout open):
//!
//! - `H` is BLAKE3.
//! - Stratum: `t = LE64(BLAKE3(LE64(data_index))[0..8]) mod S_e`. `S_e` is a power of two, so
//!   this is the low bits of the hash.
//! - Custody key: `BLAKE3("aip7-custody" ‖ row ‖ LE64(t) ‖ LE64(era))`, 32 bytes, where `row`
//!   is one byte (the piece position) and the tag is the 12 ASCII bytes without terminator.
//!   All fields have fixed length, so the concatenation is unambiguous. The key is placed in
//!   the DSN's XOR metric as piece-cache keys are (step 2).
//! - `S_e = max(1, 2^⌊log2(n̂_e · c_t / (256 · r_c))⌋)` with `c_t` = 2, `r_c` = 4, computed in
//!   integers: `⌊log2(x)⌋ = ⌊log2(⌊x⌋)⌋` for `x ≥ 1`.

use crate::grid::{DataIndex, ROWS, RowIndex};

/// Custody-key domain tag.
pub const CUSTODY_TAG: &[u8; 12] = b"aip7-custody";
/// `c_t`: target custody topics per node.
pub const TARGET_TOPICS_PER_NODE: u64 = 2;
/// `r_c`: custodians per row and stratum.
pub const CUSTODIANS_PER_ROW: u64 = 4;

/// An era number (as the runtime counts eras).
pub type Era = u64;

/// `S_e` for an estimated `n̂_e` nodes.
pub fn strata_count(nodes: u64) -> u64 {
    let x = nodes.saturating_mul(TARGET_TOPICS_PER_NODE) / (ROWS as u64 * CUSTODIANS_PER_ROW);
    if x == 0 { 1 } else { 1 << x.ilog2() }
}

/// The stratum `t` of a data segment when there are `strata` (a power of two) strata.
pub fn stratum(data_index: DataIndex, strata: u64) -> u64 {
    assert!(strata.is_power_of_two(), "S_e must be a power of two");
    let h = blake3::hash(&data_index.0.to_le_bytes());
    let mut first = [0u8; 8];
    first.copy_from_slice(&h.as_bytes()[..8]);
    u64::from_le_bytes(first) & (strata - 1)
}

/// The custody key of `(row, stratum, era)`.
pub fn custody_key(row: RowIndex, stratum: u64, era: Era) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(CUSTODY_TAG);
    hasher.update(&[row.0]);
    hasher.update(&stratum.to_le_bytes());
    hasher.update(&era.to_le_bytes());
    *hasher.finalize().as_bytes()
}

/// The custody key of a row of a given data segment.
pub fn segment_row_key(data_index: DataIndex, row: RowIndex, strata: u64, era: Era) -> [u8; 32] {
    custody_key(row, stratum(data_index, strata), era)
}

/// All `256 · S_e` custody keys of an era, indexed `[t][row]`: what each node checks against
/// its routing table once per era.
pub fn era_keys(strata: u64, era: Era) -> Vec<[[u8; 32]; ROWS]> {
    (0..strata)
        .map(|t| core::array::from_fn(|r| custody_key(RowIndex(r as u8), t, era)))
        .collect()
}
