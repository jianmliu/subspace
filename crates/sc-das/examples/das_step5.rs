//! PoC-4 step 5: reconstructor discovery, a re-sampling budget, and a confirmed trigger (b), on
//! the in-process test network of step 4.
//!
//! ```text
//! cargo run --release -p sc-das --example das_step5 -- --nodes 64 --runs A1,A2,AF1 \
//!     --out aip/aip-7-analysis/das_testnet/step5/heal
//! ```
//!
//! Unlike step 4, the harness does **not** tell nodes the reconstructors: reconstructors announce
//! themselves to the registry (`sc_das::discovery`), and every node finds them there
//! (`--harness-reconstructors` restores step 4's list). Adversaries also hide reconstructors
//! when they are registry nodes.
//!
//! Runs (`--runs`, each `<mode><reconstructors>`):
//! - `A1`, `A2`, `AF1`, `H1`: as in step 4 (selective serving; `AF`: the adversaries also serve the
//!   reconstructors' own samples, so only trigger (b) can start them; `H`: honest network).
//! - `SY1`, `SN1`: honest network, and two Sybil clients ask the reconstructor every
//!   `--sybil-every` seconds for one sample of each of `--sybil-rows` random rows, from the
//!   verdict point for `--sybil-secs`. `SY`: trigger (b) with the confirmation; `SN`: without it
//!   (step 4's rule).
//! - `M2`, `MN2`: `--many` unrecoverable segments (a colluding writer gave 129 rows of each only
//!   to adversarial custodians; all-zero data, so they cost no memory) and one recoverable
//!   segment (the real one, served selectively as in `A`), announced `--stagger` seconds apart
//!   with the recoverable one first; each marked `Live` 30 s after its announcement. `M`: with
//!   the re-sampling budget (`--budget-segments`, `--budget-rpm`); `MN`: without it. Fixed
//!   observation window `--many-window` after the last `mark_live`.
//!
//! Reconstructors are Kademlia clients with their own CPU permits (`--recon-cpu`, default 2).
//!
//! Step 6 runs (same harness, `--out .../step6/...`):
//! - `RF<k>`, `RFO<k>`: as `A`, and `--fakes` clients announce themselves as reconstructors every
//!   `--fake-every` seconds, starting `--fake-head` seconds before the trial, and hold nothing.
//!   `--fake-keys` of them have eligible farmer keys (an attacker with that many farmers).
//!   `RF`: with admission (signed announcements, one entry per key, no push-out);
//!   `RFO`: step 5's registry (anyone, oldest dropped).
//! - `AI<k>`, `AIO<k>`: as `A` with `k` ≥ 2, and reconstructor 2 is inert (announced, never
//!   starts). `AI`: with notices (the split counts only reconstructors that said they started);
//!   `AIO`: without (step 5: the cover check).
//! - `MR<k>`, `MF<k>`: as `M`, with notices (`MR`), and also with the first-round budget
//!   (`MF`, `--first-segments`). `M` and `MN` run without either, as in step 5.
//!
//! Unless a mode says otherwise, step 6's defaults are on: admission (the active reconstructors
//! hold eligible keys), notices, and the first-round budget.

mod common;

use common::*;
use futures::future::join_all;
use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use rand::{RngExt, SeedableRng};
use sc_das::availability::SegmentStatus;
use sc_das::metrics::MetricsSnapshot;
use sc_das::node::ServePolicy;
use sc_das::store::StoredRow;
use sc_das::testing::{start_node_with, zero_segment};
use sc_das::{DasConfig, DasNode, EraParams, ReconstructPolicy, ResampleBudget};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use subspace_core_primitives::pieces::RecordCommitment;
use subspace_das::row::Row;
use subspace_das::{DasSetup, DataIndex, ROWS, RowIndex};
use subspace_networking::libp2p::identity::Keypair;
use subspace_networking::libp2p::{Multiaddr, PeerId};
use subspace_networking::protocols::request_response::handlers::das::DasSampleRequest;
use tokio::sync::Semaphore;

struct Args {
    nodes: usize,
    cpu: usize,
    recon_cpu: usize,
    cache: PathBuf,
    out: PathBuf,
    seed: u64,
    max_connections: Option<u32>,
    beta: f64,
    eras: usize,
    runs: Vec<String>,
    force_captured: usize,
    live_after: u64,
    window: u64,
    harness_reconstructors: bool,
    sybil_rows: usize,
    sybil_every: u64,
    sybil_secs: u64,
    many: usize,
    stagger: u64,
    many_window: u64,
    budget_segments: usize,
    budget_rpm: u64,
    fakes: usize,
    fake_every: u64,
    fake_keys: usize,
    fake_head: u64,
    first_segments: usize,
}

