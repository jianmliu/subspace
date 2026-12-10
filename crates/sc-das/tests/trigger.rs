//! PoC-4 step 4: the automatic reconstruction trigger and re-sampling, with no call to the
//! reconstructor from the test. Every node (and the reconstructor) runs its availability loop
//! (`DasNode::start_driver`); the test only plays the chain (`mark_live`).
//!
//! - Segment 0: the writer pushes 160 of 256 rows and leaves. No node can sample it. Once a
//!   block marks it `Live`, the reconstructor collects what it can of the 160 rows (at least
//!   128; a row a busy custodian is slow to serve can miss the collection window), recovers the
//!   others, re-seeds custodians, and every node finds it available on re-sampling.
//! - Segment 1: 127 rows pushed (unrecoverable). The reconstructor tries
//!   `ReconstructPolicy::max_attempts` times, then gives up and does not try again; no node
//!   finds it available.
//! - Segment 2: all 256 rows pushed. Every node finds it available at once and the trigger never
//!   fires.
//!
//! Uses the all-zero segment (identity proofs, no FK20).

mod support;

use sc_das::availability::{AvailableBy, Trigger};
use sc_das::testing::zero_segment;
use sc_das::writer::{load_segment, push_segment};
use std::time::{Duration, Instant};
use subspace_das::{DasSetup, DataIndex, ROWS, RowIndex};
use support::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn automatic_reconstruction() {
    let net = start().await;
    for n in net.nodes.iter().chain([&net.reconstructor]) {
        n.set_reconstructors(vec![net.reconstructor.id()]);
    }
    let recoverable = DataIndex(0);
    let unrecoverable = DataIndex(1);
    let honest = DataIndex(2);
    let pushed: [(DataIndex, Vec<u8>); 3] = [
        (recoverable, (0..160).map(|i| i as u8).collect()),
        (unrecoverable, (0..127).map(|i| (2 * i + 1) as u8).collect()),
        (honest, (0..=u8::MAX).collect()),
    ];
    for (d, rows) in &pushed {
        let (announcement, all) = zero_segment(&DasSetup::get(), *d);
        net.feed.announce(announcement);
        let rows: Vec<_> = rows
            .iter()
            .map(|&r| (all[usize::from(r)].clone(), RowIndex(r)))
            .collect();
        load_segment(&net.writer, *d, &rows);
    }
    for (d, rows) in &pushed {
        let report = push_segment(
            &net.writer,
            *d,
            rows.iter().map(|&r| RowIndex(r)).collect(),
            16,
        )
        .await;
        assert_eq!(report.pushed, rows.len(), "{report:?}");
    }
    settle(&net).await;
    // Rows short of custodians after the push are pulled by their custodians while they sample
    // (shown if the test fails).
    for (d, rows) in &pushed {
        let short: Vec<(u8, usize)> = rows
            .iter()
            .map(|&r| (r, holders(&net, *d, r)))
            .filter(|&(_, h)| h < 4)
            .collect();
        println!("{d:?}: rows with fewer than 4 holders after the push: {short:?}");
    }
    // The writer leaves.
    net.writer.store.clear();
    net.writer.set_silent(true);

    // Every node samples on its own.
    let everyone: Vec<_> = net
        .nodes
        .iter()
        .chain([&net.reconstructor])
        .cloned()
        .collect();
    let drivers: Vec<_> = everyone.iter().map(|n| n.start_driver()).collect();
    let deadline = Instant::now() + Duration::from_secs(120);
    while !everyone.iter().all(|n| {
        pushed.iter().all(|(d, _)| {
            n.segment_status(*d)
                .is_some_and(|s| s.first_verdict.is_some())
        })
    }) {
        assert!(Instant::now() < deadline, "first verdicts took too long");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    for n in &everyone {
        let first = |d| n.segment_status(d).unwrap().first_verdict.unwrap().1;
        assert!(
            !first(recoverable),
            "160 rows: a node was convinced at once"
        );
        assert!(!first(unrecoverable), "127 rows: a node was convinced");
        assert!(
            first(honest),
            "honest segment: false alarm at {}: custody rows missing now (holders) {:?}; {:?}",
            n.id(),
            n.missing_custody_rows(honest)
                .into_iter()
                .map(|r| (r.0, holders(&net, honest, r.0)))
                .collect::<Vec<_>>(),
            n.segment_status(honest)
        );
    }

    // The chain marks all three `Live`.
    for (d, _) in &pushed {
        net.feed.mark_live(*d);
    }
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        let healed = everyone.iter().all(|n| {
            n.segment_status(recoverable)
                .is_some_and(|s| s.available_at.is_some())
        });
        let gave_up = net
            .reconstructor
            .segment_status(unrecoverable)
            .is_some_and(|s| s.reconstruction.gave_up);
        if healed && gave_up {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "healed {healed}, gave up {gave_up}: {:?}",
            net.reconstructor.segment_status(recoverable)
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    // Recoverable: reconstructed on the trigger, all rows back with their custodians.
    let status = net.reconstructor.segment_status(recoverable).unwrap();
    let r = &status.reconstruction;
    assert_eq!(r.trigger, Some(Trigger::OwnSampling));
    assert!(r.done);
    assert_eq!(r.attempts, 1);
    // Normally all 160 rows are collected; on a slow machine a row can miss the collection
    // window and is recovered with the others (the holder check below covers every row).
    assert!((128..=160).contains(&r.held), "{r:?}");
    assert_eq!(r.held + r.recovered.len(), ROWS, "{r:?}");
    assert_eq!(status.available_by, Some(AvailableBy::Reconstruction));
    for n in &net.nodes {
        let s = n.segment_status(recoverable).unwrap();
        assert_eq!(s.available_by, Some(AvailableBy::Sampling));
        assert!(s.rounds >= 2, "{s:?}");
    }
    // The reconstructor told the samplers that asked it for missing rows (step 6's notices).
    assert!(net.reconstructor.metrics.snapshot().notices_sent >= 1);
    let told: u32 = net
        .nodes
        .iter()
        .map(|n| n.segment_status(recoverable).unwrap().notices)
        .sum();
    assert!(told >= 1, "no sampler received a recovered notice");
    settle(&net).await;
    for r in 0..=u8::MAX {
        assert_eq!(holders(&net, recoverable, r), 4, "row {r}");
    }

    // Unrecoverable: bounded attempts, then nothing more; nobody convinced.
    tokio::time::sleep(Duration::from_secs(15)).await;
    let r = net
        .reconstructor
        .segment_status(unrecoverable)
        .unwrap()
        .reconstruction;
    assert_eq!(r.attempts, 2, "{r:?}");
    assert_eq!(r.held, 127);
    assert!(r.recovered.is_empty() && !r.done && !r.running);
    for n in &everyone {
        assert!(
            n.segment_status(unrecoverable)
                .unwrap()
                .available_at
                .is_none()
        );
    }
    assert_eq!(net.reconstructor.store.rows_of(unrecoverable).len(), 127);

    // Honest: the trigger never fired, and nobody re-sampled.
    let s = net.reconstructor.segment_status(honest).unwrap();
    assert_eq!(s.reconstruction.attempts, 0, "{s:?}");
    assert_eq!(net.reconstructor.fallback_evidence(honest), 0);
    for n in &everyone {
        assert_eq!(n.segment_status(honest).unwrap().rounds, 1);
    }
    for d in drivers {
        d.abort();
    }
}
