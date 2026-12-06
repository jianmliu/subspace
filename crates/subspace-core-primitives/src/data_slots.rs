//! PoC-2: data slots and live-set commitments (AIP-3 Sections 4, 5 and 7), `no_std`.
//!
//! One definition shared by the farmer (through `subspace-data-segments`), the client and the
//! runtime verifier:
//! - the target of a data slot, `(live_index, position)` from `(sector, offset, v, |live_v|)`;
//! - the live-set commitment: the root of a sum tree over 256-bit words of the live bitvector,
//!   whose nodes carry the number of live segments below them (AIP-3 Section 4a);
//! - proof that a data segment is the `i`-th live segment of a version.

#[cfg(not(feature = "std"))]
extern crate alloc;

use crate::hashes::{Blake3Hash, blake3_hash, blake3_hash_with_key};
use crate::pieces::PieceOffset;
use crate::sectors::{EMPTY_DATA_SLOT_VERSION, SectorId};
use crate::segments::DataSegmentIndex;
use crate::solutions::LiveSetProof;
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
    /// PoC-2: every segment shown, by its own storage tickets, to have at least half of its pieces
    /// held (AIP-6 Section 5.4). A milestone of a live blob after `Plotted`; appended last so the
    /// encoding of the other statuses is unchanged.
    Recoverable,
}

impl DataSegmentStatus {
    /// Whether pieces of a segment in this status count for solutions (AIP-3 Section 5), which is
    /// also whether the segment is in the live list
    pub fn counts_for_solutions(self) -> bool {
        matches!(
            self,
            Self::Live | Self::Plotted | Self::Recoverable | Self::SoftExpired
        )
    }

