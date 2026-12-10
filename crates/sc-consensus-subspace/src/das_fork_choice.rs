//! AIP-7 fork choice (PoC-4 step 5): pending validity of blocks that mark a blob `Live`,
//! re-admission, and the archiving guard (AIP-7 Section 4).
//!
//! The rules are kept apart from the node: they read the block tree through [`BlockTree`] and
//! data availability through [`SegmentAvailability`], and take the time as an argument, so they
//! can be tested on an in-memory tree. They follow rule R5h of the fork-choice simulation
//! (`aip/aip-7-analysis/fork_choice/sim4.py`, `World.update`), with these differences:
//! - sides are compared by fork-choice weight rather than height; the margin `m` blocks is
//!   converted to weight with the weight of the best block (the current solution range);
//! - `T_retry` counts blocks of the best chain above the contested block, not seconds;
//! - a hold is interrupted when the best chain stops extending the chain it held for.
//!
//! A block is *contested* when its body marks a blob `Live`. It is *accepted* once every data
//! segment of those blobs is available to the node, and stays accepted. A block is *acceptable*
//! when it and its ancestors above the archived point are contested only by accepted blocks: only
//! acceptable blocks count in fork choice and are built on. A contested block that is not
//! accepted is *pending* for `T_retry` blocks and invalid for fork choice afterwards; it is
//! re-admitted (accepted) whenever its data becomes available.

mod link;

pub use link::{ClientTree, DasForkChoiceLink, DasSelectChain, run_reselection};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Debug;
use std::hash::Hash;
use std::time::Duration;

/// The block tree as the rules see it.
pub trait BlockTree {
    /// Block hash.
    type Hash: Copy + Eq + Hash + Debug;

    /// Block number, if the block is known.
    fn number(&self, hash: &Self::Hash) -> Option<u64>;

    /// Parent hash, if the block is known and is not genesis.
    fn parent(&self, hash: &Self::Hash) -> Option<Self::Hash>;

    /// Cumulative fork-choice weight of the chain ending at this block.
    fn weight(&self, hash: &Self::Hash) -> Option<u128>;
}

/// Data availability as found by the node's sampling (AIP-7 Section 3).
pub trait SegmentAvailability {
    /// Whether the data segment is available to the node.
    fn is_available(&self, data_segment_index: u64) -> bool;
}

/// Parameters of AIP-7 Section 4 and 7.
#[derive(Debug, Clone, Copy)]
pub struct DasForkChoiceParams {
    /// Archiving depth `K` (the chain's confirmation depth).
    pub confirmation_depth_k: u64,
    /// `T_retry`: blocks after which a pending block is invalid for fork choice.
    pub t_retry: u64,
    /// `m`: the archiving guard's margin, in blocks.
    pub margin_blocks: u64,
    /// `H`: how long the conditions to archive past a contested fork point must hold.
    pub hold: Duration,
}

impl Default for DasForkChoiceParams {
    fn default() -> Self {
        Self {
            confirmation_depth_k: 100,
            t_retry: 60,
            margin_blocks: 6,
            hold: Duration::from_secs(48),
        }
    }
}

impl DasForkChoiceParams {
    /// The default parameters for a chain whose archiving depth is `confirmation_depth_k`.
    ///
    /// A node that holds its archiving point authors at most `K` blocks past it (the block after
    /// those must carry segment headers the node has not made), so the conditions that release a
    /// hold by chain growth, the margin `m` and `T_retry`, are kept below `K`. Otherwise a chain
    /// with a small `K`, such as a dev chain, could hold its archiving point forever.
    pub fn for_depth(confirmation_depth_k: u64) -> Self {
        let defaults = Self::default();
        let below_k = confirmation_depth_k.saturating_sub(1).max(1);
        Self {
            confirmation_depth_k,
            t_retry: defaults.t_retry.min(below_k),
            margin_blocks: defaults.margin_blocks.min(below_k),
            hold: defaults.hold,
        }
    }
}

/// Lists of items (segment headers) carried by blocks imported while archiving was held, per
/// block number, to be compared with the lists expected once they are known (approach A).
#[derive(Debug)]
pub struct CarriedLists<H, T> {
    lists: BTreeMap<u64, Vec<(H, Vec<T>)>>,
}

