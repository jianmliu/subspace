//! PoC-4 step 3: reconstruction on a small in-process network. A reconstructor recovers a
//! segment from at least 128 rows (and nothing from 127) after the writer left, and re-seeds the
//! custodians. Uses the all-zero segment (identity commitments and proofs, so no FK20); erasure
//! decoding itself is tested on a random segment in `reconstructor.rs`.

mod support;

use std::time::{Duration, Instant};
use subspace_das::{DataIndex, ROWS, RowIndex};
use support::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "multi-node network run with 2 s request timeouts: fails under machine load (CI runners); run with `cargo test -p sc-das --release -- --ignored` on an idle machine"]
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
    let (pulled, passes) = collect(&net, d).await;
    assert_eq!(pulled, 127, "{}; {passes}", row_transfers(&net));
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
    let (pulled, passes) = collect(&net, d).await;
    assert_eq!(pulled, 130, "{}; {passes}", row_transfers(&net));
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

/// The reconstructor collects rows in passes of 4 s while a pass still gets rows, as the
/// automatic reconstruction does (`ReconstructPolicy::collect_passes`). Within a pass, the rows
/// that were never pushed hold their pull slots, retrying, until the pass ends; past that, each
/// row is tried once, with the custodians of its cached lookup, which under load can have missed
/// them (on Windows CI two passes got 118 of 127 rows). So before each further pass, the
/// lookups of the rows still missing are dropped. Returns the rows pulled and a description of
/// the passes, with how many of the rows still missing some node holds.
async fn collect(net: &Net, d: DataIndex) -> (usize, String) {
    let reconstructor = &net.reconstructor;
    let missing = || -> Vec<RowIndex> {
        (0..=u8::MAX)
            .map(RowIndex)
            .filter(|&r| !reconstructor.store.contains(&(d, r)))
            .collect()
    };
    let mut passes = Vec::new();
    let mut pulled = 0;
    for pass in 0..5 {
        if pass > 0 {
            for r in missing() {
                reconstructor
                    .custody
                    .forget(&reconstructor.custody.key(d, r));
            }
        }
        let report = reconstructor
            .collect_segment(d, Instant::now() + Duration::from_secs(4))
            .await;
        pulled += report.pulled;
        let done = report.pulled == 0;
        passes.push(report);
        if done {
            break;
        }
    }
    let held_elsewhere = missing()
        .into_iter()
        .filter(|r| holders(net, d, r.0) > 0)
        .count();
    let passes = format!(
        "{held_elsewhere} missing rows held by custodians; passes (pulled, failed, elapsed): {:?}",
        passes
            .iter()
            .map(|p| (p.pulled, p.failed, p.elapsed))
            .collect::<Vec<_>>()
    );
    (pulled, passes)
}
