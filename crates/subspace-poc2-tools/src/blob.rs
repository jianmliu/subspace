//! Writer side of AIP-6 Section 2: a blob's bytes split into data segments, each with its 256
//! pieces and its 128 source record commitments (what `add_records` carries).

use std::num::NonZeroUsize;
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::pieces::{Record, RecordCommitment};
use subspace_core_primitives::segments::{
    ArchivedHistorySegment, DataSegmentIndex, SegmentCommitment,
};
use subspace_data_segments::builder::{SEGMENT_SOURCE_BYTES, SOURCE_RECORDS, build_from_bytes};
use subspace_data_segments::header::{DataSegmentMeta, RetentionPredicate};
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::Kzg;

/// Source bytes per data segment (128 raw records)
pub const DATA_SEGMENT_SOURCE_BYTES: usize = SEGMENT_SOURCE_BYTES;

/// The erasure coding pieces and records use (same as the archiver)
pub fn erasure_coding() -> ErasureCoding {
    ErasureCoding::new(
        NonZeroUsize::new(Record::NUM_S_BUCKETS.next_power_of_two().ilog2() as usize)
            .expect("Not zero; qed"),
    )
    .expect("Valid erasure coding parameters; qed")
}

/// One data segment of a blob, as the writer builds it
pub struct BuiltSegment {
    /// The 128 source record commitments, in record order (positions 0, 2, 4, … of the segment)
    pub source_commitments: Vec<RecordCommitment>,
    /// Commitment over all 256 record commitments; the chain derives the same from the source
    /// ones in `add_records`
    pub segment_commitment: SegmentCommitment,
    /// The 256 pieces, by position
    pub pieces: ArchivedHistorySegment,
}

/// Build the data segment of `source` (exactly [`DATA_SEGMENT_SOURCE_BYTES`] bytes).
///
/// Pieces and commitments do not depend on the header metadata (index, retention), so they can
/// be built before the chain assigns an index.
pub fn build_segment(
    kzg: &Kzg,
    erasure_coding: &ErasureCoding,
    source: &[u8],
) -> Result<BuiltSegment, String> {
    let meta = DataSegmentMeta {
        segment_index: DataSegmentIndex(0),
        prev_segment_header_hash: Blake3Hash::default(),
        retention: RetentionPredicate::Never,
        object: [0; 32],
        owner_refund: [0; 32],
    };
    let (segment, pieces) = build_from_bytes(kzg, erasure_coding, source, meta)?;
    let source_commitments = segment
        .record_commitments
        .iter()
        .step_by(2)
        .copied()
        .collect::<Vec<_>>();
    debug_assert_eq!(source_commitments.len(), SOURCE_RECORDS);
    Ok(BuiltSegment {
        source_commitments,
        segment_commitment: segment.header.segment_commitment(),
        pieces,
    })
}

/// Number of data segments a blob of `len` bytes needs
pub fn segments_for_len(len: usize) -> usize {
    len.div_ceil(DATA_SEGMENT_SOURCE_BYTES)
}

/// Source bytes of segment `segment` of a blob, the last one zero-padded
pub fn segment_source(blob: &[u8], segment: usize) -> Vec<u8> {
    let start = segment * DATA_SEGMENT_SOURCE_BYTES;
    let end = (start + DATA_SEGMENT_SOURCE_BYTES).min(blob.len());
    let mut source = blob[start..end].to_vec();
    source.resize(DATA_SEGMENT_SOURCE_BYTES, 0);
    source
}

/// Deterministic pseudo-random bytes (xorshift64*), for generated blobs and fixtures
pub fn random_bytes(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        out.extend_from_slice(&x.wrapping_mul(0x2545_f491_4f6c_dd1d).to_le_bytes());
    }
    out.truncate(len);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_split() {
        assert_eq!(segments_for_len(1), 1);
        assert_eq!(segments_for_len(DATA_SEGMENT_SOURCE_BYTES), 1);
        assert_eq!(segments_for_len(DATA_SEGMENT_SOURCE_BYTES + 1), 2);
        let blob = random_bytes(DATA_SEGMENT_SOURCE_BYTES + 10, 1);
        let last = segment_source(&blob, 1);
        assert_eq!(last.len(), DATA_SEGMENT_SOURCE_BYTES);
        assert_eq!(&last[..10], &blob[DATA_SEGMENT_SOURCE_BYTES..]);
        assert!(last[10..].iter().all(|b| *b == 0));
    }
}
