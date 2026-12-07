//! PoC-2: the live-set tree of AIP-3 Section 4a in runtime storage.
//!
//! The tree is the one `subspace_core_primitives::data_slots` defines: leaves are 256-bit words of
//! the live bitvector, and every node carries the number of live segments below it. Storage holds
//! it in items of 16 entries (four levels): band 0 items hold 16 leaf words, items of higher bands
//! hold 16 nodes. Empty subtrees are the empty node and take no storage.
//!
//! Items are keyed by their position (band and first leaf) and their *birth*, the version they were
//! written for: the working tree is the next version, its generation. Each node item also stores
//! the births of its entries, so a reader descends from a root and its birth. That gives:
//!
//! - **Copy on write per version.** Changing an item of the current generation overwrites it in
//!   place, so the many updates between two versions leave no garbage. Changing an item born
//!   earlier writes a new one, and the old one stays for the sealed versions that hold it.
//! - **No sharing.** Two equal subtrees at different positions are different items, so an item has
//!   exactly one position and one lifetime: from its birth up to the generation that replaced it.
//!   When an item born at `b` is replaced in generation `g > b`, versions `b..g` hold it, and it
//!   is recorded as retired at `g - 1`, its last version. It is deleted once version `g - 1` is
//!   no longer kept ([`prune`]). An item replaced in its own generation is in no version and is
//!   deleted at once.
//!
//! Roots and lengths of every version stay in `LiveSetVersions`; only the items of old versions
//! go. A farmer keeps the proof of a slot from when it filled it: a version's proofs never change.

use crate::Config;
use crate::pallet::{
    CurrentLiveSetVersion, LiveTreeLeafItems, LiveTreeNodeItems, LiveTreePruneCursor,
    LiveTreeRetired, LiveWorkingTree,
};
use frame_support::traits::Get;
use frame_support::weights::Weight;
use parity_scale_codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use scale_info::TypeInfo;
use sp_std::collections::btree_map::BTreeMap;
use sp_std::vec::Vec;
use subspace_core_primitives::data_slots::{
    LIVE_SET_GROUP, LIVE_SET_LEAF_BITS, LiveSetNode, LiveSetWord, MAX_LIVE_SET_BANDS,
    live_set_bands, live_set_item_siblings, live_set_reduce, live_set_word_bit, live_set_word_node,
    set_live_set_word_bit,
};
use subspace_core_primitives::segments::DataSegmentIndex;
use subspace_core_primitives::solutions::LiveSetProof;

/// `B_live`: most leaf updates applied per block (AIP-3 Section 4a), within what remains of the
/// block's PoC-2 budget after ticket work and expiry (`OnInitializeBudget`); at least
/// [`LIVE_SET_MIN_CHANGES_PER_BLOCK`] changes are applied whatever the budget. PoC-2 measured 4%
/// of normal dispatch at 100 times today's live set (implementation plan, Section 5.1).
pub const LIVE_SET_LEAF_UPDATES_PER_BLOCK: u32 = 512;

/// Most queued changes (entries, not leaves) applied per block, within the budget. Each applied
/// addition also writes its segment's `first_live_version`, so this bounds that work; a quarter
/// of a blob of 4,096 segments (4 of its 16 leaves). It also bounds the changes the seal applies.
pub const LIVE_SET_CHANGES_PER_BLOCK: u32 = 1_024;

/// Queued changes applied in every block even when the PoC-2 budget is spent, so that the live
/// set always progresses: 64 changes, at most 64 leaf updates (about 147 ms on the deepest tree).
/// With only one, a backlog of large `AtHeight` releases could hold the live set at one change a
/// block for hundreds of blocks and fill `LiveSetChanges`, after which `set_blob_live` fails.
pub const LIVE_SET_MIN_CHANGES_PER_BLOCK: u32 = 64;

/// Leaf updates `advance_live_set_version` applies itself before sealing, on top of what
/// `on_initialize` applied. Small, so that its declared worst case (every leaf touching an item
/// in each of [`MAX_LIVE_SET_BANDS`] bands) fits in a block; whatever is left waits for the next
/// blocks' `on_initialize` and the next version.
pub const LIVE_SET_LEAF_UPDATES_PER_SEAL: u32 = 128;

/// Most queued changes `LiveSetChanges` holds. A status change that would queue more fails with
/// `LiveSetChangesFull`, and hard expiry waits for room, so the queue decoded and rewritten in each
/// block's `on_initialize` stays within about 150 KB. It holds four of the largest blobs.
pub const MAX_QUEUED_LIVE_SET_CHANGES: u32 = 16_384;

