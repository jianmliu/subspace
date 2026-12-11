//! Shared harness code of the DAS test-network examples (`das_testnet`, `das_step3`):
//! segments, network start-up, statistics and output.

#![allow(dead_code)]

use futures::future::join_all;
use rand::SeedableRng;
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;
use sc_das::custody::{LookupMode, closest};
use sc_das::metrics::MetricsSnapshot;
use sc_das::node::RECORD_BYTES;
use sc_das::store::StoredRow;
use sc_das::testing::start_node_with;
use sc_das::{DasConfig, DasNode, EraParams, PendingFeed, SegmentAnnouncement};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use subspace_core_primitives::ScalarBytes;
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::pieces::Record;
use subspace_das::grid::SOURCE_ROWS;
use subspace_das::{
    DasSetup, DataIndex, ROWS, RecordTree, RowIndex, SegmentManifest, WrittenSegment, write_segment,
};
use subspace_networking::libp2p::{Multiaddr, PeerId};
use tokio::task::JoinHandle;

// ---------------------------------------------------------------------------------------------
// Segments: synthetic source records, written with hash commitments (record and segment roots,
// `y_1, y_2`).

pub struct SegmentData {
    pub segment_root: Blake3Hash,
    pub y_digest: Blake3Hash,
    pub manifest: Arc<SegmentManifest>,
    pub rows: Vec<StoredRow>,
}

impl SegmentData {
    pub fn announcement(&self, data_index: DataIndex) -> SegmentAnnouncement {
        SegmentAnnouncement {
            data_index,
            segment_root: self.segment_root,
            y_digest: self.y_digest,
            manifest: Arc::clone(&self.manifest),
        }
    }

    pub fn from_written(written: WrittenSegment) -> Self {
        Self {
            segment_root: written.segment_root,
            y_digest: written.y_digest,
            manifest: Arc::new(written.manifest),
            rows: written
                .records
                .iter()
                .map(|r| StoredRow {
                    record: Arc::new(AsRef::<[u8]>::as_ref(r).to_vec()),
                })
                .collect(),
        }
    }
}

/// 128 pseudo-random source records of valid scalars.
pub fn source_records(seed: u64) -> Vec<Record> {
    let mut reader = blake3::Hasher::new()
        .update(b"das-testnet")
        .update(&seed.to_le_bytes())
        .finalize_xof();
    let mut records = Record::new_zero_vec(SOURCE_ROWS);
    for record in &mut records {
        for chunk in record.iter_mut() {
            let mut safe = [0u8; ScalarBytes::SAFE_BYTES];
            reader.fill(&mut safe);
            // A 31-byte value below the field modulus, big-endian in 32 bytes.
            chunk[1..].copy_from_slice(&safe);
            chunk[0] = 0;
        }
    }
    records
}

pub fn prepare_segment(setup: &Arc<DasSetup>, seed: u64, log: &mut String) -> SegmentData {
    let source = source_records(seed);
    let start = Instant::now();
    let written = write_segment(&setup.erasure_coding, &source);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let line = format!(
        "segment {seed}: written in {:.1} s on {threads} threads (column and row extension, 256 record trees, y_1, y_2)",
        start.elapsed().as_secs_f64()
    );
    println!("{line}");
    log.push_str(&line);
    log.push('\n');
    SegmentData::from_written(written)
}

// ---------------------------------------------------------------------------------------------
// Network.

pub struct Net {
    pub nodes: Vec<Arc<DasNode>>,
    /// Runner of each node (aborting it stops the node)
    pub handles: Vec<JoinHandle<()>>,
    pub addresses: Vec<Multiaddr>,
    pub writer: Arc<DasNode>,
    pub feed: Arc<PendingFeed>,
    pub peers: Arc<Vec<PeerId>>,
    pub max_connections: Option<u32>,
}

