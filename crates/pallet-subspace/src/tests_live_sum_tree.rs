//! PoC-2: tests and storage-cost measurement of the live-set sum tree (AIP-3 Section 4a).
//!
//! Run the measurement with
//! `SKIP_WASM_BUILD=1 cargo test -p pallet-subspace --release live_sum_tree_cost -- --ignored --nocapture`

use crate::live_sum_tree::{
    LeafChange, LiveTreeItemKey, LiveTreeRoot, UpdateStats, apply_leaf_changes,
    apply_segment_changes, members, membership, prune,
};
use crate::mock::Test;
use crate::pallet::{
    CurrentLiveSetVersion, LiveTreeLeafItems, LiveTreeNodeItems, LiveTreeRetired, LiveWorkingTree,
};
use sp_io::TestExternalities;
use sp_runtime::StateVersion;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;
use subspace_core_primitives::data_slots::{
    LIVE_SET_GROUP, LIVE_SET_LEAF_BITS, LiveSetTree, LiveSetWord, live_set_commitment,
    verify_live_set_membership,
};
use subspace_core_primitives::segments::DataSegmentIndex;

type Word = LiveSetWord;

/// Deterministic xorshift, so runs are comparable.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn word(&mut self, density_percent: u64) -> Word {
        let mut w = [0u8; 32];
        for byte in w.iter_mut() {
            for bit in 0..8 {
                if self.next() % 100 < density_percent {
                    *byte |= 1 << bit;
                }
            }
        }
        w
    }
}

/// Keys of every item of `tree`, read from storage.
fn reachable(tree: &LiveTreeRoot, out: &mut BTreeSet<LiveTreeItemKey>) {
    fn walk(band: u8, birth: u32, first_leaf: u64, out: &mut BTreeSet<LiveTreeItemKey>) {
        let key = LiveTreeItemKey {
            birth,
            band,
            first_leaf,
        };
        out.insert(key);
        if band == 0 {
            assert!(LiveTreeLeafItems::<Test>::contains_key(key));
            return;
        }
        let item = LiveTreeNodeItems::<Test>::get(key).expect("reachable items are stored");
        let span = (LIVE_SET_GROUP as u64).pow(u32::from(band));
        for slot in 0..LIVE_SET_GROUP {
            if !item.entries[slot].is_empty() {
                walk(
                    band - 1,
                    item.births[slot],
                    first_leaf + slot as u64 * span,
                    out,
                );
            }
        }
    }
    if tree.bands > 0 {
        walk(tree.bands - 1, tree.birth, 0, out);
    }
}

/// Keys of every stored item.
fn stored() -> BTreeSet<LiveTreeItemKey> {
    LiveTreeLeafItems::<Test>::iter_keys()
        .chain(LiveTreeNodeItems::<Test>::iter_keys())
        .collect()
}

/// Seal the working tree as the next version, as far as the tree is concerned.
fn seal() -> LiveTreeRoot {
    CurrentLiveSetVersion::<Test>::mutate(|v| *v = Some(v.map_or(1, |v| v + 1)));
    LiveWorkingTree::<Test>::get()
}

