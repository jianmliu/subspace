//! PoC-4 for AIP-7, step 1: the cryptography of data availability sampling on data segments.
//!
//! Design: `aip/aip-7-analysis/poc-4-design.md` (Sections 3, 4, 6). This crate is a proof of
//! concept for design validation, not production code.
//!
//! - [`grid`]: the segment grid (256 rows × 65,536 columns of 32-byte cells), sample
//!   identifiers, and the 4,096 cell groups of `c` = 16 cells per row, each a coset of the
//!   2^16 domain. **Ordering is documented there** and summarised below.
//! - [`setup`]: the reference string Subspace embeds (`subspace-kzg`: 2^15 G1 powers, 65 G2
//!   powers) with a 2^16 FFT domain, and the FK20 multi-proof precomputation.
//! - [`row`]: a row (record) as a polynomial of degree < 2^15, its commitment (equal to the
//!   archiver's record commitment), and its extension by FFT to the 2^16 evaluations.
//! - [`proof_set`]: FK20 multi-proofs of all 4,096 groups of a row (the writer's proof set,
//!   4,096 × 48 bytes = 192 KiB), a single group's multi-proof on demand, and the batched
//!   check of a whole proof set with one random linear combination.
//! - [`sample`]: the 568-byte [`sample::Sample`] (AIP-7 Section 2) and its verification: the
//!   multi-proof against `C_row` on the group's coset, with `C_row` taken from the segment's
//!   checked commitment manifest.
//! - [`custody`]: strata, custody keys, and `S_e`.
//! - [`manifest`]: the commitment-manifest consistency check (`extend_commitments` over the
//!   128 source record commitments), and [`manifest::CheckedManifest`], the 256 record
//!   commitments a sampler keeps after the check.
//!
//! # Ordering (natural, not bit-reversed)
//!
//! Subspace uses **natural order** on the evaluation domains everywhere:
//!
//! - a record's chunk `i` (`i < 2^15`) is `f(ω_15^i) = f(ω^(2i))`, where `ω` is the primitive
//!   2^16-th root of unity of `rust-kzg`'s `FsFFTSettings::new(16)` and `ω_15 = ω^2`;
//! - the farmer's s-bucket `s` (`s < 2^16`) holds `f(ω^s)`: source chunks at even `s`,
//!   `ErasureCoding::extend`'s parity chunk `i` at `s = 2i + 1`; solutions open the record
//!   commitment at `ω^s` (`Kzg::create_witness(poly, 2^16, s)`).
//!
//! The grid's column `s` is the same position `s`, so a column is an s-bucket. Group `g` holds
//! columns `g + j · 4096` for `j = 0 … 15`, in that (natural) order of `j`: the evaluations of
//! `f` at `ω^g · ζ^j` with `ζ = ω^4096` a primitive 16th root of unity. This is the order
//! `rust-kzg`'s `check_proof_multi(x = ω^g, ys)` expects.
//!
//! `rust-kzg`'s FK20 `data_availability` returns the 4,096 proofs in **bit-reversed** order
//! (proof at position `p` is that of group `bitrev12(p)`); this crate uses
//! `data_availability_optimized`, whose output is in natural group order, and stores proof
//! sets in natural group order: proof `g` at bytes `48·g .. 48·g + 48`.
//!
//! Rows are piece positions within the segment: source and parity interleaved, as the
//! archiver and `subspace-data-segments` lay them out (even rows source record `r / 2`, odd
//! rows parity); row `r`'s commitment is entry `r` of the extended manifest.

pub mod custody;
pub mod grid;
pub mod manifest;
pub mod proof_set;
pub mod row;
pub mod sample;
pub mod setup;

mod curve;

pub use grid::{
    CELLS_PER_GROUP, COLUMNS, DataIndex, GROUPS_PER_ROW, GroupIndex, ROWS, RowIndex, SampleId,
};
pub use manifest::CheckedManifest;
pub use proof_set::ProofSet;
pub use row::Row;
pub use sample::Sample;
pub use setup::DasSetup;