    /// PoC-2: whether storage tickets for a segment in this status count (AIP-6 Section 5.4.1):
    /// its blob is `Live` or `Plotted`, not yet `Recoverable`
    pub fn takes_tickets(self) -> bool {
        matches!(self, Self::Live | Self::Plotted)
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

/// Live segments per leaf of the live-set tree: one 256-bit word of the live bitvector.
pub const LIVE_SET_LEAF_BITS: u64 = 256;
/// Entries per stored item of the live-set tree (four tree levels).
pub const LIVE_SET_GROUP: usize = 16;
/// Tree levels per stored item.
pub const LIVE_SET_LEVELS_PER_BAND: usize = 4;
/// Most bands a live-set tree may have: `16^15` leaves, `2^68` data segments.
pub const MAX_LIVE_SET_BANDS: usize = 15;

/// A leaf of the live-set tree: bit `i` (byte `i / 8`, bit `i % 8`) is data segment
/// `leaf × 256 + i`.
pub type LiveSetWord = [u8; 32];

/// A node of the live-set tree (AIP-3 Section 4a): the hash of its subtree and the number of live
/// data segments below it. The empty subtree is the all-zero node.
#[derive(
    Debug,
    Default,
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
pub struct LiveSetNode {
    /// Hash of the subtree
    pub hash: Blake3Hash,
    /// Live data segments below
    pub count: u64,
}

impl LiveSetNode {
    /// The empty subtree
    pub const EMPTY: Self = Self {
        hash: Blake3Hash::new([0; 32]),
        count: 0,
    };

    /// Whether this is the empty subtree
    pub fn is_empty(&self) -> bool {
        *self == Self::EMPTY
    }
}

/// Whether bit `bit` of a leaf word is set.
pub fn live_set_word_bit(word: &LiveSetWord, bit: u64) -> bool {
    word[(bit / 8) as usize] >> (bit % 8) & 1 == 1
}

/// Set or clear bit `bit` of a leaf word.
pub fn set_live_set_word_bit(word: &mut LiveSetWord, bit: u64, live: bool) {
    let mask = 1u8 << (bit % 8);
    if live {
        word[(bit / 8) as usize] |= mask;
    } else {
        word[(bit / 8) as usize] &= !mask;
    }
}

/// Node of a leaf word: `blake3("aip3-live-word" ‖ word)` and its number of set bits.
pub fn live_set_word_node(word: &LiveSetWord) -> LiveSetNode {
    if word == &[0; 32] {
        return LiveSetNode::EMPTY;
    }
    let mut b = [0u8; 14 + 32];
    b[..14].copy_from_slice(b"aip3-live-word");
    b[14..].copy_from_slice(word);
    LiveSetNode {
        hash: blake3_hash(&b),
        count: word.iter().map(|byte| u64::from(byte.count_ones())).sum(),
    }
}

/// Parent of two nodes: `blake3(left.hash ‖ left.count ‖ right.hash ‖ right.count)`, or the empty
/// node if both are empty.
pub fn live_set_parent(left: &LiveSetNode, right: &LiveSetNode) -> LiveSetNode {
    if left.is_empty() && right.is_empty() {
        return LiveSetNode::EMPTY;
    }
    let mut b = [0u8; 80];
    b[..32].copy_from_slice(left.hash.as_ref());
    b[32..40].copy_from_slice(&left.count.to_le_bytes());
    b[40..72].copy_from_slice(right.hash.as_ref());
    b[72..].copy_from_slice(&right.count.to_le_bytes());
    LiveSetNode {
        hash: blake3_hash(&b),
        count: left.count.saturating_add(right.count),
    }
}

/// The node four levels above 16 consecutive nodes.
pub fn live_set_reduce(entries: &[LiveSetNode; LIVE_SET_GROUP]) -> LiveSetNode {
    let mut level = *entries;
    let mut len = LIVE_SET_GROUP;
    while len > 1 {
        for i in 0..len / 2 {
            level[i] = live_set_parent(&level[2 * i], &level[2 * i + 1]);
        }
        len /= 2;
    }
    level[0]
}

/// Siblings of entry `slot` within an item, bottom-up: the four nodes a proof needs to climb from
/// the entry to the item's reduced node.
pub fn live_set_item_siblings(
    entries: &[LiveSetNode; LIVE_SET_GROUP],
    slot: usize,
) -> [LiveSetNode; LIVE_SET_LEVELS_PER_BAND] {
    let mut level = *entries;
    let mut len = LIVE_SET_GROUP;
    let mut i = slot;
    let mut siblings = [LiveSetNode::EMPTY; LIVE_SET_LEVELS_PER_BAND];
    for sibling in siblings.iter_mut() {
        *sibling = level[i ^ 1];
        for j in 0..len / 2 {
            level[j] = live_set_parent(&level[2 * j], &level[2 * j + 1]);
        }
        len /= 2;
        i /= 2;
    }
    siblings
}

/// Bands of the smallest tree holding `leaves` leaves: `0` for none, else the smallest `h ≥ 1`
/// with `16^h ≥ leaves`. Roots are always computed at this height, so a tree's root does not
/// depend on how it was built.
pub fn live_set_bands(leaves: u64) -> u8 {
    if leaves == 0 {
        return 0;
    }
    let mut h = 1u8;
    while (LIVE_SET_GROUP as u64).saturating_pow(u32::from(h)) < leaves {
        h += 1;
    }
    h
}

/// Commitment to a live-set version: `blake3("aip3-live-root" ‖ bands ‖ count ‖ hash)` of the
/// tree's root node.
pub fn live_set_commitment(bands: u8, root: &LiveSetNode) -> Blake3Hash {
    let mut b = [0u8; 14 + 1 + 8 + 32];
    b[..14].copy_from_slice(b"aip3-live-root");
    b[14] = bands;
    b[15..23].copy_from_slice(&root.count.to_le_bytes());
    b[23..].copy_from_slice(root.hash.as_ref());
    blake3_hash(&b)
}

/// Commitment to the live set made of `segments`, in any order.
///
/// Builds a [`LiveSetTree`] with [`LiveSetTree::new`], so it allocates in proportion to the largest
/// index: for lists the caller built itself. Use [`LiveSetTree::new_bounded`] for lists received
/// from elsewhere.
pub fn live_set_root(segments: &[DataSegmentIndex]) -> Blake3Hash {
    LiveSetTree::new(segments).root()
}

/// Proof that the `index`-th live segment of `segments` is what it is, as
/// [`verify_live_set_membership`] checks it. `None` if `index` is out of range.
///
/// Like [`live_set_root`], for lists the caller built itself.
pub fn live_set_proof(segments: &[DataSegmentIndex], index: u64) -> Option<LiveSetProof> {
    LiveSetTree::new(segments).proof(index)
}

/// PoC-2: a whole live-set tree in memory, for farmers, the node's RPC and tests. The runtime keeps
/// the same tree in storage (`pallet-subspace`); both give the same root for the same set.
#[derive(Debug, Clone)]
pub struct LiveSetTree {
    /// Live segments in increasing order: `live_v[i]` is `segments[i]`
    segments: Vec<DataSegmentIndex>,
    /// Leaf words; missing trailing words are zero
    words: Vec<LiveSetWord>,
    /// Node levels, leaves first, `4 × bands` levels above them; missing nodes are empty
    levels: Vec<Vec<LiveSetNode>>,
    bands: u8,
}

impl LiveSetTree {
    /// Build the tree of a set of live data segments.
    ///
    /// Allocates one leaf word per 256 indexes up to the largest index, before anything is
    /// checked: a single huge index exhausts memory. Use it only for lists the caller built
    /// itself; a caller holding a list it received (from a node, an RPC, a file) must use
    /// [`Self::new_bounded`].
    pub fn new(segments: &[DataSegmentIndex]) -> Self {
        let mut segments = segments.to_vec();
        segments.sort_unstable();
        segments.dedup();
        let leaves = segments
            .last()
            .map_or(0, |last| last.0 / LIVE_SET_LEAF_BITS + 1);
        let mut words = vec![[0u8; 32]; leaves as usize];
        for segment in &segments {
            set_live_set_word_bit(
                &mut words[(segment.0 / LIVE_SET_LEAF_BITS) as usize],
                segment.0 % LIVE_SET_LEAF_BITS,
                true,
            );
        }
        let bands = live_set_bands(leaves);
        let mut levels = vec![words.iter().map(live_set_word_node).collect::<Vec<_>>()];
        for _ in 0..usize::from(bands) * LIVE_SET_LEVELS_PER_BAND {
            let below = levels.last().expect("non-empty; qed");
            let next = below
                .chunks(2)
                .map(|c| live_set_parent(&c[0], c.get(1).unwrap_or(&LiveSetNode::EMPTY)))
                .collect();
            levels.push(next);
        }
        Self {
            segments,
            words,
            levels,
            bands,
        }
    }

    /// Build the tree of an untrusted list of live data segments, or `None` if any index is at
    /// or above `index_bound`. Memory stays within one leaf word per 256 indexes below the bound.
    ///
    /// The bound is exclusive: pass the chain's number of data segments ever registered
    /// (`pallet_subspace::Pallet::data_segment_count`), above every valid index.
    pub fn new_bounded(segments: &[DataSegmentIndex], index_bound: u64) -> Option<Self> {
        if segments.iter().any(|segment| segment.0 >= index_bound) {
            return None;
        }
        Some(Self::new(segments))
    }

    /// Number of live segments
    pub fn len(&self) -> u64 {
        self.segments.len() as u64
    }

    /// Whether the set is empty
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// Live segments in increasing order
    pub fn segments(&self) -> &[DataSegmentIndex] {
        &self.segments
    }

    /// The `index`-th live segment
    pub fn segment(&self, index: u64) -> Option<DataSegmentIndex> {
        self.segments.get(usize::try_from(index).ok()?).copied()
    }

    /// Bands of the tree
    pub fn bands(&self) -> u8 {
        self.bands
    }

    /// Root node of the tree
    pub fn root_node(&self) -> LiveSetNode {
        if self.bands == 0 {
            return LiveSetNode::EMPTY;
        }
        self.levels
            .last()
            .and_then(|level| level.first())
            .copied()
            .unwrap_or(LiveSetNode::EMPTY)
    }

    /// Commitment to the set
    pub fn root(&self) -> Blake3Hash {
        live_set_commitment(self.bands, &self.root_node())
    }

    /// Proof of the `index`-th live segment, or `None` if out of range
    pub fn proof(&self, index: u64) -> Option<LiveSetProof> {
        let segment = self.segment(index)?;
        let mut position = (segment.0 / LIVE_SET_LEAF_BITS) as usize;
        let word = self.words[position];
        let mut siblings = Vec::with_capacity(self.levels.len() - 1);
        for level in &self.levels[..self.levels.len() - 1] {
            siblings.push(
                level
                    .get(position ^ 1)
                    .copied()
                    .unwrap_or(LiveSetNode::EMPTY),
            );
            position /= 2;
        }
        Some(LiveSetProof { word, siblings })
    }
}

/// Check that the `index`-th live segment of a version with `len` live segments, committed by
/// `root`, is `segment`.
///
/// The proof carries the leaf word holding `segment`'s bit and the sibling of every node on the
/// path to the root, with their counts. `index` must equal the live segments left of the path plus
/// the set bits below `segment`'s in its word.
pub fn verify_live_set_membership(
    root: &Blake3Hash,
    len: u64,
    index: u64,
    segment: DataSegmentIndex,
    proof: &LiveSetProof,
) -> bool {
    let levels = proof.siblings.len();
    if index >= len
        || levels == 0
        || !levels.is_multiple_of(LIVE_SET_LEVELS_PER_BAND)
        || levels > MAX_LIVE_SET_BANDS * LIVE_SET_LEVELS_PER_BAND
    {
        return false;
    }
    let bands = (levels / LIVE_SET_LEVELS_PER_BAND) as u8;
    let leaf = segment.0 / LIVE_SET_LEAF_BITS;
    let bit = segment.0 % LIVE_SET_LEAF_BITS;
    if leaf >> levels != 0 || !live_set_word_bit(&proof.word, bit) {
        return false;
    }
    let mut before = (0..bit)
        .filter(|b| live_set_word_bit(&proof.word, *b))
        .count() as u64;
    let mut node = live_set_word_node(&proof.word);
    let mut position = leaf;
    for sibling in &proof.siblings {
        node = if position.is_multiple_of(2) {
            live_set_parent(&node, sibling)
        } else {
            before = before.saturating_add(sibling.count);
            live_set_parent(sibling, &node)
        };
        position /= 2;
    }
    before == index && node.count == len && &live_set_commitment(bands, &node) == root
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PoC-2: proofs of every index verify, and tampered ones do not
    #[test]
    fn live_set_tree_proofs_verify() {
        for (len, stride) in [
            (0u64, 7u64),
            (1, 7),
            (5, 7),
            (17, 7),
            (40, 300),
            (300, 1),
            (9, 70_000),
        ] {
            let list = (0..len)
                .map(|i| DataSegmentIndex(i * stride + 3))
                .collect::<Vec<_>>();
            let tree = LiveSetTree::new(&list);
            let root = live_set_root(&list);
            assert_eq!(tree.root(), root);
            assert_eq!(tree.len(), len);
            for index in 0..len {
                let proof = tree.proof(index).unwrap();
                assert_eq!(
                    proof.siblings.len(),
                    usize::from(tree.bands()) * LIVE_SET_LEVELS_PER_BAND
                );
                let segment = list[index as usize];
                assert!(verify_live_set_membership(
                    &root, len, index, segment, &proof
                ));
                // Another index, segment or length does not verify
                assert!(
                    !verify_live_set_membership(
                        &root,
                        len,
                        (index + 1) % len.max(2),
                        segment,
                        &proof
                    ) || len == 1
                );
                assert!(!verify_live_set_membership(
                    &root,
                    len,
                    index,
                    DataSegmentIndex(segment.0 + 1),
                    &proof
                ));
                assert!(!verify_live_set_membership(
                    &root,
                    len + 1,
                    index,
                    segment,
                    &proof
                ));
                // A changed count or a dropped level does not verify
                let mut bad = proof.clone();
                bad.siblings[0].count += 1;
                assert!(!verify_live_set_membership(
                    &root, len, index, segment, &bad
                ));
                let mut short = proof.clone();
                short.siblings.pop();
                assert!(!verify_live_set_membership(
                    &root, len, index, segment, &short
                ));
            }
            assert_eq!(tree.proof(len), None);
        }
    }

    /// The root does not depend on order or duplicates, and the empty set has the empty root
    #[test]
    fn live_set_roots_are_canonical() {
        let a = [
            DataSegmentIndex(9),
            DataSegmentIndex(1),
            DataSegmentIndex(4_000),
        ];
        let b = [
            DataSegmentIndex(4_000),
            DataSegmentIndex(1),
            DataSegmentIndex(9),
            DataSegmentIndex(1),
        ];
        assert_eq!(live_set_root(&a), live_set_root(&b));
        assert_eq!(
            live_set_root(&[]),
            live_set_commitment(0, &LiveSetNode::EMPTY)
        );
        assert_ne!(live_set_root(&a[..2]), live_set_root(&a));
        let s = DataSegmentIndex(7);
        let tree = LiveSetTree::new(&[s]);
        let root = tree.root();
        let proof = tree.proof(0).unwrap();
        assert!(verify_live_set_membership(&root, 1, 0, s, &proof));
        assert!(!verify_live_set_membership(
            &root,
            1,
            0,
            DataSegmentIndex(8),
            &proof
        ));
        assert!(!verify_live_set_membership(&root, 2, 0, s, &proof));
    }

    /// The bounded constructor refuses indexes at or above the bound before allocating, and
    /// otherwise builds the same tree as `new`
    #[test]
    fn bounded_tree_rejects_out_of_range_indexes() {
        let list = [DataSegmentIndex(3), DataSegmentIndex(9)];
        assert_eq!(
            LiveSetTree::new_bounded(&list, 10).map(|tree| tree.root()),
            Some(live_set_root(&list))
        );
        assert!(LiveSetTree::new_bounded(&list, 9).is_none());
        assert!(LiveSetTree::new_bounded(&[], 0).is_some_and(|tree| tree.is_empty()));
        // Would allocate 2^56 words with `new`
        assert!(LiveSetTree::new_bounded(&[DataSegmentIndex(u64::MAX)], 1_000).is_none());
    }

    /// A valid proof at a tree of two bands, with its root, length, index and segment
    fn sample() -> (Blake3Hash, u64, u64, DataSegmentIndex, LiveSetProof) {
        let list = (0..40u64)
            .map(|i| DataSegmentIndex(i * 300 + 5))
            .collect::<Vec<_>>();
        let tree = LiveSetTree::new(&list);
        assert_eq!(tree.bands(), 2);
        let index = 21;
        let proof = tree.proof(index).unwrap();
        let segment = list[index as usize];
        assert!(verify_live_set_membership(
            &tree.root(),
            tree.len(),
            index,
            segment,
            &proof
        ));
        (tree.root(), tree.len(), index, segment, proof)
    }

    /// Hardening: every part of a proof is bound by the root
    #[test]
    fn tampered_proofs_do_not_verify() {
        let (root, len, index, segment, proof) = sample();
        let verify =
            |proof: &LiveSetProof| verify_live_set_membership(&root, len, index, segment, proof);

        // A flipped bit of the leaf word, the segment's own or any other
        for bit in 0..LIVE_SET_LEAF_BITS {
            let mut bad = proof.clone();
            let live = live_set_word_bit(&bad.word, bit);
            set_live_set_word_bit(&mut bad.word, bit, !live);
            assert!(!verify(&bad), "flipped bit {bit}");
        }
        for level in 0..proof.siblings.len() {
            // A tampered sibling hash
            let mut bad = proof.clone();
            let mut hash = *bad.siblings[level].hash;
            hash[0] ^= 1;
            bad.siblings[level].hash = Blake3Hash::new(hash);
            assert!(!verify(&bad), "hash at level {level}");
            // A tampered sibling count, up or down
            for delta in [1i64, -1] {
                let mut bad = proof.clone();
                let count = &mut bad.siblings[level].count;
                *count = count.wrapping_add_signed(delta);
                assert!(!verify(&bad), "count at level {level}");
            }
            // Counts moved between levels, keeping the total
            if level + 1 < proof.siblings.len() && proof.siblings[level].count > 0 {
                let mut bad = proof.clone();
                bad.siblings[level].count -= 1;
                bad.siblings[level + 1].count += 1;
                assert!(!verify(&bad), "moved count at level {level}");
            }
        }
        // An extra band of empty siblings, a partial band, or a band dropped
        let mut extra = proof.clone();
        extra
            .siblings
            .extend([LiveSetNode::EMPTY; LIVE_SET_LEVELS_PER_BAND]);
        assert!(!verify(&extra));
        let mut partial = proof.clone();
        partial.siblings.push(LiveSetNode::EMPTY);
        assert!(!verify(&partial));
        let mut dropped = proof.clone();
        dropped
            .siblings
            .truncate(proof.siblings.len() - LIVE_SET_LEVELS_PER_BAND);
        assert!(!verify(&dropped));
        let empty = LiveSetProof {
            word: proof.word,
            siblings: Vec::new(),
        };
        assert!(!verify(&empty));
    }

    /// A leaf beyond the tree's width shares the low bits of its path with a leaf inside it; the
    /// verifier must not let it through on the same siblings
    #[test]
    fn leaf_beyond_tree_width_does_not_verify() {
        let (root, len, index, segment, proof) = sample();
        let width_in_segments = (1u64 << proof.siblings.len()) * LIVE_SET_LEAF_BITS;
        for alias in [
            segment.0 + width_in_segments,
            segment.0 + 5 * width_in_segments,
            segment.0 | (1 << 63),
        ] {
            assert!(!verify_live_set_membership(
                &root,
                len,
                index,
                DataSegmentIndex(alias),
                &proof
            ));
        }
    }

    /// A proof of one version does not verify against another version's root, even for a segment
    /// at the same index in both
    #[test]
    fn proof_of_one_version_does_not_verify_against_another() {
        let v1 = [3u64, 700, 1_400, 9_000].map(DataSegmentIndex);
        let v2 = [3u64, 700, 1_400, 9_001].map(DataSegmentIndex);
        let (t1, t2) = (LiveSetTree::new(&v1), LiveSetTree::new(&v2));
        assert_eq!(t1.len(), t2.len());
        for index in 0..t1.len() {
            let proof = t1.proof(index).unwrap();
            let segment = v1[index as usize];
            assert!(verify_live_set_membership(
                &t1.root(),
                t1.len(),
                index,
                segment,
                &proof
            ));
            assert!(!verify_live_set_membership(
                &t2.root(),
                t2.len(),
                index,
                segment,
                &proof
            ));
        }
    }

    /// Decoding caps the siblings at the verifier's maximum, so a proof too deep to verify is
    /// rejected before it is read
    #[test]
    fn too_deep_proofs_are_rejected() {
        use crate::solutions::MAX_LIVE_SET_PROOF_DEPTH;
        use parity_scale_codec::{Decode, Encode};

        assert_eq!(
            MAX_LIVE_SET_PROOF_DEPTH,
            MAX_LIVE_SET_BANDS * LIVE_SET_LEVELS_PER_BAND
        );
        let deepest = LiveSetProof {
            word: [1; 32],
            siblings: vec![LiveSetNode::EMPTY; MAX_LIVE_SET_PROOF_DEPTH],
        };
        assert_eq!(
            LiveSetProof::decode(&mut &deepest.encode()[..]).unwrap(),
            deepest
        );
        let too_deep = LiveSetProof {
            word: [1; 32],
            siblings: vec![LiveSetNode::EMPTY; MAX_LIVE_SET_PROOF_DEPTH + 1],
        };
        assert!(LiveSetProof::decode(&mut &too_deep.encode()[..]).is_err());
        assert!(LiveSetProof::new(too_deep.word, too_deep.siblings.clone()).is_err());
        // The verifier refuses it too, whatever the root
        assert!(!verify_live_set_membership(
            &Blake3Hash::default(),
            1,
            0,
            DataSegmentIndex(0),
            &too_deep
        ));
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