/// The working tree's commitment, members and proofs agree with the in-memory tree of
/// `subspace_core_primitives`, through growth, changes and shrinking; sealed trees stay readable.
#[test]
fn storage_tree_matches_core_tree() {
    let mut rng = Rng(7);
    for space in [1u64, 200, 5_000, 70_000, 2_000_000] {
        TestExternalities::new_empty().execute_with(|| {
            let mut live = BTreeSet::new();
            let mut sealed = Vec::new();
            for round in 0..6 {
                // Several updates per version: items of the working tree are overwritten in place
                for _ in 0..3 {
                    let mut changes = Vec::new();
                    for _ in 0..(space.min(400) / 6 + 1) {
                        let segment = rng.next() % space;
                        // Late rounds mostly clear, to exercise shrinking
                        let set = if round >= 4 {
                            rng.next().is_multiple_of(5)
                        } else {
                            !rng.next().is_multiple_of(4)
                        };
                        changes.push((DataSegmentIndex(segment), set));
                        if set {
                            live.insert(segment);
                        } else {
                            live.remove(&segment);
                        }
                    }
                    let stats = apply_segment_changes::<Test>(&changes);
                    // The declared worst case covers what was done
                    let bound = UpdateStats::apply_bound(stats.leaves);
                    assert!(stats.reads <= bound.reads, "{stats:?} {bound:?}");
                    assert!(
                        stats.writes + stats.deletes <= bound.writes + bound.deletes,
                        "{stats:?} {bound:?}"
                    );
                }
                let list: Vec<DataSegmentIndex> =
                    live.iter().copied().map(DataSegmentIndex).collect();
                let tree = LiveSetTree::new(&list);
                let working = LiveWorkingTree::<Test>::get();
                let commitment = live_set_commitment(working.bands, &working.node);
                assert_eq!(
                    (working.bands, working.node),
                    (tree.bands(), tree.root_node()),
                    "space {space} round {round}"
                );
                assert_eq!(commitment, tree.root());
                assert_eq!(members::<Test>(&working), list);
                for _ in 0..20 {
                    if list.is_empty() {
                        break;
                    }
                    let index = rng.next() % list.len() as u64;
                    let (segment, proof) = membership::<Test>(&working, index).unwrap();
                    assert_eq!(segment, list[index as usize]);
                    assert_eq!(Some(proof.clone()), tree.proof(index));
                    assert!(verify_live_set_membership(
                        &commitment,
                        list.len() as u64,
                        index,
                        segment,
                        &proof
                    ));
                }
                assert_eq!(membership::<Test>(&working, list.len() as u64), None);
                sealed.push((seal(), list));
            }
            // Every sealed tree is still readable after later changes
            for (tree, list) in &sealed {
                assert_eq!(&members::<Test>(tree), list);
            }
            // Nothing leaks: storage holds exactly the items of the sealed trees and the working tree
            let mut kept = BTreeSet::new();
            for (tree, _) in &sealed {
                reachable(tree, &mut kept);
            }
            reachable(&LiveWorkingTree::<Test>::get(), &mut kept);
            assert_eq!(stored(), kept, "space {space}");

            // Keep versions 4 and later: what only versions 1 to 3 held is deleted, the rest stays
            prune::<Test>(4, u32::MAX);
            let mut kept = BTreeSet::new();
            for (tree, _) in &sealed[3..] {
                reachable(tree, &mut kept);
            }
            reachable(&LiveWorkingTree::<Test>::get(), &mut kept);
            assert_eq!(stored(), kept, "space {space}");
            for (tree, list) in &sealed[3..] {
                assert_eq!(&members::<Test>(tree), list);
            }
            assert_eq!(LiveTreeRetired::<Test>::iter_prefix(3).count(), 0);
        });
    }
}

#[test]
fn clearing_everything_leaves_the_empty_tree() {
    TestExternalities::new_empty().execute_with(|| {
        let set: Vec<(DataSegmentIndex, bool)> = (0..40)
            .map(|i| (DataSegmentIndex(i * 1_000), true))
            .collect();
        apply_segment_changes::<Test>(&set);
        assert_eq!(LiveWorkingTree::<Test>::get().node.count, 40);
        let clear: Vec<(DataSegmentIndex, bool)> = set.iter().map(|(s, _)| (*s, false)).collect();
        apply_segment_changes::<Test>(&clear);
        let tree = LiveWorkingTree::<Test>::get();
        assert_eq!(tree, LiveTreeRoot::default());
        assert_eq!(
            live_set_commitment(tree.bands, &tree.node),
            LiveSetTree::new(&[]).root()
        );
        // In one version, nothing was sealed, so nothing is left
        assert!(stored().is_empty());
    });
}

/// Replace whole leaf words, as the measurement does.
fn apply_words(updates: &[(u64, Word)]) -> UpdateStats {
    let changes: BTreeMap<u64, LeafChange> = updates
        .iter()
        .map(|(leaf, word)| (*leaf, LeafChange::Word(*word)))
        .collect();
    apply_leaf_changes::<Test>(changes)
}

struct Sample {
    apply_us: f64,
    root_us: f64,
    commit_us: f64,
    reads: f64,
    writes: f64,
    deletes: f64,
    leaves: f64,
}

