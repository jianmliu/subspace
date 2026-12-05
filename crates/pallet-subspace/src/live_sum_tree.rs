//! PoC-2: the live-set tree of AIP-3 Section 4a in runtime storage.
//!
//! The tree is the one `subspace_core_primitives::data_slots` defines: leaves are 256-bit words of
//! the live bitvector, and every node carries the number of live segments below it. Storage holds
//! it in items of 16 entries (four levels): band 0 items hold 16 leaf words, items of higher bands
//! hold 16 nodes. Each item is keyed by the hash of the node it reduces to, so items are immutable:
//! an update writes new items along the changed paths, and every sealed version stays readable from
//! its root. Empty subtrees are the empty node and take no storage.
//!
//! Not in the PoC: deleting items no kept version needs (reference counts, or farmers keeping the
//! proofs of their slots once filled).

use crate::pallet::{Config, LiveTreeLeafItems, LiveTreeNodeItems, LiveWorkingTree};
use sp_std::collections::btree_map::BTreeMap;
use sp_std::vec::Vec;
use subspace_core_primitives::data_slots::{
    LIVE_SET_GROUP, LIVE_SET_LEAF_BITS, LiveSetNode, LiveSetWord, live_set_bands,
    live_set_item_siblings, live_set_reduce, live_set_word_bit, live_set_word_node,
    set_live_set_word_bit,
};
use subspace_core_primitives::segments::DataSegmentIndex;
use subspace_core_primitives::solutions::LiveSetProof;

/// `B_live`: leaf updates applied per block (AIP-3 Section 4a). PoC-2 measured 4% of normal
/// dispatch at 100 times today's live set (implementation plan, Section 5.1).
pub const LIVE_SET_LEAF_UPDATES_PER_BLOCK: u32 = 512;

/// Storage traffic and hashing of one update.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct UpdateStats {
    /// Items read
    pub reads: u32,
    /// Items written
    pub writes: u32,
    /// Distinct leaves changed
    pub leaves: u32,
}

/// A change to one leaf: set some bits, or replace the whole word.
#[derive(Debug, Clone)]
pub enum LeafChange {
    /// `(bit, live)` in order
    Bits(Vec<(u64, bool)>),
    /// The new word
    Word(LiveSetWord),
}

fn apply_leaf_change(word: &mut LiveSetWord, change: &LeafChange) {
    match change {
        LeafChange::Bits(bits) => {
            for (bit, live) in bits {
                set_live_set_word_bit(word, *bit, *live);
            }
        }
        LeafChange::Word(new) => *word = *new,
    }
}

fn leaf_item<T: Config>(node: &LiveSetNode, stats: &mut UpdateStats) -> [LiveSetWord; LIVE_SET_GROUP] {
    if node.is_empty() {
        return [[0; 32]; LIVE_SET_GROUP];
    }
    stats.reads += 1;
    LiveTreeLeafItems::<T>::get(node.hash).expect("items of reachable nodes are kept; qed")
}

fn node_item<T: Config>(node: &LiveSetNode, stats: &mut UpdateStats) -> [LiveSetNode; LIVE_SET_GROUP] {
    if node.is_empty() {
        return [LiveSetNode::EMPTY; LIVE_SET_GROUP];
    }
    stats.reads += 1;
    LiveTreeNodeItems::<T>::get(node.hash).expect("items of reachable nodes are kept; qed")
}

/// Entries of the item under `node` at `band`, as nodes.
fn item_entries<T: Config>(band: u8, node: &LiveSetNode) -> [LiveSetNode; LIVE_SET_GROUP] {
    let mut stats = UpdateStats::default();
    if band == 0 {
        let words = leaf_item::<T>(node, &mut stats);
        core::array::from_fn(|i| live_set_word_node(&words[i]))
    } else {
        node_item::<T>(node, &mut stats)
    }
}

fn leaves_per_entry(band: u8) -> u64 {
    (LIVE_SET_GROUP as u64).pow(u32::from(band))
}

/// Apply `changes` (sorted by leaf, all within the item) to the item under `node` at `band`, whose
/// first leaf is `first_leaf`, and return the item's new node.
fn update<T: Config>(
    band: u8,
    node: LiveSetNode,
    first_leaf: u64,
    changes: &[(u64, LeafChange)],
    stats: &mut UpdateStats,
) -> LiveSetNode {
    if band == 0 {
        let mut words = leaf_item::<T>(&node, stats);
        for (leaf, change) in changes {
            apply_leaf_change(&mut words[(leaf - first_leaf) as usize], change);
        }
        let entries = core::array::from_fn(|i| live_set_word_node(&words[i]));
        let new = live_set_reduce(&entries);
        if !new.is_empty() && new != node {
            LiveTreeLeafItems::<T>::insert(new.hash, words);
            stats.writes += 1;
        }
        return new;
    }
    let mut entries = node_item::<T>(&node, stats);
    let span = leaves_per_entry(band);
    let mut start = 0;
    while start < changes.len() {
        let slot = ((changes[start].0 - first_leaf) / span) as usize;
        let mut end = start;
        while end < changes.len() && ((changes[end].0 - first_leaf) / span) as usize == slot {
            end += 1;
        }
        entries[slot] = update::<T>(
            band - 1,
            entries[slot],
            first_leaf + slot as u64 * span,
            &changes[start..end],
            stats,
        );
        start = end;
    }
    let new = live_set_reduce(&entries);
    if !new.is_empty() && new != node {
        LiveTreeNodeItems::<T>::insert(new.hash, entries);
        stats.writes += 1;
    }
    new
}

