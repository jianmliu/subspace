//! Rules of AIP-7 Section 4 on an in-memory block tree where every block weighs 1, so weight equals
//! height as in the fork-choice simulation (`aip/aip-7-analysis/fork_choice/sim4.py`).

use super::*;
use std::collections::HashSet;

#[derive(Default)]
struct Tree {
    /// id -> (parent, number)
    blocks: HashMap<u64, (Option<u64>, u64)>,
    next: u64,
}

impl Tree {
    fn new() -> Self {
        let mut tree = Self::default();
        tree.blocks.insert(0, (None, 0));
        tree.next = 1;
        tree
    }

    /// `n` blocks on top of `parent`; returns their ids.
    fn extend(&mut self, parent: u64, n: u64) -> Vec<u64> {
        let mut ids = Vec::new();
        let mut parent = parent;
        for _ in 0..n {
            let id = self.next;
            self.next += 1;
            let number = self.blocks[&parent].1 + 1;
            self.blocks.insert(id, (Some(parent), number));
            ids.push(id);
            parent = id;
        }
        ids
    }

    fn leaves(&self) -> Vec<u64> {
        let parents: HashSet<u64> = self.blocks.values().filter_map(|(p, _)| *p).collect();
        let mut leaves: Vec<u64> = self
            .blocks
            .keys()
            .copied()
            .filter(|id| !parents.contains(id))
            .collect();
        leaves.sort();
        leaves
    }
}

impl BlockTree for Tree {
    type Hash = u64;

    fn number(&self, hash: &u64) -> Option<u64> {
        self.blocks.get(hash).map(|(_, n)| *n)
    }

    fn parent(&self, hash: &u64) -> Option<u64> {
        self.blocks.get(hash).and_then(|(p, _)| *p)
    }

    fn weight(&self, hash: &u64) -> Option<u128> {
        self.number(hash).map(u128::from)
    }
}

#[derive(Default)]
struct Available(HashSet<u64>);

impl SegmentAvailability for Available {
    fn is_available(&self, segment: u64) -> bool {
        self.0.contains(&segment)
    }
}

const GENESIS: (u64, u64) = (0, 0);

fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn last(ids: &[u64]) -> u64 {
    *ids.last().unwrap()
}

#[test]
fn without_contested_blocks_archives_at_depth() {
    let mut tree = Tree::new();
    let chain = tree.extend(0, 150);
    let mut rules = DasForkChoice::new(DasForkChoiceParams::default());
    let limit = rules.archive_limit(
        &tree,
        secs(0),
        last(&chain),
        &tree.leaves(),
        GENESIS,
        tree.number(&last(&chain)).unwrap(),
    );
    assert_eq!(limit, 50);
}

#[test]
fn pending_block_has_no_weight_and_is_readmitted() {
    let mut tree = Tree::new();
    let common = tree.extend(0, 10);
    let a = tree.extend(last(&common), 3);
    let c = tree.extend(last(&common), 1);
    let mut available = Available::default();
    let mut rules = DasForkChoice::new(DasForkChoiceParams::default());

    assert!(!rules.note_contested(a[0], last(&common), 11, vec![7], &available));
    assert!(rules.is_unaccepted(&a[0]));
    assert!(!rules.is_acceptable(&tree, a[2]));
    assert_eq!(rules.acceptable_tip(&tree, a[2]), Some(last(&common)));
    // A's three blocks count for nothing: C's one block wins
    assert_eq!(rules.best(&tree, &tree.leaves(), c[0]), Some(c[0]));
    assert_eq!(rules.wanted_segments().collect::<Vec<_>>(), vec![7]);

    available.0.insert(7);
    assert_eq!(rules.refresh(&available), vec![a[0]]);
    assert!(rules.is_acceptable(&tree, a[2]));
    assert_eq!(rules.best(&tree, &tree.leaves(), c[0]), Some(a[2]));
    assert!(rules.refresh(&available).is_empty());
}

#[test]
fn best_prefers_current_best_on_a_tie() {
    let mut tree = Tree::new();
    let a = tree.extend(0, 5);
    let b = tree.extend(0, 5);
    let rules = DasForkChoice::<u64>::new(DasForkChoiceParams::default());
    assert_eq!(rules.best(&tree, &tree.leaves(), last(&b)), Some(last(&b)));
    assert_eq!(rules.best(&tree, &tree.leaves(), last(&a)), Some(last(&a)));
}