fn mean(samples: &[Sample], f: impl Fn(&Sample) -> f64) -> f64 {
    samples.iter().map(f).sum::<f64>() / samples.len() as f64
}

/// One block, then the state root and the commit to the backend. The block applies `updates`
/// leaf changes, first sealing a version if `seal`; or, with `updates` 0, prunes up to
/// `LIVE_SET_ITEM_DELETIONS_PER_BLOCK` retired items of every version sealed so far.
fn block(
    ext: &mut TestExternalities,
    rng: &mut Rng,
    leaves: u64,
    updates: usize,
    seal_first: bool,
) -> Sample {
    let changes: Vec<(u64, Word)> = (0..updates)
        .map(|_| (rng.next() % leaves, rng.word(64)))
        .collect();
    let (apply_us, stats) = ext.execute_with(|| {
        if seal_first {
            seal();
        }
        let t = Instant::now();
        let stats = if updates == 0 {
            let kept_from = CurrentLiveSetVersion::<Test>::get().unwrap_or(0) + 1;
            prune::<Test>(
                kept_from,
                crate::live_sum_tree::LIVE_SET_ITEM_DELETIONS_PER_BLOCK,
            )
        } else {
            apply_words(&changes)
        };
        (t.elapsed().as_secs_f64() * 1e6, stats)
    });
    let root_us = ext.execute_with(|| {
        let t = Instant::now();
        let _ = sp_io::storage::root(StateVersion::V1);
        t.elapsed().as_secs_f64() * 1e6
    });
    let t = Instant::now();
    ext.commit_all().expect("commit");
    let commit_us = t.elapsed().as_secs_f64() * 1e6;
    Sample {
        apply_us,
        root_us,
        commit_us,
        reads: stats.reads as f64 + 1.0,
        writes: stats.writes as f64 + 1.0,
        deletes: stats.deletes as f64,
        leaves: stats.leaves as f64,
    }
}

/// Plain overwrites of `n` random existing leaf items, for the cost of a write alone.
fn plain_writes(ext: &mut TestExternalities, rng: &mut Rng, n: usize) -> (f64, f64) {
    let words: Vec<Word> = (0..n).map(|_| rng.word(64)).collect();
    ext.execute_with(|| {
        for word in &words {
            let key = LiveTreeItemKey {
                birth: u32::MAX,
                band: 0,
                first_leaf: u64::from_le_bytes(word[..8].try_into().unwrap()),
            };
            LiveTreeLeafItems::<Test>::insert(key, [*word; 16]);
        }
    });
    let root_us = ext.execute_with(|| {
        let t = Instant::now();
        let _ = sp_io::storage::root(StateVersion::V1);
        t.elapsed().as_secs_f64() * 1e6
    });
    let t = Instant::now();
    ext.commit_all().expect("commit");
    (root_us, t.elapsed().as_secs_f64() * 1e6)
}

