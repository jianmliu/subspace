//! PoC-2: data slots and live-set commitments (AIP-3 Sections 4, 5 and 7), `no_std`.
//!
//! One definition shared by the farmer (through `subspace-data-segments`), the client and the
//! runtime verifier:
//! - the target of a data slot, `(live_index, position)` from `(sector, offset, v, |live_v|)`;
//! - the live-set root `blake3("aip3-live-root" ‖ len ‖ merkle_root)` over leaves
//!   `blake3("aip3-live-leaf" ‖ data_segment_index)`, odd levels duplicating their last node;
//! - Merkle membership of a data segment at an index of a live list.

#[cfg(not(feature = "std"))]
extern crate alloc;

use crate::hashes::{Blake3Hash, blake3_hash, blake3_hash_with_key};
use crate::pieces::PieceOffset;
use crate::sectors::{EMPTY_DATA_SLOT_VERSION, SectorId};
use crate::segments::DataSegmentIndex;
#[cfg(not(feature = "std"))]
use alloc::vec;
#[cfg(not(feature = "std"))]
use alloc::vec::Vec;
use parity_scale_codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use scale_info::TypeInfo;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

/// Number of pieces per data segment, source and parity.
pub const PIECES_PER_DATA_SEGMENT: u64 = 256;

/// Status of a data segment (AIP-3 Section 4, AIP-6 Section 5.1).
#[derive(
    Debug,
    Copy,
    Clone,
    Eq,
    PartialEq,
    Encode,
    Decode,
    TypeInfo,
    MaxEncodedLen,
    DecodeWithMemTracking,
)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum DataSegmentStatus {
    /// Archived, not confirmed available
    Pending,
    /// Confirmed available
    Live,
    /// Recoverability shown by solutions
    Plotted,
    /// Predicate fired; still counts for solutions
    SoftExpired,
    /// Left the live set
    HardExpired,
    /// Shown under-replicated; left the live set
    Demoted,
    /// Never confirmed
    Dropped,
}

impl DataSegmentStatus {
    /// Whether pieces of a segment in this status count for solutions (AIP-3 Section 5), which is
    /// also whether the segment is in the live list
    pub fn counts_for_solutions(self) -> bool {
        matches!(self, Self::Live | Self::Plotted | Self::SoftExpired)
    }
}

/// Where a data slot points: an index into the live list of version `v`, and a piece position.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct DataSlotTarget {
    /// Index into `live_v`
    pub live_index: u64,
    /// Piece position within the data segment
    pub position: u16,
}

/// Hash of `(sector, offset, v)` that selects a data slot's piece:
/// `blake3_keyed(sector_id, "aip3-data-slot" ‖ offset ‖ v)`.
pub fn data_slot_hash(sector_id: &SectorId, offset: PieceOffset, version: u32) -> Blake3Hash {
    let mut key = [0u8; 32];
    key.copy_from_slice(sector_id.as_ref());
    let mut input = [0u8; 14 + 2 + 4];
    input[..14].copy_from_slice(b"aip3-data-slot");
    input[14..16].copy_from_slice(&u16::from(offset).to_le_bytes());
    input[16..].copy_from_slice(&version.to_le_bytes());
    blake3_hash_with_key(&key, &input)
}

/// Target of data slot `offset` at live-set version `version` with `live_len` live segments.
/// `None` for an empty live list or an empty slot.
pub fn derive_data_slot(
    sector_id: &SectorId,
    offset: PieceOffset,
    version: u32,
    live_len: u64,
) -> Option<DataSlotTarget> {
    if live_len == 0 || version == EMPTY_DATA_SLOT_VERSION {
        return None;
    }
    let h = data_slot_hash(sector_id, offset, version);
    let a = u64::from_le_bytes(h[0..8].try_into().expect("8 bytes; qed"));
    let b = u64::from_le_bytes(h[8..16].try_into().expect("8 bytes; qed"));
    Some(DataSlotTarget {
        live_index: a % live_len,
        position: (b % PIECES_PER_DATA_SEGMENT) as u16,
    })
}

/// Leaf of a live-set tree.
pub fn live_set_leaf(index: DataSegmentIndex) -> Blake3Hash {
    let mut b = [0u8; 14 + 8];
    b[..14].copy_from_slice(b"aip3-live-leaf");
    b[14..].copy_from_slice(&index.0.to_le_bytes());
    blake3_hash(&b)
}

/// Inner node of a live-set tree.
pub fn live_set_node(a: &Blake3Hash, b: &Blake3Hash) -> Blake3Hash {
    let mut x = [0u8; 64];
    x[..32].copy_from_slice(a.as_ref());
    x[32..].copy_from_slice(b.as_ref());
    blake3_hash(&x)
}

/// Live-set root from the list length and the Merkle root.
pub fn live_set_root_with_len(len: u64, merkle_root: &Blake3Hash) -> Blake3Hash {
    let mut b = [0u8; 14 + 8 + 32];
    b[..14].copy_from_slice(b"aip3-live-root");
    b[14..22].copy_from_slice(&len.to_le_bytes());
    b[22..].copy_from_slice(merkle_root.as_ref());
    blake3_hash(&b)
}

/// Live-set root of an ordered list of live data segments. An empty list has the all-zero Merkle
/// root.
pub fn live_set_root(segments: &[DataSegmentIndex]) -> Blake3Hash {
    let mut level = segments
        .iter()
        .copied()
        .map(live_set_leaf)
        .collect::<Vec<_>>();
    while level.len() > 1 {
        level = level
            .chunks(2)
            .map(|c| live_set_node(&c[0], c.get(1).unwrap_or(&c[0])))
            .collect();
    }
    live_set_root_with_len(
        segments.len() as u64,
        &level.first().copied().unwrap_or_default(),
    )
}