impl Net {
    /// Indices of nodes that have not left.
    pub fn live(&self) -> Vec<usize> {
        (0..self.nodes.len())
            .filter(|&i| !self.handles[i].is_finished())
            .collect()
    }

    /// Peer IDs of nodes that have not left.
    pub fn live_peers(&self) -> Vec<PeerId> {
        self.live()
            .into_iter()
            .map(|i| self.nodes[i].id())
            .collect()
    }
}

/// Start `nodes` DSN nodes in Kademlia server mode, each bootstrapping from node 0 and two
/// random earlier nodes, and a writer in client mode; fill routing tables.
pub async fn start_net(
    nodes: usize,
    seed: u64,
    config: DasConfig,
    lookup_dht: bool,
    max_connections: Option<u32>,
) -> Net {
    let setup = DasSetup::get();
    let feed = Arc::new(PendingFeed::new(EraParams::default()));
    let mut das_nodes = Vec::new();
    let mut handles = Vec::new();
    let mut addresses: Vec<Multiaddr> = Vec::new();
    let mut rng = StdRng::seed_from_u64(seed);
    for i in 0..nodes {
        let das = DasNode::new(Arc::clone(&setup), config.clone(), Arc::clone(&feed));
        let mut bootstrap: Vec<Multiaddr> = addresses.first().cloned().into_iter().collect();
        if i > 1 {
            bootstrap.extend(addresses[1..].sample(&mut rng, 2).cloned());
        }
        let (address, handle) = start_node_with(&das, bootstrap, true, max_connections).await;
        addresses.push(address);
        handles.push(handle);
        das_nodes.push(das);
    }
    let writer = DasNode::new(Arc::clone(&setup), config.clone(), Arc::clone(&feed));
    start_node_with(
        &writer,
        addresses[..3.min(addresses.len())].to_vec(),
        false,
        max_connections,
    )
    .await;

    // Fill routing tables.
    for _ in 0..2 {
        join_all(das_nodes.iter().map(|n| async move {
            let _ = n.node().bootstrap().await;
        }))
        .await;
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let _ = writer.node().bootstrap().await;

    let peers: Arc<Vec<PeerId>> = Arc::new(das_nodes.iter().map(|n| n.id()).collect());
    if !lookup_dht {
        for n in das_nodes.iter().chain([&writer]) {
            n.custody
                .set_mode(LookupMode::KnownPeers(Arc::clone(&peers)));
        }
    }
    Net {
        nodes: das_nodes,
        handles,
        addresses,
        writer,
        feed,
        peers,
        max_connections,
    }
}

/// Start one more node (it joins: bootstraps from three live nodes and fills its routing
/// table). Returns its index.
pub async fn join_node(net: &mut Net, config: DasConfig, rng: &mut StdRng) -> usize {
    let live = net.live();
    let bootstrap: Vec<Multiaddr> = live
        .sample(rng, 3.min(live.len()))
        .map(|&i| net.addresses[i].clone())
        .collect();
    let das = DasNode::new(DasSetup::get(), config, Arc::clone(&net.feed));
    let (address, handle) = start_node_with(&das, bootstrap, true, net.max_connections).await;
    let _ = das.node().bootstrap().await;
    net.addresses.push(address);
    net.handles.push(handle);
    net.nodes.push(das);
    net.nodes.len() - 1
}

/// Stop a node (it leaves: its runner is aborted and its connections close).
pub async fn leave_node(net: &Net, i: usize) {
    net.handles[i].abort();
    while !net.handles[i].is_finished() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    net.nodes[i].store.clear();
}

// ---------------------------------------------------------------------------------------------
// Statistics.

pub fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let i = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[i]
}

pub fn stats(mut v: Vec<f64>) -> (f64, f64, f64, f64, f64) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean = v.iter().sum::<f64>() / v.len().max(1) as f64;
    (
        percentile(&v, 0.0),
        percentile(&v, 0.5),
        mean,
        percentile(&v, 0.9),
        percentile(&v, 1.0),
    )
}