#[test]
#[ignore = "measurement; run with --release -- --ignored --nocapture"]
fn live_sum_tree_cost() {
    // ParityDbWeight in subspace-runtime: 8 µs per read, 50 µs per write
    const READ_US: f64 = 8.0;
    const WRITE_US: f64 = 50.0;
    // Normal dispatch: 75% of a 2 s block
    const NORMAL_BLOCK_US: f64 = 1_500_000.0;
    const BLOCKS: usize = 20;

    // data_index space including two years of expired writes (aip-3-analysis/runtime_work)
    for (label, index_space) in [("today", 1_356_688u64), ("100x", 86_284_275u64)] {
        let leaves = index_space.div_ceil(LIVE_SET_LEAF_BITS);
        let mut rng = Rng(42);
        let mut ext = TestExternalities::new_empty();

        let t = Instant::now();
        let chunk = 65_536u64;
        let mut start = 0;
        while start < leaves {
            let end = (start + chunk).min(leaves);
            let updates: Vec<(u64, Word)> = (start..end).map(|leaf| (leaf, rng.word(64))).collect();
            ext.execute_with(|| {
                apply_words(&updates);
            });
            ext.commit_all().expect("commit");
            start = end;
        }
        let (bands, items_leaves, items_nodes) = ext.execute_with(|| {
            (
                LiveWorkingTree::<Test>::get().bands,
                LiveTreeLeafItems::<Test>::iter_keys().count(),
                LiveTreeNodeItems::<Test>::iter_keys().count(),
            )
        });
        println!(
            "\n== {label}: {leaves} leaves, {bands} bands, {items_leaves} leaf items, {items_nodes} node items; built in {:.1} s",
            t.elapsed().as_secs_f64()
        );
        println!(
            "  {:<12} {:>7} {:>6} {:>6} {:>7} {:>9} {:>9} {:>9} {:>9} {:>11} {:>7}",
            "block",
            "updates",
            "reads",
            "writes",
            "deletes",
            "apply ms",
            "root ms",
            "commit ms",
            "total ms",
            "weight ms",
            "% block"
        );
        let mut row = |kind: &str, updates: usize, seal_first: bool| {
            let samples: Vec<Sample> = (0..BLOCKS)
                .map(|_| block(&mut ext, &mut rng, leaves, updates, seal_first))
                .collect();
            let total = mean(&samples, |s| s.apply_us + s.root_us + s.commit_us);
            // A deletion costs as much as a write
            let weight = mean(&samples, |s| {
                s.reads * READ_US + (s.writes + s.deletes) * WRITE_US
            });
            println!(
                "  {:<12} {:>7.0} {:>6.0} {:>6.0} {:>7.0} {:>9.2} {:>9.2} {:>9.2} {:>9.2} {:>11.1} {:>6.1}%",
                kind,
                mean(&samples, |s| s.leaves),
                mean(&samples, |s| s.reads),
                mean(&samples, |s| s.writes),
                mean(&samples, |s| s.deletes),
                mean(&samples, |s| s.apply_us) / 1e3,
                mean(&samples, |s| s.root_us) / 1e3,
                mean(&samples, |s| s.commit_us) / 1e3,
                total / 1e3,
                weight / 1e3,
                weight / NORMAL_BLOCK_US * 100.0,
            );
        };
        // Within a version: items of the working tree are overwritten in place
        for updates in [64usize, 256, 512, 1_024, 2_752] {
            row("same version", updates, false);
        }
        // Right after each seal, every changed item is new and the old one is retired
        for updates in [512usize, 2_752] {
            row("after seal", updates, true);
        }
        // Then delete what only the sealed versions held
        row("prune", 0, false);
        drop(row);
        let (retired, items) =
            ext.execute_with(|| (LiveTreeRetired::<Test>::iter_keys().count(), stored().len()));
        println!("  left: {retired} retired, {items} items stored");
        let runs: Vec<(f64, f64)> = (0..BLOCKS)
            .map(|_| plain_writes(&mut ext, &mut rng, 1_000))
            .collect();
        let root = runs.iter().map(|r| r.0).sum::<f64>() / runs.len() as f64;
        let commit = runs.iter().map(|r| r.1).sum::<f64>() / runs.len() as f64;
        println!(
            "  calibration: 1000 inserts of 512-byte items: root {:.2} ms, commit {:.2} ms, {:.1} µs per write",
            root / 1e3,
            commit / 1e3,
            (root + commit) / 1_000.0
        );
    }
}

fn put_queue(queue: Vec<(DataSegmentIndex, bool)>) {
    crate::pallet::LiveSetChanges::<Test>::put(
        frame_support::BoundedVec::try_from(queue).expect("within the queue bound"),
    );
}

