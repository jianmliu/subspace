//! PoC-2: tests and storage-cost measurement of the live-set sum tree (AIP-3 Section 4a).
//!
//! Run the measurement with
//! `SKIP_WASM_BUILD=1 cargo test -p pallet-subspace --release live_sum_tree_cost -- --ignored --nocapture`

use crate::live_sum_tree::{GROUP, LEAF_BITS, Word, apply_updates, bands_for, root, root_of_words, select};
use crate::mock::Test;
use sp_io::TestExternalities;
use sp_runtime::StateVersion;
use std::time::Instant;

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

fn count_bits(words: &[Word]) -> u64 {
    words
        .iter()
        .flat_map(|w| w.iter())
        .map(|b| b.count_ones() as u64)
        .sum()
}

#[test]
fn sum_tree_matches_direct_root_and_select() {
    let mut rng = Rng(7);
    for leaves in [1u64, 5, 16, 17, 300, 4_097] {
        let bands = bands_for(leaves);
        let mut words: Vec<Word> = (0..leaves).map(|_| rng.word(30)).collect();
        TestExternalities::new_empty().execute_with(|| {
            let updates: Vec<(u64, Word)> =
                words.iter().enumerate().map(|(i, w)| (i as u64, *w)).collect();
            apply_updates::<Test>(&updates, bands);
            assert_eq!(root::<Test>(), root_of_words(&words, bands), "{leaves} leaves");
            assert_eq!(root::<Test>().count, count_bits(&words));

            // Change some leaves, clear others
            let mut changes = Vec::new();
            for _ in 0..(leaves / 3 + 1) {
                let leaf = rng.next() % leaves;
                let word = if rng.next() % 4 == 0 { [0; 32] } else { rng.word(60) };
                words[leaf as usize] = word;
                changes.push((leaf, word));
            }
            apply_updates::<Test>(&changes, bands);
            assert_eq!(root::<Test>(), root_of_words(&words, bands), "{leaves} leaves after changes");

            // select agrees with a scan of the bitvector
            let mut positions = Vec::new();
            for (leaf, word) in words.iter().enumerate() {
                for (byte_index, byte) in word.iter().enumerate() {
                    for bit in 0..8 {
                        if byte >> bit & 1 == 1 {
                            positions.push(leaf as u64 * LEAF_BITS + byte_index as u64 * 8 + bit);
                        }
                    }
                }
            }
            for _ in 0..50 {
                if positions.is_empty() {
                    break;
                }
                let i = rng.next() % positions.len() as u64;
                assert_eq!(select::<Test>(i), Some(positions[i as usize]));
            }
            assert_eq!(select::<Test>(positions.len() as u64), None);
        });
    }
}

#[test]
fn clearing_everything_empties_storage() {
    TestExternalities::new_empty().execute_with(|| {
        let bands = bands_for(40);
        let updates: Vec<(u64, Word)> = (0..40).map(|i| (i, [0xff; 32])).collect();
        apply_updates::<Test>(&updates, bands);
        let cleared: Vec<(u64, Word)> = (0..40).map(|i| (i, [0; 32])).collect();
        apply_updates::<Test>(&cleared, bands);
        assert_eq!(root::<Test>().count, 0);
        assert_eq!(crate::pallet::LiveTreeLeaves::<Test>::iter().count(), 0);
        assert_eq!(crate::pallet::LiveTreeNodes::<Test>::iter().count(), 0);
    });
}

struct Sample {
    apply_us: f64,
    root_us: f64,
    commit_us: f64,
    reads: f64,
    writes: f64,
    hashes: f64,
}

fn mean(samples: &[Sample], f: impl Fn(&Sample) -> f64) -> f64 {
    samples.iter().map(f).sum::<f64>() / samples.len() as f64
}

