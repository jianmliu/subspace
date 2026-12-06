//! PoC-4 step 2: an in-process test network for data availability sampling (AIP-7).
//!
//! Starts N DSN nodes (real libp2p, TCP on localhost, Kademlia in server mode) and a writer,
//! builds synthetic data segments with real commitments and FK20 proof sets, pushes rows to
//! custodians, has every node sample every segment, and runs adversarial scenarios.
//!
//! ```text
//! cargo run --release -p sc-das --example das_testnet -- \
//!     --nodes 32 --segments 2 --strata 1,2,4 --out aip/aip-7-analysis/das_testnet
//! ```
//!
//! Options: `--nodes N` (32), `--segments 1|2` (2), `--strata LIST` (1,2,4; the first is used
//! for the adversarial runs), `--cpu P` (3: concurrent CPU-heavy jobs over all nodes),
//! `--lookup dht|known` (dht), `--cache DIR` (target/das_testnet_cache: segments and proof sets,
//! built once, about 8 minutes per segment on 4 cores), `--out DIR`, `--no-adversarial`,
//! `--seed S`.

use futures::future::join_all;
use parking_lot::Mutex;
use rand::SeedableRng;
use rand::rngs::StdRng;
use rand::seq::{IndexedRandom, SliceRandom};
use sc_das::custody::{LookupMode, closest};
use sc_das::metrics::MetricsSnapshot;
use sc_das::node::RECORD_BYTES;
use sc_das::sampler::SamplingReport;
use sc_das::store::StoredRow;
use sc_das::testing::start_node;
use sc_das::writer::{load_segment, push_segment};
use sc_das::{DasConfig, DasNode, EraParams, PendingFeed, SegmentAnnouncement};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use subspace_core_primitives::pieces::RecordCommitment;
use subspace_core_primitives::segments::SegmentCommitment;
use subspace_das::custody::stratum;
use subspace_das::proof_set::{PROOF_SET_BYTES, ProofSet};
use subspace_das::row::Row;
use subspace_das::{DasSetup, DataIndex, GROUPS_PER_ROW, ROWS, RowIndex};
use subspace_data_segments::builder::{SEGMENT_SOURCE_BYTES, build_from_bytes};
use subspace_data_segments::header::{DataSegmentIndex, DataSegmentMeta, RetentionPredicate};
use subspace_networking::libp2p::{Multiaddr, PeerId};
use tokio::sync::Semaphore;

/// AIP-7 accounting of one sample: 8 index bytes, 16 cells, one proof.
const SAMPLE_BYTES: u64 = subspace_das::sample::SAMPLE_BYTES as u64;

struct Args {
    nodes: usize,
    segments: usize,
    strata: Vec<u64>,
    cpu: usize,
    lookup_dht: bool,
    cache: PathBuf,
    out: PathBuf,
    adversarial: bool,
    seed: u64,
}

fn parse_args() -> Args {
    let mut args = Args {
        nodes: 32,
        segments: 2,
        strata: vec![1, 2, 4],
        cpu: 3,
        lookup_dht: true,
        cache: PathBuf::from("target/das_testnet_cache"),
        out: PathBuf::from("das_testnet_out"),
        adversarial: true,
        seed: 1,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut v = || it.next().expect("option needs a value");
        match a.as_str() {
            "--nodes" => args.nodes = v().parse().unwrap(),
            "--segments" => args.segments = v().parse().unwrap(),
            "--strata" => args.strata = v().split(',').map(|s| s.parse().unwrap()).collect(),
            "--cpu" => args.cpu = v().parse().unwrap(),
            "--lookup" => args.lookup_dht = v() == "dht",
            "--cache" => args.cache = PathBuf::from(v()),
            "--out" => args.out = PathBuf::from(v()),
            "--seed" => args.seed = v().parse().unwrap(),
            "--no-adversarial" => args.adversarial = false,
            other => panic!("unknown option {other}"),
        }
    }
    assert!((1..=2).contains(&args.segments));
    args
}

// ---------------------------------------------------------------------------------------------
// Segments: synthetic bytes, real commitments (PoC-1's builder), FK20 proof sets, cached on disk.

struct SegmentData {
    commitment: SegmentCommitment,
    commitments: Vec<RecordCommitment>,
    rows: Vec<StoredRow>,
}