#[test]
fn pending_block_holds_archiving_at_its_fork_point_until_t_retry() {
    // A short archiving depth, so that `T_retry` binds
    let params = DasForkChoiceParams {
        confirmation_depth_k: 10,
        t_retry: 60,
        ..Default::default()
    };
    let mut tree = Tree::new();
    let common = tree.extend(0, 10);
    let a = tree.extend(last(&common), 1);
    let c = tree.extend(last(&common), 50);
    let mut rules = DasForkChoice::new(params);
    rules.note_contested(a[0], last(&common), 11, vec![1], &Available::default());

    // Best at 60 < 11 + 60: pending, so not past the fork point 10
    let limit = rules.archive_limit(
        &tree,
        secs(0),
        last(&c),
        &tree.leaves(),
        GENESIS,
        tree.number(&last(&c)).unwrap(),
    );
    assert_eq!(limit, 10);

    // Best at 71: invalid for fork choice, and C leads by far more than `m`; then the hold
    let c = tree.extend(last(&c), 11);
    let limit = rules.archive_limit(
        &tree,
        secs(100),
        last(&c),
        &tree.leaves(),
        GENESIS,
        tree.number(&last(&c)).unwrap(),
    );
    assert_eq!(limit, 10, "held for H");
    let limit = rules.archive_limit(
        &tree,
        secs(148),
        last(&c),
        &tree.leaves(),
        GENESIS,
        tree.number(&last(&c)).unwrap(),
    );
    assert_eq!(limit, 61);
}

#[test]
fn level_chains_at_depth_guard_both_sides_forever() {
    let mut tree = Tree::new();
    let common = tree.extend(0, 10);
    let a = tree.extend(last(&common), 110);
    let c = tree.extend(last(&common), 108);
    let mut rules = DasForkChoice::new(DasForkChoiceParams::default());

    // A at 120 and C at 118 are both at depth (>= 111) and within m = 6: both sides fire
    let limit = rules.archive_limit(
        &tree,
        secs(0),
        last(&a),
        &tree.leaves(),
        GENESIS,
        tree.number(&last(&a)).unwrap(),
    );
    assert_eq!(limit, 10);
    let guards: HashSet<Guard<u64>> = rules.guards().copied().collect();
    assert_eq!(
        guards,
        HashSet::from([
            Guard {
                fork_point: last(&common),
                side: a[0]
            },
            Guard {
                fork_point: last(&common),
                side: c[0]
            },
        ])
    );

    // A pulls far ahead; neither side may be archived past the fork point
    let a = tree.extend(last(&a), 200);
    let limit = rules.archive_limit(
        &tree,
        secs(1_000),
        last(&a),
        &tree.leaves(),
        GENESIS,
        tree.number(&last(&a)).unwrap(),
    );
    assert_eq!(limit, 10);
    let c = tree.extend(last(&c), 400);
    let limit = rules.archive_limit(
        &tree,
        secs(2_000),
        last(&c),
        &tree.leaves(),
        GENESIS,
        tree.number(&last(&c)).unwrap(),
    );
    assert_eq!(limit, 10);
}

#[test]
fn guard_for_one_side_blocks_only_branches_without_it() {
    let mut tree = Tree::new();
    let common = tree.extend(0, 10);
    // A at depth (115 >= 111) within m of C (105, not at depth): only A's guard fires
    let a = tree.extend(last(&common), 105);
    let c = tree.extend(last(&common), 95);
    let mut rules = DasForkChoice::new(DasForkChoiceParams::default());
    rules.archive_limit(
        &tree,
        secs(0),
        last(&a),
        &tree.leaves(),
        GENESIS,
        tree.number(&last(&a)).unwrap(),
    );
    assert_eq!(
        rules.guards().copied().collect::<Vec<_>>(),
        vec![Guard {
            fork_point: last(&common),
            side: a[0]
        }]
    );

    // On A, the node archives past the fork point once A leads by more than m (no contested block
    // here, so no hold)
    let a = tree.extend(last(&a), 400);
    let limit = rules.archive_limit(
        &tree,
        secs(1_000),
        last(&a),
        &tree.leaves(),
        GENESIS,
        tree.number(&last(&a)).unwrap(),
    );
    assert_eq!(limit, 415);

    // Had the node switched to C instead, A's guard keeps it below the fork point, however
    // heavy C becomes (C at depth then fires its own guard as well)
    let mut rules = DasForkChoice::new(DasForkChoiceParams::default());
    rules.restore_guards([Guard {
        fork_point: last(&common),
        side: a[0],
    }]);
    let c = tree.extend(last(&c), 700);
    let limit = rules.archive_limit(
        &tree,
        secs(2_000),
        last(&c),
        &tree.leaves(),
        GENESIS,
        tree.number(&last(&c)).unwrap(),
    );
    assert_eq!(limit, 10);
}

