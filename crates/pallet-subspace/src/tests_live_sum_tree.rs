//! PoC-2: tests and storage-cost measurement of the live-set sum tree (AIP-3 Section 4a).
//!
//! Run the measurement with
//! `SKIP_WASM_BUILD=1 cargo test -p pallet-subspace --release live_sum_tree_cost -- --ignored --nocapture`

use crate::live_sum_tree::{
    LeafChange, UpdateStats, apply_leaf_changes, apply_segment_changes, members, membership,
};
use crate::mock::Test;
use crate::pallet::{LiveTreeLeafItems, LiveTreeNodeItems, LiveWorkingTree};
use sp_io::TestExternalities;
use sp_runtime::StateVersion;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;
use subspace_core_primitives::data_slots::{
    LIVE_SET_LEAF_BITS, LiveSetTree, LiveSetWord, live_set_commitment, verify_live_set_membership,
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
                let mut changes = Vec::new();
                for _ in 0..(space.min(400) / 2 + 1) {
                    let segment = rng.next() % space;
                    // Late rounds mostly clear, to exercise shrinking
                    let set = if round >= 4 { rng.next() % 5 == 0 } else { rng.next() % 4 != 0 };
                    changes.push((DataSegmentIndex(segment), set));
                    if set {
                        live.insert(segment);
                    } else {
                        live.remove(&segment);
                    }
                }
                apply_segment_changes::<Test>(&changes);
                let list: Vec<DataSegmentIndex> = live.iter().copied().map(DataSegmentIndex).collect();
                let tree = LiveSetTree::new(&list);
                let (bands, root) = LiveWorkingTree::<Test>::get();
                let commitment = live_set_commitment(bands, &root);
                assert_eq!((bands, root), (tree.bands(), tree.root_node()), "space {space} round {round}");
                assert_eq!(commitment, tree.root());
                assert_eq!(members::<Test>(bands, &root), list);
                for _ in 0..20 {
                    if list.is_empty() {
                        break;
                    }
                    let index = rng.next() % list.len() as u64;
                    let (segment, proof) = membership::<Test>(bands, &root, index).unwrap();
                    assert_eq!(segment, list[index as usize]);
                    assert_eq!(Some(proof.clone()), tree.proof(index));
                    assert!(verify_live_set_membership(&commitment, list.len() as u64, index, segment, &proof));
                }
                assert_eq!(membership::<Test>(bands, &root, list.len() as u64), None);
                sealed.push((bands, root, list));
            }
            // Every sealed tree is still readable after later changes
            for (bands, root, list) in sealed {
                assert_eq!(members::<Test>(bands, &root), list);
            }
        });
    }
}

#[test]
fn clearing_everything_leaves_the_empty_tree() {
    TestExternalities::new_empty().execute_with(|| {
        let set: Vec<(DataSegmentIndex, bool)> = (0..40).map(|i| (DataSegmentIndex(i * 1_000), true)).collect();
        apply_segment_changes::<Test>(&set);
        assert_eq!(LiveWorkingTree::<Test>::get().1.count, 40);
        let clear: Vec<(DataSegmentIndex, bool)> = set.iter().map(|(s, _)| (*s, false)).collect();
        apply_segment_changes::<Test>(&clear);
        let (bands, root) = LiveWorkingTree::<Test>::get();
        assert_eq!((bands, root.count), (0, 0));
        assert_eq!(live_set_commitment(bands, &root), LiveSetTree::new(&[]).root());
    });
}

/// Replace whole leaf words, as the measurement does.
fn apply_words(updates: &[(u64, Word)]) -> UpdateStats {
    let changes: BTreeMap<u64, LeafChange> =
        updates.iter().map(|(leaf, word)| (*leaf, LeafChange::Word(*word))).collect();
    apply_leaf_changes::<Test>(changes)
}

struct Sample {
    apply_us: f64,
    root_us: f64,
    commit_us: f64,
    reads: f64,
    writes: f64,
    leaves: f64,
}

fn mean(samples: &[Sample], f: impl Fn(&Sample) -> f64) -> f64 {
    samples.iter().map(f).sum::<f64>() / samples.len() as f64
}

