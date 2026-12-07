//! PoC-4 step 3: the handover of custody at an era change on a small in-process network.
//! Custody of era 0 is seeded directly (the push is tested in `testnet.rs`); at the era change
//! new custodians pull their rows from the previous era's custodians while every node samples.
//! Uses the all-zero segment.

mod support;

use sc_das::testing::zero_segment;
use sc_das::{DasConfig, EraParams};
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::Duration;
use subspace_das::{DasSetup, DataIndex, RowIndex};
use support::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "multi-node network run with 2 s request timeouts: fails under machine load (CI runners); run with `cargo test -p sc-das --release -- --ignored` on an idle machine"]
async fn handover() {
    // Every sampled row of a segment, and every custody row a node pulls while sampling, shares
    // one deadline, `sample_window` after sampling starts; only `parallel_rows` rows are sampled
    // and `pull_parallel` pulled at once. At the era change below, 8 nodes each pull ~70 rows
    // while sampling: in a debug build on a 4-core CI runner that took over 100 s, so allow
    // 240 s. The last check, which expects nodes to find the segment unavailable, waits it out.
    let net = start_with(DasConfig {
        sample_window: Duration::from_secs(240),
        ..config()
    })
    .await;
    let d = DataIndex(0);
    let (announcement, rows) = zero_segment(&DasSetup::get(), d);
    net.feed.announce(announcement);
    for n in &net.nodes {
        for r in 0..=u8::MAX {
            if n.custody.is_custodian(d, RowIndex(r)) {
                n.store
                    .insert((d, RowIndex(r)), rows[usize::from(r)].clone());
            }
        }
    }
    for r in 0..=u8::MAX {
        assert_eq!(holders(&net, d, r), 4, "row {r}");
    }

    // Era change with handover. Custody keys change with the era; new custodians pull their
    // rows from the previous era's custodians (the writer is gone), which keep and serve them
    // during the overlap. Every node samples at once, during the handover.
    let era0: Vec<HashSet<u8>> = net
        .nodes
        .iter()
        .map(|n| {
            (0..=u8::MAX)
                .filter(|&r| n.custody.is_custodian(d, RowIndex(r)))
                .collect()
        })
        .collect();
    assign(&net, EraParams { era: 1, strata: 1 }).await;
    let moved: usize = net
        .nodes
        .iter()
        .zip(&era0)
        .map(|(n, before)| {
            (0..=u8::MAX)
                .filter(|&r| n.custody.is_custodian(d, RowIndex(r)) && !before.contains(&r))
                .count()
        })
        .sum();
    assert!(moved > 0);
    assert!(sample_all(&net, d).await.into_iter().all(|a| a));
    settle(&net).await;
    let from_previous: u64 = net
        .nodes
        .iter()
        .map(|n| n.metrics.custody_pulled_prev_era.load(Ordering::Relaxed))
        .sum();
    assert!(from_previous > 0);
    for n in &net.nodes {
        assert!(n.missing_custody_rows(d).is_empty());
        n.custody.end_overlap();
        n.prune();
        for (data_index, row) in n.store.keys() {
            assert!(n.custody.is_custodian(data_index, row));
        }
    }
    for r in 0..=u8::MAX {
        assert_eq!(holders(&net, d, r), 4, "row {r}");
    }

    // An era change without overlap: the new custodians cannot get their rows (the previous
    // era's custodians are not asked and there is no reconstructor), so nodes that custody a
    // moved row find the segment unavailable. This is why the overlap is needed.
    for n in &net.nodes {
        n.custody.set_overlap(Duration::ZERO);
    }
    assign(&net, EraParams { era: 2, strata: 1 }).await;
    let available = sample_all(&net, d).await;
    let lacking: Vec<bool> = net
        .nodes
        .iter()
        .map(|n| !n.missing_custody_rows(d).is_empty())
        .collect();
    assert!(lacking.iter().any(|&l| l));
    for (a, l) in available.iter().zip(&lacking) {
        if *l {
            assert!(!a);
        }
    }
}
