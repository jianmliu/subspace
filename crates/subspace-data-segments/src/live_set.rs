//! Live-set versions and their commitments (AIP-3 Section 4).
//!
//! `root_v = blake3("aip3-live-root" ‖ len ‖ merkle_root)`, over leaves
//! `blake3("aip3-live-leaf" ‖ data_segment_index)`. Odd levels duplicate their last node; the
//! length in the root makes that unambiguous.

use crate::header::DataSegmentIndex;
use subspace_core_primitives::hashes::Blake3Hash;

// PoC-2: the hashing has one definition, shared with the `no_std` verifier
use subspace_core_primitives::data_slots::{
    live_set_leaf as leaf, live_set_node as node, live_set_root_with_len as root_with_len,
};

/// An ordered list of live data segments at one version.
#[derive(Debug, Clone)]
pub struct LiveSet {
    /// Version number (one per era)
    pub version: u32,
    /// Live data segments, in order
    pub segments: Vec<DataSegmentIndex>,
    levels: Vec<Vec<Blake3Hash>>,
}

impl LiveSet {
    /// Build the tree for a list of live segments.
    pub fn new(version: u32, segments: Vec<DataSegmentIndex>) -> Self {
        let mut levels = vec![segments.iter().map(|s| leaf(*s)).collect::<Vec<_>>()];
        while levels.last().expect("non-empty; qed").len() > 1 {
            let prev = levels.last().expect("non-empty; qed");
            let next = prev
                .chunks(2)
                .map(|c| node(&c[0], c.get(1).unwrap_or(&c[0])))
                .collect();
            levels.push(next);
        }
        Self {
            version,
            segments,
            levels,
        }
    }

    /// Number of live segments
    pub fn len(&self) -> u64 {
        self.segments.len() as u64
    }

    /// Whether the list is empty
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// Commitment to this version
    pub fn root(&self) -> Blake3Hash {
        let merkle = self
            .levels
            .last()
            .and_then(|l| l.first())
            .copied()
            .unwrap_or_default();
        root_with_len(self.len(), &merkle)
    }

    /// Merkle path for the segment at `index`
    pub fn proof(&self, index: u64) -> Vec<Blake3Hash> {
        let mut i = index as usize;
        let mut path = Vec::new();
        for level in &self.levels[..self.levels.len() - 1] {
            let sibling = i ^ 1;
            path.push(*level.get(sibling).unwrap_or(&level[i]));
            i /= 2;
        }
        path
    }
}

/// Check that `segment` is at `index` in a live list of length `len` committed by `root`.
pub fn verify_membership(
    root: &Blake3Hash,
    len: u64,
    index: u64,
    segment: DataSegmentIndex,
    proof: &[Blake3Hash],
) -> bool {
    // PoC-2: one definition, shared with the `no_std` verifier
    subspace_core_primitives::data_slots::verify_live_set_membership(root, len, index, segment, proof)
}
