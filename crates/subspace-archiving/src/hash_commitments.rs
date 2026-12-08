//! Hash-based commitments to archived history, kept alongside the KZG commitments ("dual
//! commitments"; post-quantum analysis, `aip/pq-analysis`).
//!
//! KZG commitments rest on the discrete logarithm in BLS12-381, which a quantum computer can
//! solve; whoever learns the setup's secret can open any commitment to any value. A BLAKE3 Merkle
//! tree does not depend on it. If every piece also carries the Merkle root of its record and the
//! path of that root to a per-segment root, and every segment header carries the segment root, the
//! proof of archival storage can later move to Merkle proofs without re-archiving or re-plotting
//! history.
//!
//! - **Record root**: the root of a binary Merkle tree over the record's
//!   [`Record::NUM_S_BUCKETS`] erasure-coded chunks in s-bucket order (source and parity chunks
//!   interleaved, as plotting and the chunk witness use them).
//! - **Segment root**: the root of a binary Merkle tree over the
//!   [`ArchivedHistorySegment::NUM_PIECES`] record roots in piece order.
//!
//! Leaves and inner nodes are domain-separated, so a leaf cannot be passed off as an inner node.

extern crate alloc;

use alloc::vec::Vec;
#[cfg(feature = "parallel")]
use rayon::prelude::*;
use subspace_core_primitives::ScalarBytes;
use subspace_core_primitives::hashes::{Blake3Hash, blake3_hash_list};
use subspace_core_primitives::pieces::Record;
use subspace_core_primitives::segments::ArchivedHistorySegment;
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::Scalar;

const CHUNK_LEAF: &[u8] = b"pq-dual/chunk";
const RECORD_LEAF: &[u8] = b"pq-dual/record";
const NODE: &[u8] = b"pq-dual/node";

/// Depth of a record tree (`log2(NUM_S_BUCKETS)` = 16).
pub const RECORD_TREE_DEPTH: usize = Record::NUM_S_BUCKETS.ilog2() as usize;
/// Depth of a segment tree (`log2(NUM_PIECES)` = 8).
pub const SEGMENT_TREE_DEPTH: usize = ArchivedHistorySegment::NUM_PIECES.ilog2() as usize;

/// Leaf of a record tree.
pub fn chunk_leaf(chunk: &[u8; ScalarBytes::FULL_BYTES]) -> Blake3Hash {
    blake3_hash_list(&[CHUNK_LEAF, chunk])
}

/// Leaf of a segment tree.
pub fn record_leaf(record_root: &Blake3Hash) -> Blake3Hash {
    blake3_hash_list(&[RECORD_LEAF, record_root.as_ref()])
}

fn node(left: &Blake3Hash, right: &Blake3Hash) -> Blake3Hash {
    blake3_hash_list(&[NODE, left.as_ref(), right.as_ref()])
}

/// All levels of a binary Merkle tree, leaves first, root last. The number of leaves must be a
/// power of two.
pub fn tree_levels(leaves: Vec<Blake3Hash>) -> Vec<Vec<Blake3Hash>> {
    assert!(leaves.len().is_power_of_two(), "power of two leaves");
    let mut levels = Vec::with_capacity(leaves.len().ilog2() as usize + 1);
    levels.push(leaves);
    while levels.last().map_or(0, Vec::len) > 1 {
        let prev = levels.last().expect("not empty");
        let next = prev
            .as_chunks::<2>()
            .0
            .iter()
            .map(|[left, right]| node(left, right))
            .collect();
        levels.push(next);
    }
    levels
}

/// Root of a tree built by [`tree_levels`].
pub fn root(levels: &[Vec<Blake3Hash>]) -> Blake3Hash {
    levels.last().expect("at least the leaves")[0]
}

/// Sibling path of leaf `index`, from the leaf level up.
pub fn path(levels: &[Vec<Blake3Hash>], index: usize) -> Vec<Blake3Hash> {
    let mut index = index;
    let mut out = Vec::with_capacity(levels.len().saturating_sub(1));
    for level in &levels[..levels.len() - 1] {
        out.push(level[index ^ 1]);
        index /= 2;
    }
    out
}

/// Check that `leaf` is at `index` under `root`.
pub fn verify_path(
    root: &Blake3Hash,
    leaf: &Blake3Hash,
    index: usize,
    path: &[Blake3Hash],
) -> bool {
    if path.len() >= usize::BITS as usize || index >> path.len() != 0 {
        return false;
    }
    let mut acc = *leaf;
    let mut index = index;
    for sibling in path {
        acc = if index.is_multiple_of(2) {
            node(&acc, sibling)
        } else {
            node(sibling, &acc)
        };
        index /= 2;
    }
    acc == *root
}

/// The record's erasure-coded chunks in s-bucket order: source and parity interleaved.
pub fn s_bucket_chunks(
    record: &Record,
    erasure_coding: &ErasureCoding,
) -> Vec<[u8; ScalarBytes::FULL_BYTES]> {
    let source: Vec<Scalar> = record
        .iter()
        .map(|chunk| Scalar::try_from(chunk).expect("archived records hold valid scalars; qed"))
        .collect();
    let parity = erasure_coding
        .extend(&source)
        .expect("erasure coding configured for records; qed");
    source
        .iter()
        .zip(&parity)
        .flat_map(|(s, p)| [s.to_bytes(), p.to_bytes()])
        .collect()
}