/// Retired items deleted per block. At 100 times today's live set the whole tree is about 22,500
/// items, so even a version that replaced all of them is pruned in 44 blocks.
pub const LIVE_SET_ITEM_DELETIONS_PER_BLOCK: u32 = 512;

/// Units of pruning work (an item deleted, or a version found drained) done in every block even
/// when the PoC-2 budget is spent.
pub const LIVE_SET_MIN_ITEM_DELETIONS_PER_BLOCK: u32 = 1;

/// Versions before the active one whose items are kept, so that farmers switching from the
/// previous version can still fetch its proofs.
pub const LIVE_SET_TREE_VERSIONS_BEFORE_ACTIVE: u32 = 1;

/// Where an item is: the version it was written for, its band and its first leaf.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    DecodeWithMemTracking,
    TypeInfo,
    MaxEncodedLen,
)]
pub struct LiveTreeItemKey {
    /// Version the item was written for
    pub birth: u32,
    /// Band: 0 for items of leaf words
    pub band: u8,
    /// First leaf below the item
    pub first_leaf: u64,
}

/// An item of band 1 or higher: 16 nodes and the births of their items.
#[derive(
    Debug, Clone, PartialEq, Eq, Encode, Decode, DecodeWithMemTracking, TypeInfo, MaxEncodedLen,
)]
pub struct LiveTreeNodeItem {
    /// Entries
    pub entries: [LiveSetNode; LIVE_SET_GROUP],
    /// Birth of each entry's item; 0 for empty entries
    pub births: [u32; LIVE_SET_GROUP],
}

impl LiveTreeNodeItem {
    const EMPTY: Self = Self {
        entries: [LiveSetNode::EMPTY; LIVE_SET_GROUP],
        births: [0; LIVE_SET_GROUP],
    };
}

/// A tree: its bands, root node, and the birth of its root item.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Encode,
    Decode,
    DecodeWithMemTracking,
    TypeInfo,
    MaxEncodedLen,
)]
pub struct LiveTreeRoot {
    /// Bands; 0 for the empty tree
    pub bands: u8,
    /// Root node
    pub node: LiveSetNode,
    /// Birth of the root item; 0 for the empty tree
    pub birth: u32,
}

impl Default for LiveTreeRoot {
    fn default() -> Self {
        Self {
            bands: 0,
            node: LiveSetNode::EMPTY,
            birth: 0,
        }
    }
}

/// Storage traffic and hashing of one update or pruning step.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct UpdateStats {
    /// Items read
    pub reads: u32,
    /// Items written, and retirements recorded
    pub writes: u32,
    /// Items and retirement records deleted
    pub deletes: u32,
    /// Distinct leaves changed
    pub leaves: u32,
}

impl UpdateStats {
    /// Weight of this storage traffic: database reads and writes (a delete is a write) under the
    /// runtime's `DbWeight`, and the compute of every item written or retired (benchmark
    /// `live_tree_item_hashing`: an item decoded, hashed and encoded, in wasm).
    pub fn weight<T: Config>(&self) -> Weight {
        use crate::weights::WeightInfo;
        T::DbWeight::get()
            .reads_writes(
                u64::from(self.reads),
                u64::from(self.writes).saturating_add(u64::from(self.deletes)),
            )
            .saturating_add(T::WeightInfo::live_tree_item_hashing(self.writes))
    }

