//! PoC-4 step 3: reconstruction, churn and selective custodians on an in-process test network
//! (AIP-7). Shares the network and the cached segments with `das_testnet`.
//!
//! ```text
//! cargo run --release -p sc-das --example das_step3 -- --scenario reconstruct --nodes 32 \
//!     --out aip/aip-7-analysis/das_testnet/step3/reconstruct
//! cargo run --release -p sc-das --example das_step3 -- --scenario churn --nodes 32 \
//!     --out aip/aip-7-analysis/das_testnet/step3/churn
//! cargo run --release -p sc-das --example das_step3 -- --scenario selective --nodes 64 \
//!     --out aip/aip-7-analysis/das_testnet/step3/selective
//! ```
//!
//! - `reconstruct`: the writer pushes only some rows of a segment (`--pushed`, default 160,127)
//!   and leaves; a reconstructor collects the rows from custodians, recovers the others by erasure
//!   decoding if it holds at least 128, computes their proof sets (FK20), and re-seeds custodians;
//!   then every node samples.
//! - `churn`: after the writer's push and departure, one node leaves and one joins every
//!   `--churn-interval` seconds for `--churn-secs`; nodes refresh custody from lookups every
//!   `--refresh-secs` and pull rows they now custody; every node samples every
//!   `--sample-every` seconds. Records live holders per row over time.
//! - `selective`: adversarial custodians (a share `--betas` of nodes) answer samples only from a
//!   chosen half of the honest nodes, and rows to no honest node. Modes: `A` (all rows were placed
//!   with custodians; views split only on rows whose custodians are all adversarial), `AR` (as A,
//!   with an honest reconstructor as fallback), `B` (a colluding writer gave 129 rows only to
//!   adversarial custodians: the segment is unrecoverable from honest nodes). One trial per era
//!   (`--eras`), with new custody keys each time. Writes per-node verdicts and per-segment split
//!   fractions as CSV.
//!
//! `--force-captured K` places adversaries on all custodians of K rows (a Sybil placement near
//! custody keys) before filling up to the share `β` at random.
//!
//! Common options: `--nodes N`, `--cpu P` (3), `--cache DIR`, `--out DIR`, `--seed S`,
//! `--max-connections C`.

mod common;

use common::*;
use futures::future::join_all;
use rand::SeedableRng;
use rand::rngs::StdRng;
use rand::seq::{IndexedRandom, SliceRandom};
use sc_das::node::ServePolicy;
use sc_das::sampler::SamplingReport;
use sc_das::testing::start_node_with;
use sc_das::writer::{load_segment, push_segment};
use sc_das::{DasConfig, DasNode, EraParams};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use subspace_das::row::{ExtendedRow, Row};
use subspace_das::{DasSetup, DataIndex, ROWS, RowIndex};
use subspace_networking::libp2p::PeerId;
use tokio::sync::Semaphore;

struct Args {
    scenario: String,
    nodes: usize,
    cpu: usize,
    cache: PathBuf,
    out: PathBuf,
    seed: u64,
    max_connections: Option<u32>,
    pushed: Vec<usize>,
    churn_secs: u64,
    churn_interval: u64,
    refresh_secs: u64,
    sample_every: u64,
    betas: Vec<f64>,
    eras: usize,
    modes: Vec<String>,
    force_captured: usize,
}

fn parse_args() -> Args {
    let mut args = Args {
        scenario: "reconstruct".into(),
        nodes: 32,
        cpu: 3,
        cache: PathBuf::from("target/das_testnet_cache"),
        out: PathBuf::from("das_step3_out"),
        seed: 1,
        max_connections: None,
        pushed: vec![160, 127],
        churn_secs: 300,
        churn_interval: 10,
        refresh_secs: 20,
        sample_every: 45,
        betas: vec![0.125, 0.25, 0.5],
        eras: 2,
        modes: vec!["A".into(), "AR".into(), "B".into()],
        force_captured: 0,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut v = || it.next().expect("option needs a value");
        match a.as_str() {
            "--scenario" => args.scenario = v(),
            "--nodes" => args.nodes = v().parse().unwrap(),
            "--cpu" => args.cpu = v().parse().unwrap(),
            "--cache" => args.cache = PathBuf::from(v()),
            "--out" => args.out = PathBuf::from(v()),
            "--seed" => args.seed = v().parse().unwrap(),
            "--max-connections" => args.max_connections = Some(v().parse().unwrap()),
            "--pushed" => args.pushed = v().split(',').map(|s| s.parse().unwrap()).collect(),
            "--churn-secs" => args.churn_secs = v().parse().unwrap(),
            "--churn-interval" => args.churn_interval = v().parse().unwrap(),
            "--refresh-secs" => args.refresh_secs = v().parse().unwrap(),
            "--sample-every" => args.sample_every = v().parse().unwrap(),
            "--betas" => args.betas = v().split(',').map(|s| s.parse().unwrap()).collect(),
            "--eras" => args.eras = v().parse().unwrap(),
            "--modes" => args.modes = v().split(',').map(String::from).collect(),
            "--force-captured" => args.force_captured = v().parse().unwrap(),
            other => panic!("unknown option {other}"),
        }
    }
    if args.max_connections.is_none() && args.nodes > 48 {
        args.max_connections = Some(2 * args.nodes as u32 + 20);
    }
    args
}