/// One block: `updates` leaf changes, then the state root and the commit to the backend.
fn block(ext: &mut TestExternalities, rng: &mut Rng, leaves: u64, updates: usize) -> Sample {
    let changes: Vec<(u64, Word)> = (0..updates).map(|_| (rng.next() % leaves, rng.word(64))).collect();
    let (apply_us, stats) = ext.execute_with(|| {
        let t = Instant::now();
        let stats = apply_words(&changes);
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
        leaves: stats.leaves as f64,
    }
}

/// Plain overwrites of `n` random existing leaf items, for the cost of a write alone.
fn plain_writes(ext: &mut TestExternalities, rng: &mut Rng, n: usize) -> (f64, f64) {
    let words: Vec<Word> = (0..n).map(|_| rng.word(64)).collect();
    ext.execute_with(|| {
        for word in &words {
            let key = subspace_core_primitives::hashes::blake3_hash(word);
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
                LiveWorkingTree::<Test>::get().0,
                LiveTreeLeafItems::<Test>::iter_keys().count(),
                LiveTreeNodeItems::<Test>::iter_keys().count(),
            )
        });
        println!(
            "\n== {label}: {leaves} leaves, {bands} bands, {items_leaves} leaf items, {items_nodes} node items (incl. superseded); built in {:.1} s",
            t.elapsed().as_secs_f64()
        );
        println!(
            "  {:>7} {:>6} {:>6} {:>9} {:>9} {:>9} {:>9} {:>11} {:>7}",
            "updates", "reads", "writes", "apply ms", "root ms", "commit ms", "total ms", "weight ms", "% block"
        );
        for updates in [64usize, 256, 512, 1_024, 2_752] {
            let samples: Vec<Sample> = (0..BLOCKS).map(|_| block(&mut ext, &mut rng, leaves, updates)).collect();
            let total = mean(&samples, |s| s.apply_us + s.root_us + s.commit_us);
            let weight = mean(&samples, |s| s.reads * READ_US + s.writes * WRITE_US);
            println!(
                "  {:>7} {:>6.0} {:>6.0} {:>9.2} {:>9.2} {:>9.2} {:>9.2} {:>11.1} {:>6.1}%",
                mean(&samples, |s| s.leaves),
                mean(&samples, |s| s.reads),
                mean(&samples, |s| s.writes),
                mean(&samples, |s| s.apply_us) / 1e3,
                mean(&samples, |s| s.root_us) / 1e3,
                mean(&samples, |s| s.commit_us) / 1e3,
                total / 1e3,
                weight / 1e3,
                weight / NORMAL_BLOCK_US * 100.0,
            );
        }
        let runs: Vec<(f64, f64)> = (0..BLOCKS).map(|_| plain_writes(&mut ext, &mut rng, 1_000)).collect();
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

/// Queued changes are applied at most `max_leaves` leaves at a time, in order; the rest wait.
#[test]
fn queued_changes_respect_the_leaf_budget() {
    use crate::pallet::{LiveSetAdded, LiveSetChanges};
    TestExternalities::new_empty().execute_with(|| {
        // 600 segments in 600 distinct leaves, then segment 0 cleared again
        let mut queue: Vec<(DataSegmentIndex, bool)> =
            (0..600).map(|i| (DataSegmentIndex(i * LIVE_SET_LEAF_BITS), true)).collect();
        queue.push((DataSegmentIndex(0), false));
        LiveSetChanges::<Test>::put(queue);

        crate::Pallet::<Test>::process_live_set_changes(512);
        assert_eq!(LiveWorkingTree::<Test>::get().1.count, 512);
        assert_eq!(LiveSetChanges::<Test>::get().len(), 89);
        assert_eq!(LiveSetAdded::<Test>::get().len(), 512);

        // The next call reaches the clear of segment 0, in a leaf already touched before
        crate::Pallet::<Test>::process_live_set_changes(512);
        assert!(LiveSetChanges::<Test>::get().is_empty());
        let (bands, root) = LiveWorkingTree::<Test>::get();
        assert_eq!(root.count, 599);
        assert_eq!(members::<Test>(bands, &root).first(), Some(&DataSegmentIndex(LIVE_SET_LEAF_BITS)));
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
        crate::pallet::LiveSetChanges::<Test>::put(segments.clone());
        crate::Pallet::<Test>::do_advance_live_set_version().unwrap();
        // Version 2 drops half of them
        let drops: Vec<(DataSegmentIndex, bool)> =
            segments.iter().step_by(2).map(|(s, _)| (*s, false)).collect();
        crate::pallet::LiveSetChanges::<Test>::put(drops);
        crate::Pallet::<Test>::do_advance_live_set_version().unwrap();

        for (version, len) in [(1u32, 50u64), (2, 25)] {
            let info = LiveSetVersions::<Test>::get(version).unwrap();
            assert_eq!(info.len, len);
            let indexes: Vec<u64> = (0..=len).collect();
            let found = crate::Pallet::<Test>::live_set_memberships(version, &indexes).unwrap();
            assert!(found[len as usize].is_none());
            for (index, entry) in found.iter().take(len as usize).enumerate() {
                let (segment, proof) = entry.clone().unwrap();
                assert!(verify_live_set_membership(&info.root, len, index as u64, segment, &proof));
            }
        }
        assert_eq!(crate::Pallet::<Test>::live_set_memberships(3, &[0]), None);
    });
}