impl<H, T> Default for CarriedLists<H, T> {
    fn default() -> Self {
        Self {
            lists: BTreeMap::new(),
        }
    }
}

impl<H, T: PartialEq> CarriedLists<H, T> {
    /// Records the whole list, possibly empty, the block at `number` carried.
    pub fn record(&mut self, number: u64, block: H, list: Vec<T>) {
        self.lists.entry(number).or_default().push((block, list));
    }

    /// Takes the lists of blocks up to `known_up_to`, whose expected lists are now known, and
    /// returns the blocks whose list differs from `expected(number)` in any way: an item left
    /// out, added, reordered or changed.
    pub fn take_mismatched(
        &mut self,
        known_up_to: u64,
        expected: impl Fn(u64) -> Vec<T>,
    ) -> Vec<(H, u64)> {
        let rest = self.lists.split_off(&known_up_to.saturating_add(1));
        let checked = std::mem::replace(&mut self.lists, rest);
        let mut mismatched = Vec::new();
        for (number, blocks) in checked {
            let expected = expected(number);
            for (block, list) in blocks {
                if list != expected {
                    mismatched.push((block, number));
                }
            }
        }
        mismatched
    }
}

/// Data segments of the blobs a block marks `Live`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkedSegments {
    /// Known from the parent's state.
    Known(Vec<u64>),
    /// Known only once the block has executed: a marked blob has no data segments in the
    /// parent's state (for example it is closed in the same block).
    AfterExecution,
}

#[derive(Debug, Clone)]
struct Contested<H> {
    number: u64,
    parent: H,
    /// `None` until the block's data segments are known (see [`DasForkChoice::note_unresolved`]).
    segments: Option<Vec<u64>>,
    accepted: bool,
}

/// A guard: never archive past `fork_point` on a branch without `side` (the block at
/// `fork_point + 1` of the side that was seen at archiving depth).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Guard<H> {
    /// The fork point `F`.
    pub fork_point: H,
    /// The side's block at `F + 1`.
    pub side: H,
}

#[derive(Debug, Clone, Copy)]
struct Hold<H> {
    /// Best block when the hold was last checked; the hold continues while the best chain
    /// extends it.
    tip: H,
    since: Duration,
}

/// State of the AIP-7 fork-choice rules for one node.
#[derive(Debug)]
pub struct DasForkChoice<H> {
    params: DasForkChoiceParams,
    contested: HashMap<H, Contested<H>>,
    guards: HashSet<Guard<H>>,
    /// Blocks found invalid after import (segment headers that did not match the node's own
    /// archiving, AIP-7 approach A); treated like contested blocks that are never accepted.
    invalid: HashSet<H>,
    /// Holds per contested fork-point height.
    holds: BTreeMap<u64, Hold<H>>,
}

/// Ancestor of `hash` at `number` (or `hash` itself), if known.
pub fn ancestor_at<T: BlockTree>(tree: &T, hash: T::Hash, number: u64) -> Option<T::Hash> {
    let mut current = hash;
    let mut current_number = tree.number(&current)?;
    if current_number < number {
        return None;
    }
    while current_number > number {
        current = tree.parent(&current)?;
        current_number -= 1;
    }
    Some(current)
}

/// Whether `ancestor` is `descendant` or one of its ancestors.
pub fn is_ancestor<T: BlockTree>(tree: &T, ancestor: T::Hash, descendant: T::Hash) -> bool {
    tree.number(&ancestor)
        .and_then(|number| ancestor_at(tree, descendant, number))
        .is_some_and(|hash| hash == ancestor)
}

/// The last block that the chains ending at `a` and `b` share.
pub fn lowest_common_ancestor<T: BlockTree>(tree: &T, a: T::Hash, b: T::Hash) -> Option<T::Hash> {
    let number = tree.number(&a)?.min(tree.number(&b)?);
    let mut a = ancestor_at(tree, a, number)?;
    let mut b = ancestor_at(tree, b, number)?;
    while a != b {
        a = tree.parent(&a)?;
        b = tree.parent(&b)?;
    }
    Some(a)
}

/// Per side of a fork point: the highest number and the highest weight of the chains seen on it.
#[derive(Debug, Clone, Copy, Default)]
struct Side {
    number: u64,
    weight: u128,
}