/// Apply leaf changes to the working tree, growing or shrinking it to its minimal height.
pub fn apply_leaf_changes<T: Config>(changes: BTreeMap<u64, LeafChange>) -> UpdateStats {
    let mut stats = UpdateStats {
        leaves: changes.len() as u32,
        ..Default::default()
    };
    let (mut bands, mut root) = LiveWorkingTree::<T>::get();
    let Some(last_leaf) = changes.keys().next_back().copied() else {
        return stats;
    };
    // Grow: the old root becomes entry 0 of a new top item
    let needed = live_set_bands(last_leaf + 1);
    while bands < needed {
        if !root.is_empty() && bands >= 1 {
            let mut entries = [LiveSetNode::EMPTY; LIVE_SET_GROUP];
            entries[0] = root;
            root = live_set_reduce(&entries);
            LiveTreeNodeItems::<T>::insert(root.hash, entries);
            stats.writes += 1;
        }
        bands += 1;
    }
    let changes: Vec<(u64, LeafChange)> = changes.into_iter().collect();
    root = update::<T>(bands - 1, root, 0, &changes, &mut stats);
    // Shrink while the top item holds only entry 0
    while bands > 1 && !root.is_empty() {
        let entries = item_entries::<T>(bands - 1, &root);
        if entries[1..].iter().any(|entry| !entry.is_empty()) {
            break;
        }
        root = entries[0];
        bands -= 1;
    }
    if root.is_empty() {
        bands = 0;
    }
    LiveWorkingTree::<T>::put((bands, root));
    stats
}

/// Set or clear segments in the working tree.
pub fn apply_segment_changes<T: Config>(changes: &[(DataSegmentIndex, bool)]) -> UpdateStats {
    let mut by_leaf: BTreeMap<u64, LeafChange> = BTreeMap::new();
    for (segment, live) in changes {
        let leaf = segment.0 / LIVE_SET_LEAF_BITS;
        let bit = segment.0 % LIVE_SET_LEAF_BITS;
        match by_leaf
            .entry(leaf)
            .or_insert_with(|| LeafChange::Bits(Vec::new()))
        {
            LeafChange::Bits(bits) => bits.push((bit, *live)),
            LeafChange::Word(_) => unreachable!("only bits here; qed"),
        }
    }
    apply_leaf_changes::<T>(by_leaf)
}

/// Every live segment of the tree `(bands, root)`, in increasing order.
pub fn members<T: Config>(bands: u8, root: &LiveSetNode) -> Vec<DataSegmentIndex> {
    let mut out = Vec::new();
    if bands > 0 {
        collect::<T>(bands - 1, root, 0, &mut out);
    }
    out
}

fn collect<T: Config>(band: u8, node: &LiveSetNode, first_leaf: u64, out: &mut Vec<DataSegmentIndex>) {
    if node.is_empty() {
        return;
    }
    if band == 0 {
        let mut stats = UpdateStats::default();
        for (slot, word) in leaf_item::<T>(node, &mut stats).iter().enumerate() {
            for bit in 0..LIVE_SET_LEAF_BITS {
                if live_set_word_bit(word, bit) {
                    out.push(DataSegmentIndex(
                        (first_leaf + slot as u64) * LIVE_SET_LEAF_BITS + bit,
                    ));
                }
            }
        }
        return;
    }
    let span = leaves_per_entry(band);
    for (slot, entry) in item_entries::<T>(band, node).iter().enumerate() {
        collect::<T>(band - 1, entry, first_leaf + slot as u64 * span, out);
    }
}

/// The `index`-th live segment of the tree `(bands, root)` and its proof, by descending by counts.
pub fn membership<T: Config>(
    bands: u8,
    root: &LiveSetNode,
    mut index: u64,
) -> Option<(DataSegmentIndex, LiveSetProof)> {
    if bands == 0 || index >= root.count {
        return None;
    }
    let mut node = *root;
    let mut first_leaf = 0u64;
    // Siblings per band, top band first
    let mut per_band = Vec::with_capacity(usize::from(bands));
    for band in (1..bands).rev() {
        let entries = item_entries::<T>(band, &node);
        let slot = pick(&entries, &mut index)?;
        per_band.push(live_set_item_siblings(&entries, slot));
        first_leaf += slot as u64 * leaves_per_entry(band);
        node = entries[slot];
    }
    let mut stats = UpdateStats::default();
    let words = leaf_item::<T>(&node, &mut stats);
    let entries = core::array::from_fn(|i| live_set_word_node(&words[i]));
    let slot = pick(&entries, &mut index)?;
    per_band.push(live_set_item_siblings(&entries, slot));
    let word = words[slot];
    let bit = (0..LIVE_SET_LEAF_BITS)
        .filter(|bit| live_set_word_bit(&word, *bit))
        .nth(index as usize)?;
    let segment = DataSegmentIndex((first_leaf + slot as u64) * LIVE_SET_LEAF_BITS + bit);
    let siblings = per_band.into_iter().rev().flatten().collect();
    Some((segment, LiveSetProof::new(word, siblings).ok()?))
}

fn pick(entries: &[LiveSetNode; LIVE_SET_GROUP], index: &mut u64) -> Option<usize> {
    for (slot, entry) in entries.iter().enumerate() {
        if *index < entry.count {
            return Some(slot);
        }
        *index -= entry.count;
    }
    None
}
