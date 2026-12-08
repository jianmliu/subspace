//! Shared set-up of the step-3 network tests.

#![allow(dead_code)]

use futures::future::join_all;
use sc_das::testing::{start_node, zero_segment};
use sc_das::writer::{load_segment, push_segment};
use sc_das::{DasConfig, DasNode, DiscoveryPolicy, EraParams, PendingFeed, ReconstructPolicy};

use std::sync::{Arc, OnceLock};
use tokio::sync::Semaphore;

use std::time::Duration;
use subspace_das::{DasSetup, DataIndex, RowIndex};

pub const NODES: usize = 8;

pub struct Net {
    pub nodes: Vec<Arc<DasNode>>,
    pub writer: Arc<DasNode>,
    pub reconstructor: Arc<DasNode>,
    pub feed: Arc<PendingFeed>,
}

/// All nodes of a test network run on one machine, so they share one semaphore for CPU-heavy
/// jobs (row checks, extensions), with a permit per core but one, as in the `das_step3` example.
/// Without it, each node would take a permit per core: 8 nodes on 4 cores ran up to 32 such
/// jobs at once, and a node answering samples (one request at a time, each waiting for a row
/// extension) timed its peers out.
fn cpu() -> Arc<Semaphore> {
    static CPU: OnceLock<Arc<Semaphore>> = OnceLock::new();
    Arc::clone(CPU.get_or_init(|| Arc::new(Semaphore::new(permits()))))
}

/// Sample checks get their own permits, shared by all nodes, so that rows pulled at an era
/// change do not delay them (see `DasConfig::verify_cpu`).
fn verify_cpu() -> Arc<Semaphore> {
    static VERIFY: OnceLock<Arc<Semaphore>> = OnceLock::new();
    Arc::clone(VERIFY.get_or_init(|| Arc::new(Semaphore::new(permits()))))
}

/// A permit per core but one, and at least 2: decoding takes `ReconstructPolicy::threads`
/// permits at once, and `reconstruction.rs` decodes on 2.
fn permits() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .saturating_sub(1)
        .max(2)
}

pub fn config() -> DasConfig {
    DasConfig {
        cpu: cpu(),
        verify_cpu: Some(verify_cpu()),
        attempt_timeout: Duration::from_secs(2),
        // Keep the requests a server receives at once below the 50 that the networking
        // crate's request handler queues.
        parallel_rows: 4,
        // The writer serves its rows (1 MiB each) one request at a time, to every custodian
        // that accepted them: in a debug build on a Windows CI runner, fetches of pushed rows
        // outlasted the default timeouts (20 s, 60 s, for real networks) and rows were lost
        // (as in `testnet.rs`).
        offer_timeout: Duration::from_secs(300),
        fetch_timeout: Duration::from_secs(300),
        sample_window: Duration::from_secs(30),
        // Each node checks at most two pulled rows at a time, leaving CPU permits for
        // verifying samples (all nodes share 4 cores here).
        pull_parallel: 2,
        extended_cache_rows: 256,
        handover_overlap: Duration::from_secs(120),
        // The availability loop (only `trigger.rs` starts it): short waits for a quick test.
        resample_backoff: Duration::from_secs(3),
        resample_backoff_max: Duration::from_secs(10),
        // A reconstructor announces itself once per interval, and an announcement that timed
        // out (10 s per registry node, under load on a Windows CI runner) is not retried before
        // the next: re-announce every 15 s, so that one lost announcement does not keep nodes
        // from finding it for a minute (`discovery.rs`).
        discovery: DiscoveryPolicy {
            announce_interval: Duration::from_secs(15),
            ..DiscoveryPolicy::default()
        },
        reconstruct: ReconstructPolicy {
            collect_window: Duration::from_secs(10),
            backoff: Duration::from_secs(5),
            max_attempts: 2,
            // Decoding takes this many permits of `cpu` at once: no more than it has.
            threads: permits(),
            ..ReconstructPolicy::default()
        },
        ..DasConfig::default()
    }
}

pub async fn start() -> Net {
    start_with(config()).await
}