fn parse_args() -> Args {
    let mut args = Args {
        nodes: 64,
        cpu: 3,
        recon_cpu: 2,
        cache: PathBuf::from("target/das_testnet_cache"),
        out: PathBuf::from("das_step5_out"),
        seed: 3,
        max_connections: None,
        beta: 0.25,
        eras: 1,
        runs: ["A2", "AF1", "SY1", "SN1"].map(String::from).to_vec(),
        force_captured: 2,
        live_after: 30,
        window: 600,
        harness_reconstructors: false,
        sybil_rows: 4,
        sybil_every: 10,
        sybil_secs: 120,
        many: 12,
        stagger: 3,
        many_window: 480,
        budget_segments: ResampleBudget::default().max_segments,
        budget_rpm: ResampleBudget::default().requests_per_minute,
        fakes: 40,
        fake_every: 5,
        fake_keys: 2,
        fake_head: 15,
        first_segments: ResampleBudget::default().first_segments,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        if a == "--harness-reconstructors" {
            args.harness_reconstructors = true;
            continue;
        }
        let mut v = || it.next().expect("option needs a value");
        match a.as_str() {
            "--nodes" => args.nodes = v().parse().unwrap(),
            "--cpu" => args.cpu = v().parse().unwrap(),
            "--recon-cpu" => args.recon_cpu = v().parse().unwrap(),
            "--cache" => args.cache = PathBuf::from(v()),
            "--out" => args.out = PathBuf::from(v()),
            "--seed" => args.seed = v().parse().unwrap(),
            "--max-connections" => args.max_connections = Some(v().parse().unwrap()),
            "--beta" => args.beta = v().parse().unwrap(),
            "--eras" => args.eras = v().parse().unwrap(),
            "--runs" => args.runs = v().split(',').map(String::from).collect(),
            "--force-captured" => args.force_captured = v().parse().unwrap(),
            "--live-after" => args.live_after = v().parse().unwrap(),
            "--window" => args.window = v().parse().unwrap(),
            "--sybil-rows" => args.sybil_rows = v().parse().unwrap(),
            "--sybil-every" => args.sybil_every = v().parse().unwrap(),
            "--sybil-secs" => args.sybil_secs = v().parse().unwrap(),
            "--many" => args.many = v().parse().unwrap(),
            "--stagger" => args.stagger = v().parse().unwrap(),
            "--many-window" => args.many_window = v().parse().unwrap(),
            "--budget-segments" => args.budget_segments = v().parse().unwrap(),
            "--budget-rpm" => args.budget_rpm = v().parse().unwrap(),
            "--fakes" => args.fakes = v().parse().unwrap(),
            "--fake-every" => args.fake_every = v().parse().unwrap(),
            "--fake-keys" => args.fake_keys = v().parse().unwrap(),
            "--fake-head" => args.fake_head = v().parse().unwrap(),
            "--first-segments" => args.first_segments = v().parse().unwrap(),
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
    let segment = prepare_segment(&setup, &args.cache, 0, &mut log);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(std::thread::available_parallelism().map_or(1, |n| n.get()))
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(run(args, segment, out));
}

fn verify_cpu(cpu: &Arc<Semaphore>) -> Arc<Semaphore> {
    static VERIFY: std::sync::OnceLock<Arc<Semaphore>> = std::sync::OnceLock::new();
    Arc::clone(VERIFY.get_or_init(|| Arc::new(Semaphore::new(cpu.available_permits().max(1)))))
}

fn config(cpu: &Arc<Semaphore>) -> DasConfig {
    DasConfig {
        cpu: Arc::clone(cpu),
        verify_cpu: Some(verify_cpu(cpu)),
        // Room for the cached extensions of several segments (the zero segments share one).
        extended_cache_rows: 256,
        handover_overlap: Duration::from_secs(1800),
        ..DasConfig::default()
    }
}

/// A reconstructor: a Kademlia client with its own CPU permits.
async fn reconstructor(net: &Net, base: &DasConfig, permits: usize) -> (Arc<DasNode>, Multiaddr) {
    let config = DasConfig {
        cpu: Arc::new(Semaphore::new(permits)),
        extended_cache_rows: 64,
        reconstruct: ReconstructPolicy {
            threads: permits,
            ..ReconstructPolicy::default()
        },
        ..base.clone()
    };
    let das = DasNode::new(DasSetup::get(), config, Arc::clone(&net.feed));
    let (address, _) = start_node_with(
        &das,
        net.addresses[..3].to_vec(),
        false,
        net.max_connections,
    )
    .await;
    let _ = das.node().bootstrap().await;
    das.set_reconstructor(true);
    (das, address)
}

/// A client that only sends requests (a Sybil).
async fn client(net: &Net, base: &DasConfig) -> Arc<DasNode> {
    let das = DasNode::new(DasSetup::get(), base.clone(), Arc::clone(&net.feed));
    start_node_with(
        &das,
        net.addresses[..3].to_vec(),
        false,
        net.max_connections,
    )
    .await;
    let _ = das.node().bootstrap().await;
    das
}

fn custodians_of(net: &Net, d: DataIndex, r: u8) -> Vec<usize> {
    (0..net.nodes.len())
        .filter(|&i| net.nodes[i].custody.is_custodian(d, RowIndex(r)))
        .collect()
}

/// Adversaries: all custodians of `force` rows' custodian sets, then random up to `count`.
fn place_adversaries(
    net: &Net,
    d: DataIndex,
    count: usize,
    force: usize,
    rng: &mut StdRng,
) -> HashSet<usize> {
    let n = net.nodes.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.shuffle(rng);
    if force > 0 {
        let mut rows: Vec<u8> = (0..=u8::MAX).collect();
        rows.shuffle(rng);
        let mut forced: Vec<usize> = Vec::new();
        let mut sets = 0;
        for r in rows {
            if sets == force {
                break;
            }
            let set = custodians_of(net, d, r);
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
    order[..count].iter().copied().collect()
}

fn ms(t: Option<Instant>, from: Instant) -> String {
    t.map_or(String::new(), |t| {
        format!(
            "{:.0}",
            t.saturating_duration_since(from).as_secs_f64() * 1e3
        )
    })
}

/// The all-zero segment as `SegmentData`, with one shared row and extension.
fn zero_data(setup: &DasSetup) -> (SegmentData, Vec<Arc<subspace_das::row::ExtendedRow>>) {
    let (announcement, rows) = zero_segment(setup, DataIndex(0));
    let row: StoredRow = rows[0].clone();
    let chunks = row.record.as_chunks::<32>().0;
    let ext = Arc::new(
        Row::from_chunks(setup, chunks)
            .expect("zero record")
            .extend(setup),
    );
    (
        SegmentData {
            commitment: announcement.segment_commitment,
            commitments: vec![RecordCommitment::from(sc_das::testing::G1_IDENTITY); ROWS],
            rows: vec![row; ROWS],
        },
        vec![ext; ROWS],
    )
}

/// Polls until every node in `nodes` knows all of `expected` as reconstructors of `d`, or
/// `limit` passes; returns per node the time from `from`.
async fn time_to_know(
    nodes: Vec<Arc<DasNode>>,
    expected: Vec<PeerId>,
    d: DataIndex,
    from: Instant,
    limit: Duration,
) -> Vec<Option<Duration>> {
    let mut known: Vec<Option<Duration>> = vec![None; nodes.len()];
    while from.elapsed() < limit && known.iter().any(|k| k.is_none()) {
        for (i, n) in nodes.iter().enumerate() {
            if known[i].is_none() {
                let me = n.id();
                let have = n.reconstructors_for(d);
                if expected.iter().all(|p| *p == me || have.contains(p)) {
                    known[i] = Some(from.elapsed());
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    known
}

struct Ctx {
    net: Net,
    recons: Vec<Arc<DasNode>>,
    recon_addresses: Vec<(PeerId, Multiaddr)>,
    sybils: Vec<Arc<DasNode>>,
    fakes: Vec<Arc<DasNode>>,
    recon_keys: Vec<Keypair>,
    eligible: Arc<HashSet<Vec<u8>>>,
    seg: SegmentData,
    extended: Vec<Arc<subspace_das::row::ExtendedRow>>,
    zero: SegmentData,
    zero_ext: Vec<Arc<subspace_das::row::ExtendedRow>>,
}

#[derive(Default)]
struct Csvs {
    trials: String,
    nodes: String,
    timeline: String,
    discovery: String,
    load: String,
    step6: String,
}

/// Step 6's per-trial counters (`step6.csv`).
#[allow(clippy::too_many_arguments)]
fn step6_line(
    csv: &mut Csvs,
    trial: usize,
    run_name: &str,
    mode: &str,
    k: usize,
    captured: usize,
    heal_all_s: Option<f64>,
    available_end: usize,
    convinced_first: usize,
    honest_nodes: &[Arc<DasNode>],
    honest_delta: &[MetricsSnapshot],
    active: &[Arc<DasNode>],
    recon_delta: &[MetricsSnapshot],
    d: DataIndex,
    fakes: &[Arc<DasNode>],
    fake_delta: &[MetricsSnapshot],
    all_delta: &[MetricsSnapshot],
    live: Instant,
) {
    let recon = |f: &dyn Fn(&SegmentStatus, &MetricsSnapshot) -> String| {
        active
            .iter()
            .zip(recon_delta)
            .map(|(r, m)| f(&r.segment_status(d).unwrap_or_default(), m))
            .collect::<Vec<_>>()
            .join(";")
    };
    let fake_ids: HashSet<PeerId> = fakes.iter().map(|f| f.id()).collect();
    let active_ids: Vec<PeerId> = active.iter().map(|r| r.id()).collect();
    let mut fakes_known: Vec<usize> = honest_nodes
        .iter()
        .map(|n| {
            n.reconstructors_for(d)
                .iter()
                .filter(|p| fake_ids.contains(p))
                .count()
        })
        .collect();
    fakes_known.sort();
    let know_all_recons = honest_nodes
        .iter()
        .filter(|n| {
            let have = n.reconstructors_for(d);
            active_ids.iter().all(|p| have.contains(p))
        })
        .count();
    let sum = |f: &dyn Fn(&MetricsSnapshot) -> u64, v: &[MetricsSnapshot]| -> u64 {
        v.iter().map(f).sum()
    };
    let _ = writeln!(
        csv.step6,
        "{trial},{run_name},{mode},{k},{captured},{},{available_end},{},{convinced_first},{},{},{},{},{},{},{},{},{},{},{},{},{},{know_all_recons},{},{}",
        heal_all_s.map_or(String::new(), |h| format!("{:.0}", h * 1e3)),
        honest_nodes.len(),
        recon(&|s, _| s.reconstruction.recovered.len().to_string()),
        recon(&|s, _| s.reconstruction.covered.len().to_string()),
        recon(&|s, _| s.reconstruction.left_to_others.to_string()),
        recon(&|s, _| ms(s.reconstruction.done_at, live)),
        recon(&|_, m| m.notices_sent.to_string()),
        recon(&|_, m| m.started_received.to_string()),
        recon(&|_, m| format!("{:.0}", m.proof_set_micros as f64 / 1e6)),
        sum(&|m| m.recovered_received, honest_delta),
        sum(&|m| m.fallback_hits, honest_delta),
        sum(&|m| m.sample_fallbacks, honest_delta),
        sum(&|m| m.sample_requests_served, fake_delta),
        fakes_known.get(fakes_known.len() / 2).copied().unwrap_or(0),
        fakes_known.last().copied().unwrap_or(0),
        sum(&|m| m.registry_refused, all_delta),
        sum(&|m| m.first_deferred, honest_delta),
    );
}

async fn run(args: Args, seg: SegmentData, mut out: Out) {
    let cpu = Arc::new(Semaphore::new(args.cpu));
    let base = config(&cpu);
    let start = Instant::now();
    let net = start_net(
        args.nodes,
        args.seed,
        base.clone(),
        true,
        args.max_connections,
    )
    .await;
    let n = net.nodes.len();
    let max_recons = args
        .runs
        .iter()
        .map(|r| {
            r.trim_start_matches(|c: char| c.is_alphabetic())
                .parse::<usize>()
                .unwrap()
        })
        .max()
        .unwrap_or(0);
    let mut recons = Vec::new();
    let mut recon_addresses = Vec::new();
    for _ in 0..max_recons {
        let (r, address) = reconstructor(&net, &base, args.recon_cpu).await;
        recon_addresses.push((r.id(), address));
        recons.push(r);
    }
    let mut sybils = Vec::new();
    if args.runs.iter().any(|r| r.starts_with('S')) {
        for _ in 0..2 {
            sybils.push(client(&net, &base).await);
        }
    }
    let mut fakes = Vec::new();
    if args.runs.iter().any(|r| r.starts_with("RF")) {
        for _ in 0..args.fakes {
            fakes.push(client(&net, &base).await);
        }
    }
    // Farmer keys: one per reconstructor, and `--fake-keys` held by fakes; all eligible.
    let recon_keys: Vec<Keypair> = (0..max_recons)
        .map(|_| Keypair::generate_ed25519())
        .collect();
    let mut eligible: HashSet<Vec<u8>> = recon_keys
        .iter()
        .map(|k| k.public().encode_protobuf())
        .collect();
    for f in fakes.iter().take(args.fake_keys) {
        let key = Keypair::generate_ed25519();
        eligible.insert(key.public().encode_protobuf());
        f.set_farmer_key(Some(key));
    }
    let eligible = Arc::new(eligible);
    out.line(&format!(
        "# PoC-4 step 5: reconstructor discovery, re-sampling budget, confirmed trigger (b)\n\n{n} nodes + writer + {max_recons} reconstructors ({} CPU permits each) + {} Sybil clients, {} shared CPU permits (+ as many for sample checks); network up in {:.1} s. Reconstructors {}.\n",
        args.recon_cpu,
        sybils.len(),
        args.cpu,
        start.elapsed().as_secs_f64(),
        if args.harness_reconstructors {
            "given to every node by the harness"
        } else {
            "found through the registry (discovery)"
        }
    ));
    let extended = extend_all(&seg);
    let (zero, zero_ext) = zero_data(&DasSetup::get());
    let ctx = Ctx {
        net,
        recons,
        recon_addresses,
        sybils,
        fakes,
        recon_keys,
        eligible,
        seg,
        extended,
        zero,
        zero_ext,
    };
    let mut csv = Csvs {
        trials: String::from(
            "trial,era,run,mode,reconstructors,captured_rows,honest,convinced_first,available_end,all_available,heal_all_ms,heal_median_unconvinced_ms,honest_requests_after_verdict,know_all_honest,know_median_ms,know_max_ms,discovery_lookups,discovery_requests,discovery_ms_per_node,registry_announces,registry_queries,recon_trigger,recon_trigger_ms,recon_confirmations,recon_dismissed,recon_confirm_pulled,recon_attempts,recon_held,recon_recovered,recon_done_ms,recon_check_core_s,recon_decode_core_s,recon_fk20_core_s,recon_row_fetches,recon_fallback_misses\n",
        ),
        nodes: String::from(
            "trial,run,node,role,first_verdict_ms,first_available,available_ms,heal_ms,rounds,requests,fallbacks,know_reconstructors_ms\n",
        ),
        timeline: String::from("trial,run,t_since_live_s,honest_available\n"),
        discovery: String::from("trial,run,node,kind,know_ms\n"),
        load: String::from(
            "trial,run,t_s,honest_sample_requests,honest_resample_requests,honest_row_fetches,recoverable_available,unrecoverable_available\n",
        ),
        step6: String::from(
            "trial,run,mode,reconstructors,captured_rows,heal_all_ms,available_end,honest,convinced_first,recon_recovered,recon_covered,recon_left_to_others,recon_done_ms,recon_notices_sent,recon_started_received,recon_fk20_core_s,honest_recovered_notices,honest_fallback_hits,honest_fallback_requests,fake_requests_served,fakes_known_median,fakes_known_max,honest_knowing_all_reconstructors,registry_refused,honest_first_deferred\n",
        ),
    };
    out.line("| trial | run | captured | honest | convinced at verdict | all honest available after `mark_live` | samplers knowing all reconstructors (median / max after start) | discovery per node: lookups / requests | reconstructors: trigger, confirmations (dismissed), attempts, held, recovered, done after verdict | reconstructor CPU (checks / decode / FK20) core-s | honest requests after verdict |");
    out.line("|---|---|---|---|---|---|---|---|---|---|---|");
    let mut rng = StdRng::seed_from_u64(args.seed + 5);
    let mut trial = 0usize;
    for era in 0..args.eras as u64 {
        let params = EraParams {
            era: era + 1,
            strata: 1,
        };
        assign(&ctx.net, params).await;
        for r in ctx
            .recons
            .iter()
            .chain(ctx.sybils.iter())
            .chain(ctx.fakes.iter())
        {
            r.custody.set_params(params);
        }
        join_all(
            ctx.net
                .nodes
                .iter()
                .chain(ctx.recons.iter())
                .map(|n| n.custody.lookup_all(4)),
        )
        .await;
        for node in &ctx.net.nodes {
            node.custody.end_overlap();
        }
        let probe = DataIndex(1000 * (era + 1));
        let count = ((args.beta * n as f64).round() as usize).clamp(1, n - 2);
        let adversaries = place_adversaries(&ctx.net, probe, count, args.force_captured, &mut rng);
        let mut honest: Vec<usize> = (0..n).filter(|i| !adversaries.contains(i)).collect();
        honest.sort();
        let mut shuffled = honest.clone();
        shuffled.shuffle(&mut rng);
        let favoured: HashSet<usize> = shuffled[..honest.len() / 2].iter().copied().collect();
        let captured: HashSet<u8> = (0..=u8::MAX)
            .filter(|&r| {
                let set = custodians_of(&ctx.net, probe, r);
                !set.is_empty() && set.iter().all(|i| adversaries.contains(i))
            })
            .collect();
        println!(
            "era {}: {count} adversaries, {} captured rows",
            params.era,
            captured.len()
        );
        let world = World {
            params,
            adversaries,
            honest,
            favoured,
            captured,
        };
        for run_name in &args.runs {
            trial += 1;
            let mode = run_name.trim_end_matches(|c: char| c.is_ascii_digit());
            let k: usize = run_name[mode.len()..].parse().unwrap();
            if matches!(mode, "M" | "MN" | "MR" | "MF") {
                many_trial(
                    &args, &ctx, &world, trial, run_name, mode, k, &mut csv, &mut out,
                )
                .await;
            } else {
                trial_one(
                    &args, &ctx, &world, trial, run_name, mode, k, &mut csv, &mut out,
                )
                .await;
            }
            out.file("trials.csv", &csv.trials);
            out.file("nodes.csv", &csv.nodes);
            out.file("timeline.csv", &csv.timeline);
            out.file("discovery.csv", &csv.discovery);
            out.file("load.csv", &csv.load);
            out.file("step6.csv", &csv.step6);
            let summary = out.summary.clone();
            out.file("summary.md", &summary);
        }
    }
    for node in ctx.net.nodes.iter().chain(ctx.recons.iter()) {
        node.store.clear();
    }
    let summary = std::mem::take(&mut out.summary);
    out.file("summary.md", &summary);
}

struct World {
    params: EraParams,
    adversaries: HashSet<usize>,
    honest: Vec<usize>,
    favoured: HashSet<usize>,
    captured: HashSet<u8>,
}

/// Reset every node for a trial and set the adversaries' policy (none in `H` and `S`).
fn reset(args: &Args, ctx: &Ctx, world: &World, mode: &str, k: usize) {
    let net = &ctx.net;
    let m_mode = matches!(mode, "M" | "MN" | "MR" | "MF");
    for node in net
        .nodes
        .iter()
        .chain(ctx.recons.iter())
        .chain(ctx.sybils.iter())
        .chain(ctx.fakes.iter())
    {
        node.store.clear();
        node.clear_notices();
        node.set_eligible_farmers((mode != "RFO").then(|| Arc::clone(&ctx.eligible)));
        node.set_notices(!matches!(mode, "AIO" | "M" | "MN"));
        node.set_trigger_enabled(true);
        node.manifests.clear();
        node.set_policy(ServePolicy::default());
        if args.harness_reconstructors {
            node.set_reconstructors_with_addresses(ctx.recon_addresses[..k].to_vec());
        } else {
            node.set_reconstructors(Vec::new());
        }
        node.clear_segment_status();
        node.clear_discovery();
        node.set_confirm_rows(if mode == "SN" {
            0
        } else {
            ReconstructPolicy::default().confirm_rows
        });
        node.set_resample_budget(if mode == "MN" {
            ResampleBudget::unbounded()
        } else {
            ResampleBudget {
                max_segments: args.budget_segments,
                requests_per_minute: args.budget_rpm,
                first_segments: if m_mode && mode != "MF" {
                    0
                } else {
                    args.first_segments
                },
                ..ResampleBudget::default()
            }
        });
    }
    for (r, key) in ctx.recons.iter().zip(&ctx.recon_keys) {
        r.set_farmer_key(Some(key.clone()));
    }
    if (mode == "AI" || mode == "AIO") && k >= 2 {
        ctx.recons[1].set_trigger_enabled(false);
    }
    if mode != "H" && mode != "SY" && mode != "SN" {
        let active_ids: Vec<PeerId> = ctx.recons[..k].iter().map(|r| r.id()).collect();
        let adversary_peers: Arc<HashSet<PeerId>> = Arc::new(
            world
                .adversaries
                .iter()
                .map(|&i| net.nodes[i].id())
                .collect(),
        );
        let mut served: HashSet<PeerId> = world
            .adversaries
            .iter()
            .chain(world.favoured.iter())
            .map(|&i| net.nodes[i].id())
            .collect();
        if mode == "AF" {
            served.extend(active_ids.iter().copied());
        }
        let served = Arc::new(served);
        for &i in &world.adversaries {
            net.nodes[i].set_policy(ServePolicy {
                samples_to: Some(Arc::clone(&served)),
                rows_to: Some(Arc::clone(&adversary_peers)),
                hide_reconstructors: true,
            });
        }
    }
}

fn recon_columns(
    active: &[Arc<DasNode>],
    d: DataIndex,
    delta: &[MetricsSnapshot],
    verdict_point: Instant,
) -> (Vec<String>, String, String) {
    let statuses: Vec<SegmentStatus> = active
        .iter()
        .map(|r| r.segment_status(d).unwrap_or_default())
        .collect();
    let join = |f: &dyn Fn(&SegmentStatus, &MetricsSnapshot) -> String| {
        statuses
            .iter()
            .zip(delta)
            .map(|(s, m)| f(s, m))
            .collect::<Vec<_>>()
            .join(";")
    };
    let core = |micros: u64| micros as f64 / 1e6;
    let cols = vec![
        join(&|s, _| {
            s.reconstruction
                .trigger
                .map_or("none".into(), |t| format!("{t:?}"))
        }),
        join(&|s, _| ms(s.reconstruction.triggered_at, verdict_point)),
        join(&|s, _| s.reconstruction.confirmations.to_string()),
        join(&|s, _| s.reconstruction.dismissed.to_string()),
        join(&|s, _| s.reconstruction.confirm_pulled.to_string()),
        join(&|s, _| s.reconstruction.attempts.to_string()),
        join(&|s, _| s.reconstruction.held.to_string()),
        join(&|s, _| s.reconstruction.recovered.len().to_string()),
        join(&|s, _| ms(s.reconstruction.done_at, verdict_point)),
        join(&|_, m| format!("{:.1}", core(m.row_check_micros))),
        join(&|_, m| format!("{:.1}", core(m.decode_core_micros))),
        join(&|_, m| format!("{:.1}", core(m.proof_set_micros))),
        join(&|_, m| m.row_fetches.to_string()),
        join(&|_, m| m.fallback_misses.to_string()),
    ];
    let cell = statuses
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let r = &s.reconstruction;
            format!(
                "R{}: {}, {} ({}), {}, {}, {}, {}",
                i + 1,
                r.trigger.map_or("none".into(), |t| format!("{t:?}")),
                r.confirmations,
                r.dismissed,
                r.attempts,
                r.held,
                r.recovered.len(),
                r.done_at.map_or("–".into(), |t| format!(
                    "{:.0} s",
                    t.saturating_duration_since(verdict_point).as_secs_f64()
                ))
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    let cpu = delta
        .iter()
        .map(|m| {
            format!(
                "{:.0} / {:.0} / {:.0}",
                core(m.row_check_micros),
                core(m.decode_core_micros),
                core(m.proof_set_micros)
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    (cols, cell, cpu)
}

/// Discovery summary over honest nodes: (all know, median ms, max ms).
fn know_stats(known: &[Option<Duration>]) -> (usize, f64, f64) {
    let v: Vec<f64> = known
        .iter()
        .flatten()
        .map(|d| d.as_secs_f64() * 1e3)
        .collect();
    let all = v.len();
    let (_, med, _, _, max) = stats(v);
    (all, med, max)
}

#[allow(clippy::too_many_arguments)]
async fn trial_one(
    args: &Args,
    ctx: &Ctx,
    world: &World,
    trial: usize,
    run_name: &str,
    mode: &str,
    k: usize,
    csv: &mut Csvs,
    out: &mut Out,
) {
    let net = &ctx.net;
    let d = DataIndex(1000 * world.params.era + trial as u64);
    let active: Vec<Arc<DasNode>> = ctx.recons[..k].to_vec();
    let active_ids: Vec<PeerId> = active.iter().map(|r| r.id()).collect();
    reset(args, ctx, world, mode, k);
    seed_filtered(
        net,
        d,
        &ctx.seg,
        &ctx.extended,
        &(0..=u8::MAX).collect::<Vec<_>>(),
        |_| true,
    );
    let honest_nodes: Vec<Arc<DasNode>> = world
        .honest
        .iter()
        .map(|&i| Arc::clone(&net.nodes[i]))
        .collect();
    let all_before = snapshots(&net.nodes);
    let recon_before = snapshots(&active);
    let fakes_before = snapshots(&ctx.fakes);
    // Fakes announce themselves from before the trial (step 6, `RF`, `RFO`).
    let stop_fakes = Arc::new(std::sync::atomic::AtomicBool::new(false));
    if mode == "RF" || mode == "RFO" {
        let fakes = ctx.fakes.clone();
        let stop = Arc::clone(&stop_fakes);
        let era = world.params.era;
        let every = Duration::from_secs(args.fake_every);
        tokio::spawn(async move {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                join_all(fakes.iter().map(|f| f.announce_now(era, 0))).await;
                tokio::time::sleep(every).await;
            }
        });
        tokio::time::sleep(Duration::from_secs(args.fake_head)).await;
    }
    let started = Instant::now();
    let drivers: Vec<_> = honest_nodes
        .iter()
        .chain(active.iter())
        .map(|n| n.start_driver())
        .collect();
    // Discovery: when each honest node (and each reconstructor) knows all active reconstructors.
    let knowers: Vec<Arc<DasNode>> = honest_nodes.iter().chain(active.iter()).cloned().collect();
    let know = tokio::spawn(time_to_know(
        knowers,
        active_ids.clone(),
        d,
        started,
        Duration::from_secs(120),
    ));
    net.feed.announce(ctx.seg.announcement(d));
    tokio::time::sleep(Duration::from_secs(args.live_after)).await;
    let verdict_point = Instant::now();
    let honest_before = snapshots(&honest_nodes);
    // Sybils: two clients ask the reconstructor for samples of random rows.
    let sybil_task = if mode == "SY" || mode == "SN" {
        let sybils = ctx.sybils.clone();
        let (target, address) = ctx.recon_addresses[0].clone();
        let rows = args.sybil_rows;
        let every = Duration::from_secs(args.sybil_every);
        let until = Instant::now() + Duration::from_secs(args.sybil_secs);
        Some(tokio::spawn(async move {
            let mut sent = 0u64;
            while Instant::now() < until {
                for s in &sybils {
                    let picks: Vec<(u8, u16)> = {
                        let mut rng = rand::rng();
                        (0..rows)
                            .map(|_| (rng.random_range(0..=u8::MAX), rng.random_range(0..4096u16)))
                            .collect()
                    };
                    for (row, group) in picks {
                        let request = DasSampleRequest {
                            data_index: d.0,
                            row,
                            groups: vec![group],
                        };
                        let _ = s
                            .node()
                            .send_generic_request(target, vec![address.clone()], request)
                            .await;
                        sent += 1;
                    }
                }
                tokio::time::sleep(every).await;
            }
            sent
        }))
    } else {
        None
    };
    net.feed.mark_live(d);
    let live = Instant::now();
    let window = Duration::from_secs(if mode == "SY" || mode == "SN" {
        args.sybil_secs + 30
    } else {
        args.window
    });
    let mut last_line = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let available = honest_nodes
            .iter()
            .filter(|n| {
                n.segment_status(d)
                    .is_some_and(|s| s.available_at.is_some())
            })
            .count();
        let since = live.elapsed().as_secs_f64();
        let _ = writeln!(csv.timeline, "{trial},{run_name},{since:.0},{available}");
        let recon_statuses: Vec<Option<SegmentStatus>> =
            active.iter().map(|r| r.segment_status(d)).collect();
        let recons_idle = recon_statuses.iter().all(|s| {
            s.as_ref()
                .is_none_or(|s| !s.reconstruction.running && !s.reconstruction.confirming)
        });
        if last_line.elapsed() >= Duration::from_secs(20) {
            last_line = Instant::now();
            println!(
                "trial {trial} {run_name}: {since:.0} s after mark_live, {available} / {} honest available; reconstructors {:?}",
                honest_nodes.len(),
                recon_statuses
                    .iter()
                    .map(|s| s.as_ref().map(|s| (
                        s.reconstruction.confirmations,
                        s.reconstruction.attempts,
                        s.reconstruction.held,
                        s.reconstruction.recovered.len(),
                        s.reconstruction.done
                    )))
                    .collect::<Vec<_>>()
            );
        }
        let healed = available == honest_nodes.len();
        let timed = mode == "H" || mode == "SY" || mode == "SN";
        if (!timed && healed && recons_idle)
            || (timed && live.elapsed() >= window && recons_idle)
            || live.elapsed() >= window + Duration::from_secs(if timed { 300 } else { 0 })
        {
            break;
        }
    }
    let sybil_sent = match sybil_task {
        Some(t) => t.await.unwrap_or(0),
        None => 0,
    };
    for dr in drivers {
        dr.abort();
    }
    stop_fakes.store(true, std::sync::atomic::Ordering::Relaxed);
    let known = know.await.unwrap_or_default();
    let honest_after = snapshots(&honest_nodes);
    let all_after = snapshots(&net.nodes);
    let recon_after = snapshots(&active);
    let recon_delta: Vec<MetricsSnapshot> = recon_after
        .iter()
        .zip(&recon_before)
        .map(|(a, b)| a.since(b))
        .collect();
    let statuses: Vec<SegmentStatus> = honest_nodes
        .iter()
        .map(|n| n.segment_status(d).unwrap_or_default())
        .collect();
    let convinced_first = statuses
        .iter()
        .filter(|s| s.first_verdict.is_some_and(|(_, ok)| ok))
        .count();
    let available_end = statuses.iter().filter(|s| s.available_at.is_some()).count();
    let all_available = available_end == statuses.len();
    let heal = |s: &SegmentStatus| {
        s.available_at
            .map(|t| t.saturating_duration_since(live).as_secs_f64() * 1e3)
    };
    let heal_all = if all_available {
        format!(
            "{:.0}",
            statuses.iter().filter_map(heal).fold(0.0, f64::max)
        )
    } else {
        String::new()
    };
    let (_, heal_med, _, _, _) = stats(
        statuses
            .iter()
            .filter(|s| s.available_at.is_some_and(|t| t > live))
            .filter_map(heal)
            .collect(),
    );
    let honest_requests: u64 = honest_after
        .iter()
        .zip(&honest_before)
        .map(|(a, b)| a.since(b).sample_requests_sent)
        .sum();
    // Discovery cost: honest nodes and reconstructors (lookups, requests, time); registry work at
    // all nodes.
    let all_delta: Vec<MetricsSnapshot> = all_after
        .iter()
        .zip(&all_before)
        .map(|(a, b)| a.since(b))
        .collect();
    let honest_delta: Vec<MetricsSnapshot> = world.honest.iter().map(|&i| all_delta[i]).collect();
    let hn = honest_delta.len().max(1) as f64;
    let lookups = honest_delta
        .iter()
        .map(|m| m.discovery_lookups)
        .sum::<u64>() as f64
        / hn;
    let requests = honest_delta
        .iter()
        .map(|m| m.discovery_requests)
        .sum::<u64>() as f64
        / hn;
    let disc_ms = honest_delta.iter().map(|m| m.discovery_micros).sum::<u64>() as f64 / hn / 1e3;
    let announces: u64 = all_delta.iter().map(|m| m.registry_announces).sum();
    let queries: u64 = all_delta.iter().map(|m| m.registry_queries).sum();
    let honest_known = &known[..honest_nodes.len().min(known.len())];
    let (know_all, know_med, know_max) = know_stats(honest_known);
    let (cols, recon_cell, cpu_cell) = recon_columns(&active, d, &recon_delta, verdict_point);
    let fake_delta: Vec<MetricsSnapshot> = snapshots(&ctx.fakes)
        .iter()
        .zip(&fakes_before)
        .map(|(a, b)| a.since(b))
        .collect();
    step6_line(
        csv,
        trial,
        run_name,
        mode,
        k,
        world.captured.len(),
        heal_all.parse::<f64>().ok().map(|h| h / 1e3),
        available_end,
        convinced_first,
        &honest_nodes,
        &honest_delta,
        &active,
        &recon_delta,
        d,
        &ctx.fakes,
        &fake_delta,
        &all_delta,
        live,
    );
    let _ = writeln!(
        csv.trials,
        "{trial},{},{run_name},{mode},{k},{},{},{convinced_first},{available_end},{all_available},{heal_all},{heal_med:.0},{honest_requests},{know_all},{know_med:.0},{know_max:.0},{lookups:.2},{requests:.2},{disc_ms:.0},{announces},{queries},{}",
        world.params.era,
        world.captured.len(),
        statuses.len(),
        cols.join(","),
    );
    for (j, kn) in known.iter().enumerate() {
        let (node, kind) = if j < world.honest.len() {
            (world.honest[j].to_string(), "honest")
        } else {
            (format!("R{}", j - world.honest.len() + 1), "reconstructor")
        };
        let _ = writeln!(
            csv.discovery,
            "{trial},{run_name},{node},{kind},{}",
            kn.map_or(String::new(), |d| format!("{:.0}", d.as_secs_f64() * 1e3))
        );
    }
    for ((&i, s), kn) in world.honest.iter().zip(&statuses).zip(&known) {
        let role = if world.favoured.contains(&i) {
            "favoured"
        } else {
            "unfavoured"
        };
        let heal_ms = s.available_at.map_or(String::new(), |a| {
            if a <= live {
                "0".into()
            } else {
                format!("{:.0}", (a - live).as_secs_f64() * 1e3)
            }
        });
        let _ = writeln!(
            csv.nodes,
            "{trial},{run_name},{i},{role},{},{},{},{heal_ms},{},{},{},{}",
            ms(s.first_verdict.map(|v| v.0), started),
            s.first_verdict.is_some_and(|v| v.1),
            ms(s.available_at, started),
            s.rounds,
            s.requests,
            s.fallbacks,
            kn.map_or(String::new(), |d| format!("{:.0}", d.as_secs_f64() * 1e3)),
        );
    }
    let heal_cell = if mode == "SY" || mode == "SN" || mode == "H" {
        format!(
            "{available_end} / {} (Sybil requests sent: {sybil_sent})",
            statuses.len()
        )
    } else if all_available {
        format!("{:.0} s", heal_all.parse::<f64>().unwrap_or(0.0) / 1e3)
    } else {
        format!(
            "not within {} s ({available_end} / {})",
            args.window,
            statuses.len()
        )
    };
    out.line(&format!(
        "| {trial} | {run_name} | {} | {} | {convinced_first} | {heal_cell} | {know_all} / {}: {:.1} / {:.1} s | {lookups:.2} / {requests:.2} ({disc_ms:.0} ms) | {recon_cell} | {cpu_cell} | {honest_requests} |",
        world.captured.len(),
        statuses.len(),
        statuses.len(),
        know_med / 1e3,
        know_max / 1e3,
    ));
    net.feed.remove(d);
    tokio::time::sleep(Duration::from_secs(5)).await;
}

#[allow(clippy::too_many_arguments)]
async fn many_trial(
    args: &Args,
    ctx: &Ctx,
    world: &World,
    trial: usize,
    run_name: &str,
    mode: &str,
    k: usize,
    csv: &mut Csvs,
    out: &mut Out,
) {
    let net = &ctx.net;
    let base = 1000 * world.params.era + 100 * trial as u64;
    let recoverable = DataIndex(base);
    let unrecoverable: Vec<DataIndex> = (1..=args.many as u64)
        .map(|i| DataIndex(base + i))
        .collect();
    let active: Vec<Arc<DasNode>> = ctx.recons[..k].to_vec();
    // A reconstruction of the previous trial (FK20 can outlast its window) must not load this
    // one: wait until every reconstructor's CPU permits have been free for 30 s (at most 20 min).
    let idle_since = Instant::now();
    let mut free_since: Option<Instant> = None;
    while idle_since.elapsed() < Duration::from_secs(1200) {
        let free = ctx
            .recons
            .iter()
            .all(|r| r.config.cpu.available_permits() == args.recon_cpu);
        match (free, free_since) {
            (true, Some(t)) if t.elapsed() >= Duration::from_secs(30) => break,
            (true, None) => free_since = Some(Instant::now()),
            (false, _) => free_since = None,
            _ => {}
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    println!(
        "trial {trial} {run_name}: waited {:.0} s for reconstructors to go idle",
        idle_since.elapsed().as_secs_f64()
    );
    reset(args, ctx, world, mode, k);
    let all_rows: Vec<u8> = (0..=u8::MAX).collect();
    seed_filtered(net, recoverable, &ctx.seg, &ctx.extended, &all_rows, |_| {
        true
    });
    // Each unrecoverable segment: 129 rows, those with the most adversarial custodians, given only
    // to adversarial custodians.
    let mut withheld_rows = Vec::new();
    for &d in &unrecoverable {
        let mut by_adv: Vec<(u8, usize, usize)> = all_rows
            .iter()
            .map(|&r| {
                let set = custodians_of(net, d, r);
                let a = set.iter().filter(|i| world.adversaries.contains(i)).count();
                (r, a, set.len())
            })
            .collect();
        by_adv.shuffle(&mut rand::rng());
        by_adv.sort_by_key(|(_, a, c)| std::cmp::Reverse((*a * 1000) / (*c).max(1)));
        let withheld: HashSet<u8> = by_adv.iter().take(129).map(|(r, _, _)| *r).collect();
        let open: Vec<u8> = all_rows
            .iter()
            .copied()
            .filter(|r| !withheld.contains(r))
            .collect();
        let closed: Vec<u8> = withheld.iter().copied().collect();
        seed_filtered(net, d, &ctx.zero, &ctx.zero_ext, &open, |_| true);
        seed_filtered(net, d, &ctx.zero, &ctx.zero_ext, &closed, |i| {
            world.adversaries.contains(&i)
        });
        withheld_rows.push(withheld.len());
    }
    let honest_nodes: Vec<Arc<DasNode>> = world
        .honest
        .iter()
        .map(|&i| Arc::clone(&net.nodes[i]))
        .collect();
    let recon_before = snapshots(&active);
    let honest_start = snapshots(&honest_nodes);
    let started = Instant::now();
    let drivers: Vec<_> = honest_nodes
        .iter()
        .chain(active.iter())
        .map(|n| n.start_driver())
        .collect();
    // Announce the recoverable segment first, then the others, `stagger` apart; each is marked
    // `Live` `live_after` after its announcement.
    let order: Vec<(DataIndex, bool)> = std::iter::once((recoverable, true))
        .chain(unrecoverable.iter().map(|&d| (d, false)))
        .collect();
    let feed = Arc::clone(&net.feed);
    let seg_announcement = ctx.seg.announcement(recoverable);
    let zero_announcements: Vec<_> = unrecoverable
        .iter()
        .map(|&d| {
            let mut a = ctx.zero.announcement(d);
            a.data_index = d;
            a
        })
        .collect();
    let stagger = Duration::from_secs(args.stagger);
    let live_after = Duration::from_secs(args.live_after);
    let chain = tokio::spawn({
        let order = order.clone();
        async move {
            let t0 = Instant::now();
            let mut events: Vec<(Duration, DataIndex, bool)> = Vec::new();
            for (i, (d, _)) in order.iter().enumerate() {
                events.push((stagger * i as u32, *d, false));
                events.push((stagger * i as u32 + live_after, *d, true));
            }
            events.sort_by_key(|e| e.0);
            let mut live_at = Vec::new();
            for (at, d, live) in events {
                tokio::time::sleep(at.saturating_sub(t0.elapsed())).await;
                if live {
                    feed.mark_live(d);
                    live_at.push((d, Instant::now()));
                } else if d == recoverable {
                    feed.announce(seg_announcement.clone());
                } else {
                    let a = zero_announcements
                        .iter()
                        .find(|a| a.data_index == d)
                        .expect("announced")
                        .clone();
                    feed.announce(a);
                }
            }
            live_at
        }
    });
    let mut prev = snapshots(&honest_nodes);
    let end_at =
        started + stagger * order.len() as u32 + live_after + Duration::from_secs(args.many_window);
    let mut last_line = Instant::now();
    let mut minute_requests: Vec<u64> = Vec::new();
    let mut minute_acc = 0u64;
    let mut minute_start = Instant::now();
    while Instant::now() < end_at {
        tokio::time::sleep(Duration::from_secs(10)).await;
        let now = snapshots(&honest_nodes);
        let delta: Vec<MetricsSnapshot> = now.iter().zip(&prev).map(|(a, b)| a.since(b)).collect();
        prev = now;
        let req: u64 = delta.iter().map(|m| m.sample_requests_sent).sum();
        let resample: u64 = delta.iter().map(|m| m.resample_requests).sum();
        let rows: u64 = delta.iter().map(|m| m.row_fetches).sum();
        let rec_avail = honest_nodes
            .iter()
            .filter(|n| {
                n.segment_status(recoverable)
                    .is_some_and(|s| s.available_at.is_some())
            })
            .count();
        let unrec_avail: usize = unrecoverable
            .iter()
            .map(|&d| {
                honest_nodes
                    .iter()
                    .filter(|n| {
                        n.segment_status(d)
                            .is_some_and(|s| s.available_at.is_some())
                    })
                    .count()
            })
            .sum();
        let t = started.elapsed().as_secs_f64();
        let _ = writeln!(
            csv.load,
            "{trial},{run_name},{t:.0},{req},{resample},{rows},{rec_avail},{unrec_avail}"
        );
        minute_acc += req;
        if minute_start.elapsed() >= Duration::from_secs(60) {
            minute_requests.push(minute_acc);
            minute_acc = 0;
            minute_start = Instant::now();
        }
        if last_line.elapsed() >= Duration::from_secs(30) {
            last_line = Instant::now();
            println!(
                "trial {trial} {run_name}: {t:.0} s, recoverable {rec_avail} / {} available; honest sample requests in the last 10 s: {req} ({resample} re-sampling)",
                honest_nodes.len()
            );
        }
    }
    let live_at = chain.await.unwrap_or_default();
    for dr in drivers {
        dr.abort();
    }
    let rec_live = live_at
        .iter()
        .find(|(d, _)| *d == recoverable)
        .map(|(_, t)| *t)
        .unwrap_or(started);
    let last_live = live_at.iter().map(|(_, t)| *t).max().unwrap_or(started);
    let recon_after = snapshots(&active);
    let recon_delta: Vec<MetricsSnapshot> = recon_after
        .iter()
        .zip(&recon_before)
        .map(|(a, b)| a.since(b))
        .collect();
    let statuses: Vec<SegmentStatus> = honest_nodes
        .iter()
        .map(|n| n.segment_status(recoverable).unwrap_or_default())
        .collect();
    let convinced_first = statuses
        .iter()
        .filter(|s| s.first_verdict.is_some_and(|(_, ok)| ok))
        .count();
    let available_end = statuses.iter().filter(|s| s.available_at.is_some()).count();
    let heal_all = (available_end == statuses.len()).then(|| {
        statuses
            .iter()
            .filter_map(|s| s.available_at)
            .map(|t| t.saturating_duration_since(rec_live).as_secs_f64())
            .fold(0.0, f64::max)
    });
    // Request load from the last `mark_live` to the end: per honest node and minute.
    let per_node_minute: Vec<f64> = minute_requests
        .iter()
        .map(|&r| r as f64 / honest_nodes.len() as f64)
        .collect();
    let unrec_rounds: Vec<u32> = honest_nodes
        .iter()
        .flat_map(|n| {
            unrecoverable
                .iter()
                .filter_map(|&d| n.segment_status(d).map(|s| s.rounds))
                .collect::<Vec<_>>()
        })
        .collect();
    let honest_end: Vec<MetricsSnapshot> = snapshots(&honest_nodes)
        .iter()
        .zip(&honest_start)
        .map(|(a, b)| a.since(b))
        .collect();
    let total_resample: u64 = honest_end.iter().map(|m| m.resample_requests).sum();
    let deferred: u64 = honest_end.iter().map(|m| m.resample_deferred).sum();
    let mut rec_rounds: Vec<u32> = statuses.iter().map(|s| s.rounds).collect();
    rec_rounds.sort();
    let rec_rounds_median = rec_rounds.get(rec_rounds.len() / 2).copied().unwrap_or(0);
    let window_after_last = Instant::now().saturating_duration_since(last_live);
    let (cols, recon_cell, cpu_cell) = recon_columns(&active, recoverable, &recon_delta, rec_live);
    step6_line(
        csv,
        trial,
        run_name,
        mode,
        k,
        world.captured.len(),
        heal_all,
        available_end,
        convinced_first,
        &honest_nodes,
        &honest_end,
        &active,
        &recon_delta,
        recoverable,
        &[],
        &[],
        &honest_end,
        rec_live,
    );
    let _ = writeln!(
        csv.trials,
        "{trial},{},{run_name},{mode},{k},{},{},{convinced_first},{available_end},{},{},,,,,,,,,,,{}",
        world.params.era,
        world.captured.len(),
        statuses.len(),
        heal_all.is_some(),
        heal_all.map_or(String::new(), |h| format!("{:.0}", h * 1e3)),
        cols.join(","),
    );
    let (_, med_minute, _, _, max_minute) = stats(per_node_minute.clone());
    let budget = if mode == "MN" {
        "none".to_string()
    } else {
        format!(
            "{} segments, {} requests/min",
            args.budget_segments, args.budget_rpm
        )
    };
    let many = args.many;
    let captured = world.captured.len();
    let honest_count = statuses.len();
    let heal_text = heal_all.map_or("not within the window".into(), |h| format!("{h:.0} s"));
    let minutes: Vec<u64> = per_node_minute.iter().map(|v| v.round() as u64).collect();
    let median_rounds = {
        let mut r: Vec<u32> = unrec_rounds.clone();
        r.sort();
        r.get(r.len() / 2).copied().unwrap_or(0)
    };
    let observed = window_after_last.as_secs_f64();
    out.line(&format!(
        "\n**Trial {trial} `{run_name}`** ({many} unrecoverable segments, withheld rows {withheld_rows:?}, + 1 recoverable with {captured} captured rows; budget: {budget}; {observed:.0} s observed after the last `mark_live`):\n\n- recoverable segment: convinced at the verdict {convinced_first} / {honest_count}; available at the end {available_end} / {honest_count}; all honest available {heal_text} after its `mark_live`\n- honest sample requests per node and minute (all segments, from the first announcement): median {med_minute:.0}, max {max_minute:.0}; per minute: {minutes:?}\n- re-sampling requests in all: {total_resample}; due re-sampling rounds held back by the budget: {deferred}; rounds per node and unrecoverable segment: median {median_rounds}; rounds per node of the recoverable segment: median {rec_rounds_median}\n- reconstructors (recoverable segment): {recon_cell}; CPU {cpu_cell}\n"
    ));
    net.feed.remove(recoverable);
    for d in unrecoverable {
        net.feed.remove(d);
    }
    tokio::time::sleep(Duration::from_secs(5)).await;
}
