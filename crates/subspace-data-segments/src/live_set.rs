//! Live-set versions and their commitments (AIP-3 Sections 4 and 4a).
//!
//! PoC-2: the commitment is the root of a sum tree over 256-bit words of the live bitvector, whose
//! nodes carry the number of live segments below them. `live_v[i]` is the `i`-th live segment in
//! increasing order. The tree has one definition, shared with the `no_std` verifier and the
//! runtime.

use crate::header::DataSegmentIndex;
use subspace_core_primitives::data_slots::LiveSetTree;
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::solutions::LiveSetProof;

/// The live set of one version.
#[derive(Debug, Clone)]
pub struct LiveSet {
    /// Version number (one per era)
    pub version: u32,
    /// Live data segments, in increasing order
    pub segments: Vec<DataSegmentIndex>,
    tree: LiveSetTree,
}

impl LiveSet {
    /// Build the tree for a set of live segments, in any order.
    pub fn new(version: u32, segments: Vec<DataSegmentIndex>) -> Self {
        let tree = LiveSetTree::new(&segments);
        Self {
            version,
            segments: tree.segments().to_vec(),
            tree,
        }
    }

    /// Number of live segments
    pub fn len(&self) -> u64 {
        self.tree.len()
    }

    /// Whether the set is empty
    pub fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    /// Commitment to this version
    pub fn root(&self) -> Blake3Hash {
        self.tree.root()
    }

    /// Proof for the segment at `index`
    pub fn proof(&self, index: u64) -> LiveSetProof {
        self.tree.proof(index).expect("index in range")
    }
}

/// Check that `segment` is the `index`-th of `len` live segments committed by `root`.
pub fn verify_membership(
    root: &Blake3Hash,
    len: u64,
    index: u64,
    segment: DataSegmentIndex,
    proof: &LiveSetProof,
) -> bool {
    subspace_core_primitives::data_slots::verify_live_set_membership(
        root, len, index, segment, proof,
    )
}
