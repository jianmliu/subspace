//! PoC-4 step 3: reconstruction on a small in-process network. A reconstructor recovers a
//! segment from at least 128 rows (and nothing from 127) after the writer left, and re-seeds the
//! custodians. Uses the all-zero segment (identity commitments and proofs, so no FK20); erasure
//! decoding itself is tested on a random segment in `reconstructor.rs`.

mod support;

use std::time::{Duration, Instant};
use subspace_das::{DataIndex, ROWS};
use support::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reconstruction() {
    let net = start().await;
    for n in &net.nodes {
        n.set_reconstructors(vec![net.reconstructor.id()]);
    }

    // 127 rows reach custodians, then the writer leaves: the reconstructor collects the 127
    // rows and must not claim to have reconstructed the segment.
    let d = DataIndex(1);
    let rows: Vec<u8> = (0..127).map(|i| (2 * i + 1) as u8).collect();
    push_and_leave(&net, d, &rows).await;
    let collected = net
        .reconstructor
        .collect_segment(d, collect_deadline())
        .await;
    assert_eq!(collected.pulled, 127, "{collected:?}");
    let report = net.reconstructor.reconstruct_segment(d, 2).await;
    assert_eq!(report.held, 127);
    assert!(!report.complete, "{report:?}");
    assert_eq!(report.recovered, 0);
    assert_eq!(net.reconstructor.store.rows_of(d).len(), 127);
    assert!(
        sample_all(&net, d).await.into_iter().all(|a| !a),
        "segment with 127 rows found available"
    );

    // 130 rows (all parity rows but two, and four source rows) reach custodians, then the
    // writer leaves. The reconstructor collects them, recovers the other 126 by erasure
    // decoding, computes their proof sets, and re-seeds the custodians, which check every row.
    let d = DataIndex(0);
    let mut rows: Vec<u8> = (0..126).map(|i| (2 * i + 1) as u8).collect();
    rows.extend([0, 2, 4, 6]);
    push_and_leave(&net, d, &rows).await;
    let collected = net
        .reconstructor
        .collect_segment(d, collect_deadline())
        .await;
    assert_eq!(collected.pulled, 130, "{collected:?}");
    let report = net.reconstructor.reconstruct_segment(d, 2).await;
    assert!(report.complete, "{report:?}");
    assert_eq!(report.recovered, ROWS - 130);
    let reseed = net.reconstructor.reseed_segment(d, 8).await;
    assert_eq!(reseed.rows, ROWS);
    assert!(reseed.accepted >= ROWS - 130, "{reseed:?}");
    settle(&net).await;
    for r in 0..=u8::MAX {
        assert_eq!(holders(&net, d, r), 4, "row {r}");
    }
    let rejected: u64 = net
        .nodes
        .iter()
        .map(|n| n.metrics.snapshot().rows_rejected)
        .sum();
    assert_eq!(rejected, 0);
    // Without the reconstructor as a fallback: the custodians alone serve every sample.
    for n in &net.nodes {
        n.set_reconstructors(Vec::new());
    }
    assert!(sample_all(&net, d).await.into_iter().all(|a| a));
}

/// Until when the reconstructor collects rows. Past it, each row is still tried once; before it,
/// a row whose fetch failed is retried. 4 s left no retry on Windows CI (debug build), where 3 of
/// 127 rows failed their one try.
fn collect_deadline() -> Instant {
    Instant::now() + Duration::from_secs(30)
}
