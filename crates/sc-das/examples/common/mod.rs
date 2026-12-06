//! Shared harness code of the DAS test-network examples (`das_testnet`, `das_step3`):
//! cached segments, network start-up, statistics and output.

#![allow(dead_code)]

use futures::future::join_all;
use parking_lot::Mutex;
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
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use subspace_core_primitives::pieces::RecordCommitment;
use subspace_core_primitives::segments::SegmentCommitment;
use subspace_das::proof_set::{PROOF_SET_BYTES, ProofSet};
use subspace_das::row::Row;
use subspace_das::{DasSetup, DataIndex, ROWS, RowIndex};
use subspace_data_segments::builder::{SEGMENT_SOURCE_BYTES, build_from_bytes};
use subspace_data_segments::header::{DataSegmentIndex, DataSegmentMeta, RetentionPredicate};
use subspace_networking::libp2p::{Multiaddr, PeerId};
use tokio::task::JoinHandle;

// ---------------------------------------------------------------------------------------------
// Segments: synthetic bytes, real commitments (PoC-1's builder), FK20 proof sets, cached on disk.

pub struct SegmentData {
    pub commitment: SegmentCommitment,
    pub commitments: Vec<RecordCommitment>,
    pub rows: Vec<StoredRow>,
}

impl SegmentData {
    pub fn announcement(&self, data_index: DataIndex) -> SegmentAnnouncement {
        SegmentAnnouncement {
            data_index,
            segment_commitment: self.commitment,
            manifest: Arc::new(self.commitments.iter().step_by(2).copied().collect()),
        }
    }
}

fn random_bytes(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        out.extend_from_slice(&x.wrapping_mul(0x2545_f491_4f6c_dd1d).to_le_bytes());
    }
    out.truncate(len);
    out
}

const MAGIC: &[u8; 8] = b"DASSEG01";

fn load_cached(path: &Path) -> Option<SegmentData> {
    let mut f = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let mut magic = [0u8; 8];
    f.read_exact(&mut magic).ok()?;
    if &magic != MAGIC {
        return None;
    }
    let mut c = [0u8; 48];
    f.read_exact(&mut c).ok()?;
    let commitment = SegmentCommitment::from(c);
    let mut commitments = Vec::with_capacity(ROWS);
    for _ in 0..ROWS {
        f.read_exact(&mut c).ok()?;
        commitments.push(RecordCommitment::from(c));
    }
    let mut rows = Vec::with_capacity(ROWS);
    for _ in 0..ROWS {
        let mut record = vec![0u8; RECORD_BYTES];
        f.read_exact(&mut record).ok()?;
        let mut proof_set = vec![0u8; PROOF_SET_BYTES];
        f.read_exact(&mut proof_set).ok()?;
        rows.push(StoredRow {
            record: Arc::new(record),
            proof_set: Arc::new(proof_set),
        });
    }
    Some(SegmentData {
        commitment,
        commitments,
        rows,
    })
}

fn save_cached(path: &Path, seg: &SegmentData) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let tmp = path.with_extension("tmp");
    let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp).unwrap());
    f.write_all(MAGIC).unwrap();
    f.write_all(seg.commitment.as_ref()).unwrap();
    for c in &seg.commitments {
        f.write_all(c.as_ref()).unwrap();
    }
    for r in &seg.rows {
        f.write_all(&r.record).unwrap();
        f.write_all(&r.proof_set).unwrap();
    }
    f.flush().unwrap();
    drop(f);
    std::fs::rename(tmp, path).unwrap();
}

pub fn prepare_segment(
    setup: &Arc<DasSetup>,
    cache: &Path,
    seed: u64,
    log: &mut String,
) -> SegmentData {
    let path = cache.join(format!("segment-{seed}.bin"));
    if let Some(seg) = load_cached(&path) {
        println!("segment {seed}: loaded from {}", path.display());
        return seg;
    }
    let start = Instant::now();
    let meta = DataSegmentMeta {
        segment_index: DataSegmentIndex(seed),
        prev_segment_header_hash: Default::default(),
        retention: RetentionPredicate::Never,
        object: [1; 32],
        owner_refund: [2; 32],
    };
    let bytes = random_bytes(SEGMENT_SOURCE_BYTES, 1000 + seed);
    let (segment, pieces) =
        build_from_bytes(&setup.kzg, &setup.erasure_coding, &bytes, meta).unwrap();
    let build = start.elapsed();
    let start = Instant::now();
    setup.fk20();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let next = AtomicUsize::new(0);
    let proof_sets: Mutex<Vec<Option<Vec<u8>>>> = Mutex::new(vec![None; ROWS]);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= ROWS {
                        break;
                    }
                    let row = Row::from_chunks(setup, pieces[i].record().as_slice()).unwrap();
                    let ps = ProofSet::compute(setup, &row).as_bytes().to_vec();
                    proof_sets.lock()[i] = Some(ps);
                    if i % 32 == 31 {
                        println!("segment {seed}: FK20 {} / {ROWS} rows", i + 1);
                    }
                }
            });
        }
    });
    let fk20 = start.elapsed();
    let rows = proof_sets
        .into_inner()
        .into_iter()
        .enumerate()
        .map(|(i, ps)| StoredRow {
            record: Arc::new(pieces[i].record().as_slice().as_flattened().to_vec()),
            proof_set: Arc::new(ps.unwrap()),
        })
        .collect();
    let seg = SegmentData {
        commitment: segment.header.segment_commitment(),
        commitments: segment.record_commitments.clone(),
        rows,
    };
    let line = format!(
        "segment {seed}: built in {:.1} s (one core); FK20 proof sets of 256 rows in {:.0} s on {threads} threads ({:.2} s per row per thread, {:.2} core-hours per segment)",
        build.as_secs_f64(),
        fk20.as_secs_f64(),
        fk20.as_secs_f64() * threads as f64 / ROWS as f64,
        fk20.as_secs_f64() * threads as f64 / 3600.0
    );
    println!("{line}");
    log.push_str(&line);
    log.push('\n');
    save_cached(&path, &seg);
    seg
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