fn main() {
    subspace_process::init_logger();
    let args = parse_args();
    let out = Out::new(args.out.clone());
    let setup = DasSetup::get();
    let mut log = String::new();
    let segments: Vec<SegmentData> = (0..2u64)
        .map(|s| prepare_segment(&setup, &args.cache, s, &mut log))
        .collect();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(std::thread::available_parallelism().map_or(1, |n| n.get()))
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async move {
        match args.scenario.as_str() {
            "reconstruct" => reconstruct(args, segments, out).await,
            "churn" => churn(args, segments, out).await,
            "selective" => selective(args, segments, out).await,
            other => panic!("unknown scenario {other}"),
        }
    });
}

/// Sample checks get their own permits (as many as `cpu` has), shared by all nodes.
fn verify_cpu(cpu: &Arc<Semaphore>) -> Arc<Semaphore> {
    static VERIFY: std::sync::OnceLock<Arc<Semaphore>> = std::sync::OnceLock::new();
    Arc::clone(VERIFY.get_or_init(|| Arc::new(Semaphore::new(cpu.available_permits().max(1)))))
}

fn config(cpu: &Arc<Semaphore>) -> DasConfig {
    DasConfig {
        cpu: Arc::clone(cpu),
        verify_cpu: Some(verify_cpu(cpu)),
        extended_cache_rows: 160,
        handover_overlap: Duration::from_secs(1800),
        ..DasConfig::default()
    }
}

async fn network(args: &Args, cpu: &Arc<Semaphore>, out: &mut Out) -> Net {
    let start = Instant::now();
    let net = start_net(
        args.nodes,
        args.seed,
        config(cpu),
        true,
        args.max_connections,
    )
    .await;
    let params = EraParams { era: 0, strata: 1 };
    assign(&net, params).await;
    join_all(net.nodes.iter().map(|n| n.custody.lookup_all(4))).await;
    out.line(&format!(
        "# PoC-4 step 3, scenario {}: {} nodes + writer, {} shared CPU permits; network up and custodians looked up in {:.1} s\n",
        args.scenario,
        args.nodes,
        args.cpu,
        start.elapsed().as_secs_f64()
    ));
    net
}

/// A node outside the DHT's routing tables (Kademlia client), e.g. a reconstructor.
async fn client_node(net: &Net, config: DasConfig) -> Arc<DasNode> {
    let das = DasNode::new(DasSetup::get(), config, Arc::clone(&net.feed));
    start_node_with(
        &das,
        net.addresses[..3].to_vec(),
        false,
        net.max_connections,
    )
    .await;
    let _ = das.node().bootstrap().await;
    das.custody.assign(net.feed.era()).await;
    das
}

fn holders(net: &Net, d: DataIndex, r: u8, live: &[usize]) -> usize {
    live.iter()
        .filter(|&&i| net.nodes[i].store.contains(&(d, RowIndex(r))))
        .count()
}

fn holder_hist(net: &Net, d: DataIndex) -> BTreeMap<usize, usize> {
    let live = net.live();
    let mut hist = BTreeMap::new();
    for r in 0..=u8::MAX {
        *hist.entry(holders(net, d, r, &live)).or_insert(0) += 1;
    }
    hist
}

async fn sample_nodes(net: &Net, d: DataIndex, which: &[usize]) -> Vec<(usize, SamplingReport)> {
    let segment = net.feed.get(d).unwrap();
    join_all(which.iter().map(|&i| {
        let das = Arc::clone(&net.nodes[i]);
        let segment = segment.clone();
        async move { (i, das.sample_segment(&segment).await) }
    }))
    .await
}

fn summarize(reports: &[(usize, SamplingReport)]) -> String {
    let available = reports.iter().filter(|(_, r)| r.available()).count();
    let (_, t50, _, t90, tmax) = stats(
        reports
            .iter()
            .map(|(_, r)| r.elapsed.as_secs_f64())
            .collect(),
    );
    let n = reports.len().max(1) as f64;
    let sum =
        |f: fn(&SamplingReport) -> u64| reports.iter().map(|(_, r)| f(r)).sum::<u64>() as f64 / n;
    format!(
        "{available} / {} available; time median {t50:.2} / p90 {t90:.2} / max {tmax:.2} s; per node: {:.1} requests, {:.2} failed, {:.2} to reconstructors",
        reports.len(),
        sum(|r| r.requests),
        sum(|r| r.failed_requests),
        sum(|r| r.fallbacks),
    )
}

// ---------------------------------------------------------------------------------------------
// Reconstruction.

