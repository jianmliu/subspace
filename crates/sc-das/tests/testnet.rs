//! A small in-process network: custody push and replication, sampling, silent custodians,
//! withholding, a corrupted row, and an inconsistent writer caught by a fraud proof. Uses the
//! all-zero segment (real roots, `y = 0`); the cryptography itself is tested in
//! `subspace-archiving` and `subspace-das`.

use futures::future::join_all;
use sc_das::custody::{LookupMode, closest};
use sc_das::segments::SegmentAnnouncement;
use sc_das::store::StoredRow;
use sc_das::testing::{start_node, zero_segment};
use sc_das::writer::{load_segment, push_segment};
use sc_das::{DasConfig, DasNode, EraParams, PendingFeed};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use subspace_core_primitives::pieces::Record;
use subspace_das::hash_da::commit_records;
use subspace_das::{DasSetup, DataIndex, ROWS, RowIndex};

const NODES: usize = 10;

struct Net {
    nodes: Vec<Arc<DasNode>>,
    writer: Arc<DasNode>,
    feed: Arc<PendingFeed>,
}

async fn start() -> Net {
    let setup = DasSetup::get();
    let feed = Arc::new(PendingFeed::new(EraParams::default()));
    let config = DasConfig {
        attempt_timeout: Duration::from_secs(2),
        // Each of 10 nodes custodies 40% of the rows: keep the requests a server receives at
        // once below the 50 that `subspace-networking`'s request handler queues (it drops the
        // rest).
        parallel_rows: 4,
        // Pushing 256 rows of 1 MiB through one debug-built process takes minutes on a slow CI
        // runner; the default offer and fetch timeouts (20 s, 60 s) are for real networks
        offer_timeout: Duration::from_secs(300),
        fetch_timeout: Duration::from_secs(300),
        sample_window: Duration::from_secs(30),
        extended_cache_rows: 256,
        ..DasConfig::default()
    };
    let mut nodes = Vec::new();
    let mut first = None;
    for _ in 0..NODES {
        let das = DasNode::new(Arc::clone(&setup), config.clone(), Arc::clone(&feed));
        let address = start_node(&das, first.iter().cloned().collect(), true).await;
        first.get_or_insert(address);
        nodes.push(das);
    }
    let writer = DasNode::new(Arc::clone(&setup), config, Arc::clone(&feed));
    start_node(&writer, first.iter().cloned().collect(), false).await;
    for _ in 0..2 {
        join_all(nodes.iter().map(|n| async move {
            let _ = n.node().bootstrap().await;
        }))
        .await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let _ = writer.node().bootstrap().await;
    let params = EraParams { era: 0, strata: 1 };
    feed.set_era(params);
    writer.custody.set_params(params);
    join_all(nodes.iter().map(|n| n.custody.assign(params))).await;
    Net {
        nodes,
        writer,
        feed,
    }
}

async fn settle(net: &Net) {
    let mut stable = 0;
    while stable < 4 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if net.nodes.iter().all(|n| n.in_flight() == 0) {
            stable += 1;
        } else {
            stable = 0;
        }
    }
}

fn holders(net: &Net, d: DataIndex, r: u8) -> usize {
    net.nodes
        .iter()
        .filter(|n| n.store.contains(&(d, RowIndex(r))))
        .count()
}

async fn push(net: &Net, d: DataIndex, rows: Vec<StoredRow>, pushed: &[u8]) {
    let (announcement, _) = zero_segment(&DasSetup::get(), d);
    net.feed.announce(announcement);
    let rows: Vec<_> = rows
        .into_iter()
        .zip((0..ROWS).map(|r| RowIndex(r as u8)))
        .filter(|(_, r)| pushed.contains(&r.0))
        .collect();
    load_segment(&net.writer, d, &rows);
    let report = push_segment(
        &net.writer,
        d,
        pushed.iter().map(|&r| RowIndex(r)).collect(),
        16,
    )
    .await;
    assert_eq!(report.pushed, pushed.len(), "{report:?}");
    settle(net).await;
}