#[test]
fn hold_delays_archiving_past_a_contested_fork_point() {
    let mut tree = Tree::new();
    let common = tree.extend(0, 10);
    let chain = tree.extend(last(&common), 190);
    let mut available = Available::default();
    available.0.insert(3);
    let mut rules = DasForkChoice::new(DasForkChoiceParams::default());
    assert!(rules.note_contested(chain[0], last(&common), 11, vec![3], &available));

    let best = last(&chain);
    assert_eq!(
        rules.archive_limit(
            &tree,
            secs(0),
            best,
            &tree.leaves(),
            GENESIS,
            tree.number(&best).unwrap()
        ),
        10
    );
    assert_eq!(
        rules.archive_limit(
            &tree,
            secs(47),
            best,
            &tree.leaves(),
            GENESIS,
            tree.number(&best).unwrap()
        ),
        10
    );
    assert_eq!(
        rules.archive_limit(
            &tree,
            secs(48),
            best,
            &tree.leaves(),
            GENESIS,
            tree.number(&best).unwrap()
        ),
        100
    );
}

#[test]
fn hold_restarts_when_the_best_chain_is_reorganized() {
    let mut tree = Tree::new();
    let common = tree.extend(0, 10);
    let a = tree.extend(last(&common), 190);
    let mut rules = DasForkChoice::new(DasForkChoiceParams::default());
    let mut available = Available::default();
    available.0.insert(3);
    rules.note_contested(a[0], last(&common), 11, vec![3], &available);
    assert_eq!(
        rules.archive_limit(
            &tree,
            secs(0),
            last(&a),
            &tree.leaves(),
            GENESIS,
            tree.number(&last(&a)).unwrap()
        ),
        10
    );

    // At 30 s the best chain switches to a heavier branch from block 150
    let d = tree.extend(a[139], 60);
    assert_eq!(tree.number(&last(&d)), Some(210));
    assert_eq!(
        rules.archive_limit(
            &tree,
            secs(30),
            last(&d),
            &tree.leaves(),
            GENESIS,
            tree.number(&last(&d)).unwrap()
        ),
        10
    );
    assert_eq!(
        rules.archive_limit(
            &tree,
            secs(60),
            last(&d),
            &tree.leaves(),
            GENESIS,
            tree.number(&last(&d)).unwrap()
        ),
        10,
        "the hold restarted at 30 s"
    );
    assert_eq!(
        rules.archive_limit(
            &tree,
            secs(78),
            last(&d),
            &tree.leaves(),
            GENESIS,
            tree.number(&last(&d)).unwrap()
        ),
        110
    );
}

#[test]
fn several_contested_blocks_hold_at_the_fork_point_not_below_the_pending_block() {
    // A short archiving depth, so that the pending block binds
    let params = DasForkChoiceParams {
        confirmation_depth_k: 10,
        ..Default::default()
    };
    let mut tree = Tree::new();
    let common = tree.extend(0, 10);
    // A: B1 at 11 (accepted), B2 at 20 (pending); C forks at 10
    let a = tree.extend(last(&common), 20);
    let c = tree.extend(last(&common), 50);
    let mut available = Available::default();
    available.0.insert(1);
    let mut rules = DasForkChoice::new(params);
    rules.note_contested(a[0], last(&common), 11, vec![1], &available);
    rules.note_contested(a[9], a[8], 20, vec![2], &available);
    assert_eq!(rules.acceptable_tip(&tree, last(&a)), Some(a[8]));

    // A rule keyed to h(B2) would allow archiving C up to 19, past C's fork with A at 10
    let limit = rules.archive_limit(
        &tree,
        secs(0),
        last(&c),
        &tree.leaves(),
        GENESIS,
        tree.number(&last(&c)).unwrap(),
    );
    assert_eq!(limit, 10);
}