/// Queued changes are applied at most `max_leaves` leaves and `max_entries` changes at a time, in
/// order; the rest wait. The work is weighed.
#[test]
fn queued_changes_respect_the_leaf_budget() {
    use crate::pallet::LiveSetChanges;
    TestExternalities::new_empty().execute_with(|| {
        // 600 segments in 600 distinct leaves, then segment 0 cleared again
        let mut queue: Vec<(DataSegmentIndex, bool)> = (0..600)
            .map(|i| (DataSegmentIndex(i * LIVE_SET_LEAF_BITS), true))
            .collect();
        queue.push((DataSegmentIndex(0), false));
        put_queue(queue);

        let weight = crate::Pallet::<Test>::process_live_set_changes(512, u32::MAX);
        assert_eq!(LiveWorkingTree::<Test>::get().node.count, 512);
        assert_eq!(LiveSetChanges::<Test>::get().len(), 89);
        assert!(weight.ref_time() > 0);
        assert!(
            weight.all_lte(crate::Pallet::<Test>::process_live_set_changes_weight_bound(512, 512))
        );

        // The next call reaches the clear of segment 0, in a leaf already touched before
        crate::Pallet::<Test>::process_live_set_changes(512, u32::MAX);
        assert!(LiveSetChanges::<Test>::get().is_empty());
        let tree = LiveWorkingTree::<Test>::get();
        assert_eq!(tree.node.count, 599);
        assert_eq!(
            members::<Test>(&tree).first(),
            Some(&DataSegmentIndex(LIVE_SET_LEAF_BITS))
        );

        // 100 changes in one leaf: the entry budget applies, not the leaf budget
        put_queue((0..100).map(|i| (DataSegmentIndex(i), true)).collect());
        crate::Pallet::<Test>::process_live_set_changes(512, 30);
        assert_eq!(LiveSetChanges::<Test>::get().len(), 70);
        assert_eq!(LiveWorkingTree::<Test>::get().node.count, 599 + 30);
    });
}

/// The change queue is bounded: a status change that would overflow it fails and changes nothing,
/// and hard expiry takes only as many segments as the queue has room for.
#[test]
fn live_set_change_queue_is_bounded() {
    use crate::live_sum_tree::MAX_QUEUED_LIVE_SET_CHANGES;
    use crate::pallet::{CountingDataSegments, DataSegments, Error, LiveSetChanges};
    use subspace_core_primitives::data_slots::DataSegmentStatus;
    use subspace_core_primitives::segments::SegmentCommitment;
    TestExternalities::new_empty().execute_with(|| {
        let segments: Vec<DataSegmentIndex> = (0..4)
            .map(|_| {
                crate::Pallet::<Test>::do_register_data_segment(SegmentCommitment::default(), None)
            })
            .collect();
        // Room for one more change
        let filler = DataSegmentIndex(1_000_000);
        put_queue(vec![
            (filler, true);
            MAX_QUEUED_LIVE_SET_CHANGES as usize - 1
        ]);
        assert!(
            crate::Pallet::<Test>::do_set_data_segment_status(segments[0], DataSegmentStatus::Live)
                .is_ok()
        );
        assert_eq!(
            crate::Pallet::<Test>::do_set_data_segment_status(segments[1], DataSegmentStatus::Live),
            Err(Error::<Test>::LiveSetChangesFull.into())
        );
        assert_eq!(
            DataSegments::<Test>::get(segments[1]).unwrap().status,
            DataSegmentStatus::Pending
        );
        assert_eq!(CountingDataSegments::<Test>::get(), 1);

        // Three segments soft-expired and eligible, room for two: two hard-expire, one waits
        put_queue(Vec::new());
        for segment in &segments[1..] {
            for status in [DataSegmentStatus::Live, DataSegmentStatus::SoftExpired] {
                crate::Pallet::<Test>::do_set_data_segment_status(*segment, status).unwrap();
            }
        }
        for segment in &segments[1..] {
            crate::Pallet::<Test>::queue_hard_expiry(*segment, 0);
        }
        put_queue(vec![
            (filler, true);
            MAX_QUEUED_LIVE_SET_CHANGES as usize - 2
        ]);
        CountingDataSegments::<Test>::put(1_000_000);
        crate::Pallet::<Test>::process_hard_expiry_queue(1, true);
        assert_eq!(
            crate::Pallet::<Test>::hard_expiry_queue(),
            vec![(segments[3], 0)]
        );
        assert_eq!(
            DataSegments::<Test>::get(segments[2]).unwrap().status,
            DataSegmentStatus::HardExpired
        );
        assert_eq!(
            DataSegments::<Test>::get(segments[3]).unwrap().status,
            DataSegmentStatus::SoftExpired
        );
        assert_eq!(
            LiveSetChanges::<Test>::get().len(),
            MAX_QUEUED_LIVE_SET_CHANGES as usize
        );
    });
}