async fn reconstruct(args: Args, segments: Vec<SegmentData>, mut out: Out) {
    let cpu = Arc::new(Semaphore::new(args.cpu));
    let net = network(&args, &cpu, &mut out).await;
    let all: Vec<usize> = (0..net.nodes.len()).collect();
    let reconstructor = client_node(
        &net,
        DasConfig {
            extended_cache_rows: 16,
            ..config(&cpu)
        },
    )
    .await;
    reconstructor.set_reconstructor(true);
    let mut rng = StdRng::seed_from_u64(args.seed + 3);
    let mut csv = String::from(
        "data_index,pushed,collected,collect_s,held,recovered,complete,decode_s,proof_sets_s,proof_set_s_per_row,reseed_rows_accepted,refill_s,rows_with_4_holders,available,samplers,sampling_median_s,fallback_requests_per_node\n",
    );
    for (case, &pushed) in args.pushed.iter().enumerate() {
        let d = DataIndex(case as u64);
        let seg = &segments[case % segments.len()];
        net.feed.announce(seg.announcement(d));
        // The writer withholds all but `pushed` rows (a random choice), pushes those, and
        // leaves.
        let mut rows: Vec<u8> = (0..=u8::MAX).collect();
        rows.shuffle(&mut rng);
        rows.truncate(pushed);
        rows.sort();
        let loaded: Vec<_> = rows
            .iter()
            .map(|&r| (seg.rows[usize::from(r)].clone(), RowIndex(r)))
            .collect();
        load_segment(&net.writer, d, &loaded);
        let start = Instant::now();
        let push = push_segment(
            &net.writer,
            d,
            rows.iter().map(|&r| RowIndex(r)).collect(),
            16,
        )
        .await;
        settle(&net).await;
        out.line(&format!(
            "\n## Segment {d}: the writer pushes {pushed} of 256 rows and leaves\n\n- push: {} rows accepted, custody filled in {:.0} s; holders per row (holders: rows) {:?}",
            push.pushed,
            start.elapsed().as_secs_f64(),
            holder_hist(&net, d)
        ));
        net.writer.store.clear();
        net.writer.set_silent(true);

        // The reconstructor collects what custodians hold.
        let start = Instant::now();
        let collected = reconstructor
            .collect_segment(d, Instant::now() + Duration::from_secs(20))
            .await;
        let collect_s = start.elapsed().as_secs_f64();
        out.line(&format!(
            "- reconstructor collected {} rows from custodians in {collect_s:.0} s ({} not found)",
            collected.pulled, collected.failed
        ));

        // Decode and proof sets.
        let before = reconstructor.metrics.snapshot();
        let report = reconstructor.reconstruct_segment(d, args.cpu).await;
        let delta = reconstructor.metrics.snapshot().since(&before);
        let per_row = delta.proof_set_micros as f64 / 1e6 / delta.proof_sets_computed.max(1) as f64;
        out.line(&format!(
            "- reconstruction: held {}, recovered {}, complete {}; erasure decoding {:.1} s on {} threads; FK20 proof sets of the recovered rows {:.0} s wall ({per_row:.1} s per row on one core)",
            report.held,
            report.recovered,
            report.complete,
            report.decode_time.as_secs_f64(),
            args.cpu,
            report.proof_time.as_secs_f64()
        ));

        // Re-seed custodians.
        let (accepted, refill_s) = if report.complete {
            let start = Instant::now();
            let reseed = reconstructor.reseed_segment(d, 16).await;
            settle(&net).await;
            let refill = start.elapsed().as_secs_f64();
            out.line(&format!(
                "- re-seed: {} rows offered to {} custodians, {} accepted; custody refilled in {refill:.0} s; holders per row (holders: rows) {:?}",
                reseed.rows,
                reseed.peers,
                reseed.accepted,
                holder_hist(&net, d)
            ));
            (reseed.accepted, refill)
        } else {
            out.line("- not re-seeded: fewer than 128 rows, nothing recovered or claimed");
            (0, 0.0)
        };
        let rejected: u64 = net
            .nodes
            .iter()
            .map(|n| n.metrics.snapshot().rows_rejected)
            .sum();
        let live = net.live();
        let four = (0..=u8::MAX)
            .filter(|&r| holders(&net, d, r, &live) >= 4)
            .count();

        // Sampling, with the reconstructor as the fallback.
        for n in &net.nodes {
            n.manifests.clear();
            n.set_reconstructors(vec![reconstructor.id()]);
        }
        let reports = sample_nodes(&net, d, &all).await;
        out.line(&format!(
            "- sampling (reconstructor as fallback): {}; rows rejected by custodians so far: {rejected}",
            summarize(&reports)
        ));
        let available = reports.iter().filter(|(_, r)| r.available()).count();
        let (_, t50, _, _, _) = stats(
            reports
                .iter()
                .map(|(_, r)| r.elapsed.as_secs_f64())
                .collect(),
        );
        let fallbacks =
            reports.iter().map(|(_, r)| r.fallbacks).sum::<u64>() as f64 / reports.len() as f64;
        let _ = writeln!(
            csv,
            "{d},{pushed},{},{collect_s:.1},{},{},{},{:.2},{:.1},{per_row:.2},{accepted},{refill_s:.1},{four},{available},{},{t50:.2},{fallbacks:.2}",
            collected.pulled,
            report.held,
            report.recovered,
            report.complete,
            report.decode_time.as_secs_f64(),
            report.proof_time.as_secs_f64(),
            reports.len()
        );
        out.file("reconstruct.csv", &csv);
    }
    let summary = std::mem::take(&mut out.summary);
    out.file("summary.md", &summary);
}

// ---------------------------------------------------------------------------------------------
// Churn.

/// A churn-round verdict: node, report, start of the round (s), round.
type RoundReport = (usize, SamplingReport, f64, usize);