    /// Most traffic [`apply_leaf_changes`] can cause for `leaves` distinct leaves: each leaf
    /// touches at most one item per band (one read, one write, one retirement), and the tree may
    /// grow or shrink by every band once.
    pub fn apply_bound(leaves: u32) -> Self {
        let bands = MAX_LIVE_SET_BANDS as u32;
        let items = leaves.saturating_mul(bands).saturating_add(bands);
        Self {
            reads: items,
            writes: items.saturating_add(bands),
            deletes: items,
            leaves,
        }
    }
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

/// The version the working tree will be sealed as.
pub fn working_generation<T: Config>() -> u32 {
    CurrentLiveSetVersion::<T>::get().map_or(1, |version| version + 1)
}

fn key(birth: u32, band: u8, first_leaf: u64) -> LiveTreeItemKey {
    LiveTreeItemKey {
        birth,
        band,
        first_leaf,
    }
}

fn leaf_item<T: Config>(
    node: &LiveSetNode,
    key: LiveTreeItemKey,
    stats: &mut UpdateStats,
) -> [LiveSetWord; LIVE_SET_GROUP] {
    if node.is_empty() {
        return [[0; 32]; LIVE_SET_GROUP];
    }
    stats.reads += 1;
    LiveTreeLeafItems::<T>::get(key).expect("items of kept trees are kept; qed")
}

fn node_item<T: Config>(
    node: &LiveSetNode,
    key: LiveTreeItemKey,
    stats: &mut UpdateStats,
) -> LiveTreeNodeItem {
    if node.is_empty() {
        return LiveTreeNodeItem::EMPTY;
    }
    stats.reads += 1;
    LiveTreeNodeItems::<T>::get(key).expect("items of kept trees are kept; qed")
}

fn remove_item<T: Config>(key: LiveTreeItemKey) {
    if key.band == 0 {
        LiveTreeLeafItems::<T>::remove(key);
    } else {
        LiveTreeNodeItems::<T>::remove(key);
    }
}

/// The item at `key` is no longer in the working tree of `generation`.
fn retire<T: Config>(key: LiveTreeItemKey, generation: u32, stats: &mut UpdateStats) {
    if key.birth == generation {
        // In no sealed version
        remove_item::<T>(key);
        stats.deletes += 1;
    } else {
        LiveTreeRetired::<T>::insert(generation - 1, key, ());
        stats.writes += 1;
    }
}

fn leaves_per_entry(band: u8) -> u64 {
    (LIVE_SET_GROUP as u64).pow(u32::from(band))
}

/// After an item at `band`, `first_leaf` changed from `(old, birth)` to `new`: store it, retire
/// the old item if needed, and return the new node and birth.
fn replace<T: Config>(
    band: u8,
    first_leaf: u64,
    (old, birth): (LiveSetNode, u32),
    new: LiveSetNode,
    generation: u32,
    stats: &mut UpdateStats,
    store: impl FnOnce(LiveTreeItemKey),
) -> (LiveSetNode, u32) {
    if new == old {
        return (old, birth);
    }
    if !old.is_empty() && (new.is_empty() || birth != generation) {
        retire::<T>(key(birth, band, first_leaf), generation, stats);
    }
    if new.is_empty() {
        return (LiveSetNode::EMPTY, 0);
    }
    // Overwrites the old item if it is of this generation
    store(key(generation, band, first_leaf));
    stats.writes += 1;
    (new, generation)
}

/// Apply `changes` (sorted by leaf, all within the item) to the item at `band`, `first_leaf`
/// under `(node, birth)`, and return the item's new node and birth.
fn update<T: Config>(
    band: u8,
    (node, birth): (LiveSetNode, u32),
    first_leaf: u64,
    changes: &[(u64, LeafChange)],
    generation: u32,
    stats: &mut UpdateStats,
) -> (LiveSetNode, u32) {
    if band == 0 {
        let mut words = leaf_item::<T>(&node, key(birth, 0, first_leaf), stats);
        for (leaf, change) in changes {
            apply_leaf_change(&mut words[(leaf - first_leaf) as usize], change);
        }
        let entries = core::array::from_fn(|i| live_set_word_node(&words[i]));
        let new = live_set_reduce(&entries);
        return replace::<T>(
            0,
            first_leaf,
            (node, birth),
            new,
            generation,
            stats,
            |key| LiveTreeLeafItems::<T>::insert(key, words),
        );
    }
    let mut item = node_item::<T>(&node, key(birth, band, first_leaf), stats);
    let span = leaves_per_entry(band);
    let mut start = 0;
    while start < changes.len() {
        let slot = ((changes[start].0 - first_leaf) / span) as usize;
        let mut end = start;
        while end < changes.len() && ((changes[end].0 - first_leaf) / span) as usize == slot {
            end += 1;
        }
        (item.entries[slot], item.births[slot]) = update::<T>(
            band - 1,
            (item.entries[slot], item.births[slot]),
            first_leaf + slot as u64 * span,
            &changes[start..end],
            generation,
            stats,
        );
        start = end;
    }
    let new = live_set_reduce(&item.entries);
    replace::<T>(
        band,
        first_leaf,
        (node, birth),
        new,
        generation,
        stats,
        |key| LiveTreeNodeItems::<T>::insert(key, item),
    )
}

/// Apply leaf changes to the working tree, growing or shrinking it to its minimal height.
pub fn apply_leaf_changes<T: Config>(changes: BTreeMap<u64, LeafChange>) -> UpdateStats {
    let mut stats = UpdateStats {
        leaves: changes.len() as u32,
        ..Default::default()
    };
    let Some(last_leaf) = changes.keys().next_back().copied() else {
        return stats;
    };
    let generation = working_generation::<T>();
    let mut tree = LiveWorkingTree::<T>::get();
    // Grow: the old root becomes entry 0 of a new top item
    let needed = live_set_bands(last_leaf + 1);
    while tree.bands < needed {
        if !tree.node.is_empty() {
            let mut item = LiveTreeNodeItem::EMPTY;
            item.entries[0] = tree.node;
            item.births[0] = tree.birth;
            tree.node = live_set_reduce(&item.entries);
            tree.birth = generation;
            LiveTreeNodeItems::<T>::insert(key(generation, tree.bands, 0), item);
            stats.writes += 1;
        }
        tree.bands += 1;
    }
    let changes: Vec<(u64, LeafChange)> = changes.into_iter().collect();
    (tree.node, tree.birth) = update::<T>(
        tree.bands - 1,
        (tree.node, tree.birth),
        0,
        &changes,
        generation,
        &mut stats,
    );
    // Shrink while the top item holds only entry 0
    while tree.bands > 1 && !tree.node.is_empty() {
        let top = key(tree.birth, tree.bands - 1, 0);
        let item = node_item::<T>(&tree.node, top, &mut stats);
        if item.entries[1..].iter().any(|entry| !entry.is_empty()) {
            break;
        }
        retire::<T>(top, generation, &mut stats);
        tree.node = item.entries[0];
        tree.birth = item.births[0];
        tree.bands -= 1;
    }
    if tree.node.is_empty() {
        tree = LiveTreeRoot::default();
    }
    LiveWorkingTree::<T>::put(tree);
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

/// Delete items retired at versions before `kept_from`, in order of versions, doing at most
/// `max_deletions` units of work (one per item deleted, one per version found drained).
pub fn prune<T: Config>(kept_from: u32, max_deletions: u32) -> UpdateStats {
    let mut stats = UpdateStats::default();
    let mut cursor = LiveTreePruneCursor::<T>::get();
    let mut work = 0u32;
    while cursor < kept_from && work < max_deletions {
        let budget = max_deletions - work;
        let mut drained = 0u32;
        for (key, ()) in LiveTreeRetired::<T>::drain_prefix(cursor).take(budget as usize) {
            remove_item::<T>(key);
            drained += 1;
        }
        // Each one: read and delete the record, delete the item
        stats.reads += drained;
        stats.deletes += 2 * drained;
        work += drained;
        if drained == budget {
            break;
        }
        // The version is drained: that took one more read
        stats.reads += 1;
        work += 1;
        cursor += 1;
    }
    LiveTreePruneCursor::<T>::put(cursor);
    stats
}

/// Every live segment of `tree`, in increasing order.
pub fn members<T: Config>(tree: &LiveTreeRoot) -> Vec<DataSegmentIndex> {
    let mut out = Vec::new();
    if tree.bands > 0 {
        collect::<T>(tree.bands - 1, (tree.node, tree.birth), 0, &mut out);
    }
    out
}

fn collect<T: Config>(
    band: u8,
    (node, birth): (LiveSetNode, u32),
    first_leaf: u64,
    out: &mut Vec<DataSegmentIndex>,
) {
    if node.is_empty() {
        return;
    }
    let mut stats = UpdateStats::default();
    if band == 0 {
        for (slot, word) in leaf_item::<T>(&node, key(birth, 0, first_leaf), &mut stats)
            .iter()
            .enumerate()
        {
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
    let item = node_item::<T>(&node, key(birth, band, first_leaf), &mut stats);
    for slot in 0..LIVE_SET_GROUP {
        collect::<T>(
            band - 1,
            (item.entries[slot], item.births[slot]),
            first_leaf + slot as u64 * span,
            out,
        );
    }
}

/// The `index`-th live segment of `tree` and its proof, by descending by counts.
pub fn membership<T: Config>(
    tree: &LiveTreeRoot,
    mut index: u64,
) -> Option<(DataSegmentIndex, LiveSetProof)> {
    if tree.bands == 0 || index >= tree.node.count {
        return None;
    }
    let mut stats = UpdateStats::default();
    let (mut node, mut birth) = (tree.node, tree.birth);
    let mut first_leaf = 0u64;
    // Siblings per band, top band first
    let mut per_band = Vec::with_capacity(usize::from(tree.bands));
    for band in (1..tree.bands).rev() {
        let item = node_item::<T>(&node, key(birth, band, first_leaf), &mut stats);
        let slot = pick(&item.entries, &mut index)?;
        per_band.push(live_set_item_siblings(&item.entries, slot));
        first_leaf += slot as u64 * leaves_per_entry(band);
        (node, birth) = (item.entries[slot], item.births[slot]);
    }
    let words = leaf_item::<T>(&node, key(birth, 0, first_leaf), &mut stats);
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