/// As [`start`], with every node (writer and reconstructor included) on `config`.
pub async fn start_with(config: DasConfig) -> Net {
    let setup = DasSetup::get();
    let feed = Arc::new(PendingFeed::new(EraParams::default()));
    let mut nodes = Vec::new();
    let mut first = None;
    for _ in 0..NODES {
        let das = DasNode::new(Arc::clone(&setup), config.clone(), Arc::clone(&feed));
        let address = start_node(&das, first.iter().cloned().collect(), true).await;
        first.get_or_insert(address);
        nodes.push(das);
    }
    // The writer and the reconstructor are Kademlia clients: they custody nothing by placement.
    let writer = DasNode::new(Arc::clone(&setup), config.clone(), Arc::clone(&feed));
    start_node(&writer, first.iter().cloned().collect(), false).await;
    let reconstructor = DasNode::new(Arc::clone(&setup), config.clone(), Arc::clone(&feed));
    start_node(&reconstructor, first.iter().cloned().collect(), false).await;
    reconstructor.set_reconstructor(true);
    for _ in 0..2 {
        join_all(nodes.iter().map(|n| async move {
            let _ = n.node().bootstrap().await;
        }))
        .await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let _ = writer.node().bootstrap().await;
    let _ = reconstructor.node().bootstrap().await;
    let net = Net {
        nodes,
        writer,
        reconstructor,
        feed,
    };
    assign(&net, EraParams { era: 0, strata: 1 }).await;
    net
}

pub async fn assign(net: &Net, params: EraParams) {
    net.feed.set_era(params);
    net.writer.custody.set_params(params);
    // The reconstructor is a Kademlia client: no lookup finds it, so nobody pushes rows to it by
    // placement. Assigning it custody from its own routing table (which counts itself) made it
    // "custody" rows it then had to pull within `T_s` before finding a segment available: about
    // 40 rows, too many for a debug build on a CI runner (a false alarm in `trigger.rs`). As in
    // the step 4 and 5 harnesses, it only takes the era's parameters.
    net.reconstructor.custody.set_params(params);
    join_all(net.nodes.iter().map(|n| n.custody.assign(params))).await;
}

pub async fn settle(net: &Net) {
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

pub fn holders(net: &Net, d: DataIndex, r: u8) -> usize {
    net.nodes
        .iter()
        .filter(|n| n.store.contains(&(d, RowIndex(r))))
        .count()
}

pub async fn sample_all(net: &Net, d: DataIndex) -> Vec<bool> {
    let segment = net.feed.get(d).unwrap();
    join_all(net.nodes.iter().map(|das| {
        let segment = segment.clone();
        async move {
            let report = das.sample_segment(&segment).await;
            // Printed on every unavailable report: the test harness shows it only when the
            // test fails, and it says which condition failed.
            if !report.available() {
                println!(
                    "unavailable: manifest {}, verified {} of {}, custody held {} of {} rows \
                     (missing {} pulled {}), failed rows {:?}, requests {} failed {} timeouts {} \
                     retries {} invalid {}, {:?}",
                    report.manifest_ok,
                    report.verified,
                    report.samples,
                    report.custody_held,
                    report.custody_rows,
                    report.custody_missing,
                    report.custody_pulled,
                    report.failed_rows,
                    report.requests,
                    report.failed_requests,
                    report.timeouts,
                    report.retries,
                    report.invalid,
                    report.elapsed
                );
            }
            report.available()
        }
    }))
    .await
}

/// The writer pushes `rows` of a zero segment and then leaves (its store is emptied).
pub async fn push_and_leave(net: &Net, d: DataIndex, rows: &[u8]) {
    let (announcement, all) = zero_segment(&DasSetup::get(), d);
    net.feed.announce(announcement);
    let pushed: Vec<_> = rows
        .iter()
        .map(|&r| (all[usize::from(r)].clone(), RowIndex(r)))
        .collect();
    load_segment(&net.writer, d, &pushed);
    let report = push_segment(
        &net.writer,
        d,
        rows.iter().map(|&r| RowIndex(r)).collect(),
        16,
    )
    .await;
    assert_eq!(report.pushed, rows.len(), "{report:?}");
    settle(net).await;
    net.writer.store.clear();
    net.writer.set_silent(true);
}

/// Row offers and fetches of all nodes, the writer and the reconstructor, for failure messages.
pub fn row_transfers(net: &Net) -> String {
    let mut sum = [0u64; 6];
    for n in net.nodes.iter().chain([&net.writer, &net.reconstructor]) {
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