/// Tree over a record's s-bucket chunks.
pub fn record_tree(record: &Record, erasure_coding: &ErasureCoding) -> Vec<Vec<Blake3Hash>> {
    tree_levels(
        s_bucket_chunks(record, erasure_coding)
            .iter()
            .map(chunk_leaf)
            .collect(),
    )
}

/// Merkle root of a record (see the module documentation).
pub fn record_root(record: &Record, erasure_coding: &ErasureCoding) -> Blake3Hash {
    root(&record_tree(record, erasure_coding))
}

/// Tree over the record roots of a segment, in piece order.
pub fn segment_tree(record_roots: &[Blake3Hash]) -> Vec<Vec<Blake3Hash>> {
    assert_eq!(record_roots.len(), ArchivedHistorySegment::NUM_PIECES);
    tree_levels(record_roots.iter().map(record_leaf).collect())
}

/// Segment root of an archived segment (the record roots are not kept).
pub fn segment_root(
    segment: &ArchivedHistorySegment,
    erasure_coding: &ErasureCoding,
) -> Blake3Hash {
    #[cfg(feature = "parallel")]
    let record_roots: Vec<Blake3Hash> = segment
        .par_iter()
        .map(|piece| record_root(piece.record(), erasure_coding))
        .collect();
    #[cfg(not(feature = "parallel"))]
    let record_roots: Vec<Blake3Hash> = segment
        .iter()
        .map(|piece| record_root(piece.record(), erasure_coding))
        .collect();
    root(&segment_tree(&record_roots))
}

/// Per-piece data of the dual commitment: the record root and its path to the segment root
/// (`32 + 8 × 32` = 288 bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PieceHashCommitment {
    /// Merkle root of the record.
    pub record_root: Blake3Hash,
    /// Path of the record root to the segment root.
    pub segment_path: Vec<Blake3Hash>,
}

impl PieceHashCommitment {
    /// Encoded size in bytes.
    pub const SIZE: usize = Blake3Hash::SIZE * (1 + SEGMENT_TREE_DEPTH);
}

/// Hash commitments of an archived segment: the segment root and each piece's data.
pub fn segment_hash_commitments(
    segment: &ArchivedHistorySegment,
    erasure_coding: &ErasureCoding,
) -> (Blake3Hash, Vec<PieceHashCommitment>) {
    #[cfg(feature = "parallel")]
    let record_roots: Vec<Blake3Hash> = segment
        .par_iter()
        .map(|piece| record_root(piece.record(), erasure_coding))
        .collect();
    #[cfg(not(feature = "parallel"))]
    let record_roots: Vec<Blake3Hash> = segment
        .iter()
        .map(|piece| record_root(piece.record(), erasure_coding))
        .collect();
    let levels = segment_tree(&record_roots);
    let pieces = record_roots
        .iter()
        .enumerate()
        .map(|(position, record_root)| PieceHashCommitment {
            record_root: *record_root,
            segment_path: path(&levels, position),
        })
        .collect();
    (root(&levels), pieces)
}

/// A post-quantum proof of archival storage for one audited chunk: the chunk's path to its record
/// root, and the record root's path to the segment root (`32 + 16 × 32 + 32 + 8 × 32` = 832
/// bytes, chunk included).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HashChunkProof {
    /// The audited chunk.
    pub chunk: [u8; ScalarBytes::FULL_BYTES],
    /// Path of the chunk to the record root.
    pub chunk_path: Vec<Blake3Hash>,
    /// Hash commitment of the piece.
    pub piece: PieceHashCommitment,
}

impl HashChunkProof {
    /// Encoded size in bytes.
    pub const SIZE: usize =
        ScalarBytes::FULL_BYTES + Blake3Hash::SIZE * RECORD_TREE_DEPTH + PieceHashCommitment::SIZE;

    /// Check the proof for s-bucket `s_bucket` of the piece at `position` against `segment_root`.
    pub fn verify(&self, segment_root: &Blake3Hash, position: usize, s_bucket: usize) -> bool {
        self.chunk_path.len() == RECORD_TREE_DEPTH
            && self.piece.segment_path.len() == SEGMENT_TREE_DEPTH
            && verify_path(
                &self.piece.record_root,
                &chunk_leaf(&self.chunk),
                s_bucket,
                &self.chunk_path,
            )
            && verify_path(
                segment_root,
                &record_leaf(&self.piece.record_root),
                position,
                &self.piece.segment_path,
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaves(n: usize) -> Vec<Blake3Hash> {
        (0..n as u32)
            .map(|i| blake3_hash_list(&[&i.to_le_bytes()]))
            .collect()
    }

    #[test]
    fn paths_verify_and_reject() {
        let levels = tree_levels(leaves(256));
        let r = root(&levels);
        for i in [0, 1, 77, 255] {
            let p = path(&levels, i);
            assert_eq!(p.len(), 8);
            assert!(verify_path(&r, &levels[0][i], i, &p));
            assert!(!verify_path(&r, &levels[0][i], i ^ 1, &p));
            assert!(!verify_path(&r, &levels[0][(i + 1) % 256], i, &p));
            let mut bad = p.clone();
            bad[3] = Blake3Hash::default();
            assert!(!verify_path(&r, &levels[0][i], i, &bad));
        }
        // An index beyond the tree is refused rather than truncated.
        assert!(!verify_path(&r, &levels[0][0], 256, &path(&levels, 0)));
    }

    #[test]
    fn leaves_and_nodes_are_separated() {
        let a = Blake3Hash::default();
        assert_ne!(chunk_leaf(&[0; 32]), record_leaf(&a));
        assert_ne!(record_leaf(&a), node(&a, &a));
    }
}
