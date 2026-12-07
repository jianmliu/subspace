//! Data segment headers (AIP-3 Section 1, design option B: a chain of their own).

use parity_scale_codec::{Decode, Encode};
use subspace_core_primitives::hashes::{Blake3Hash, blake3_hash};
use subspace_core_primitives::segments::SegmentCommitment;

/// Index of a data segment, in its own index space (not counted in `history_size`); PoC-2 moved it
/// into `subspace-core-primitives` so that `Solution` can carry it.
pub use subspace_core_primitives::segments::DataSegmentIndex;

/// Identifier of an allow-listed release source (AIP-3 Section 2). `0` is `Owner`.
pub type SourceId = u32;

/// Retention predicate fixed at write time (AIP-3 Section 2).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Encode, Decode)]
pub enum RetentionPredicate {
    /// Kept forever
    #[codec(index = 0)]
    Never,
    /// Released by an event from `source` about `object`
    #[codec(index = 1)]
    OnRelease {
        /// Release source
        source: SourceId,
        /// Object identifier
        object: [u8; 32],
    },
    /// Released at a consensus-chain height
    #[codec(index = 2)]
    AtHeight {
        /// Height
        height: u64,
    },
}

/// Fields of a data segment header other than its commitment.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Encode, Decode)]
pub struct DataSegmentMeta {
    /// Index of this data segment
    pub segment_index: DataSegmentIndex,
    /// Hash of the previous data segment header
    pub prev_segment_header_hash: Blake3Hash,
    /// Retention predicate of the blob this segment belongs to
    pub retention: RetentionPredicate,
    /// Object the blob belongs to
    pub object: [u8; 32],
    /// Account refunded on release (raw bytes in the PoC)
    pub owner_refund: [u8; 32],
}

/// Versioned data segment header.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Encode, Decode)]
pub enum DataSegmentHeader {
    /// First version
    #[codec(index = 0)]
    V0 {
        /// Index of this data segment
        segment_index: DataSegmentIndex,
        /// Commitment to the 256 record commitments (source and parity)
        segment_commitment: SegmentCommitment,
        /// Hash of the previous data segment header
        prev_segment_header_hash: Blake3Hash,
        /// Retention predicate
        retention: RetentionPredicate,
        /// Object the blob belongs to
        object: [u8; 32],
        /// Account refunded on release
        owner_refund: [u8; 32],
    },
}

impl DataSegmentHeader {
    /// Create a header from its fields
    pub fn new(meta: DataSegmentMeta, segment_commitment: SegmentCommitment) -> Self {
        Self::V0 {
            segment_index: meta.segment_index,
            segment_commitment,
            prev_segment_header_hash: meta.prev_segment_header_hash,
            retention: meta.retention,
            object: meta.object,
            owner_refund: meta.owner_refund,
        }
    }

    /// Hash of the whole header
    pub fn hash(&self) -> Blake3Hash {
        blake3_hash(&self.encode())
    }

    /// Segment index
    pub fn segment_index(&self) -> DataSegmentIndex {
        match self {
            Self::V0 { segment_index, .. } => *segment_index,
        }
    }

    /// Segment commitment
    pub fn segment_commitment(&self) -> SegmentCommitment {
        match self {
            Self::V0 {
                segment_commitment, ..
            } => *segment_commitment,
        }
    }

    /// Hash of the previous data segment header
    pub fn prev_segment_header_hash(&self) -> Blake3Hash {
        match self {
            Self::V0 {
                prev_segment_header_hash,
                ..
            } => *prev_segment_header_hash,
        }
    }

    /// Retention predicate
    pub fn retention(&self) -> RetentionPredicate {
        match self {
            Self::V0 { retention, .. } => *retention,
        }
    }
}