#[test]
fn state_below_the_archived_point_is_forgotten() {
    let mut tree = Tree::new();
    let common = tree.extend(0, 10);
    let a = tree.extend(last(&common), 110);
    let c = tree.extend(last(&common), 108);
    let mut rules = DasForkChoice::new(DasForkChoiceParams::default());
    rules.note_contested(c[0], last(&common), 11, vec![9], &Available::default());
    rules.archive_limit(
        &tree,
        secs(0),
        last(&a),
        &tree.leaves(),
        GENESIS,
        tree.number(&last(&a)).unwrap(),
    );
    assert_eq!(rules.guards().count(), 2);

    // Archived past the fork point (as a node that had archived before the rules applied)
    let archived = (a[20], 31);
    rules.archive_limit(
        &tree,
        secs(1),
        last(&a),
        &tree.leaves(),
        archived,
        tree.number(&last(&a)).unwrap(),
    );
    assert_eq!(rules.guards().count(), 0);
    assert!(!rules.is_unaccepted(&c[0]));
}

#[test]
fn invalid_block_and_its_descendants_count_for_nothing() {
    let mut tree = Tree::new();
    let common = tree.extend(0, 10);
    let a = tree.extend(last(&common), 5);
    let c = tree.extend(last(&common), 2);
    let mut rules = DasForkChoice::<u64>::new(DasForkChoiceParams::default());
    assert_eq!(rules.best(&tree, &tree.leaves(), last(&a)), Some(last(&a)));

    rules.mark_invalid(a[2]);
    assert!(rules.is_unaccepted(&a[2]));
    assert!(!rules.is_acceptable(&tree, last(&a)));
    assert_eq!(rules.acceptable_tip(&tree, last(&a)), Some(a[1]));
    assert_eq!(rules.best(&tree, &tree.leaves(), last(&a)), Some(a[1]));
    rules.mark_invalid(a[0]);
    assert_eq!(rules.best(&tree, &tree.leaves(), last(&a)), Some(last(&c)));
}

#[test]
fn depth_counts_from_the_importing_block() {
    // The archiver asks while a block on top of the best one is being imported: without
    // contested blocks it archives at depth K from that block, not one below
    let mut tree = Tree::new();
    let chain = tree.extend(0, 150);
    let mut rules = DasForkChoice::new(DasForkChoiceParams::default());
    let limit = rules.archive_limit(&tree, secs(0), last(&chain), &tree.leaves(), GENESIS, 151);
    assert_eq!(limit, 51);
}

/// A single node on a chain with archiving depth `k` that authors one block a second when its
/// archiving point lets it, after a one-block contested sibling at 39 was accepted. The archiver
/// asks for the limit when a block is imported and again every second. Returns the best block's
/// number and the archived block's number after `seconds`.
fn single_node_after_accepted_sibling(params: DasForkChoiceParams, seconds: u64) -> (u64, u64) {
    let k = params.confirmation_depth_k;
    let mut tree = Tree::new();
    let main = tree.extend(0, 38);
    let fork_point = last(&main);
    let sibling = tree.extend(fork_point, 1)[0];
    let available = Available([0].into_iter().collect());
    let mut rules = DasForkChoice::new(params);
    assert!(rules.note_contested(sibling, fork_point, 39, vec![0], &available));

    let mut best = fork_point;
    let mut archived = (main[(37 - k) as usize], 38 - k);
    let archive = |rules: &mut DasForkChoice<u64>,
                   tree: &Tree,
                   now,
                   best,
                   archived: (u64, u64),
                   tip_number| {
        let limit =
            rules.archive_limit(tree, secs(now), best, &tree.leaves(), archived, tip_number);
        if limit > archived.1 {
            (ancestor_at(tree, best, limit).unwrap(), limit)
        } else {
            archived
        }
    };
    for now in 0..seconds {
        let next = tree.number(&best).unwrap() + 1;
        if next <= archived.1 + 1 + k {
            archived = archive(&mut rules, &tree, now, best, archived, next);
            best = tree.extend(best, 1)[0];
        }
        let tip_number = tree.number(&best).unwrap();
        archived = archive(&mut rules, &tree, now, best, archived, tip_number);
    }
    (tree.number(&best).unwrap(), archived.1)
}

#[test]
fn held_node_keeps_authoring_on_a_chain_with_small_k() {
    // The dev chain of the end-to-end run: with `m` = 6 against `K` = 5 the node stopped at 44,
    // one block before its chain could clear the margin over the sibling
    let stuck = DasForkChoiceParams {
        confirmation_depth_k: 5,
        ..Default::default()
    };
    assert_eq!(single_node_after_accepted_sibling(stuck, 300), (44, 38));

    let params = DasForkChoiceParams::for_depth(5);
    assert_eq!((params.margin_blocks, params.t_retry), (4, 4));
    let (best, archived) = single_node_after_accepted_sibling(params, 300);
    assert!(best > 200, "best {best}");
    assert_eq!(archived, best - 5);
}

