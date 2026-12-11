//! PoC-4 for AIP-7: data availability sampling of data segments, with the hash commitments of the
//! 2026-12-08 revision (`aip/pq-analysis/hash_da`).
//!
//! Design: `aip/aip-7-analysis/poc-4-design.md`. This crate is a proof of concept for design
//! validation, not production code. The commitments, the record check, samples and fraud proofs
//! are shared with the rest of the chain in `subspace_archiving::hash_da` and re-exported here.
//!
//! - [`grid`]: the segment grid (256 rows × 65,536 columns of 32-byte cells), sample identifiers,
//!   and the 4,096 groups of `c` = 16 consecutive cells per row.
//! - [`setup`]: the shared erasure coding.
//! - [`sample`]: the 1,192-byte [`sample::Sample`] on the wire (AIP-7 Section 2).
//! - [`custody`]: strata, custody keys, and `S_e`.
//!
//! # Ordering
//!
//! Column `s` is the farmer's s-bucket `s`: source chunks at even `s`, the row code's parity
//! chunk `i` at `s = 2i + 1`. Rows are piece positions within the segment: source and parity
//! interleaved, as the archiver lays them out (even rows source record `r / 2`, odd rows
//! parity).

pub mod custody;
pub mod grid;
pub mod sample;
pub mod setup;

pub use grid::{
    CELLS_PER_GROUP, COLUMNS, DataIndex, GROUPS_PER_ROW, GroupIndex, ROWS, RowIndex, SampleId,
};
pub use sample::Sample;
pub use setup::DasSetup;
pub use subspace_archiving::hash_da::{
    self, CheckedManifest, FraudEvidence, FraudProof, ManifestError, RecordCheckError, RecordTree,
    SegmentManifest, WrittenSegment, check_extended_record, check_record, write_segment,
};