impl SegmentData {
    fn announcement(&self, data_index: DataIndex) -> SegmentAnnouncement {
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

fn prepare_segment(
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

struct Net {
    nodes: Vec<Arc<DasNode>>,
    writer: Arc<DasNode>,
    feed: Arc<PendingFeed>,
    peers: Arc<Vec<PeerId>>,
}

async fn start_net(args: &Args, setup: &Arc<DasSetup>, cpu: &Arc<Semaphore>) -> Net {
    let feed = Arc::new(PendingFeed::new(EraParams::default()));
    let config = DasConfig {
        cpu: Arc::clone(cpu),
        extended_cache_rows: 160,
        ..DasConfig::default()
    };
    let mut nodes = Vec::new();
    let mut addresses: Vec<Multiaddr> = Vec::new();
    let mut rng = StdRng::seed_from_u64(args.seed);
    for i in 0..args.nodes {
        let das = DasNode::new(Arc::clone(setup), config.clone(), Arc::clone(&feed));
        // Bootstrap from node 0 and two random earlier nodes.
        let mut bootstrap: Vec<Multiaddr> = addresses.first().cloned().into_iter().collect();
        if i > 1 {
            bootstrap.extend(addresses[1..].sample(&mut rng, 2).cloned());
        }
        addresses.push(start_node(&das, bootstrap, true).await);
        nodes.push(das);
    }
    let writer = DasNode::new(Arc::clone(setup), config.clone(), Arc::clone(&feed));
    start_node(&writer, addresses[..3.min(addresses.len())].to_vec(), false).await;

    // Fill routing tables.
    for _ in 0..2 {
        join_all(nodes.iter().map(|n| async move {
            let _ = n.node().bootstrap().await;
        }))
        .await;
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let _ = writer.node().bootstrap().await;

    let peers: Arc<Vec<PeerId>> = Arc::new(nodes.iter().map(|n| n.id()).collect());
    if !args.lookup_dht {
        for n in nodes.iter().chain([&writer]) {
            n.custody
                .set_mode(LookupMode::KnownPeers(Arc::clone(&peers)));
        }
    }
    Net {
        nodes,
        writer,
        feed,
        peers,
    }
}

// ---------------------------------------------------------------------------------------------
// Statistics.

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let i = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[i]
}

fn stats(mut v: Vec<f64>) -> (f64, f64, f64, f64, f64) {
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

fn snapshots(nodes: &[Arc<DasNode>]) -> Vec<MetricsSnapshot> {
    nodes.iter().map(|n| n.metrics.snapshot()).collect()
}

// ---------------------------------------------------------------------------------------------
// Custody.

struct Out {
    dir: PathBuf,
    summary: String,
}

impl Out {
    fn file(&self, name: &str, content: &str) {
        std::fs::write(self.dir.join(name), content).unwrap();
    }

    fn line(&mut self, s: &str) {
        println!("{s}");
        self.summary.push_str(s);
        self.summary.push('\n');
    }
}

/// Assign custody for an era at every node (from its routing table).
async fn assign(net: &Net, params: EraParams) -> Vec<usize> {
    net.feed.set_era(params);
    net.writer.custody.set_params(params);
    join_all(net.nodes.iter().map(|n| n.custody.assign(params))).await
}

/// Wait until no node has a row in flight and stored rows stop changing.
async fn settle(net: &Net) {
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

/// Push segments' rows through the network (writer offers, custodians fetch, check and
/// replicate) and report custody.
async fn push_round(
    net: &Net,
    label: &str,
    segments: &[(DataIndex, &SegmentData)],
    params: EraParams,
    out: &mut Out,
) {
    let topics = assign(net, params).await;
    for n in &net.nodes {
        n.store.clear();
    }
    net.writer.store.clear();
    // Every node looks up the custodians of all topics of the era once (cached).
    let lookup_start = Instant::now();
    let before_lookups = snapshots(&net.nodes);
    join_all(net.nodes.iter().map(|n| n.custody.lookup_all(4))).await;
    let lookup_wall = lookup_start.elapsed();
    let lookup_delta: Vec<MetricsSnapshot> = snapshots(&net.nodes)
        .iter()
        .zip(&before_lookups)
        .map(|(a, b)| a.since(b))
        .collect();
    let before = snapshots(&net.nodes);
    let start = Instant::now();
    let mut push_lines = Vec::new();
    for (d, seg) in segments {
        net.feed.announce(seg.announcement(*d));
        let rows: Vec<_> = seg
            .rows
            .iter()
            .cloned()
            .zip((0..ROWS).map(|r| RowIndex(r as u8)))
            .collect();
        load_segment(&net.writer, *d, &rows);
    }
    for (d, _) in segments {
        let report = push_segment(
            &net.writer,
            *d,
            (0..ROWS).map(|r| RowIndex(r as u8)).collect(),
            16,
        )
        .await;
        push_lines.push(format!(
            "segment {d} (stratum {} of {}): writer pushed {} rows, {} refused by every custodian it found, {} offers, offers sent in {:.1} s",
            stratum(*d, params.strata),
            params.strata,
            report.pushed,
            report.refused,
            report.offers,
            report.elapsed.as_secs_f64()
        ));
    }
    settle(net).await;
    let elapsed = start.elapsed();
    let after = snapshots(&net.nodes);
    let delta: Vec<MetricsSnapshot> = after.iter().zip(&before).map(|(a, b)| a.since(b)).collect();
    let writer_served = net.writer.metrics.snapshot();

    out.line(&format!(
        "\n### Custody: {label} (era {}, S_e = {})\n",
        params.era, params.strata
    ));
    for l in &push_lines {
        out.line(&format!("- {l}"));
    }
    let stored: u64 = delta.iter().map(|d| d.rows_stored).sum();
    let rejected: u64 = delta.iter().map(|d| d.rows_rejected).sum();
    let check: u64 = delta.iter().map(|d| d.row_check_micros).sum();
    let fetch_failed: u64 = delta.iter().map(|d| d.row_fetches_failed).sum();
    out.line(&format!(
        "- custody filled in {:.0} s: {stored} rows stored by custodians, {rejected} rejected, {fetch_failed} fetches failed; custodian check {:.0} ms per row (wall, including queueing for the {} shared CPU permits)",
        elapsed.as_secs_f64(),
        check as f64 / 1e3 / stored.max(1) as f64,
        net.nodes[0].config.cpu.available_permits()
    ));
    let (mn, med, mean, p90, mx) = stats(topics.iter().map(|&t| t as f64).collect());
    out.line(&format!(
        "- topics custodied per node: min {mn:.0}, median {med:.0}, mean {mean:.1}, p90 {p90:.0}, max {mx:.0} (expected 256 · S_e · r_c / n = {:.1})",
        256.0 * params.strata as f64 * 4.0 / net.nodes.len() as f64
    ));
    for (d, _) in segments {
        let holders: Vec<usize> = (0..ROWS)
            .map(|r| {
                net.nodes
                    .iter()
                    .filter(|n| n.store.contains(&(*d, RowIndex(r as u8))))
                    .count()
            })
            .collect();
        let mut hist = BTreeMap::new();
        for h in &holders {
            *hist.entry(*h).or_insert(0) += 1;
        }
        out.line(&format!(
            "- segment {d}: holders per row (holders: rows) {:?}",
            hist
        ));
    }
    let received: Vec<f64> = delta
        .iter()
        .map(|d| d.row_bytes_received as f64 / (1 << 20) as f64)
        .collect();
    let forwarded: Vec<f64> = delta
        .iter()
        .map(|d| d.row_bytes_served as f64 / (1 << 20) as f64)
        .collect();
    let (mn, med, mean, p90, mx) = stats(received);
    out.line(&format!(
        "- custody MiB received per node: min {mn:.1}, median {med:.1}, mean {mean:.1}, p90 {p90:.1}, max {mx:.1}"
    ));
    let (mn, med, mean, p90, mx) = stats(forwarded);
    out.line(&format!(
        "- custody MiB forwarded per node (replication): min {mn:.1}, median {med:.1}, mean {mean:.1}, p90 {p90:.1}, max {mx:.1}; writer uploaded {:.0} MiB in total so far",
        writer_served.row_bytes_served as f64 / (1 << 20) as f64
    ));

    // Self-assignment against the ground truth (the r_c closest of all nodes).
    let mut equal = 0;
    let mut sizes = BTreeMap::new();
    let mut total = 0;
    for t in 0..params.strata {
        for r in 0..ROWS {
            let key = subspace_das::custody::custody_key(RowIndex(r as u8), t, params.era);
            let truth: HashSet<PeerId> = closest(&key, net.peers.iter().copied(), 4)
                .into_iter()
                .collect();
            let selfs: HashSet<PeerId> = net
                .nodes
                .iter()
                .filter(|n| n.custody.topics().contains(&key))
                .map(|n| n.id())
                .collect();
            *sizes.entry(selfs.len()).or_insert(0) += 1;
            if selfs == truth {
                equal += 1;
            }
            total += 1;
        }
    }
    out.line(&format!(
        "- self-assigned custodians equal the true r_c closest for {equal} of {total} topics; self-assigned custodians per topic (count: topics) {sizes:?}"
    ));
    let lookups: u64 = lookup_delta.iter().map(|d| d.lookups).sum();
    let lookup_us: u64 = lookup_delta.iter().map(|d| d.lookup_micros).sum();
    out.line(&format!(
        "- lookups: every node looked up all {} topics: {lookups} lookups in {:.1} s wall, {:.0} ms per lookup",
        256 * params.strata,
        lookup_wall.as_secs_f64(),
        lookup_us as f64 / 1e3 / lookups.max(1) as f64
    ));
    agreement(net, params, out);
}

/// Agreement between the custodians each node found by lookup, the self-assigned custodians,
/// and the true `r_c` closest of all nodes.
fn agreement(net: &Net, params: EraParams, out: &mut Out) {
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
fn seed_direct(net: &Net, d: DataIndex, seg: &SegmentData, rows: &[RowIndex]) {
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
// Sampling.

async fn sample_round(
    net: &Net,
    label: &str,
    segments: &[DataIndex],
    samplers: &[usize],
    reconstructors: bool,
    sequential: bool,
    out: &mut Out,
) {
    for n in &net.nodes {
        n.manifests.clear();
        n.set_reconstructors(if reconstructors {
            vec![net.writer.id()]
        } else {
            Vec::new()
        });
    }
    let before = snapshots(&net.nodes);
    let start = Instant::now();
    let jobs = samplers.iter().flat_map(|&i| {
        segments.iter().map(move |d| {
            let das = Arc::clone(&net.nodes[i]);
            let seg = net.feed.get(*d).unwrap();
            async move { (i, das.sample_segment(&seg).await) }
        })
    });
    let reports: Vec<(usize, SamplingReport)> = if sequential {
        let mut reports = Vec::new();
        for job in jobs {
            reports.push(job.await);
        }
        reports
    } else {
        join_all(jobs).await
    };
    let wall = start.elapsed();
    let after = snapshots(&net.nodes);
    let delta: Vec<MetricsSnapshot> = after.iter().zip(&before).map(|(a, b)| a.since(b)).collect();

    // Raw per-node output.
    let mut csv = String::from(
        "node,data_index,available,samples_ok,manifest_ok,custody_held,custody_rows,elapsed_ms,manifest_ms,verify_ms,samples,verified,rows,local_rows,first_try_rows,requests,failed_requests,timeouts,retries,fallbacks,invalid,bytes\n",
    );
    for (i, r) in &reports {
        let _ = writeln!(
            csv,
            "{i},{},{},{},{},{},{},{:.1},{:.1},{:.1},{},{},{},{},{},{},{},{},{},{},{},{}",
            r.data_index,
            r.available(),
            r.samples_ok,
            r.manifest_ok,
            r.custody_held,
            r.custody_rows,
            r.elapsed.as_secs_f64() * 1e3,
            r.manifest_time.as_secs_f64() * 1e3,
            r.verify_time.as_secs_f64() * 1e3,
            r.samples,
            r.verified,
            r.rows,
            r.local_rows,
            r.first_try_rows,
            r.requests,
            r.failed_requests,
            r.timeouts,
            r.retries,
            r.fallbacks,
            r.invalid,
            r.bytes
        );
    }
    out.file(&format!("{label}-sampling.csv"), &csv);
    let mut csv = String::from(
        "node,silent,topics,groups_sampled,groups_local,groups_served,sample_bytes_received,sample_bytes_served,requests_served,row_extensions,extension_ms\n",
    );
    for (i, d) in delta.iter().enumerate() {
        let _ = writeln!(
            csv,
            "{i},{},{},{},{},{},{},{},{},{},{:.1}",
            net.nodes[i].is_silent(),
            net.nodes[i].custody.topics().len(),
            d.sample_groups_ok,
            d.sample_groups_local,
            d.sample_groups_served,
            d.sample_bytes_received,
            d.sample_bytes_served,
            d.sample_requests_served,
            d.row_extensions,
            d.row_extension_micros as f64 / 1e3
        );
    }
    out.file(&format!("{label}-serving.csv"), &csv);

    out.line(&format!(
        "\n### Sampling: {label} ({} samplers × {} segments, {}; wall {:.1} s)\n",
        samplers.len(),
        segments.len(),
        if sequential {
            "one at a time"
        } else {
            "all at once"
        },
        wall.as_secs_f64()
    ));
    out.line("| segment | available | samples verified | time median / p90 / max (s) | manifest check median (ms) | verify CPU median (ms) | requests / node | failed req. / node | retries / node | fallbacks / node | rows answered by first custodian |");
    out.line("|---|---|---|---|---|---|---|---|---|---|---|");
    for d in segments {
        let rs: Vec<&SamplingReport> = reports
            .iter()
            .filter(|(_, r)| r.data_index == *d)
            .map(|(_, r)| r)
            .collect();
        let n = rs.len() as f64;
        let avail = rs.iter().filter(|r| r.available()).count();
        let verified: usize = rs.iter().map(|r| r.verified).sum();
        let samples: usize = rs.iter().map(|r| r.samples).sum();
        let (_, t50, _, t90, tmax) = stats(rs.iter().map(|r| r.elapsed.as_secs_f64()).collect());
        let (_, m50, _, _, _) = stats(
            rs.iter()
                .map(|r| r.manifest_time.as_secs_f64() * 1e3)
                .collect(),
        );
        let (_, v50, _, _, _) = stats(
            rs.iter()
                .map(|r| r.verify_time.as_secs_f64() * 1e3)
                .collect(),
        );
        let sum = |f: fn(&SamplingReport) -> u64| rs.iter().map(|r| f(r)).sum::<u64>() as f64 / n;
        let rows: usize = rs.iter().map(|r| r.rows - r.local_rows).sum();
        let first: usize = rs.iter().map(|r| r.first_try_rows - r.local_rows).sum();
        out.line(&format!(
            "| {d} | {avail} / {} | {verified} / {samples} | {t50:.2} / {t90:.2} / {tmax:.2} | {m50:.0} | {v50:.0} | {:.1} | {:.2} | {:.2} | {:.2} | {:.1}% |",
            rs.len(),
            sum(|r| r.requests),
            sum(|r| r.failed_requests),
            sum(|r| r.retries),
            sum(|r| r.fallbacks),
            100.0 * first as f64 / rows.max(1) as f64,
        ));
    }

    // Serving against sampling, per honest sampler.
    let ratio: Vec<f64> = samplers
        .iter()
        .map(|&i| delta[i].sample_groups_served as f64 / delta[i].sample_groups_ok.max(1) as f64)
        .collect();
    let sampled_kib: Vec<f64> = samplers
        .iter()
        .map(|&i| delta[i].sample_groups_ok as f64 * SAMPLE_BYTES as f64 / 1024.0)
        .collect();
    let served_kib: Vec<f64> = samplers
        .iter()
        .map(|&i| delta[i].sample_groups_served as f64 * SAMPLE_BYTES as f64 / 1024.0)
        .collect();
    let ratio_self: Vec<f64> = samplers
        .iter()
        .map(|&i| {
            (delta[i].sample_groups_served + delta[i].sample_groups_local) as f64
                / delta[i].sample_groups_ok.max(1) as f64
        })
        .collect();
    let local_share: f64 = samplers
        .iter()
        .map(|&i| delta[i].sample_groups_local)
        .sum::<u64>() as f64
        / samplers
            .iter()
            .map(|&i| delta[i].sample_groups_ok)
            .sum::<u64>()
            .max(1) as f64;
    let wire_ratio: f64 = samplers
        .iter()
        .map(|&i| delta[i].sample_bytes_served)
        .sum::<u64>() as f64
        / samplers
            .iter()
            .map(|&i| delta[i].sample_bytes_received)
            .sum::<u64>()
            .max(1) as f64;
    let served_total: u64 = delta.iter().map(|d| d.sample_groups_served).sum();
    let writer_served = net.writer.metrics.snapshot().sample_groups_served;
    let (mn, med, mean, p90, mx) = stats(sampled_kib);
    out.line(&format!(
        "\n- KiB sampled per node (568 B per verified group): min {mn:.1}, median {med:.1}, mean {mean:.1}, p90 {p90:.1}, max {mx:.1}"
    ));
    let (mn, med, mean, p90, mx) = stats(served_kib);
    out.line(&format!(
        "- KiB served per node (568 B per group served): min {mn:.1}, median {med:.1}, mean {mean:.1}, p90 {p90:.1}, max {mx:.1}"
    ));
    let (mn, med, mean, p90, mx) = stats(ratio);
    out.line(&format!(
        "- served / sampled per node: min {mn:.2}, median {med:.2}, mean {mean:.2}, p90 {p90:.2}, max {mx:.2}; on the wire (encoded requests and responses) served / received over all samplers {wire_ratio:.3}; groups served by the network {served_total}, by the writer as reconstructor (cumulative) {writer_served}"
    ));
    let (mn, med, mean, p90, mx) = stats(ratio_self);
    out.line(&format!(
        "- (served to others + answered from own custody) / sampled per node: min {mn:.2}, median {med:.2}, mean {mean:.2}, p90 {p90:.2}, max {mx:.2}; {:.1}% of a node's samples fall on rows it custodies itself (r_c / n = {:.1}%)",
        100.0 * local_share,
        100.0 * 4.0 / net.nodes.len() as f64
    ));
    let ext: u64 = delta.iter().map(|d| d.row_extensions).sum();
    let ext_ms: u64 = delta.iter().map(|d| d.row_extension_micros).sum();
    let served_req: u64 = delta.iter().map(|d| d.sample_requests_served).sum();
    out.line(&format!(
        "- servers: {served_req} sample requests answered, {ext} row extensions by FFT ({:.0} ms each, wall incl. queueing)",
        ext_ms as f64 / 1e3 / ext.max(1) as f64
    ));
}

// ---------------------------------------------------------------------------------------------

fn main() {
    subspace_process::init_logger();
    let args = parse_args();
    std::fs::create_dir_all(&args.out).unwrap();
    let out = Out {
        dir: args.out.clone(),
        summary: String::new(),
    };
    let setup = DasSetup::get();
    let mut prep_log = String::new();
    let segments: Vec<SegmentData> = (0..args.segments as u64)
        .map(|s| prepare_segment(&setup, &args.cache, s, &mut prep_log))
        .collect();
    if !prep_log.is_empty() {
        out.file("prepare.txt", &prep_log);
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(std::thread::available_parallelism().map_or(1, |n| n.get()))
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(run(args, setup, segments, out));
}

async fn run(args: Args, setup: Arc<DasSetup>, segments: Vec<SegmentData>, mut out: Out) {
    let cpu = Arc::new(Semaphore::new(args.cpu));
    let start = Instant::now();
    let net = start_net(&args, &setup, &cpu).await;
    out.line(&format!(
        "# DAS test network: {} nodes + writer, {} segment(s), lookup {}, {} shared CPU permits, {} threads\n\nnetwork up in {:.1} s",
        args.nodes,
        args.segments,
        if args.lookup_dht { "Kademlia get_closest_peers" } else { "known peer set" },
        args.cpu,
        std::thread::available_parallelism().map_or(1, |n| n.get()),
        start.elapsed().as_secs_f64()
    ));
    let all: Vec<usize> = (0..net.nodes.len()).collect();
    let data: Vec<(DataIndex, &SegmentData)> = segments
        .iter()
        .enumerate()
        .map(|(i, s)| (DataIndex(i as u64), s))
        .collect();
    let indices: Vec<DataIndex> = data.iter().map(|(d, _)| *d).collect();
    let mut rng = StdRng::seed_from_u64(args.seed + 7);

    for (era, &strata) in args.strata.iter().enumerate() {
        let params = EraParams {
            era: era as u64,
            strata,
        };
        let label = format!("honest-s{strata}");
        push_round(&net, &label, &data, params, &mut out).await;
        sample_round(&net, &label, &indices, &all, false, false, &mut out).await;
        if era == 0 {
            // Uncontended latency: 8 nodes sample one after another.
            sample_round(
                &net,
                &format!("{label}-solo"),
                &indices,
                &all[..8.min(all.len())],
                false,
                true,
                &mut out,
            )
            .await;
        }

        if era == 0 && args.adversarial {
            // Silent custodians: a quarter of the nodes answer no sample request.
            let mut order = all.clone();
            order.shuffle(&mut rng);
            let silent: HashSet<usize> = order[..net.nodes.len() / 4].iter().copied().collect();
            let honest: Vec<usize> = all
                .iter()
                .copied()
                .filter(|i| !silent.contains(i))
                .collect();
            for &i in &silent {
                net.nodes[i].set_silent(true);
            }
            let mut fully_silent = 0;
            for (d, _) in &data {
                for r in 0..ROWS {
                    let row = RowIndex(r as u8);
                    let holders: Vec<usize> = all
                        .iter()
                        .copied()
                        .filter(|&i| net.nodes[i].store.contains(&(*d, row)))
                        .collect();
                    if holders.iter().all(|i| silent.contains(i)) {
                        fully_silent += 1;
                    }
                }
            }
            out.line(&format!(
                "\n## Silent custodians: {} of {} nodes silent; rows whose holders are all silent: {fully_silent} (over {} segments)",
                silent.len(),
                net.nodes.len(),
                data.len()
            ));
            sample_round(
                &net,
                &format!("silent-s{strata}"),
                &indices,
                &honest,
                false,
                false,
                &mut out,
            )
            .await;
            sample_round(
                &net,
                &format!("silent-s{strata}-reconstructor"),
                &indices,
                &honest,
                true,
                false,
                &mut out,
            )
            .await;
            for &i in &silent {
                net.nodes[i].set_silent(false);
            }
            // Let the silent nodes' queued requests drain.
            tokio::time::sleep(Duration::from_secs(1)).await;

            // Withholding writer, whole rows: 129 of 256 rows are pushed to nobody (the minimum
            // that makes the segment unrecoverable from rows).
            let seg = data[0].1;
            let d_rows = DataIndex(1000);
            let mut rows: Vec<u8> = (0..=u8::MAX).collect();
            rows.shuffle(&mut rng);
            let withheld: HashSet<u8> = rows[..129].iter().copied().collect();
            let kept: Vec<RowIndex> = (0..=u8::MAX)
                .filter(|r| !withheld.contains(r))
                .map(RowIndex)
                .collect();
            seed_direct(&net, d_rows, seg, &kept);
            out.line(&format!(
                "\n## Withholding writer: segment {d_rows} has 129 of 256 rows withheld (unrecoverable); rows seeded directly into custodians' stores"
            ));
            sample_round(
                &net,
                "withhold-rows",
                &[d_rows],
                &all,
                true,
                false,
                &mut out,
            )
            .await;

            // Withholding at the group level: 129 rows each with 2,049 of 4,096 groups withheld
            // (25.2% of the grid, just above the 1/4 bound), by every holder including the
            // writer as reconstructor.
            let d_groups = DataIndex(1001);
            let all_rows: Vec<RowIndex> = (0..=u8::MAX).map(RowIndex).collect();
            seed_direct(&net, d_groups, seg, &all_rows);
            rows.shuffle(&mut rng);
            let mut groups: Vec<u16> = (0..GROUPS_PER_ROW as u16).collect();
            for &r in &rows[..129] {
                groups.shuffle(&mut rng);
                let set: Arc<HashSet<u16>> = Arc::new(groups[..2049].iter().copied().collect());
                for n in net.nodes.iter().chain([&net.writer]) {
                    n.store.withhold((d_groups, RowIndex(r)), Arc::clone(&set));
                }
            }
            let share = 129.0 * 2049.0 / (256.0 * 4096.0);
            out.line(&format!(
                "\n## Withholding writer, groups: segment {d_groups} has 2,049 groups withheld in each of 129 rows ({:.1}% of the grid; each sample fails with probability {share:.3}, all 75 succeed with probability {:.1e})",
                100.0 * share,
                (1.0f64 - share).powi(75)
            ));
            sample_round(
                &net,
                "withhold-groups",
                &[d_groups],
                &all,
                true,
                false,
                &mut out,
            )
            .await;
            for d in [d_rows, d_groups] {
                net.feed.remove(d);
                for n in net.nodes.iter().chain([&net.writer]) {
                    n.store.remove_segment(d);
                }
            }
        }
    }
    out.line(&format!(
        "\ntotal run time {:.0} s",
        start.elapsed().as_secs_f64()
    ));
    let summary = std::mem::take(&mut out.summary);
    out.file("summary.md", &summary);
}