impl<H: Copy + Eq + Hash + Debug> DasForkChoice<H> {
    /// New state with no contested blocks and no guards.
    pub fn new(params: DasForkChoiceParams) -> Self {
        Self {
            params,
            contested: HashMap::new(),
            guards: HashSet::new(),
            invalid: HashSet::new(),
            holds: BTreeMap::new(),
        }
    }

    /// Parameters.
    pub fn params(&self) -> &DasForkChoiceParams {
        &self.params
    }

    /// Records a block whose body marks blobs `Live`, with the data segments of those blobs.
    /// Returns whether the block is accepted (its data is already available).
    pub fn note_contested(
        &mut self,
        hash: H,
        parent: H,
        number: u64,
        segments: Vec<u64>,
        availability: &dyn SegmentAvailability,
    ) -> bool {
        let accepted = segments.iter().all(|&s| availability.is_available(s));
        self.contested.insert(
            hash,
            Contested {
                number,
                parent,
                segments: Some(segments),
                accepted,
            },
        );
        accepted
    }

    /// Records a block whose body marks blobs `Live` whose data segments are only known once the
    /// block has executed (a blob closed in the same block). The block is not accepted until
    /// [`Self::resolve_segments`] gives them and [`Self::refresh`] finds them available.
    pub fn note_unresolved(&mut self, hash: H, parent: H, number: u64) {
        self.contested.insert(
            hash,
            Contested {
                number,
                parent,
                segments: None,
                accepted: false,
            },
        );
    }

    /// Gives the data segments of a block recorded with [`Self::note_unresolved`].
    pub fn resolve_segments(&mut self, hash: &H, segments: Vec<u64>) {
        if let Some(contested) = self.contested.get_mut(hash)
            && contested.segments.is_none()
        {
            contested.segments = Some(segments);
        }
    }

    /// Re-checks the availability of the data of contested blocks not yet accepted; returns the
    /// blocks accepted now (re-admitted, if past `T_retry`).
    pub fn refresh(&mut self, availability: &dyn SegmentAvailability) -> Vec<H> {
        let mut newly = Vec::new();
        for (hash, contested) in self.contested.iter_mut() {
            if !contested.accepted
                && contested
                    .segments
                    .as_ref()
                    .is_some_and(|segments| segments.iter().all(|&s| availability.is_available(s)))
            {
                contested.accepted = true;
                newly.push(*hash);
            }
        }
        newly
    }

    /// Whether a contested block was recorded and is not accepted, or the block is invalid.
    pub fn is_unaccepted(&self, hash: &H) -> bool {
        self.invalid.contains(hash) || self.contested.get(hash).is_some_and(|c| !c.accepted)
    }

    /// Marks a block invalid: neither it nor its descendants count in fork choice any more.
    pub fn mark_invalid(&mut self, hash: H) {
        self.invalid.insert(hash);
    }

    /// Whether a contested block on `parent` is not accepted.
    pub fn has_pending_child(&self, parent: &H) -> bool {
        self.contested
            .values()
            .any(|c| !c.accepted && c.parent == *parent)
    }

    /// Forgets a block that was noted but not imported.
    pub fn forget(&mut self, hash: &H) {
        self.contested.remove(hash);
        self.invalid.remove(hash);
    }