pub fn snapshots(nodes: &[Arc<DasNode>]) -> Vec<MetricsSnapshot> {
    nodes.iter().map(|n| n.metrics.snapshot()).collect()
}

// ---------------------------------------------------------------------------------------------
// Output.

pub struct Out {
    pub dir: PathBuf,
    pub summary: String,
}

impl Out {
    pub fn new(dir: PathBuf) -> Self {
        std::fs::create_dir_all(&dir).unwrap();
        Self {
            dir,
            summary: String::new(),
        }
    }

    pub fn file(&self, name: &str, content: &str) {
        std::fs::write(self.dir.join(name), content).unwrap();
    }

    pub fn line(&mut self, s: &str) {
        println!("{s}");
        self.summary.push_str(s);
        self.summary.push('\n');
    }
}

// ---------------------------------------------------------------------------------------------
// Custody.

/// Assign custody for an era at every live node (from its routing table); returns the topics
/// per node (0 for nodes that left).
pub async fn assign(net: &Net, params: EraParams) -> Vec<usize> {
    net.feed.set_era(params);
    net.writer.custody.set_params(params);
    let live: HashSet<usize> = net.live().into_iter().collect();
    join_all(net.nodes.iter().enumerate().map(|(i, n)| {
        let live = live.contains(&i);
        async move {
            if live {
                n.custody.assign(params).await
            } else {
                0
            }
        }
    }))
    .await
}

/// Wait until no node has a row in flight and stored rows stop changing.
pub async fn settle(net: &Net) {
    let mut last = u64::MAX;
    let mut stable = 0;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let in_flight: usize = net.nodes.iter().map(|n| n.in_flight()).sum();
        let stored: u64 = net
            .nodes
            .iter()
            .map(|n| n.metrics.rows_stored.load(Ordering::Relaxed))
            .sum();
        if in_flight == 0 && stored == last {
            stable += 1;
            if stable >= 3 {
                return;
            }
        } else {
            stable = 0;
        }
        last = stored;
    }
}

/// Agreement between the custodians each node found by lookup, the self-assigned custodians,
/// and the true `r_c` closest of all nodes.
pub fn agreement(net: &Net, params: EraParams, out: &mut Out) {
    let topic_holders: HashMap<[u8; 32], HashSet<PeerId>> = {
        let mut m: HashMap<[u8; 32], HashSet<PeerId>> = HashMap::new();
        for n in &net.nodes {
            for k in n.custody.topics() {
                m.entry(k).or_default().insert(n.id());
            }
        }
        m
    };
    let mut lookups = 0;
    let mut equal_self = 0;
    let mut equal_truth = 0;
    let mut overlap_self = 0usize;
    let mut overlap_truth = 0usize;
    let mut found_total = 0usize;
    for n in &net.nodes {
        for (key, found) in n.custody.cached_lookups() {
            let found: HashSet<PeerId> = found.iter().copied().collect();
            let selfs = topic_holders.get(&key).cloned().unwrap_or_default();
            let truth: HashSet<PeerId> = closest(&key, net.peers.iter().copied(), 4)
                .into_iter()
                .collect();
            lookups += 1;
            equal_self += usize::from(found == selfs);
            equal_truth += usize::from(found == truth);
            overlap_self += found.intersection(&selfs).count();
            overlap_truth += found.intersection(&truth).count();
            found_total += found.len();
        }
    }
    out.line(&format!(
        "- agreement over {lookups} lookups (era {}): found set equals the self-assigned custodians in {:.1}% and the true r_c closest in {:.1}%; {:.1}% of custodians found are self-assigned, {:.1}% are among the true r_c closest",
        params.era,
        100.0 * equal_self as f64 / lookups.max(1) as f64,
        100.0 * equal_truth as f64 / lookups.max(1) as f64,
        100.0 * overlap_self as f64 / found_total.max(1) as f64,
        100.0 * overlap_truth as f64 / found_total.max(1) as f64
    ));
}