/// A segment gets its `first_live_version` when its addition is applied: the version the working
/// tree will be sealed as. One cleared in the same batch, or no longer counting, gets none.
#[test]
fn first_live_version_is_set_when_applied() {
    use crate::pallet::DataSegments;
    use subspace_core_primitives::data_slots::DataSegmentStatus;
    use subspace_core_primitives::segments::SegmentCommitment;
    TestExternalities::new_empty().execute_with(|| {
        let segments: Vec<DataSegmentIndex> = (0..3)
            .map(|_| {
                crate::Pallet::<Test>::do_register_data_segment(SegmentCommitment::default(), None)
            })
            .collect();
        for segment in &segments {
            crate::Pallet::<Test>::do_set_data_segment_status(*segment, DataSegmentStatus::Live)
                .unwrap();
        }
        // Segment 1 leaves again before the changes are applied
        crate::Pallet::<Test>::do_set_data_segment_status(segments[1], DataSegmentStatus::Demoted)
            .unwrap();
        CurrentLiveSetVersion::<Test>::put(4);
        crate::Pallet::<Test>::process_live_set_changes(512, 512);
        let first = |i: usize| {
            DataSegments::<Test>::get(segments[i])
                .unwrap()
                .first_live_version
        };
        assert_eq!((first(0), first(1), first(2)), (Some(5), None, Some(5)));
        assert_eq!(
            members::<Test>(&LiveWorkingTree::<Test>::get()),
            vec![segments[0], segments[2]]
        );
    });
}

/// `advance_live_set_version` declares a worst case that fits in a block under the runtime's
/// `ParityDbWeight`, and the work it does stays within it.
#[test]
fn seal_weight_is_bounded() {
    use crate::live_sum_tree::LIVE_SET_LEAF_UPDATES_PER_SEAL;
    use frame_support::weights::constants::WEIGHT_REF_TIME_PER_MILLIS;
    // The measured worst case (the mock's weights are the benchmarked ones, under
    // `ParityDbWeight` as in `subspace-runtime`)
    let bound = crate::data_segments::advance_live_set_version_weight_bound::<Test>();
    let millis = bound.ref_time() / WEIGHT_REF_TIME_PER_MILLIS;
    assert!(millis > 0 && millis < 1_500, "seal bound {millis} ms");

    TestExternalities::new_empty().execute_with(|| {
        let declared = crate::data_segments::advance_live_set_version_weight_bound::<Test>();
        // 300 leaves queued: the seal applies its budget, the rest waits
        put_queue(
            (0..300)
                .map(|i| (DataSegmentIndex(i * 977 * LIVE_SET_LEAF_BITS), true))
                .collect(),
        );
        let (version, actual) = crate::Pallet::<Test>::do_advance_live_set_version().unwrap();
        assert_eq!(version, 1);
        assert!(
            actual.ref_time() > 0 && actual.all_lte(declared),
            "{actual:?} {declared:?}"
        );
        assert_eq!(
            crate::pallet::LiveSetVersions::<Test>::get(1).unwrap().len,
            u64::from(LIVE_SET_LEAF_UPDATES_PER_SEAL)
        );
        assert_eq!(
            crate::pallet::LiveSetChanges::<Test>::get().len(),
            300 - LIVE_SET_LEAF_UPDATES_PER_SEAL as usize
        );
    });
}