async fn churn(args: Args, segments: Vec<SegmentData>, mut out: Out) {
    let cpu = Arc::new(Semaphore::new(args.cpu));
    let mut net = network(&args, &cpu, &mut out).await;
    let d = DataIndex(0);
    let seg = &segments[0];
    net.feed.announce(seg.announcement(d));
    let rows: Vec<_> = seg
        .rows
        .iter()
        .cloned()
        .zip((0..ROWS).map(|r| RowIndex(r as u8)))
        .collect();
    load_segment(&net.writer, d, &rows);
    let start = Instant::now();
    push_segment(
        &net.writer,
        d,
        (0..ROWS).map(|r| RowIndex(r as u8)).collect(),
        16,
    )
    .await;
    settle(&net).await;
    out.line(&format!(
        "- writer pushed segment {d}; custody filled in {:.0} s; holders per row {:?}; the writer leaves",
        start.elapsed().as_secs_f64(),
        holder_hist(&net, d)
    ));
    net.writer.store.clear();
    net.writer.set_silent(true);

    let r_c = 4;
    let mut rng = StdRng::seed_from_u64(args.seed + 11);
    for n in &net.nodes {
        n.set_request_log(true);
    }
    // Per refresh: node, start and end (s after the start of churn), topics added (`None`:
    // skipped, the node's previous refresh was still running).
    type RefreshLog = Vec<(usize, f64, f64, Option<usize>)>;
    let refresh_log: Arc<parking_lot::Mutex<RefreshLog>> = Arc::default();
    let mut joined_at: BTreeMap<usize, f64> = BTreeMap::new();
    let start = Instant::now();
    let end = start + Duration::from_secs(args.churn_secs);
    let mut next_churn = start + Duration::from_secs(args.churn_interval);
    let mut next_refresh = start + Duration::from_secs(args.refresh_secs);
    let mut next_sample = start + Duration::from_secs(args.sample_every.min(15));
    let mut timeline = String::from(
        "t_s,live_nodes,rows_below_rc,rows_zero,min_holders,mean_holders,rows_true_closest_complete\n",
    );
    let mut sampling_csv = String::from(
        "round,t_s,node,left_during,available,samples_ok,custody_held,samples_ms,elapsed_ms,requests,failed_requests,timeouts,retries,relookups,custody_missing,custody_pulled,max_lookup_wait_ms\n",
    );
    // Open dips below r_c live holders, per row: start time and minimum holders.
    let mut dips: BTreeMap<u8, (f64, usize)> = BTreeMap::new();
    let mut episodes: Vec<(u8, f64, f64, usize)> = Vec::new();
    let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let mut sample_tasks: Vec<tokio::task::JoinHandle<Vec<RoundReport>>> = Vec::new();
    let mut sample_round = 0usize;
    let (mut joined, mut left) = (0usize, 0usize);
    let params = net.feed.era();
    let mut last_log = start;
    // When each node left (seconds after the start of churn).
    let mut left_at: BTreeMap<usize, f64> = BTreeMap::new();
    // After the churn, refreshes and sampling go on for two refresh intervals.
    let tail = Duration::from_secs(2 * args.refresh_secs);
    loop {
        let now = Instant::now();
        let t = (now - start).as_secs_f64();
        if now >= end + tail {
            break;
        }
        if now >= next_churn && now < end {
            next_churn += Duration::from_secs(args.churn_interval);
            // One node leaves, one joins.
            let live = net.live();
            if let Some(&i) = live.choose(&mut rng) {
                leave_node(&net, i).await;
                left_at.insert(i, t);
                left += 1;
            }
            let i = join_node(&mut net, config(&cpu), &mut rng).await;
            net.nodes[i].set_request_log(true);
            joined_at.insert(i, t);
            joined += 1;
            let das = Arc::clone(&net.nodes[i]);
            let log = Arc::clone(&refresh_log);
            tasks.push(tokio::spawn(async move {
                das.custody.assign(params).await;
                let r0 = (Instant::now() - start).as_secs_f64();
                let added = das.custody.refresh_from_lookups(4).await;
                log.lock()
                    .push((i, r0, (Instant::now() - start).as_secs_f64(), added));
                das.ensure_custody(d, Instant::now() + Duration::from_secs(60))
                    .await;
            }));
        }
        if now >= next_refresh {
            next_refresh += Duration::from_secs(args.refresh_secs);
            for i in net.live() {
                let das = Arc::clone(&net.nodes[i]);
                let log = Arc::clone(&refresh_log);
                tasks.push(tokio::spawn(async move {
                    das.custody.assign(params).await;
                    let r0 = (Instant::now() - start).as_secs_f64();
                    let added = das.custody.refresh_from_lookups(4).await;
                    log.lock()
                        .push((i, r0, (Instant::now() - start).as_secs_f64(), added));
                    das.ensure_custody(d, Instant::now() + Duration::from_secs(60))
                        .await;
                }));
            }
        }
        if now >= next_sample {
            next_sample += Duration::from_secs(args.sample_every);
            sample_round += 1;
            let round = sample_round;
            let samplers: Vec<(usize, Arc<DasNode>)> = net
                .live()
                .into_iter()
                .map(|i| (i, Arc::clone(&net.nodes[i])))
                .collect();
            let segment = net.feed.get(d).unwrap();
            sample_tasks.push(tokio::spawn(async move {
                join_all(samplers.into_iter().map(|(i, das)| {
                    let segment = segment.clone();
                    async move {
                        let r = das.sample_segment(&segment).await;
                        (i, r, t, round)
                    }
                }))
                .await
            }));
        }

        // Live holders per row.
        let live = net.live();
        let peers: Vec<PeerId> = live.iter().map(|&i| net.nodes[i].id()).collect();
        let mut below = 0;
        let mut zero = 0;
        let mut min = usize::MAX;
        let mut sum = 0;
        let mut true_complete = 0;
        for r in 0..=u8::MAX {
            let h = holders(&net, d, r, &live);
            min = min.min(h);
            sum += h;
            if h == 0 {
                zero += 1;
            }
            let key = net.writer.custody.key(d, RowIndex(r));
            let truth = sc_das::custody::closest(&key, peers.iter().copied(), r_c);
            if truth.iter().all(|p| {
                live.iter().any(|&i| {
                    net.nodes[i].id() == *p && net.nodes[i].store.contains(&(d, RowIndex(r)))
                })
            }) {
                true_complete += 1;
            }
            if h < r_c {
                below += 1;
                let entry = dips.entry(r).or_insert((t, h));
                entry.1 = entry.1.min(h);
            } else if let Some((s, m)) = dips.remove(&r) {
                episodes.push((r, s, t, m));
            }
        }
        let _ = writeln!(
            timeline,
            "{t:.1},{},{below},{zero},{min},{:.2},{true_complete}",
            live.len(),
            sum as f64 / 256.0
        );
        if now - last_log >= Duration::from_secs(30) {
            last_log = now;
            println!(
                "t = {t:.0} s: {} live, {left} left, {joined} joined; rows below r_c {below}, without holder {zero}; rows whose true r_c closest all hold them {true_complete}",
                live.len()
            );
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let churn_end = args.churn_secs as f64;
    // Let repairs and sampling finish, then record open dips.
    for task in tasks {
        let _ = task.await;
    }
    let mut reports = Vec::new();
    for task in sample_tasks {
        reports.extend(task.await.unwrap());
    }
    let t_end = start.elapsed().as_secs_f64();
    let live = net.live();
    for (r, (s, m)) in &dips {
        if holders(&net, d, *r, &live) >= r_c {
            episodes.push((*r, *s, t_end, *m));
        }
    }
    let open = dips
        .keys()
        .filter(|&&r| holders(&net, d, r, &live) < r_c)
        .count();
    // A sampler that left before its verdict has no verdict.
    let left_during = |i: &usize, t: f64, r: &SamplingReport| {
        left_at
            .get(i)
            .is_some_and(|&l| l <= t + r.elapsed.as_secs_f64())
    };
    for (i, r, t, round) in &reports {
        let _ = writeln!(
            sampling_csv,
            "{round},{t:.1},{i},{},{},{},{},{:.1},{:.1},{},{},{},{},{},{},{},{:.0}",
            left_during(i, *t, r),
            r.available(),
            r.samples_ok,
            r.custody_held,
            r.samples_time.as_secs_f64() * 1e3,
            r.elapsed.as_secs_f64() * 1e3,
            r.requests,
            r.failed_requests,
            r.timeouts,
            r.retries,
            r.relookups,
            r.custody_missing,
            r.custody_pulled,
            r.max_lookup_wait.as_secs_f64() * 1e3
        );
    }
    let mut episodes_csv = String::from("row,start_s,end_s,duration_s,min_holders\n");
    for (r, s, e, m) in &episodes {
        let _ = writeln!(episodes_csv, "{r},{s:.1},{e:.1},{:.1},{m}", e - s);
    }
    let records = take_request_logs(&net.nodes);
    out.file(
        "churn-requests-failed.csv",
        &request_csv(&records, &net.nodes, start, &left_at, &joined_at, true),
    );
    let mut refresh_csv = String::from("node,start_s,end_s,duration_s,skipped,topics_added\n");
    for (i, a, b, added) in refresh_log.lock().iter() {
        let _ = writeln!(
            refresh_csv,
            "{i},{a:.1},{b:.1},{:.1},{},{}",
            b - a,
            added.is_none(),
            added.unwrap_or(0)
        );
    }
    out.file("churn-refreshes.csv", &refresh_csv);
    out.file("churn-timeline.csv", &timeline);
    out.file("churn-sampling.csv", &sampling_csv);
    out.file("churn-episodes.csv", &episodes_csv);

    out.line(&format!(
        "\n## Churn: one node leaves and one joins every {} s for {} s ({left} left, {joined} joined, {} live at the end); custody refreshed from lookups every {} s\n",
        args.churn_interval,
        args.churn_secs,
        live.len(),
        args.refresh_secs
    ));
    let durations: Vec<f64> = episodes.iter().map(|(_, s, e, _)| e - s).collect();
    let (_, d50, _, d90, dmax) = stats(durations.clone());
    let min_seen = episodes.iter().map(|e| e.3).min().unwrap_or(r_c);
    out.line(&format!(
        "- rows that fell below r_c = 4 live holders: {} episodes; time to get back to 4: median {d50:.1} / p90 {d90:.1} / max {dmax:.1} s; fewest live holders seen {min_seen}; still below 4 at the end: {open}",
        episodes.len()
    ));
    let pulled: u64 = net
        .nodes
        .iter()
        .map(|n| n.metrics.snapshot().custody_pulled)
        .sum();
    let rejected: u64 = net
        .nodes
        .iter()
        .map(|n| n.metrics.snapshot().rows_rejected)
        .sum();
    out.line(&format!(
        "- rows pulled by nodes that came to custody them: {pulled}; rejected {rejected}; churn ran {churn_end:.0} s (then refreshes and sampling without churn for {} s), repairs and sampling finished at {t_end:.0} s",
        tail.as_secs()
    ));
    out.line(&format!(
        "- holders per row at the end (live nodes): {:?}",
        holder_hist(&net, d)
    ));
    let rounds: BTreeMap<usize, Vec<(usize, SamplingReport)>> =
        reports
            .iter()
            .fold(BTreeMap::new(), |mut m, (i, r, t, round)| {
                if !left_during(i, *t, r) {
                    m.entry(*round).or_default().push((*i, r.clone()));
                }
                m
            });
    for (round, rs) in &rounds {
        let samples_ok = rs.iter().filter(|(_, r)| r.samples_ok).count();
        let custody = rs.iter().filter(|(_, r)| !r.custody_held).count();
        out.line(&format!(
            "- sampling round {round} (samplers that stayed until their verdict): {}; all samples verified {samples_ok}, custody rows missing at the verdict {custody}",
            summarize(rs)
        ));
    }
    out.line("\n### Sample requests by outcome (target departed: it left before the request)\n");
    out.line(&request_summary(&records, &net.nodes, start, &left_at));
    let refreshes = refresh_log.lock();
    let run: Vec<f64> = refreshes
        .iter()
        .filter(|r| r.3.is_some())
        .map(|(_, a, b, _)| b - a)
        .collect();
    let ran = run.len();
    let (_, r50, _, r90, rmax) = stats(run);
    out.line(&format!(
        "- custody refreshes (256 lookups each, 4 at a time): {ran} run, {} skipped (the node's previous refresh still running); duration median {r50:.1} / p90 {r90:.1} / max {rmax:.1} s",
        refreshes.len() - ran
    ));
    let summary = std::mem::take(&mut out.summary);
    out.file("summary.md", &summary);
}

// ---------------------------------------------------------------------------------------------
// Selective custodians.

/// Put rows into the stores of their self-assigned custodians that pass `filter`.
/// Put rows into the stores of their self-assigned custodians that pass `filter`, with the
/// row extensions a custodian's check would have left in its cache (computed once, shared).
fn seed_filtered(
    net: &Net,
    d: DataIndex,
    seg: &SegmentData,
    extended: &[Arc<ExtendedRow>],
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

/// The 256 extended rows of a segment (one FFT each, on all cores).
fn extend_all(seg: &SegmentData) -> Vec<Arc<ExtendedRow>> {
    let setup = DasSetup::get();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: parking_lot::Mutex<Vec<Option<Arc<ExtendedRow>>>> =
        parking_lot::Mutex::new(vec![None; ROWS]);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= ROWS {
                        break;
                    }
                    let chunks = seg.rows[i].record.as_chunks::<32>().0;
                    let row = Row::from_chunks(&setup, chunks).expect("valid record");
                    out.lock()[i] = Some(Arc::new(row.extend(&setup)));
                }
            });
        }
    });
    out.into_inner()
        .into_iter()
        .map(|e| e.expect("all rows"))
        .collect()
}