    /// Data segments of blocks that are contested and not accepted, for the sampler.
    pub fn wanted_segments(&self) -> impl Iterator<Item = u64> + '_ {
        self.contested
            .values()
            .filter(|c| !c.accepted)
            .flat_map(|c| c.segments.iter().flatten().copied())
    }

    /// The lowest block on the chain ending at `hash` that is contested and not accepted, or
    /// invalid; with its number and parent.
    fn lowest_unaccepted<T: BlockTree<Hash = H>>(&self, tree: &T, hash: H) -> Option<(H, u64, H)> {
        let contested = self
            .contested
            .iter()
            .filter(|(_, c)| !c.accepted)
            .map(|(c_hash, c)| (*c_hash, c.number, c.parent));
        let invalid = self
            .invalid
            .iter()
            .filter_map(|i_hash| Some((*i_hash, tree.number(i_hash)?, tree.parent(i_hash)?)));
        contested
            .chain(invalid)
            .filter(|(u_hash, _, _)| is_ancestor(tree, *u_hash, hash))
            .min_by_key(|(_, number, _)| *number)
    }

    /// Whether the block counts in fork choice and may be built on: no contested block that is not
    /// accepted is on its chain.
    pub fn is_acceptable<T: BlockTree<Hash = H>>(&self, tree: &T, hash: H) -> bool {
        self.lowest_unaccepted(tree, hash).is_none()
    }

    /// The highest acceptable block on the chain ending at `hash`.
    pub fn acceptable_tip<T: BlockTree<Hash = H>>(&self, tree: &T, hash: H) -> Option<H> {
        match self.lowest_unaccepted(tree, hash) {
            Some((_, _, parent)) => Some(parent),
            None => Some(hash),
        }
    }

    /// The best block: the heaviest acceptable block on the chains ending at `leaves`, preferring
    /// `current_best` on a tie.
    pub fn best<T: BlockTree<Hash = H>>(
        &self,
        tree: &T,
        leaves: &[H],
        current_best: H,
    ) -> Option<H> {
        let mut best: Option<(H, u128)> = None;
        let candidates = leaves.iter().copied().chain([current_best]);
        for tip in candidates.filter_map(|leaf| self.acceptable_tip(tree, leaf)) {
            let Some(weight) = tree.weight(&tip) else {
                continue;
            };
            let better = match best {
                None => true,
                Some((best_hash, best_weight)) => {
                    weight > best_weight
                        || (weight == best_weight
                            && tip == current_best
                            && best_hash != current_best)
                }
            };
            if better {
                best = Some((tip, weight));
            }
        }
        best.map(|(hash, _)| hash)
    }

    /// Guards fired so far, for persistence.
    pub fn guards(&self) -> impl Iterator<Item = &Guard<H>> {
        self.guards.iter()
    }

    /// Restores guards (after a restart).
    pub fn restore_guards(&mut self, guards: impl IntoIterator<Item = Guard<H>>) {
        self.guards.extend(guards);
    }

    /// The highest block number of `best`'s chain that the node may archive (AIP-7 Section 4,
    /// rule R5h), given the last archived block `archived` (hash and number), the chains the node
    /// has (`leaves`), the number of the block whose import triggers archiving (`tip_number`; the
    /// depth `K` counts from it, as the archiver does) and the time `now`. Never below the
    /// archived number. Fires guards and keeps holds as a side effect, so it must be called
    /// whenever the tree changes and periodically.
    pub fn archive_limit<T: BlockTree<Hash = H>>(
        &mut self,
        tree: &T,
        now: Duration,
        best: H,
        leaves: &[H],
        archived: (H, u64),
        tip_number: u64,
    ) -> u64 {
        let (archived_hash, archived_number) = archived;
        self.prune(tree, archived_number);

        let (Some(best_number), Some(best_weight)) = (tree.number(&best), tree.weight(&best))
        else {
            return archived_number;
        };
        let block_weight = tree
            .parent(&best)
            .and_then(|parent| tree.weight(&parent))
            .map_or(1, |parent_weight| {
                best_weight.saturating_sub(parent_weight).max(1)
            });
        let margin = block_weight.saturating_mul(u128::from(self.params.margin_blocks));
        let k = self.params.confirmation_depth_k;
        let mut limit = tip_number.max(best_number).saturating_sub(k);

        // The chains this node has above its archived point, and its best chain
        let mut chains: Vec<H> = leaves
            .iter()
            .copied()
            .filter(|leaf| is_ancestor(tree, archived_hash, *leaf))
            .collect();
        if !chains.contains(&best) {
            chains.push(best);
        }

        // Sides of every fork point among them
        let mut forks: HashMap<H, (u64, HashMap<H, Side>)> = HashMap::new();
        for (i, &a) in chains.iter().enumerate() {
            for &b in &chains[i + 1..] {
                let Some(fork_point) = lowest_common_ancestor(tree, a, b) else {
                    continue;
                };
                let Some(fork_number) = tree.number(&fork_point) else {
                    continue;
                };
                for chain in [a, b] {
                    let (Some(number), Some(weight)) = (tree.number(&chain), tree.weight(&chain))
                    else {
                        continue;
                    };
                    if number <= fork_number {
                        continue;
                    }
                    let Some(side) = ancestor_at(tree, chain, fork_number + 1) else {
                        continue;
                    };
                    let entry = forks
                        .entry(fork_point)
                        .or_insert_with(|| (fork_number, HashMap::new()))
                        .1
                        .entry(side)
                        .or_default();
                    entry.number = entry.number.max(number);
                    entry.weight = entry.weight.max(weight);
                }
            }
        }

        // Guards fire for a side seen at archiving depth while heavier than the other sides or
        // within the margin of them, for every node and both sides
        for (&fork_point, (fork_number, sides)) in &forks {
            if sides.len() < 2 {
                continue;
            }
            for (&side, s) in sides {
                if s.number < fork_number + 1 + k {
                    continue;
                }
                let others = sides
                    .iter()
                    .filter(|(other, _)| **other != side)
                    .map(|(_, o)| o.weight)
                    .max()
                    .unwrap_or(0);
                if s.weight.saturating_add(margin) >= others {
                    self.guards.insert(Guard { fork_point, side });
                }
            }
        }

        if limit <= archived_number {
            self.holds.clear();
            return archived_number;
        }

        // Margin: not past a fork point while another side is heavier or within `m`
        for (&fork_point, (fork_number, sides)) in &forks {
            if *fork_number < archived_number
                || best_number <= *fork_number
                || !is_ancestor(tree, fork_point, best)
            {
                continue;
            }
            let Some(own) = ancestor_at(tree, best, fork_number + 1) else {
                continue;
            };
            let heaviest_other = sides
                .iter()
                .filter(|(side, _)| **side != own)
                .map(|(_, s)| s.weight)
                .max();
            if let Some(other) = heaviest_other
                && best_weight < other.saturating_add(margin)
            {
                limit = limit.min(*fork_number);
            }
        }

        // Pending blocks on other chains: never past their fork point before `T_retry`
        for &chain in &chains {
            let Some(fork_point) = lowest_common_ancestor(tree, chain, best) else {
                continue;
            };
            let Some(fork_number) = tree.number(&fork_point) else {
                continue;
            };
            if fork_number < archived_number || tree.number(&chain).unwrap_or(0) <= fork_number {
                continue;
            }
            let pending = self.contested.iter().any(|(c_hash, c)| {
                !c.accepted
                    && c.number > fork_number
                    && best_number < c.number + self.params.t_retry
                    && is_ancestor(tree, *c_hash, chain)
            });
            if pending {
                limit = limit.min(fork_number);
            }
        }

        // Guards: never past a guarded fork point on a branch without the guarded side
        for guard in &self.guards {
            let Some(fork_number) = tree.number(&guard.fork_point) else {
                continue;
            };
            if fork_number < archived_number || is_ancestor(tree, guard.side, best) {
                continue;
            }
            limit = limit.min(fork_number);
            if let Some(number) = lowest_common_ancestor(tree, best, guard.side)
                .and_then(|common| tree.number(&common))
            {
                limit = limit.min(number);
            }
        }

        if limit <= archived_number {
            self.holds.clear();
            return archived_number;
        }

        // Hold: archive past a contested fork point only after the conditions held for `H`
        let crossings: Vec<u64> = self
            .contested
            .values()
            .map(|c| c.number - 1)
            .filter(|&f| archived_number <= f && f < limit)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        self.holds
            .retain(|&fork_number, hold| fork_number < limit && is_ancestor(tree, hold.tip, best));
        let mut new_limit = limit;
        for fork_number in crossings {
            let hold = self.holds.entry(fork_number).or_insert(Hold {
                tip: best,
                since: now,
            });
            hold.tip = best;
            if now.saturating_sub(hold.since) < self.params.hold && new_limit == limit {
                new_limit = fork_number;
            }
        }
        new_limit.max(archived_number)
    }

    /// Forgets contested blocks, guards and holds below the archived point.
    fn prune<T: BlockTree<Hash = H>>(&mut self, tree: &T, archived_number: u64) {
        self.contested.retain(|_, c| c.number > archived_number);
        self.invalid.retain(|hash| {
            tree.number(hash)
                .is_some_and(|number| number > archived_number)
        });
        self.guards.retain(|guard| {
            tree.number(&guard.fork_point)
                .is_some_and(|number| number >= archived_number)
        });
        self.holds
            .retain(|&fork_number, _| fork_number >= archived_number);
    }
}

#[cfg(test)]
mod tests;