/// The batch membership call reads one path per index of a sealed version, and the proofs verify
/// against that version's commitment even after later versions.
#[test]
fn version_memberships_verify_after_later_changes() {
    use crate::pallet::LiveSetVersions;
    TestExternalities::new_empty().execute_with(|| {
        let segments: Vec<(DataSegmentIndex, bool)> =
            (0..50).map(|i| (DataSegmentIndex(i * 777), true)).collect();
        put_queue(segments.clone());
        crate::Pallet::<Test>::do_advance_live_set_version().unwrap();
        // Version 2 drops half of them
        let drops: Vec<(DataSegmentIndex, bool)> = segments
            .iter()
            .step_by(2)
            .map(|(s, _)| (*s, false))
            .collect();
        put_queue(drops);
        crate::Pallet::<Test>::do_advance_live_set_version().unwrap();

        for (version, len) in [(1u32, 50u64), (2, 25)] {
            let info = LiveSetVersions::<Test>::get(version).unwrap();
            assert_eq!(info.len, len);
            let indexes: Vec<u64> = (0..=len).collect();
            let found = crate::Pallet::<Test>::live_set_memberships(version, &indexes).unwrap();
            assert!(found[len as usize].is_none());
            for (index, entry) in found.iter().take(len as usize).enumerate() {
                let (segment, proof) = entry.clone().unwrap();
                assert!(verify_live_set_membership(
                    &info.root,
                    len,
                    index as u64,
                    segment,
                    &proof
                ));
            }
        }
        assert_eq!(crate::Pallet::<Test>::live_set_memberships(3, &[0]), None);
    });
}

/// Versions older than the one before the active version lose their items, not their roots:
/// their memberships are no longer served, the kept versions' still verify, and storage holds
/// only the items of kept versions and the working tree.
#[test]
fn versions_before_the_window_are_pruned() {
    use crate::pallet::LiveSetVersions;
    use frame_system::Pallet as System;
    TestExternalities::new_empty().execute_with(|| {
        // Activation delay is 3 blocks in the mock; one version per block
        for version in 1..=6u32 {
            System::<Test>::set_block_number(u64::from(version));
            let changes: Vec<(DataSegmentIndex, bool)> = (0..40u64)
                .map(|i| (DataSegmentIndex(i * 300 + u64::from(version)), true))
                .chain(
                    (0..10u64).map(|i| (DataSegmentIndex(i * 300 + u64::from(version) - 1), false)),
                )
                .collect();
            put_queue(changes);
            assert_eq!(
                crate::Pallet::<Test>::do_advance_live_set_version()
                    .ok()
                    .map(|(v, _)| v),
                Some(version)
            );
            crate::Pallet::<Test>::prune_live_set_trees(u32::MAX);
        }
        // At block 6 version 3 is active, so versions 2 and later are kept
        assert_eq!(crate::Pallet::<Test>::active_live_set_version(), Some(3));
        assert_eq!(crate::Pallet::<Test>::live_set_tree_kept_from(), 2);
        assert_eq!(crate::Pallet::<Test>::live_set_memberships(1, &[0]), None);
        assert_eq!(crate::Pallet::<Test>::live_set(1), None);
        assert!(LiveSetVersions::<Test>::get(1).is_some());
        let mut kept = BTreeSet::new();
        for version in 2..=6u32 {
            let info = LiveSetVersions::<Test>::get(version).unwrap();
            reachable(&info.tree, &mut kept);
            let found =
                crate::Pallet::<Test>::live_set_memberships(version, &[0, info.len - 1]).unwrap();
            for (index, entry) in [0, info.len - 1].into_iter().zip(found) {
                let (segment, proof) = entry.unwrap();
                assert!(verify_live_set_membership(
                    &info.root, info.len, index, segment, &proof
                ));
            }
        }
        reachable(&LiveWorkingTree::<Test>::get(), &mut kept);
        assert_eq!(stored(), kept);

        // A small budget spreads the deletions over blocks
        System::<Test>::set_block_number(9);
        assert_eq!(crate::Pallet::<Test>::active_live_set_version(), Some(6));
        let first = crate::Pallet::<Test>::prune_live_set_trees(1);
        assert_eq!(first.deletes, 2);
        while crate::Pallet::<Test>::prune_live_set_trees(1).reads > 0 {}
        assert_eq!(crate::Pallet::<Test>::live_set_tree_kept_from(), 5);
        let mut kept = BTreeSet::new();
        for version in 5..=6u32 {
            reachable(
                &LiveSetVersions::<Test>::get(version).unwrap().tree,
                &mut kept,
            );
        }
        reachable(&LiveWorkingTree::<Test>::get(), &mut kept);
        assert_eq!(stored(), kept);
        assert_eq!(
            LiveTreeRetired::<Test>::iter_keys()
                .filter(|(v, _)| *v < 5)
                .count(),
            0
        );
    });
}
