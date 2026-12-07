//! PoC-4 step 4: how fast selective-serving splits heal with the automatic reconstruction
//! trigger (AIP-7 Section 5, *Reconstructors*), on an in-process test network.
//!
//! ```text
//! cargo run --release -p sc-das --example das_step4 -- --nodes 64 --betas 0.25 \
//!     --force-captured 2 --seed 3 --out aip/aip-7-analysis/das_testnet/step4/heal
//! ```
//!
//! Adversaries (a share `β` of the nodes, optionally placed on all custodians of
//! `--force-captured` rows' custodian sets first, as in step 3) answer sample requests only from
//! a favoured half of the honest nodes and row requests from no honest node. Every honest node
//! and every active reconstructor runs its own availability loop (`DasNode::start_driver`); the
//! harness only seeds custody, announces the segment, and plays the chain: `mark_live` at
//! `--live-after` seconds after the announcement (the verdict point, `T_s` = 30 s). It then
//! records when every honest node finds the segment available.
//!
//! Runs (`--runs`, each `<mode><reconstructors>`):
//! - `A0`, `A1`, `A2`: recoverable data (every row was given to all its custodians), with 0, 1 or
//!   2 reconstructors. Views split on rows whose custodians are all adversarial ("captured").
//! - `AF1`: as `A1`, but the adversaries also serve the reconstructor's samples, so its own
//!   sampling succeeds and only the requests of failing samplers can trigger it.
//! - `B1`, `B2`: a colluding writer gave 129 rows only to adversarial custodians
//!   (unrecoverable): reconstructors must give up after bounded attempts.
//! - `AP1`: as `A1`, with the reconstructor collecting rows as soon as its own sampling fails
//!   (`EarlyStart::Collect`), before `mark_live`.
//! - `E1`: as `A1`, with the reconstructor reconstructing as soon as its own sampling fails
//!   (`EarlyStart::Reconstruct`), and `mark_live` at `--live-after-early` (600 s, `D_s` =
//!   100 blocks) after the announcement.
//! - `H1`: no adversarial behaviour (honest network); the trigger must not fire.
//!
//! Reconstructors are Kademlia clients with their own CPU permits (`--recon-cpu`, default 2):
//! each stands for its own machine. All other nodes share `--cpu` permits (3) for row checks and
//! extensions and as many again for sample checks.

mod common;

use common::*;
use futures::future::join_all;
use rand::SeedableRng;
use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use sc_das::availability::{AvailableBy, SegmentStatus};
use sc_das::metrics::MetricsSnapshot;
use sc_das::node::ServePolicy;
use sc_das::testing::start_node_with;
use sc_das::{DasConfig, DasNode, EarlyStart, EraParams, ReconstructPolicy};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use subspace_das::{DasSetup, DataIndex, RowIndex};
use subspace_networking::libp2p::{Multiaddr, PeerId};
use tokio::sync::Semaphore;

struct Args {
    nodes: usize,
    cpu: usize,
    recon_cpu: usize,
    cache: PathBuf,
    out: PathBuf,
    seed: u64,
    max_connections: Option<u32>,
    betas: Vec<f64>,
    eras: usize,
    runs: Vec<String>,
    force_captured: usize,
    live_after: u64,
    live_after_early: u64,
    window: u64,
    window_a0: u64,
}