#[test]
fn parameters_for_a_deep_chain_are_the_defaults() {
    let params = DasForkChoiceParams::for_depth(100);
    let defaults = DasForkChoiceParams::default();
    assert_eq!(
        (params.t_retry, params.margin_blocks, params.hold),
        (defaults.t_retry, defaults.margin_blocks, defaults.hold)
    );
}

#[test]
fn pending_child_until_accepted_or_forgotten() {
    let mut tree = Tree::new();
    let common = tree.extend(0, 10);
    let a = tree.extend(last(&common), 1)[0];
    let b = tree.extend(last(&common), 1)[0];
    let mut available = Available::default();
    let mut rules = DasForkChoice::new(DasForkChoiceParams::default());
    assert!(!rules.has_pending_child(&last(&common)));

    assert!(!rules.note_contested(a, last(&common), 11, vec![7], &available));
    assert!(!rules.note_contested(b, last(&common), 11, vec![7], &available));
    assert!(rules.has_pending_child(&last(&common)));
    assert!(!rules.has_pending_child(&a));

    // A block whose import failed is forgotten; the other one is still pending until accepted
    rules.forget(&b);
    assert!(!rules.is_unaccepted(&b));
    assert!(rules.has_pending_child(&last(&common)));
    available.0.insert(7);
    assert_eq!(rules.refresh(&available), vec![a]);
    assert!(!rules.has_pending_child(&last(&common)));
}

/// A blob closed in the same block as its `mark_live` has no data segments in the parent's state:
/// the block is pending until they are read from its own state and found available.
#[test]
fn segments_known_after_execution_keep_the_block_pending_until_available() {
    let mut tree = Tree::new();
    let common = tree.extend(0, 10);
    let a = tree.extend(last(&common), 1)[0];
    let b = tree.extend(last(&common), 1)[0];
    let mut available = Available::default();
    available.0.insert(7);
    let mut rules = DasForkChoice::new(DasForkChoiceParams::default());

    rules.note_unresolved(a, last(&common), 11);
    assert!(rules.is_unaccepted(&a));
    assert!(rules.has_pending_child(&last(&common)));
    // Not accepted while the segments are unknown, even with everything available
    assert!(rules.refresh(&available).is_empty());
    assert_eq!(rules.wanted_segments().count(), 0);

    rules.resolve_segments(&a, vec![7, 8]);
    assert_eq!(rules.wanted_segments().collect::<Vec<_>>(), vec![7, 8]);
    assert!(rules.refresh(&available).is_empty());
    available.0.insert(8);
    assert_eq!(rules.refresh(&available), vec![a]);
    assert!(!rules.is_unaccepted(&a));
    // Resolving again does not change a known block
    rules.resolve_segments(&a, vec![99]);
    assert_eq!(rules.wanted_segments().count(), 0);

    // A mark whose call failed leaves no segments: nothing was marked `Live`
    rules.note_unresolved(b, last(&common), 11);
    rules.resolve_segments(&b, Vec::new());
    assert_eq!(rules.refresh(&Available::default()), vec![b]);
}

/// Approach A: the whole list of segment headers a held block carried is compared with the one
/// expected, once known; leaving out a header is caught like carrying a wrong one.
#[test]
fn carried_lists_must_match_the_expected_list_exactly() {
    let expected = |number: u64| match number {
        10 => vec![1, 2],
        _ => Vec::new(),
    };
    let mut carried = CarriedLists::default();
    carried.record(10, 'a', vec![1, 2]);
    carried.record(10, 'b', vec![1]);
    carried.record(10, 'c', Vec::new());
    carried.record(10, 'd', vec![1, 3]);
    carried.record(10, 'e', vec![2, 1]);
    carried.record(11, 'f', Vec::new());
    carried.record(12, 'g', vec![5]);

    assert_eq!(
        carried.take_mismatched(11, expected),
        vec![('b', 10), ('c', 10), ('d', 10), ('e', 10)]
    );
    // Taken once; later blocks only when their list is known
    assert!(carried.take_mismatched(11, expected).is_empty());
    assert_eq!(carried.take_mismatched(12, expected), vec![('g', 12)]);
}