/// Row transfer counters summed over the network, for failure messages.
fn row_transfers(net: &Net) -> String {
    let mut sum = [0u64; 6];
    for n in net.nodes.iter().chain([&net.writer]) {
        let m = n.metrics.snapshot();
        for (total, value) in sum.iter_mut().zip([
            m.row_offers_sent,
            m.row_offers_accepted,
            m.row_fetches,
            m.row_fetches_failed,
            m.rows_stored,
            m.rows_rejected,
        ]) {
            *total += value;
        }
    }
    format!(
        "offers sent {}, accepted {}; fetches {}, failed {}; rows stored {}, rejected {}",
        sum[0], sum[1], sum[2], sum[3], sum[4], sum[5]
    )
}

async fn sample_all(net: &Net, d: DataIndex, which: &[usize]) -> Vec<bool> {
    let segment = net.feed.get(d).unwrap();
    join_all(which.iter().map(|&i| {
        let das = Arc::clone(&net.nodes[i]);
        let segment = segment.clone();
        async move {
            let report = das.sample_segment(&segment).await;
            if !report.available() {
                println!("{report:?}");
            }
            report.available()
        }
    }))
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn custody_sampling_silence_and_withholding() {
    let net = start().await;
    let setup = DasSetup::get();
    let all: Vec<usize> = (0..NODES).collect();
    let peers: Vec<_> = net.nodes.iter().map(|n| n.id()).collect();

    // Self-assignment from full routing tables equals the true r_c closest.
    for r in 0..ROWS {
        let key = net.writer.custody.key(DataIndex(0), RowIndex(r as u8));
        let truth: HashSet<_> = closest(&key, peers.iter().copied(), 4)
            .into_iter()
            .collect();
        let selfs: HashSet<_> = net
            .nodes
            .iter()
            .filter(|n| n.custody.is_custodian(DataIndex(0), RowIndex(r as u8)))
            .map(|n| n.id())
            .collect();
        assert_eq!(selfs, truth, "row {r}");
    }

    // Honest segment: every row reaches its 4 custodians (push to one, replication to the
    // others), and every node finds it available.
    let d = DataIndex(0);
    let (_, rows) = zero_segment(&setup, d);
    let every: Vec<u8> = (0..=u8::MAX).collect();
    push(&net, d, rows.clone(), &every).await;
    for r in 0..=u8::MAX {
        assert_eq!(holders(&net, d, r), 4, "row {r}; {}", row_transfers(&net));
    }
    assert!(sample_all(&net, d, &all).await.into_iter().all(|a| a));
    let served: u64 = net
        .nodes
        .iter()
        .map(|n| n.metrics.snapshot().sample_groups_served)
        .sum();
    assert!(served > 0);

    // A sampler whose cached lookups all missed the custodians (as a lookup in a churning
    // DHT can): after the first failed round it looks them up again and succeeds.
    let wrong = &net.nodes[5];
    for r in 0..=u8::MAX {
        let key = wrong.custody.key(d, RowIndex(r));
        let truth = closest(&key, peers.iter().copied(), 4);
        let others: Vec<_> = peers
            .iter()
            .copied()
            .filter(|p| !truth.contains(p) && *p != wrong.id())
            .take(4)
            .collect();
        wrong.custody.set_cached_lookup(key, others);
    }
    let report = wrong.sample_segment(&net.feed.get(d).unwrap()).await;
    assert!(report.available(), "{report:?}");
    assert!(report.relookups > 0);
    wrong.custody.set_mode(LookupMode::Dht);

    // Two silent nodes: samples are retried at other custodians.
    net.nodes[0].set_silent(true);
    net.nodes[1].set_silent(true);
    let honest: Vec<usize> = (2..NODES).collect();
    assert!(sample_all(&net, d, &honest).await.into_iter().all(|a| a));
    let retries: u64 = net
        .nodes
        .iter()
        .map(|n| n.metrics.snapshot().sample_retries)
        .sum();
    assert!(retries > 0);
    net.nodes[0].set_silent(false);
    net.nodes[1].set_silent(false);

    // Withholding writer: 129 rows never pushed; every node finds the segment unavailable.
    let d = DataIndex(1);
    let kept: Vec<u8> = (0..127).map(|i| (2 * i) as u8).collect();
    push(&net, d, rows.clone(), &kept).await;
    assert!(sample_all(&net, d, &all).await.into_iter().all(|a| !a));

    // A corrupted row 3 (one chunk changed): its root is not the committed one, so custodians
    // reject it; this proves nothing about the writer, so no fraud proof is made.
    let d = DataIndex(2);
    let mut bad = rows.clone();
    let mut record = bad[3].record.as_ref().clone();
    record[31] = 1;
    bad[3] = StoredRow {
        record: Arc::new(record),
    };
    let (announcement, _) = zero_segment(&setup, d);
    net.feed.announce(announcement);
    load_segment(
        &net.writer,
        d,
        &[(bad[3].clone(), RowIndex(3)), (bad[4].clone(), RowIndex(4))],
    );
    let report = push_segment(&net.writer, d, vec![RowIndex(3), RowIndex(4)], 2).await;
    assert_eq!(report.pushed, 2);
    settle(&net).await;
    assert_eq!(holders(&net, d, 3), 0);
    assert_eq!(holders(&net, d, 4), 4);
    let rejected: u64 = net
        .nodes
        .iter()
        .map(|n| n.metrics.snapshot().rows_rejected)
        .sum();
    assert!(rejected >= 1);
    assert!(net.nodes.iter().all(|n| n.inconsistent_since(d).is_none()));

    // An inconsistent writer: parity row 3 is unrelated data, committed as it is. It passes the
    // root check, fails a combination, and its custodians make a fraud proof that reaches
    // every node.
    let d = DataIndex(3);
    let mut records = Record::new_zero_vec(ROWS);
    for (i, chunk) in records[3].iter_mut().enumerate() {
        chunk[31] = (i % 251) as u8 + 1;
    }
    let written = commit_records(&setup.erasure_coding, records);
    net.feed.announce(SegmentAnnouncement {
        data_index: d,
        segment_root: written.segment_root,
        y_digest: written.y_digest,
        manifest: Arc::new(written.manifest.clone()),
    });
    let rows: Vec<(StoredRow, RowIndex)> = written
        .records
        .iter()
        .enumerate()
        .map(|(r, record)| {
            (
                StoredRow {
                    record: Arc::new(AsRef::<[u8]>::as_ref(record).to_vec()),
                },
                RowIndex(r as u8),
            )
        })
        .collect();
    load_segment(&net.writer, d, &rows);
    let report = push_segment(&net.writer, d, (0..=u8::MAX).map(RowIndex).collect(), 16).await;
    assert_eq!(report.pushed, ROWS);
    settle(&net).await;
    assert_eq!(holders(&net, d, 3), 0);
    let made: u64 = net
        .nodes
        .iter()
        .map(|n| n.metrics.snapshot().fraud_proofs_made)
        .sum();
    assert!(made >= 1);
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !net.nodes.iter().all(|n| n.inconsistent_since(d).is_some()) {
        assert!(
            std::time::Instant::now() < deadline,
            "fraud proof did not reach every node"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for n in &net.nodes {
        assert_eq!(
            n.fraud_record(d)
                .unwrap()
                .records
                .into_iter()
                .collect::<Vec<_>>(),
            [3]
        );
        assert!(!n.is_available(d));
    }
    let invalid: u64 = net
        .nodes
        .iter()
        .map(|n| n.metrics.snapshot().fraud_proofs_invalid)
        .sum();
    assert_eq!(invalid, 0);
}
