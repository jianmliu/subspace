//! PoC-2: the live-set sum tree of AIP-3 Section 4a, updated in place under a per-block budget.
//!
//! Leaves are 256-bit words of the live bitvector over `data_index`. Every node carries the number
//! of live segments below it, so `live_v[i]` is found by descending by counts. Empty subtrees are
//! the all-zero node and take no storage. Nodes are stored in items of 16 entries: band 0 holds 16
//! leaf words, band `b ≥ 1` holds 16 nodes of level `4b`; the 15 nodes in between are recomputed
//! when an item changes. Versions (copy-on-write) are not modelled: an update overwrites items in
//! place, which writes the same number of items as copy-on-write would.

use crate::pallet::{Config, LiveTreeBands, LiveTreeLeaves, LiveTreeNodes, LiveTreeRoot};
#[cfg(not(feature = "std"))]
use alloc::vec::Vec;
use alloc::collections::BTreeMap;
use parity_scale_codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use scale_info::TypeInfo;
use subspace_core_primitives::hashes::blake3_hash;

/// Live segments per leaf.
pub const LEAF_BITS: u64 = 256;
/// Entries per storage item, and levels per band (`16 = 2^4`).
pub const GROUP: usize = 16;
const GROUP_LOG2: u32 = 4;

/// A leaf: 256 bits of the live bitvector.
pub type Word = [u8; 32];

/// A tree node: hash of the subtree, and live segments below it.
#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, Encode, Decode, DecodeWithMemTracking, TypeInfo, MaxEncodedLen,
)]
pub struct Node {
    pub hash: [u8; 32],
    pub count: u64,
}

impl Node {
    fn is_empty(&self) -> bool {
        self.count == 0 && self.hash == [0; 32]
    }
}

/// Storage traffic and hashing of one call to [`apply_updates`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct UpdateStats {
    pub reads: u32,
    pub writes: u32,
    pub hashes: u32,
}

fn leaf_node(word: &Word) -> Node {
    if word == &[0; 32] {
        return Node::default();
    }
    let mut b = [0u8; 4 + 32];
    b[..4].copy_from_slice(b"leaf");
    b[4..].copy_from_slice(word);
    Node {
        hash: *blake3_hash(&b),
        count: word.iter().map(|byte| byte.count_ones() as u64).sum(),
    }
}

fn parent(left: &Node, right: &Node, hashes: &mut u32) -> Node {
    if left.is_empty() && right.is_empty() {
        return Node::default();
    }
    *hashes += 1;
    let mut b = [0u8; 80];
    b[..32].copy_from_slice(&left.hash);
    b[32..40].copy_from_slice(&left.count.to_le_bytes());
    b[40..72].copy_from_slice(&right.hash);
    b[72..].copy_from_slice(&right.count.to_le_bytes());
    Node {
        hash: *blake3_hash(&b),
        count: left.count + right.count,
    }
}

/// The node four levels above 16 consecutive nodes.
fn reduce(entries: &[Node; GROUP], hashes: &mut u32) -> Node {
    let mut level = *entries;
    let mut len = GROUP;
    while len > 1 {
        for i in 0..len / 2 {
            level[i] = parent(&level[2 * i], &level[2 * i + 1], hashes);
        }
        len /= 2;
    }
    level[0]
}

/// Number of bands for `leaves` leaves: the smallest `h ≥ 1` with `16^h ≥ leaves`.
pub fn bands_for(leaves: u64) -> u8 {
    let mut h = 1u8;
    while (GROUP as u64).saturating_pow(h as u32) < leaves {
        h += 1;
    }
    h
}