/// One block: `updates` leaf changes, then the state root and the commit to the backend.
fn block(ext: &mut TestExternalities, rng: &mut Rng, leaves: u64, updates: usize, bands: u8) -> Sample {
    let changes: Vec<(u64, Word)> = (0..updates).map(|_| (rng.next() % leaves, rng.word(64))).collect();
    let (apply_us, stats) = ext.execute_with(|| {
        let t = Instant::now();
        let stats = apply_updates::<Test>(&changes, bands);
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
        reads: stats.reads as f64,
        writes: stats.writes as f64,
        hashes: stats.hashes as f64,
    }
}

/// Plain overwrites of `n` random existing leaf items, for the cost of a write alone.
fn plain_writes(ext: &mut TestExternalities, rng: &mut Rng, items: u64, n: usize) -> (f64, f64) {
    let picks: Vec<u64> = (0..n).map(|_| rng.next() % items).collect();
    let words: Vec<Word> = (0..n).map(|_| rng.word(64)).collect();
    ext.execute_with(|| {
        for (item, word) in picks.iter().zip(&words) {
            crate::pallet::LiveTreeLeaves::<Test>::insert(item, [*word; GROUP]);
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
        let leaves = index_space.div_ceil(LEAF_BITS);
        let bands = bands_for(leaves);
        let mut rng = Rng(42);
        let mut ext = TestExternalities::new_empty();

        let t = Instant::now();
        let chunk = 65_536u64;
        let mut start = 0;
        while start < leaves {
            let end = (start + chunk).min(leaves);
            let updates: Vec<(u64, Word)> = (start..end).map(|leaf| (leaf, rng.word(64))).collect();
            ext.execute_with(|| {
                apply_updates::<Test>(&updates, bands);
            });
            ext.commit_all().expect("commit");
            start = end;
        }
        let (items_leaves, items_nodes) = ext.execute_with(|| {
            (
                crate::pallet::LiveTreeLeaves::<Test>::iter_keys().count(),
                crate::pallet::LiveTreeNodes::<Test>::iter_keys().count(),
            )
        });
        println!(
            "\n== {label}: {leaves} leaves, {bands} bands, {items_leaves} leaf items, {items_nodes} node items; built in {:.1} s",
            t.elapsed().as_secs_f64()
        );
        println!(
            "  {:>7} {:>6} {:>6} {:>7} {:>9} {:>9} {:>9} {:>9} {:>11} {:>7}",
            "updates", "reads", "writes", "hashes", "apply ms", "root ms", "commit ms", "total ms", "weight ms", "% block"
        );
        for updates in [64usize, 256, 512, 1_024, 2_752] {
            let samples: Vec<Sample> = (0..BLOCKS).map(|_| block(&mut ext, &mut rng, leaves, updates, bands)).collect();
            let total = mean(&samples, |s| s.apply_us + s.root_us + s.commit_us);
            let weight = mean(&samples, |s| s.reads * READ_US + s.writes * WRITE_US);
            println!(
                "  {:>7} {:>6.0} {:>6.0} {:>7.0} {:>9.2} {:>9.2} {:>9.2} {:>9.2} {:>11.1} {:>6.1}%",
                updates,
                mean(&samples, |s| s.reads),
                mean(&samples, |s| s.writes),
                mean(&samples, |s| s.hashes),
                mean(&samples, |s| s.apply_us) / 1e3,
                mean(&samples, |s| s.root_us) / 1e3,
                mean(&samples, |s| s.commit_us) / 1e3,
                total / 1e3,
                weight / 1e3,
                weight / NORMAL_BLOCK_US * 100.0,
            );
        }
        for n in [1_000usize] {
            let runs: Vec<(f64, f64)> = (0..BLOCKS).map(|_| plain_writes(&mut ext, &mut rng, items_leaves as u64, n)).collect();
            let root = runs.iter().map(|r| r.0).sum::<f64>() / runs.len() as f64;
            let commit = runs.iter().map(|r| r.1).sum::<f64>() / runs.len() as f64;
            println!(
                "  calibration: {n} plain overwrites of 512-byte items: root {:.2} ms, commit {:.2} ms, {:.1} µs per write",
                root / 1e3,
                commit / 1e3,
                (root + commit) / n as f64
            );
        }
    }

    // PoC-2 today: rebuild the root over the whole live list at each version
    for len in [554_189usize, 5_541_893] {
        let list: Vec<subspace_core_primitives::segments::DataSegmentIndex> =
            (0..len as u64).map(subspace_core_primitives::segments::DataSegmentIndex).collect();
        let t = Instant::now();
        let _ = subspace_core_primitives::data_slots::live_set_root(&list);
        println!(
            "\n  rebuild of the live-list root (PoC-2 today) over {len} segments: {:.2} s native; the list is one storage item of {:.1} MiB",
            t.elapsed().as_secs_f64(),
            len as f64 * 8.0 / 1048576.0
        );
    }
}