/// Merkle path of the segment at `index` of an ordered live list, as
/// [`verify_live_set_membership`] checks it. `None` if `index` is out of range.
pub fn live_set_proof(segments: &[DataSegmentIndex], index: u64) -> Option<Vec<Blake3Hash>> {
    LiveSetTree::new(segments).proof(index)
}

/// PoC-2: every level of a live-set tree, built once to serve many proofs (one sector's data
/// slots, or a batch RPC), with the same proofs as [`live_set_proof`].
#[derive(Debug, Clone)]
pub struct LiveSetTree {
    /// Leaves first; the last level holds the Merkle root (or is empty for an empty list)
    levels: Vec<Vec<Blake3Hash>>,
}

impl LiveSetTree {
    /// Build the tree of an ordered list of live data segments
    pub fn new(segments: &[DataSegmentIndex]) -> Self {
        let mut levels = vec![
            segments
                .iter()
                .copied()
                .map(live_set_leaf)
                .collect::<Vec<_>>(),
        ];
        while let Some(level) = levels.last()
            && level.len() > 1
        {
            let next = level
                .chunks(2)
                .map(|c| live_set_node(&c[0], c.get(1).unwrap_or(&c[0])))
                .collect();
            levels.push(next);
        }
        Self { levels }
    }

    /// Number of leaves
    pub fn len(&self) -> u64 {
        self.levels[0].len() as u64
    }

    /// Whether the list is empty
    pub fn is_empty(&self) -> bool {
        self.levels[0].is_empty()
    }

    /// Merkle path of the leaf at `index`, or `None` if out of range
    pub fn proof(&self, index: u64) -> Option<Vec<Blake3Hash>> {
        let mut i = usize::try_from(index).ok()?;
        if i >= self.levels[0].len() {
            return None;
        }
        let mut path = Vec::with_capacity(self.levels.len() - 1);
        for level in &self.levels[..self.levels.len() - 1] {
            path.push(*level.get(i ^ 1).unwrap_or(&level[i]));
            i /= 2;
        }
        Some(path)
    }
}

/// Depth of a live-set tree with `len` leaves.
pub fn live_set_depth(len: u64) -> usize {
    if len <= 1 {
        0
    } else {
        (64 - (len - 1).leading_zeros()) as usize
    }
}

/// Check that `segment` is at `index` in a live list of length `len` committed by `root`.
pub fn verify_live_set_membership(
    root: &Blake3Hash,
    len: u64,
    index: u64,
    segment: DataSegmentIndex,
    proof: &[Blake3Hash],
) -> bool {
    if index >= len || proof.len() != live_set_depth(len) {
        return false;
    }
    let mut h = live_set_leaf(segment);
    let mut i = index;
    for sibling in proof {
        h = if i.is_multiple_of(2) {
            live_set_node(&h, sibling)
        } else {
            live_set_node(sibling, &h)
        };
        i /= 2;
    }
    &live_set_root_with_len(len, &h) == root
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PoC-2: a tree built once serves the same proofs as building it per proof, and they verify
    #[test]
    fn live_set_tree_proofs_verify() {
        for len in 0..=17u64 {
            let list = (0..len).map(|i| DataSegmentIndex(i * 7 + 3)).collect::<Vec<_>>();
            let tree = LiveSetTree::new(&list);
            let root = live_set_root(&list);
            assert_eq!(tree.len(), len);
            for index in 0..len {
                let proof = tree.proof(index).unwrap();
                assert_eq!(proof.len(), live_set_depth(len));
                assert!(verify_live_set_membership(&root, len, index, list[index as usize], &proof));
            }
            assert_eq!(tree.proof(len), None);
        }
    }

    #[test]
    fn empty_and_single_roots() {
        assert_eq!(
            live_set_root(&[]),
            live_set_root_with_len(0, &Blake3Hash::default())
        );
        let s = DataSegmentIndex(7);
        let root = live_set_root(&[s]);
        assert!(verify_live_set_membership(&root, 1, 0, s, &[]));
        assert!(!verify_live_set_membership(
            &root,
            1,
            0,
            DataSegmentIndex(8),
            &[]
        ));
        assert!(!verify_live_set_membership(&root, 2, 0, s, &[]));
    }

    #[test]
    fn proofs_verify_for_every_index() {
        for len in 1..=9u64 {
            let segments = (0..len)
                .map(|i| DataSegmentIndex(i * 7 + 3))
                .collect::<Vec<_>>();
            let root = live_set_root(&segments);
            for index in 0..len {
                let proof = live_set_proof(&segments, index).unwrap();
                assert_eq!(proof.len(), live_set_depth(len));
                assert!(verify_live_set_membership(
                    &root,
                    len,
                    index,
                    segments[index as usize],
                    &proof
                ));
                // Another index or segment does not verify
                assert!(!verify_live_set_membership(
                    &root,
                    len,
                    index + 1,
                    segments[index as usize],
                    &proof
                ));
            }
            assert_eq!(live_set_proof(&segments, len), None);
        }
    }

    #[test]
    fn empty_slot_has_no_target() {
        let sector_id = SectorId::new(Blake3Hash::default(), 0, crate::segments::HistorySize::ONE);
        assert!(
            derive_data_slot(&sector_id, PieceOffset::ZERO, EMPTY_DATA_SLOT_VERSION, 5).is_none()
        );
        assert!(derive_data_slot(&sector_id, PieceOffset::ZERO, 1, 0).is_none());
        let t = derive_data_slot(&sector_id, PieceOffset::ZERO, 1, 5).unwrap();
        assert!(t.live_index < 5 && u64::from(t.position) < PIECES_PER_DATA_SEGMENT);
    }
}