/// Set leaf words and update the tree up to the root.
pub fn apply_updates<T: Config>(updates: &[(u64, Word)], bands: u8) -> UpdateStats {
    let mut stats = UpdateStats::default();
    // The PoC fixes the height at the first update. Growing it would make the old root entry 0
    // of a new top item, one write per new band.
    let old_bands = LiveTreeBands::<T>::get();
    stats.reads += 1;
    if old_bands == 0 {
        LiveTreeBands::<T>::put(bands);
        stats.writes += 1;
    } else {
        assert_eq!(bands, old_bands, "PoC: fixed height");
    }

    // Band 0: leaf items
    let mut by_item: BTreeMap<u64, Vec<(usize, Word)>> = BTreeMap::new();
    for (leaf, word) in updates {
        by_item
            .entry(leaf / GROUP as u64)
            .or_default()
            .push(((leaf % GROUP as u64) as usize, *word));
    }
    let mut changed: BTreeMap<u64, Node> = BTreeMap::new();
    for (item_index, words) in by_item {
        let mut item = LiveTreeLeaves::<T>::get(item_index);
        stats.reads += 1;
        for (slot, word) in words {
            item[slot] = word;
        }
        let nodes = core::array::from_fn(|i| leaf_node(&item[i]));
        stats.hashes += GROUP as u32;
        if item == [[0; 32]; GROUP] {
            LiveTreeLeaves::<T>::remove(item_index);
        } else {
            LiveTreeLeaves::<T>::insert(item_index, item);
        }
        stats.writes += 1;
        changed.insert(item_index, reduce(&nodes, &mut stats.hashes));
    }

    // Bands 1..bands: node items
    for band in 1..bands {
        let mut by_item: BTreeMap<u64, Vec<(usize, Node)>> = BTreeMap::new();
        for (index, node) in core::mem::take(&mut changed) {
            by_item
                .entry(index / GROUP as u64)
                .or_default()
                .push(((index % GROUP as u64) as usize, node));
        }
        for (item_index, nodes) in by_item {
            let mut item = LiveTreeNodes::<T>::get(band, item_index);
            stats.reads += 1;
            for (slot, node) in nodes {
                item[slot] = node;
            }
            if item.iter().all(Node::is_empty) {
                LiveTreeNodes::<T>::remove(band, item_index);
            } else {
                LiveTreeNodes::<T>::insert(band, item_index, item);
            }
            stats.writes += 1;
            changed.insert(item_index, reduce(&item, &mut stats.hashes));
        }
    }
    if let Some(root) = changed.get(&0) {
        debug_assert_eq!(changed.len(), 1);
        LiveTreeRoot::<T>::put(root);
        stats.writes += 1;
    }
    stats
}

/// The root of the tree, as stored.
pub fn root<T: Config>() -> Node {
    LiveTreeRoot::<T>::get()
}

/// Root of a bitvector given as leaf words, computed directly, for tests.
pub fn root_of_words(words: &[Word], bands: u8) -> Node {
    let mut hashes = 0;
    let mut level: Vec<Node> = words.iter().map(leaf_node).collect();
    let target = (GROUP as u64).pow(bands as u32) as usize;
    level.resize(target, Node::default());
    for _ in 0..(bands as u32 * GROUP_LOG2) {
        level = level
            .chunks(2)
            .map(|c| parent(&c[0], &c[1], &mut hashes))
            .collect();
    }
    level[0]
}

/// `live_v[i]`: the position of the `i`-th set bit, found by descending by counts.
pub fn select<T: Config>(mut i: u64) -> Option<u64> {
    let bands = LiveTreeBands::<T>::get();
    let root = LiveTreeRoot::<T>::get();
    if i >= root.count {
        return None;
    }
    let mut index = 0u64;
    for band in (1..bands).rev() {
        let item = LiveTreeNodes::<T>::get(band, index);
        let mut slot = 0;
        while item[slot].count <= i {
            i -= item[slot].count;
            slot += 1;
        }
        index = index * GROUP as u64 + slot as u64;
    }
    let item = LiveTreeLeaves::<T>::get(index);
    for (slot, word) in item.iter().enumerate() {
        for (byte_index, byte) in word.iter().enumerate() {
            let ones = byte.count_ones() as u64;
            if i < ones {
                let mut b = *byte;
                for bit in 0..8 {
                    if b & 1 == 1 {
                        if i == 0 {
                            return Some(
                                (index * GROUP as u64 + slot as u64) * LEAF_BITS
                                    + byte_index as u64 * 8
                                    + bit,
                            );
                        }
                        i -= 1;
                    }
                    b >>= 1;
                }
            }
            i -= ones;
        }
    }
    None
}