/// Put rows straight into the stores of the nodes that self-assign them (harness shortcut for
/// the adversarial segments; no network, no checks).
pub fn seed_direct(net: &Net, d: DataIndex, seg: &SegmentData, rows: &[RowIndex]) {
    net.feed.announce(seg.announcement(d));
    for &r in rows {
        let stored = seg.rows[usize::from(r.0)].clone();
        net.writer.store.insert((d, r), stored.clone());
        for n in &net.nodes {
            if n.custody.is_custodian(d, r) {
                n.store.insert((d, r), stored.clone());
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Request diagnostics.

/// Collect the sample requests recorded by `nodes` ([`DasNode::set_request_log`]), with the
/// index of the node that sent each.
pub fn take_request_logs(nodes: &[Arc<DasNode>]) -> Vec<(usize, sc_das::sampler::RequestRecord)> {
    nodes
        .iter()
        .enumerate()
        .flat_map(|(i, n)| n.take_request_log().into_iter().map(move |r| (i, r)))
        .collect()
}

/// One CSV line per recorded sample request. Times are seconds after `origin`; a target is
/// `departed` if it left (`left_at`, seconds after `origin`) before the request was sent;
/// `joined_at` gives the sender's age.
pub fn request_csv(
    records: &[(usize, sc_das::sampler::RequestRecord)],
    nodes: &[Arc<DasNode>],
    origin: Instant,
    left_at: &std::collections::BTreeMap<usize, f64>,
    joined_at: &std::collections::BTreeMap<usize, f64>,
    failed_only: bool,
) -> String {
    use sc_das::sampler::RequestOutcome;
    use std::fmt::Write as _;
    let index: HashMap<PeerId, usize> =
        nodes.iter().enumerate().map(|(i, n)| (n.id(), i)).collect();
    let secs = |t: Instant| {
        if t >= origin {
            (t - origin).as_secs_f64()
        } else {
            -(origin - t).as_secs_f64()
        }
    };
    let mut csv = String::from(
        "node,node_joined_s,sampling_start_s,sent_s,row,round,attempt,custodian,target,target_state,target_left_s,in_routing_table,had_addresses,lookups_in_flight,permit_wait_ms,elapsed_ms,timeout_ms,outcome\n",
    );
    for (i, r) in records {
        if failed_only && r.outcome == RequestOutcome::Answered {
            continue;
        }
        let sent = secs(r.sent);
        let target = index.get(&r.peer).copied();
        let left = target.and_then(|t| left_at.get(&t).copied());
        let state = match (target, left) {
            (None, _) => "unknown",
            (Some(_), Some(l)) if l <= sent => "departed",
            _ => "alive",
        };
        let outcome = match &r.outcome {
            RequestOutcome::Answered => "Answered".to_string(),
            RequestOutcome::Incomplete => "Incomplete".to_string(),
            RequestOutcome::PermitTimeout => "PermitTimeout".to_string(),
            RequestOutcome::Timeout => "Timeout".to_string(),
            RequestOutcome::Error(e) => e.clone(),
        };
        let _ = writeln!(
            csv,
            "{i},{},{:.1},{sent:.2},{},{},{},{},{},{state},{},{},{},{},{:.1},{:.1},{:.0},{outcome}",
            joined_at
                .get(i)
                .map_or(String::new(), |j| format!("{j:.1}")),
            secs(r.sampling_start),
            r.row.0,
            r.round,
            r.attempt,
            r.custodian,
            target.map_or(String::from("?"), |t| t.to_string()),
            left.map_or(String::new(), |l| format!("{l:.1}")),
            r.in_routing_table
                .map_or("n/a".to_string(), |b| b.to_string()),
            r.had_addresses,
            r.lookups_in_flight,
            r.permit_wait.as_secs_f64() * 1e3,
            r.elapsed.as_secs_f64() * 1e3,
            r.timeout.as_secs_f64() * 1e3,
        );
    }
    csv
}

/// Counts of request outcomes by target state and routing-table presence.
pub fn request_summary(
    records: &[(usize, sc_das::sampler::RequestRecord)],
    nodes: &[Arc<DasNode>],
    origin: Instant,
    left_at: &std::collections::BTreeMap<usize, f64>,
) -> String {
    use sc_das::sampler::RequestOutcome;
    use std::collections::BTreeMap;
    let index: HashMap<PeerId, usize> =
        nodes.iter().enumerate().map(|(i, n)| (n.id(), i)).collect();
    // (outcome, target state, in routing table, addresses passed) -> (requests, time, permit wait)
    type Key<'a> = (String, &'a str, String, bool);
    let mut counts: BTreeMap<Key, (usize, f64, f64)> = BTreeMap::new();
    for (_, r) in records {
        let sent = r.sent.saturating_duration_since(origin).as_secs_f64();
        let departed = index
            .get(&r.peer)
            .and_then(|t| left_at.get(t))
            .is_some_and(|&l| l <= sent);
        let outcome = match &r.outcome {
            RequestOutcome::Error(e) => e.clone(),
            o => format!("{o:?}"),
        };
        let e = counts
            .entry((
                outcome,
                if departed { "departed" } else { "alive" },
                r.in_routing_table
                    .map_or("n/a".to_string(), |b| b.to_string()),
                r.had_addresses,
            ))
            .or_default();
        e.0 += 1;
        e.1 += r.elapsed.as_secs_f64();
        e.2 += r.permit_wait.as_secs_f64();
    }
    let mut s = String::from(
        "| outcome | target | in routing table (failed requests) | lookup addresses passed | requests | mean time (s) | mean permit wait (s) |\n|---|---|---|---|---|---|---|\n",
    );
    for ((o, t, rt, ha), (n, el, pw)) in counts {
        s.push_str(&format!(
            "| {o} | {t} | {rt} | {ha} | {n} | {:.2} | {:.2} |\n",
            el / n as f64,
            pw / n as f64
        ));
    }
    s
}

// ---------------------------------------------------------------------------------------------
// Direct seeding for the selective scenarios (das_step3, das_step4).

/// Put rows into the stores of their self-assigned custodians that pass `filter`, with the
/// record trees a custodian's check would have left in its cache (computed once, shared).
pub fn seed_filtered(
    net: &Net,
    d: DataIndex,
    seg: &SegmentData,
    extended: &[Arc<RecordTree>],
    rows: &[u8],
    filter: impl Fn(usize) -> bool,
) {
    for &r in rows {
        let stored = seg.rows[usize::from(r)].clone();
        for (i, n) in net.nodes.iter().enumerate() {
            if filter(i) && n.custody.is_custodian(d, RowIndex(r)) {
                n.store.insert((d, RowIndex(r)), stored.clone());
                n.store
                    .put_extended((d, RowIndex(r)), Arc::clone(&extended[usize::from(r)]));
            }
        }
    }
}

/// The 256 record trees of a segment, on all cores.
pub fn extend_all(seg: &SegmentData) -> Vec<Arc<RecordTree>> {
    let setup = DasSetup::get();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: parking_lot::Mutex<Vec<Option<Arc<RecordTree>>>> =
        parking_lot::Mutex::new(vec![None; ROWS]);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= ROWS {
                        break;
                    }
                    let bytes: &[u8; RECORD_BYTES] = seg.rows[i]
                        .record
                        .as_slice()
                        .try_into()
                        .expect("record size");
                    let tree = RecordTree::from_record(&setup.erasure_coding, bytes.into())
                        .expect("valid record");
                    out.lock()[i] = Some(Arc::new(tree));
                }
            });
        }
    });
    out.into_inner()
        .into_iter()
        .map(|e| e.expect("all rows"))
        .collect()
}