async fn selective(args: Args, segments: Vec<SegmentData>, mut out: Out) {
    let cpu = Arc::new(Semaphore::new(args.cpu));
    let net = network(&args, &cpu, &mut out).await;
    let n = net.nodes.len();
    let reconstructor = client_node(
        &net,
        DasConfig {
            extended_cache_rows: 16,
            ..config(&cpu)
        },
    )
    .await;
    reconstructor.set_reconstructor(true);
    let mut rng = StdRng::seed_from_u64(args.seed + 5);
    let mut nodes_csv = String::from(
        "trial,era,beta,mode,data_index,node,role,custodian_of_withheld,available,samples_ok,custody_held,verdict_ms,failed_rows,failed_rows_captured,requests,failed_requests,fallbacks\n",
    );
    let mut segments_csv = String::from(
        "trial,era,beta,mode,data_index,adversaries,captured_rows,rows_with_adversary,withheld_rows,withheld_captured,honest,favoured,available_favoured,available_unfavoured,available_honest,convinced_fraction,split,samples_ok_favoured,samples_ok_unfavoured,verdict_median_available_ms,verdict_median_unavailable_ms\n",
    );
    let seg = &segments[0];
    let extended = extend_all(seg);
    let mut trial = 0usize;
    for era in 0..args.eras as u64 {
        let params = EraParams {
            era: era + 1,
            strata: 1,
        };
        assign(&net, params).await;
        reconstructor.custody.assign(params).await;
        join_all(net.nodes.iter().map(|n| n.custody.lookup_all(4))).await;
        for n in &net.nodes {
            n.custody.end_overlap();
        }
        // Two data indices per trial (the same custody with S_e = 1, independent samples).
        let indices = [DataIndex(10 * era), DataIndex(10 * era + 1)];
        for &beta in &args.betas {
            let mut order: Vec<usize> = (0..n).collect();
            order.shuffle(&mut rng);
            let count = ((beta * n as f64).round() as usize).clamp(1, n - 2);
            if args.force_captured > 0 {
                // Place adversaries on all custodians of `--force-captured` rows' custodian
                // sets (as a Sybil attack near custody keys would), then fill up at random.
                let mut rows: Vec<u8> = (0..=u8::MAX).collect();
                rows.shuffle(&mut rng);
                let mut forced: Vec<usize> = Vec::new();
                let mut sets = 0;
                for r in rows {
                    if sets == args.force_captured {
                        break;
                    }
                    let set: Vec<usize> = (0..n)
                        .filter(|&i| net.nodes[i].custody.is_custodian(indices[0], RowIndex(r)))
                        .collect();
                    if set.iter().all(|i| forced.contains(i)) {
                        continue;
                    }
                    if forced.len() + set.iter().filter(|i| !forced.contains(i)).count() > count {
                        break;
                    }
                    for i in set {
                        if !forced.contains(&i) {
                            forced.push(i);
                        }
                    }
                    sets += 1;
                }
                order.retain(|i| !forced.contains(i));
                forced.extend(order);
                order = forced;
            }
            let adversaries: HashSet<usize> = order[..count].iter().copied().collect();
            let mut honest: Vec<usize> = order[count..].to_vec();
            honest.sort();
            let mut shuffled = honest.clone();
            shuffled.shuffle(&mut rng);
            let favoured: HashSet<usize> = shuffled[..honest.len() / 2].iter().copied().collect();
            let adversary_peers: Arc<HashSet<PeerId>> =
                Arc::new(adversaries.iter().map(|&i| net.nodes[i].id()).collect());
            let served_peers: Arc<HashSet<PeerId>> = Arc::new(
                adversaries
                    .iter()
                    .chain(favoured.iter())
                    .map(|&i| net.nodes[i].id())
                    .collect(),
            );
            // Rows by adversarial custodians among their self-assigned custodians.
            let adversarial_custodians: Vec<(u8, usize, usize)> = (0..=u8::MAX)
                .map(|r| {
                    let custodians: Vec<usize> = (0..n)
                        .filter(|&i| net.nodes[i].custody.is_custodian(indices[0], RowIndex(r)))
                        .collect();
                    let adv = custodians
                        .iter()
                        .filter(|i| adversaries.contains(i))
                        .count();
                    (r, adv, custodians.len())
                })
                .collect();
            let captured: HashSet<u8> = adversarial_custodians
                .iter()
                .filter(|(_, a, c)| *a == *c && *c > 0)
                .map(|(r, _, _)| *r)
                .collect();
            let mut adv_hist = BTreeMap::new();
            let mut sets = HashSet::new();
            for (r, a, c) in &adversarial_custodians {
                *adv_hist.entry((*a, *c)).or_insert(0usize) += 1;
                let set: Vec<usize> = (0..n)
                    .filter(|&i| net.nodes[i].custody.is_custodian(indices[0], RowIndex(*r)))
                    .collect();
                sets.insert(set);
            }
            println!(
                "era {} β {beta}: rows by (adversarial custodians, custodians) {adv_hist:?}; {} distinct custodian sets",
                params.era,
                sets.len()
            );
            out.line(&format!(
                "\nera {} β {beta}: rows by (adversarial custodians, custodians) {adv_hist:?}; {} distinct custodian sets over 256 rows\n",
                params.era,
                sets.len()
            ));
            out.line("| era | β | mode | segment | captured rows (all 4 adversarial) | honest available: favoured / unfavoured / all | convinced | split | all samples verified (ignoring own custody): favoured / unfavoured |");
            out.line("|---|---|---|---|---|---|---|---|---|");
            let with_adversary = adversarial_custodians
                .iter()
                .filter(|(_, a, _)| *a > 0)
                .count();
            for mode in &args.modes {
                trial += 1;
                // Fresh custody for this trial.
                for node in net.nodes.iter().chain([&reconstructor]) {
                    node.store.clear();
                    node.manifests.clear();
                    node.set_policy(ServePolicy::default());
                    node.set_reconstructors(Vec::new());
                }
                // The colluding writer of mode B gives 129 rows, chosen among those with the
                // most adversarial custodians, only to adversarial custodians.
                let withheld: HashSet<u8> = if mode == "B" {
                    let mut by_adv = adversarial_custodians.clone();
                    by_adv.shuffle(&mut rng);
                    by_adv.sort_by_key(|(_, a, c)| std::cmp::Reverse((*a * 1000) / (*c).max(1)));
                    by_adv.iter().take(129).map(|(r, _, _)| *r).collect()
                } else {
                    HashSet::new()
                };
                let open: Vec<u8> = (0..=u8::MAX).filter(|r| !withheld.contains(r)).collect();
                let closed: Vec<u8> = withheld.iter().copied().collect();
                for &d in &indices {
                    net.feed.announce(seg.announcement(d));
                    seed_filtered(&net, d, seg, &extended, &open, |_| true);
                    seed_filtered(&net, d, seg, &extended, &closed, |i| {
                        adversaries.contains(&i)
                    });
                }
                for &i in &adversaries {
                    net.nodes[i].set_policy(ServePolicy {
                        samples_to: Some(Arc::clone(&served_peers)),
                        rows_to: Some(Arc::clone(&adversary_peers)),
                    });
                }
                if mode == "AR" {
                    // An honest reconstructor collects what it can (adversaries refuse it),
                    // recovers the rest from at least 128 rows, and serves as the fallback.
                    for &d in &indices {
                        let collect_start = Instant::now();
                        let collected = reconstructor
                            .collect_segment(d, Instant::now() + Duration::from_secs(10))
                            .await;
                        let report = reconstructor.reconstruct_segment(d, args.cpu).await;
                        println!(
                            "era {} β {beta} segment {d}: reconstructor collected {} rows, recovered {} (complete {}) in {:.0} s",
                            params.era,
                            collected.pulled,
                            report.recovered,
                            report.complete,
                            collect_start.elapsed().as_secs_f64()
                        );
                    }
                    for &i in &honest {
                        net.nodes[i].set_reconstructors(vec![reconstructor.id()]);
                    }
                }
                let custodian_of_withheld: HashSet<usize> = honest
                    .iter()
                    .copied()
                    .filter(|&i| {
                        withheld
                            .iter()
                            .any(|&r| net.nodes[i].custody.is_custodian(indices[0], RowIndex(r)))
                    })
                    .collect();
                // Every honest node samples both segments at once.
                let net_ref = &net;
                let jobs = honest.iter().flat_map(|&i| {
                    indices.iter().map(move |&d| async move {
                        let segment = net_ref.feed.get(d).unwrap();
                        (i, net_ref.nodes[i].sample_segment(&segment).await)
                    })
                });
                let reports: Vec<(usize, SamplingReport)> = join_all(jobs).await;
                for &d in &indices {
                    let rs: Vec<&(usize, SamplingReport)> =
                        reports.iter().filter(|(_, r)| r.data_index == d).collect();
                    let available_favoured = rs
                        .iter()
                        .filter(|(i, r)| favoured.contains(i) && r.available())
                        .count();
                    let available = rs.iter().filter(|(_, r)| r.available()).count();
                    let available_unfavoured = available - available_favoured;
                    let convinced = available as f64 / rs.len() as f64;
                    let split = available > 0 && available < rs.len();
                    let samples_ok_favoured = rs
                        .iter()
                        .filter(|(i, r)| favoured.contains(i) && r.samples_ok)
                        .count();
                    let samples_ok_unfavoured =
                        rs.iter().filter(|(_, r)| r.samples_ok).count() - samples_ok_favoured;
                    let withheld_captured = withheld.intersection(&captured).count();
                    let (_, va, _, _, _) = stats(
                        rs.iter()
                            .filter(|(_, r)| r.available())
                            .map(|(_, r)| r.elapsed.as_secs_f64() * 1e3)
                            .collect(),
                    );
                    let (_, vu, _, _, _) = stats(
                        rs.iter()
                            .filter(|(_, r)| !r.available())
                            .map(|(_, r)| r.elapsed.as_secs_f64() * 1e3)
                            .collect(),
                    );
                    let _ = writeln!(
                        segments_csv,
                        "{trial},{},{beta},{mode},{d},{count},{},{with_adversary},{},{withheld_captured},{},{},{available_favoured},{available_unfavoured},{available},{convinced:.4},{split},{samples_ok_favoured},{samples_ok_unfavoured},{va:.0},{vu:.0}",
                        params.era,
                        captured.len(),
                        withheld.len(),
                        rs.len(),
                        favoured.len(),
                    );
                    out.line(&format!(
                        "| {} | {beta} | {mode} | {d} | {} | {available_favoured} / {available_unfavoured} / {available} of {} | {:.0}% | {split} | {samples_ok_favoured} / {samples_ok_unfavoured} |",
                        params.era,
                        captured.len(),
                        rs.len(),
                        100.0 * convinced
                    ));
                    for (i, r) in rs {
                        let role = if favoured.contains(i) {
                            "favoured"
                        } else {
                            "unfavoured"
                        };
                        let failed_captured = r
                            .failed_rows
                            .iter()
                            .filter(|row| captured.contains(&row.0))
                            .count();
                        let _ = writeln!(
                            nodes_csv,
                            "{trial},{},{beta},{mode},{d},{i},{role},{},{},{},{},{:.0},{},{failed_captured},{},{},{}",
                            params.era,
                            custodian_of_withheld.contains(i),
                            r.available(),
                            r.samples_ok,
                            r.custody_held,
                            r.elapsed.as_secs_f64() * 1e3,
                            r.failed_rows.len(),
                            r.requests,
                            r.failed_requests,
                            r.fallbacks
                        );
                    }
                }
                out.file("selective-nodes.csv", &nodes_csv);
                out.file("selective-segments.csv", &segments_csv);
                let refused: u64 = adversaries
                    .iter()
                    .map(|&i| net.nodes[i].metrics.samples_refused.load(Ordering::Relaxed))
                    .sum();
                println!("trial {trial}: adversaries refused {refused} sample requests so far");
            }
            for &d in &indices {
                net.feed.remove(d);
            }
        }
    }
    for node in net.nodes.iter().chain([&reconstructor]) {
        node.store.clear();
    }
    let summary = std::mem::take(&mut out.summary);
    out.file("summary.md", &summary);
}