fn parse_args() -> Args {
    let mut args = Args {
        nodes: 64,
        cpu: 3,
        recon_cpu: 2,
        cache: PathBuf::from("target/das_testnet_cache"),
        out: PathBuf::from("das_step4_out"),
        seed: 3,
        max_connections: None,
        betas: vec![0.25],
        eras: 2,
        runs: ["H1", "A0", "A1", "A2", "AF1", "B1", "B2"]
            .map(String::from)
            .to_vec(),
        force_captured: 2,
        live_after: 30,
        live_after_early: 600,
        window: 600,
        window_a0: 300,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut v = || it.next().expect("option needs a value");
        match a.as_str() {
            "--nodes" => args.nodes = v().parse().unwrap(),
            "--cpu" => args.cpu = v().parse().unwrap(),
            "--recon-cpu" => args.recon_cpu = v().parse().unwrap(),
            "--cache" => args.cache = PathBuf::from(v()),
            "--out" => args.out = PathBuf::from(v()),
            "--seed" => args.seed = v().parse().unwrap(),
            "--max-connections" => args.max_connections = Some(v().parse().unwrap()),
            "--betas" => args.betas = v().split(',').map(|s| s.parse().unwrap()).collect(),
            "--eras" => args.eras = v().parse().unwrap(),
            "--runs" => args.runs = v().split(',').map(String::from).collect(),
            "--force-captured" => args.force_captured = v().parse().unwrap(),
            "--live-after" => args.live_after = v().parse().unwrap(),
            "--live-after-early" => args.live_after_early = v().parse().unwrap(),
            "--window" => args.window = v().parse().unwrap(),
            "--window-a0" => args.window_a0 = v().parse().unwrap(),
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
        extended_cache_rows: 160,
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

/// Custodian sets of rows (self-assigned).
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

fn ms_since(t: Option<Instant>, from: Instant) -> String {
    t.map_or(String::new(), |t| {
        format!(
            "{:.0}",
            t.saturating_duration_since(from).as_secs_f64() * 1e3
        )
    })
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
    out.line(&format!(
        "# PoC-4 step 4: automatic reconstruction under selective serving\n\n{n} nodes + writer + {max_recons} reconstructors ({} CPU permits each), {} shared CPU permits (+ as many for sample checks); network up in {:.1} s. `mark_live` {} s after the announcement.\n",
        args.recon_cpu,
        args.cpu,
        start.elapsed().as_secs_f64(),
        args.live_after
    ));
    let extended = extend_all(&seg);
    let mut rng = StdRng::seed_from_u64(args.seed + 5);
    let mut nodes_csv = String::from(
        "trial,era,beta,run,mode,reconstructors,captured_rows,node,role,custodian_of_withheld,first_verdict_ms,first_available,available_ms,heal_ms,available_by,rounds,requests,failed_requests,fallbacks\n",
    );
    let mut trials_csv = String::from(
        "trial,era,beta,run,mode,reconstructors,adversaries,captured_rows,withheld_rows,honest,favoured,convinced_first,convinced_at_live,available_end,all_available,heal_all_ms,heal_all_from_verdict_ms,heal_median_unconvinced_ms,window_s,honest_requests_after_verdict,honest_resample_rounds,recon_trigger,recon_trigger_ms,recon_attempts,recon_held,recon_recovered,recon_covered,recon_distinct_recovered,recon_done_ms,recon_gave_up,recon_check_core_s,recon_decode_core_s,recon_fk20_core_s,recon_row_fetches,recon_fallback_misses,recon_samples_served\n",
    );
    let mut timeline_csv = String::from("trial,run,era,t_since_live_s,honest_available\n");
    out.line("| trial | era | run | captured | honest | convinced at verdict | healed (all honest available) | time from `mark_live` until all honest available | reconstructors: trigger, attempts, rows held, recovered (own + covered), done after the verdict point | reconstructor CPU (checks / decode / FK20), core-s | honest requests after the verdict point |");
    out.line("|---|---|---|---|---|---|---|---|---|---|---|");
    let mut trial = 0usize;
    for era in 0..args.eras as u64 {
        let params = EraParams {
            era: era + 1,
            strata: 1,
        };
        assign(&net, params).await;
        // Reconstructors are Kademlia clients and custody nothing by placement (they do not
        // compute topics from their routing tables).
        // They look up all topics once per era, as every sampler does.
        for r in &recons {
            r.custody.set_params(params);
        }
        join_all(
            net.nodes
                .iter()
                .chain(recons.iter())
                .map(|n| n.custody.lookup_all(4)),
        )
        .await;
        for node in &net.nodes {
            node.custody.end_overlap();
        }
        for &beta in &args.betas {
            let probe = DataIndex(1000 * (era + 1));
            let count = ((beta * n as f64).round() as usize).clamp(1, n - 2);
            let adversaries = place_adversaries(&net, probe, count, args.force_captured, &mut rng);
            let mut honest: Vec<usize> = (0..n).filter(|i| !adversaries.contains(i)).collect();
            honest.sort();
            let mut shuffled = honest.clone();
            shuffled.shuffle(&mut rng);
            let favoured: HashSet<usize> = shuffled[..honest.len() / 2].iter().copied().collect();
            let adversary_peers: Arc<HashSet<PeerId>> =
                Arc::new(adversaries.iter().map(|&i| net.nodes[i].id()).collect());
            let adversarial: Vec<(u8, usize, usize)> = (0..=u8::MAX)
                .map(|r| {
                    let set = custodians_of(&net, probe, r);
                    let a = set.iter().filter(|i| adversaries.contains(i)).count();
                    (r, a, set.len())
                })
                .collect();
            let captured: HashSet<u8> = adversarial
                .iter()
                .filter(|(_, a, c)| *a == *c && *c > 0)
                .map(|(r, _, _)| *r)
                .collect();
            println!(
                "era {} β {beta}: {count} adversaries, {} captured rows",
                params.era,
                captured.len()
            );
            for run_name in &args.runs {
                trial += 1;
                let mode = run_name.trim_end_matches(|c: char| c.is_ascii_digit());
                let k: usize = run_name[mode.len()..].parse().unwrap();
                let d = DataIndex(1000 * (era + 1) + trial as u64);
                let active: Vec<Arc<DasNode>> = recons[..k].to_vec();
                let active_ids: Vec<PeerId> = active.iter().map(|r| r.id()).collect();
                for node in net.nodes.iter().chain(recons.iter()) {
                    node.store.clear();
                    node.manifests.clear();
                    node.set_policy(ServePolicy::default());
                    node.set_reconstructors_with_addresses(recon_addresses[..k].to_vec());
                    node.clear_segment_status();
                    node.set_early_start(match mode {
                        "AP" => EarlyStart::Collect,
                        "E" => EarlyStart::Reconstruct,
                        _ => EarlyStart::No,
                    });
                }
                let withheld: HashSet<u8> = if mode == "B" {
                    let mut by_adv = adversarial.clone();
                    by_adv.shuffle(&mut rng);
                    by_adv.sort_by_key(|(_, a, c)| std::cmp::Reverse((*a * 1000) / (*c).max(1)));
                    by_adv.iter().take(129).map(|(r, _, _)| *r).collect()
                } else {
                    HashSet::new()
                };
                let open: Vec<u8> = (0..=u8::MAX).filter(|r| !withheld.contains(r)).collect();
                let closed: Vec<u8> = withheld.iter().copied().collect();
                seed_filtered(&net, d, &seg, &extended, &open, |_| true);
                seed_filtered(&net, d, &seg, &extended, &closed, |i| {
                    adversaries.contains(&i)
                });
                if mode != "H" {
                    let mut served: HashSet<PeerId> = adversaries
                        .iter()
                        .chain(favoured.iter())
                        .map(|&i| net.nodes[i].id())
                        .collect();
                    if mode == "AF" {
                        served.extend(active_ids.iter().copied());
                    }
                    let served = Arc::new(served);
                    for &i in &adversaries {
                        net.nodes[i].set_policy(ServePolicy {
                            samples_to: Some(Arc::clone(&served)),
                            rows_to: Some(Arc::clone(&adversary_peers)),
                            ..ServePolicy::default()
                        });
                    }
                }
                let custodian_of_withheld: HashSet<usize> = honest
                    .iter()
                    .copied()
                    .filter(|&i| {
                        withheld
                            .iter()
                            .any(|&r| net.nodes[i].custody.is_custodian(d, RowIndex(r)))
                    })
                    .collect();

                let honest_nodes: Vec<Arc<DasNode>> =
                    honest.iter().map(|&i| Arc::clone(&net.nodes[i])).collect();
                let drivers: Vec<_> = honest_nodes
                    .iter()
                    .chain(active.iter())
                    .map(|n| n.start_driver())
                    .collect();
                let recon_before: Vec<MetricsSnapshot> = snapshots(&active);
                let announced = Instant::now();
                net.feed.announce(seg.announcement(d));
                let live_after = if mode == "E" {
                    args.live_after_early
                } else {
                    args.live_after
                };
                // The verdict point (`T_s` after the announcement): request counts start here.
                tokio::time::sleep(Duration::from_secs(args.live_after)).await;
                let verdict_point = Instant::now();
                let honest_before_live = snapshots(&honest_nodes);
                tokio::time::sleep(Duration::from_secs(
                    live_after.saturating_sub(args.live_after),
                ))
                .await;
                net.feed.mark_live(d);
                let live = Instant::now();
                let window = Duration::from_secs(if run_name == "A0" {
                    args.window_a0
                } else {
                    args.window
                });
                let mut last_line = Instant::now();
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let statuses: Vec<Option<SegmentStatus>> =
                        honest_nodes.iter().map(|n| n.segment_status(d)).collect();
                    let available = statuses
                        .iter()
                        .filter(|s| s.as_ref().is_some_and(|s| s.available_at.is_some()))
                        .count();
                    let since = live.elapsed().as_secs_f64();
                    let _ = writeln!(
                        timeline_csv,
                        "{trial},{run_name},{},{since:.0},{available}",
                        params.era
                    );
                    let recon_statuses: Vec<Option<SegmentStatus>> =
                        active.iter().map(|r| r.segment_status(d)).collect();
                    let all_gave_up = !active.is_empty()
                        && recon_statuses.iter().all(|s| {
                            s.as_ref().is_some_and(|s| {
                                s.reconstruction.gave_up && !s.reconstruction.running
                            })
                        });
                    let recons_idle = recon_statuses
                        .iter()
                        .all(|s| s.as_ref().is_none_or(|s| !s.reconstruction.running));
                    if last_line.elapsed() >= Duration::from_secs(20) {
                        last_line = Instant::now();
                        println!(
                            "trial {trial} {run_name}: {since:.0} s after mark_live, {available} / {} honest available; reconstructors {:?}",
                            honest.len(),
                            recon_statuses
                                .iter()
                                .map(|s| s.as_ref().map(|s| (
                                    s.reconstruction.attempts,
                                    s.reconstruction.held,
                                    s.reconstruction.recovered.len(),
                                    s.reconstruction.done,
                                    s.reconstruction.gave_up
                                )))
                                .collect::<Vec<_>>()
                        );
                    }
                    let healed = available == honest.len();
                    // Stop when everyone is convinced and reconstructors are idle (their cover
                    // phase finished), when every reconstructor gave up (plus 30 s to show
                    // nothing more happens), or at the end of the window.
                    let gave_up = mode == "B" && all_gave_up;
                    let honest_run_over = mode != "H" || since >= 30.0;
                    if (healed && recons_idle && honest_run_over)
                        || gave_up
                        || live.elapsed() >= window
                    {
                        if gave_up && !healed {
                            // Show that nothing more happens.
                            tokio::time::sleep(Duration::from_secs(30)).await;
                        }
                        break;
                    }
                }
                let end = Instant::now();
                for dr in drivers {
                    dr.abort();
                }
                // Let rounds already running end, so that counters are complete.
                let honest_after = snapshots(&honest_nodes);
                let recon_after = snapshots(&active);
                let statuses: Vec<SegmentStatus> = honest_nodes
                    .iter()
                    .map(|n| n.segment_status(d).unwrap_or_default())
                    .collect();
                let convinced_first = statuses
                    .iter()
                    .filter(|s| s.first_verdict.is_some_and(|(_, ok)| ok))
                    .count();
                let convinced_at_live = statuses
                    .iter()
                    .filter(|s| s.available_at.is_some_and(|t| t <= live))
                    .count();
                let available_end = statuses.iter().filter(|s| s.available_at.is_some()).count();
                let all_available = available_end == honest.len();
                let heal = |s: &SegmentStatus| {
                    s.available_at
                        .map(|t| t.saturating_duration_since(live).as_secs_f64() * 1e3)
                };
                let heal_from_verdict = if all_available {
                    format!(
                        "{:.0}",
                        statuses
                            .iter()
                            .filter_map(|s| s.available_at)
                            .map(|t| t.saturating_duration_since(verdict_point).as_secs_f64() * 1e3)
                            .fold(0.0, f64::max)
                    )
                } else {
                    String::new()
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
                    .zip(&honest_before_live)
                    .map(|(a, b)| a.since(b).sample_requests_sent)
                    .sum();
                let resample_rounds: u64 = honest_after
                    .iter()
                    .zip(&honest_before_live)
                    .map(|(a, b)| a.since(b).resample_rounds)
                    .sum();
                let recon_delta: Vec<MetricsSnapshot> = recon_after
                    .iter()
                    .zip(&recon_before)
                    .map(|(a, b)| a.since(b))
                    .collect();
                let recon_statuses: Vec<SegmentStatus> = active
                    .iter()
                    .map(|r| r.segment_status(d).unwrap_or_default())
                    .collect();
                let join = |f: &dyn Fn(usize, &SegmentStatus, &MetricsSnapshot) -> String| {
                    recon_statuses
                        .iter()
                        .zip(&recon_delta)
                        .enumerate()
                        .map(|(i, (s, m))| f(i, s, m))
                        .collect::<Vec<_>>()
                        .join(";")
                };
                let trigger = join(&|_, s, _| {
                    s.reconstruction
                        .trigger
                        .map_or("none".into(), |t| format!("{t:?}"))
                });
                let trigger_ms =
                    join(&|_, s, _| ms_since(s.reconstruction.triggered_at, verdict_point));
                let attempts = join(&|_, s, _| s.reconstruction.attempts.to_string());
                let held = join(&|_, s, _| s.reconstruction.held.to_string());
                let recovered = join(&|_, s, _| s.reconstruction.recovered.len().to_string());
                let covered = join(&|_, s, _| s.reconstruction.covered.len().to_string());
                let distinct: HashSet<RowIndex> = recon_statuses
                    .iter()
                    .flat_map(|s| {
                        s.reconstruction
                            .recovered
                            .iter()
                            .chain(&s.reconstruction.covered)
                            .copied()
                    })
                    .collect();
                let done_ms = join(&|_, s, _| ms_since(s.reconstruction.done_at, verdict_point));
                let gave_up = join(&|_, s, _| s.reconstruction.gave_up.to_string());
                let core = |micros: u64| micros as f64 / 1e6;
                let checks = join(&|_, _, m| format!("{:.0}", core(m.row_check_micros)));
                let decode = join(&|_, _, m| format!("{:.0}", core(m.decode_core_micros)));
                let fk20 = join(&|_, _, m| format!("{:.0}", core(m.proof_set_micros)));
                let fetches = join(&|_, _, m| m.row_fetches.to_string());
                let misses = join(&|_, _, m| m.fallback_misses.to_string());
                let served = join(&|_, _, m| m.sample_requests_served.to_string());
                let _ = writeln!(
                    trials_csv,
                    "{trial},{},{beta},{run_name},{mode},{k},{count},{},{},{},{},{convinced_first},{convinced_at_live},{available_end},{all_available},{heal_all},{heal_from_verdict},{heal_med:.0},{},{honest_requests},{resample_rounds},{trigger},{trigger_ms},{attempts},{held},{recovered},{covered},{},{done_ms},{gave_up},{checks},{decode},{fk20},{fetches},{misses},{served}",
                    params.era,
                    captured.len(),
                    withheld.len(),
                    honest.len(),
                    favoured.len(),
                    window.as_secs(),
                    distinct.len(),
                );
                let heal_cell = if all_available && mode == "E" {
                    format!(
                        "{:.0} s ({:.0} s after the verdict point)",
                        heal_all.parse::<f64>().unwrap_or(0.0) / 1e3,
                        heal_from_verdict.parse::<f64>().unwrap_or(0.0) / 1e3
                    )
                } else if all_available {
                    format!("{:.0} s", heal_all.parse::<f64>().unwrap_or(0.0) / 1e3)
                } else {
                    format!(
                        "not within {:.0} s",
                        end.saturating_duration_since(live).as_secs_f64()
                    )
                };
                let recon_cell = if k == 0 {
                    "–".to_string()
                } else {
                    join(&|i, s, _| {
                        let r = &s.reconstruction;
                        format!(
                            "R{}: {}, {}, {}, {} + {}, {}",
                            i + 1,
                            r.trigger.map_or("none".into(), |t| format!("{t:?}")),
                            r.attempts,
                            r.held,
                            r.recovered.len(),
                            r.covered.len(),
                            if r.gave_up {
                                "gave up".to_string()
                            } else {
                                r.done_at.map_or("–".into(), |t| {
                                    format!(
                                        "{:.0} s",
                                        t.saturating_duration_since(verdict_point).as_secs_f64()
                                    )
                                })
                            }
                        )
                    })
                    .replace(';', "; ")
                };
                let cpu_cell = if k == 0 {
                    "–".to_string()
                } else {
                    join(&|_, _, m| {
                        format!(
                            "{:.0} / {:.0} / {:.0}",
                            core(m.row_check_micros),
                            core(m.decode_core_micros),
                            core(m.proof_set_micros)
                        )
                    })
                    .replace(';', "; ")
                };
                out.line(&format!(
                    "| {trial} | {} | {run_name} | {} | {} | {convinced_first} | {available_end} / {} | {heal_cell} | {recon_cell} | {cpu_cell} | {honest_requests} |",
                    params.era,
                    captured.len(),
                    honest.len(),
                    honest.len(),
                ));
                for (&i, s) in honest.iter().zip(&statuses) {
                    let role = if favoured.contains(&i) {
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
                        nodes_csv,
                        "{trial},{},{beta},{run_name},{mode},{k},{},{i},{role},{},{},{},{},{heal_ms},{},{},{},{},{}",
                        params.era,
                        captured.len(),
                        custodian_of_withheld.contains(&i),
                        ms_since(s.first_verdict.map(|v| v.0), announced),
                        s.first_verdict.is_some_and(|v| v.1),
                        ms_since(s.available_at, announced),
                        match s.available_by {
                            Some(AvailableBy::Sampling) => "sampling",
                            Some(AvailableBy::Reconstruction) => "reconstruction",
                            None => "",
                        },
                        s.rounds,
                        s.requests,
                        s.failed_requests,
                        s.fallbacks,
                    );
                }
                out.file("heal-nodes.csv", &nodes_csv);
                out.file("heal-trials.csv", &trials_csv);
                out.file("heal-timeline.csv", &timeline_csv);
                let summary = out.summary.clone();
                out.file("summary.md", &summary);
                net.feed.remove(d);
                // Give running rounds time to end before the next trial clears the stores.
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
    for node in net.nodes.iter().chain(recons.iter()) {
        node.store.clear();
    }
    let summary = std::mem::take(&mut out.summary);
    out.file("summary.md", &summary);
}
