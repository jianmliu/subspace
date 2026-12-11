//! PoC-4 steps 2 and 3: an in-process test network for data availability sampling (AIP-7).
//!
//! Starts N DSN nodes (real libp2p, TCP on localhost, Kademlia in server mode) and a writer,
//! writes synthetic data segments with hash commitments (record and segment roots, `y_1, y_2`),
//! pushes rows to
//! custodians, has every node sample every segment, and runs adversarial scenarios. At each
//! later era (step 3) custody is handed over: new custodians pull their rows from the previous
//! era's custodians while every node samples, and the previous custodians keep serving during an
//! overlap; the writer has left by then.
//!
//! ```text
//! cargo run --release -p sc-das --example das_testnet -- \
//!     --nodes 64 --segments 2 --strata 1,2,4 --out aip/aip-7-analysis/das_testnet/step3/n64
//! ```
//!
//! Options: `--nodes N` (32), `--segments 1|2` (2), `--strata LIST` (1,2,4: one era each; the
//! first is used for the adversarial runs), `--cpu P` (3: concurrent CPU-heavy jobs over all
//! nodes), `--lookup dht|known` (dht), `--out DIR`,
//! `--no-adversarial`, `--seed S`, `--max-connections C` (raise the networking crate's limit of
//! 100 connections each way; default `2 N` above 48 nodes), `--handover-segments K` (segments
//! kept pending after era 0, 1: bounds memory), `--no-previous-eras LIST` (eras in which samplers
//! do not ask the previous era's custodians during the handover), `--no-lookup-addresses`
//! (sample requests do not carry the addresses lookups returned: the behaviour before step 3b).

mod common;

use common::*;
use futures::future::join_all;
use rand::SeedableRng;
use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use sc_das::custody::closest;
use sc_das::metrics::MetricsSnapshot;
use sc_das::sampler::SamplingReport;
use sc_das::store::StoredRow;
use sc_das::writer::{load_segment, push_segment};
use sc_das::{DasConfig, EraParams};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use subspace_core_primitives::pieces::Record;
use subspace_das::custody::stratum;
use subspace_das::hash_da::commit_records;
use subspace_das::{DasSetup, DataIndex, GROUPS_PER_ROW, ROWS, RowIndex};
use subspace_networking::libp2p::PeerId;
use tokio::sync::Semaphore;

/// AIP-7 accounting of one sample: 8 index bytes, 16 cells, one proof.
const SAMPLE_BYTES: u64 = subspace_das::sample::SAMPLE_BYTES as u64;

struct Args {
    nodes: usize,
    segments: usize,
    strata: Vec<u64>,
    cpu: usize,
    lookup_dht: bool,
    out: PathBuf,
    adversarial: bool,
    seed: u64,
    max_connections: Option<u32>,
    handover_segments: usize,
    no_previous_eras: Vec<usize>,
    lookup_addresses: bool,
}

fn parse_args() -> Args {
    let mut args = Args {
        nodes: 32,
        segments: 2,
        strata: vec![1, 2, 4],
        cpu: 3,
        lookup_dht: true,
        out: PathBuf::from("das_testnet_out"),
        adversarial: true,
        seed: 1,
        max_connections: None,
        handover_segments: 1,
        no_previous_eras: Vec::new(),
        lookup_addresses: true,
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
            "--out" => args.out = PathBuf::from(v()),
            "--seed" => args.seed = v().parse().unwrap(),
            "--no-adversarial" => args.adversarial = false,
            "--no-lookup-addresses" => args.lookup_addresses = false,
            "--max-connections" => args.max_connections = Some(v().parse().unwrap()),
            "--handover-segments" => args.handover_segments = v().parse().unwrap(),
            "--no-previous-eras" => {
                args.no_previous_eras = v().split(',').map(|s| s.parse().unwrap()).collect()
            }
            other => panic!("unknown option {other}"),
        }
    }
    assert!((1..=2).contains(&args.segments));
    if args.max_connections.is_none() && args.nodes > 48 {
        args.max_connections = Some(2 * args.nodes as u32);
    }
    args
}

// ---------------------------------------------------------------------------------------------
// Custody.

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
) -> Vec<(usize, SamplingReport)> {
    for n in &net.nodes {
        n.manifests.clear();
        n.set_reconstructors(if reconstructors {
            vec![net.writer.id()]
        } else {
            Vec::new()
        });
    }
    for n in &net.nodes {
        n.set_request_log(true);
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
        "node,data_index,available,samples_ok,manifest_ok,custody_held,custody_rows,elapsed_ms,manifest_ms,verify_ms,samples,verified,rows,local_rows,first_try_rows,requests,failed_requests,timeouts,retries,fallbacks,invalid,bytes,prev_era_requests,custody_missing,custody_pulled,failed_rows\n",
    );
    for (i, r) in &reports {
        let _ = writeln!(
            csv,
            "{i},{},{},{},{},{},{},{:.1},{:.1},{:.1},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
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
            r.bytes,
            r.previous_era_requests,
            r.custody_missing,
            r.custody_pulled,
            r.failed_rows.len()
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
    let records = take_request_logs(&net.nodes);
    let none = std::collections::BTreeMap::new();
    let failed = request_csv(&records, &net.nodes, start, &none, &none, true);
    if failed.lines().count() > 1 {
        out.file(&format!("{label}-requests-failed.csv"), &failed);
    }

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
        "\n- KiB sampled per node (1,192 B per verified group): min {mn:.1}, median {med:.1}, mean {mean:.1}, p90 {p90:.1}, max {mx:.1}"
    ));
    let (mn, med, mean, p90, mx) = stats(served_kib);
    out.line(&format!(
        "- KiB served per node (1,192 B per group served): min {mn:.1}, median {med:.1}, mean {mean:.1}, p90 {p90:.1}, max {mx:.1}"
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
        "- servers: {served_req} sample requests answered, {ext} record trees built ({:.0} ms each, wall incl. queueing)",
        ext_ms as f64 / 1e3 / ext.max(1) as f64
    ));
    out.line(&format!(
        "\nSample requests by outcome:\n\n{}",
        request_summary(&records, &net.nodes, start, &none)
    ));
    let prev: u64 = reports.iter().map(|(_, r)| r.previous_era_requests).sum();
    let missing: usize = reports.iter().map(|(_, r)| r.custody_missing).sum();
    let pulled: usize = reports.iter().map(|(_, r)| r.custody_pulled).sum();
    if prev + missing as u64 > 0 {
        out.line(&format!(
            "- custody: {prev} sample requests went to custodians of the previous era; samplers lacked {missing} rows they custody at the start and pulled {pulled} while sampling"
        ));
    }
    reports
}

// ---------------------------------------------------------------------------------------------
// Handover at an era change (step 3).

/// Per row of a pending segment: the new era's self-assigned custodians and the time at which
/// the first and the last of them held it (polled every 0.5 s).
struct RowRefill {
    custodians: usize,
    first: Option<Duration>,
    all: Option<Duration>,
}

/// An era change with handover: every node computes its new topics and looks up the new
/// custodians; new custodians pull their rows from the previous era's custodians (not the
/// writer, which has left) while every node samples every pending segment; then, once custody
/// is refilled, the overlap ends and nodes drop the rows they no longer custody.
async fn handover_round(
    net: &Net,
    label: &str,
    params: EraParams,
    sample_previous: bool,
    out: &mut Out,
) {
    let pending: Vec<DataIndex> = net.feed.pending().iter().map(|s| s.data_index).collect();
    for n in &net.nodes {
        n.set_sample_previous_custodians(sample_previous);
    }
    let held_before: Vec<HashSet<(DataIndex, RowIndex)>> = net
        .nodes
        .iter()
        .map(|n| n.store.keys().into_iter().collect())
        .collect();
    let topics = assign(net, params).await;
    let lookup_start = Instant::now();
    join_all(net.nodes.iter().map(|n| n.custody.lookup_all(4))).await;
    let lookup_wall = lookup_start.elapsed();

    // Rows whose new custodians already held them (custodians in both eras).
    let mut moved = 0;
    let mut kept = 0;
    for (i, n) in net.nodes.iter().enumerate() {
        for d in &pending {
            for r in 0..=u8::MAX {
                if n.custody.is_custodian(*d, RowIndex(r)) {
                    if held_before[i].contains(&(*d, RowIndex(r))) {
                        kept += 1;
                    } else {
                        moved += 1;
                    }
                }
            }
        }
    }
    out.line(&format!(
        "\n### Handover: {label} (era {}, S_e = {}, samplers ask the previous custodians: {sample_previous})\n",
        params.era, params.strata
    ));
    let (mn, med, mean, p90, mx) = stats(topics.iter().map(|&t| t as f64).collect());
    out.line(&format!(
        "- topics custodied per node: min {mn:.0}, median {med:.0}, mean {mean:.1}, p90 {p90:.0}, max {mx:.0}; lookups of all {} topics by every node: {:.1} s wall",
        256 * params.strata,
        lookup_wall.as_secs_f64()
    ));
    out.line(&format!(
        "- custody rows of {} pending segment(s) in the new era: {} (self-assigned), {moved} to be pulled, {kept} already held by a custodian of both eras",
        pending.len(),
        moved + kept
    ));

    let before = snapshots(&net.nodes);
    let start = Instant::now();
    let deadline = start + Duration::from_secs(1500);
    let all: Vec<usize> = (0..net.nodes.len()).collect();
    let done = std::sync::atomic::AtomicBool::new(false);
    let pulls = join_all(net.nodes.iter().flat_map(|n| {
        pending
            .iter()
            .map(move |d| async move { n.ensure_custody(*d, deadline).await })
    }));
    let monitor = async {
        let mut refill: BTreeMap<(DataIndex, u8), RowRefill> = BTreeMap::new();
        for d in &pending {
            for r in 0..=u8::MAX {
                let custodians = net
                    .nodes
                    .iter()
                    .filter(|n| n.custody.is_custodian(*d, RowIndex(r)))
                    .count();
                refill.insert(
                    (*d, r),
                    RowRefill {
                        custodians,
                        first: None,
                        all: None,
                    },
                );
            }
        }
        loop {
            let now = start.elapsed();
            let mut complete = true;
            for ((d, r), row) in refill.iter_mut() {
                if row.all.is_some() {
                    continue;
                }
                let held = net
                    .nodes
                    .iter()
                    .filter(|n| {
                        n.custody.is_custodian(*d, RowIndex(*r))
                            && n.store.contains(&(*d, RowIndex(*r)))
                    })
                    .count();
                if held > 0 && row.first.is_none() {
                    row.first = Some(now);
                }
                if held == row.custodians {
                    row.all = Some(now);
                } else {
                    complete = false;
                }
            }
            if complete
                || Instant::now() >= deadline
                || done.load(std::sync::atomic::Ordering::Relaxed)
            {
                return refill;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    };
    let during = format!("{label}-during");
    let sampling = sample_round(net, &during, &pending, &all, false, false, out);
    let pulls_done = async {
        let reports = pulls.await;
        // Let the monitor see the last rows.
        tokio::time::sleep(Duration::from_secs(1)).await;
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        reports
    };
    let (reports, refill, samples) = futures::join!(pulls_done, monitor, sampling);
    let elapsed = start.elapsed();
    let after = snapshots(&net.nodes);
    let delta: Vec<MetricsSnapshot> = after.iter().zip(&before).map(|(a, b)| a.since(b)).collect();

    let missing: usize = reports.iter().map(|r| r.missing).sum();
    let failed: usize = reports.iter().map(|r| r.failed).sum();
    let pulled: u64 = delta.iter().map(|d| d.custody_pulled).sum();
    let pulled_prev: u64 = delta.iter().map(|d| d.custody_pulled_prev_era).sum();
    let rejected: u64 = delta.iter().map(|d| d.rows_rejected).sum();
    let fetch_failed: u64 = delta.iter().map(|d| d.row_fetches_failed).sum();
    let check: u64 = delta.iter().map(|d| d.row_check_micros).sum();
    let stored: u64 = delta.iter().map(|d| d.rows_stored).sum();
    let received: f64 =
        delta.iter().map(|d| d.row_bytes_received).sum::<u64>() as f64 / (1 << 20) as f64;
    out.line(&format!(
        "- handover: {pulled} rows pulled ({pulled_prev} from custodians of the previous era), {failed} of {missing} missing at the start still missing at the end, {fetch_failed} fetch attempts without the row, {rejected} rejected; {stored} row checks ({:.0} ms each, wall incl. queueing); {received:.0} MiB received; all pulls done in {:.1} s",
        check as f64 / 1e3 / stored.max(1) as f64,
        elapsed.as_secs_f64()
    ));
    let first: Vec<f64> = refill
        .values()
        .filter_map(|r| r.first)
        .map(|t| t.as_secs_f64())
        .collect();
    let full: Vec<f64> = refill
        .values()
        .filter_map(|r| r.all)
        .map(|t| t.as_secs_f64())
        .collect();
    let never = refill.values().filter(|r| r.all.is_none()).count();
    let (_, f50, _, f90, fmax) = stats(first);
    let (_, a50, _, a90, amax) = stats(full);
    out.line(&format!(
        "- refill per row (time after the era change): first new custodian holds it median {f50:.1} / p90 {f90:.1} / max {fmax:.1} s; all new custodians hold it median {a50:.1} / p90 {a90:.1} / max {amax:.1} s; rows never complete: {never} of {}",
        refill.len()
    ));
    let mut csv = String::from("data_index,row,custodians,first_s,all_s\n");
    for ((d, r), row) in &refill {
        let _ = writeln!(
            csv,
            "{d},{r},{},{},{}",
            row.custodians,
            row.first
                .map_or(String::new(), |t| format!("{:.2}", t.as_secs_f64())),
            row.all
                .map_or(String::new(), |t| format!("{:.2}", t.as_secs_f64()))
        );
    }
    out.file(&format!("{label}-refill.csv"), &csv);
    let unavailable = samples.iter().filter(|(_, r)| !r.available()).count();
    let samples_ok = samples.iter().filter(|(_, r)| r.samples_ok).count();
    let (_, s50, _, s90, smax) = stats(
        samples
            .iter()
            .map(|(_, r)| r.samples_time.as_secs_f64())
            .collect(),
    );
    let missing_at_verdict = samples.iter().filter(|(_, r)| !r.custody_held).count();
    out.line(&format!(
        "- samples alone during the handover: all 75 verified in {samples_ok} of {} node-segments, done after median {s50:.1} / p90 {s90:.1} / max {smax:.1} s; {missing_at_verdict} node-segments did not yet hold all the rows they custody at T_s",
        samples.len()
    ));
    let failed_requests: u64 = samples.iter().map(|(_, r)| r.failed_requests).sum();
    let prev_requests: u64 = samples.iter().map(|(_, r)| r.previous_era_requests).sum();
    let requests: u64 = samples.iter().map(|(_, r)| r.requests).sum();
    out.line(&format!(
        "- sampling during the handover: {} of {} node-segments available ({unavailable} false alarms); {requests} requests, {failed_requests} failed, {prev_requests} to custodians of the previous era",
        samples.len() - unavailable,
        samples.len()
    ));

    // End of the overlap: drop rows no longer custodied.
    let held_total: usize = net.nodes.iter().map(|n| n.store.len()).sum();
    let mut pruned = 0;
    for n in &net.nodes {
        n.custody.end_overlap();
        pruned += n.prune();
    }
    for d in &pending {
        let mut hist = BTreeMap::new();
        for r in 0..=u8::MAX {
            let h = net
                .nodes
                .iter()
                .filter(|n| n.store.contains(&(*d, RowIndex(r))))
                .count();
            *hist.entry(h).or_insert(0) += 1;
        }
        out.line(&format!(
            "- segment {d} after the overlap: holders per row (holders: rows) {hist:?}"
        ));
    }
    out.line(&format!(
        "- overlap ended: {pruned} of {held_total} rows held were dropped by nodes that no longer custody them"
    ));
    agreement(net, params, out);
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
        .map(|s| prepare_segment(&setup, s, &mut prep_log))
        .collect();
    let inconsistent = inconsistent_segment(&setup, &segments[0], &mut prep_log);
    if !prep_log.is_empty() {
        out.file("prepare.txt", &prep_log);
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(std::thread::available_parallelism().map_or(1, |n| n.get()))
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(run(args, setup, segments, inconsistent, out));
}

/// Segment 0 with parity row 3 replaced by unrelated data and committed as it is: an
/// inconsistent writer. Row 3 passes the root check and fails a random combination.
fn inconsistent_segment(setup: &DasSetup, seg: &SegmentData, log: &mut String) -> SegmentData {
    let mut records = Record::new_zero_vec(ROWS);
    for (record, row) in records.iter_mut().zip(&seg.rows) {
        AsMut::<[u8]>::as_mut(record).copy_from_slice(&row.record);
    }
    records[3] = source_records(u64::MAX).remove(0);
    let start = Instant::now();
    let written = commit_records(&setup.erasure_coding, records);
    let line = format!(
        "inconsistent segment (parity row 3 replaced): committed in {:.1} s",
        start.elapsed().as_secs_f64()
    );
    println!("{line}");
    log.push_str(&line);
    log.push('\n');
    SegmentData::from_written(written)
}

/// An inconsistent writer pushes all 256 rows of `seg` as segment `d` while, under `load`, every
/// node samples the given segments. Custodians of the bad row make a fraud proof and push it to
/// their peers, which verify it and pass it on. Reports when the first proof was made and when
/// each node held a valid one.
async fn fraud_round(
    net: &Net,
    label: &str,
    d: DataIndex,
    seg: &SegmentData,
    load: Option<&[DataIndex]>,
    out: &mut Out,
) {
    net.feed.announce(seg.announcement(d));
    let rows: Vec<(StoredRow, RowIndex)> = seg
        .rows
        .iter()
        .cloned()
        .zip((0..=u8::MAX).map(RowIndex))
        .collect();
    load_segment(&net.writer, d, &rows);
    let all: Vec<usize> = (0..net.nodes.len()).collect();
    let before = snapshots(&net.nodes);
    out.line(&format!(
        "\n## Inconsistent writer ({label}): segment {d}, parity row 3 replaced by unrelated data; all 256 rows pushed{}",
        if load.is_some() {
            ", while every node samples the honest segments"
        } else {
            ""
        }
    ));
    let origin = Instant::now();
    let push = push_segment(&net.writer, d, (0..=u8::MAX).map(RowIndex).collect(), 16);
    let watch = async {
        let limit = origin + Duration::from_secs(600);
        while Instant::now() < limit && !net.nodes.iter().all(|n| n.inconsistent_since(d).is_some())
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let sampling = async {
        if let Some(segments) = load {
            sample_round(
                net,
                &format!("{label}-load"),
                segments,
                &all,
                false,
                false,
                out,
            )
            .await;
        }
    };
    let (push_report, (), ()) = futures::join!(push, watch, sampling);
    settle(net).await;
    let after = snapshots(&net.nodes);
    let delta: Vec<MetricsSnapshot> = after.iter().zip(&before).map(|(a, b)| a.since(b)).collect();
    let records: Vec<_> = net.nodes.iter().map(|n| n.fraud_record(d)).collect();
    let ms = |t: Instant| t.saturating_duration_since(origin).as_secs_f64() * 1e3;
    let made: Vec<f64> = records
        .iter()
        .flatten()
        .filter(|r| r.from.is_none())
        .map(|r| ms(r.known_at))
        .collect();
    let known: Vec<f64> = records.iter().flatten().map(|r| ms(r.known_at)).collect();
    let first_made = made.iter().copied().fold(f64::INFINITY, f64::min);
    let (_, med, _, p90, max) = stats(known.clone());
    let sum = |f: &dyn Fn(&MetricsSnapshot) -> u64| delta.iter().map(f).sum::<u64>();
    let accepted = sum(&|m| m.fraud_proofs_accepted);
    out.line(&format!(
        "- push: {} rows in {:.1} s; holders of row 3 that rejected it and made a proof: {}",
        push_report.pushed,
        push_report.elapsed.as_secs_f64(),
        made.len()
    ));
    out.line(&format!(
        "- first proof made {:.0} ms after the push started; nodes holding a valid proof: {} of {}; after the push started: median {med:.0} ms, 90th percentile {p90:.0} ms, last {max:.0} ms; last node {:.0} ms after the first proof",
        first_made,
        known.len(),
        net.nodes.len(),
        max - first_made
    ));
    out.line(&format!(
        "- offers sent {}; proofs sent {}, received {}, accepted {accepted}, invalid {}; verification {:.0} ms per accepted proof; {} proof bytes on the wire",
        sum(&|m| m.fraud_offers_sent),
        sum(&|m| m.fraud_proofs_sent),
        sum(&|m| m.fraud_proofs_received),
        sum(&|m| m.fraud_proofs_invalid),
        sum(&|m| m.fraud_verify_micros) as f64 / 1e3 / accepted.max(1) as f64,
        sum(&|m| m.fraud_proofs_sent) * FRAUD_PROOF_BYTES
    ));
    let mut csv = String::from("node,made,known_ms\n");
    for (i, r) in records.iter().enumerate() {
        let _ = writeln!(
            csv,
            "{i},{},{}",
            r.as_ref().is_some_and(|r| r.from.is_none()),
            r.as_ref()
                .map_or(String::new(), |r| format!("{:.0}", ms(r.known_at)))
        );
    }
    out.file(&format!("fraud-{label}.csv"), &csv);
    net.feed.remove(d);
    for n in net.nodes.iter().chain([&net.writer]) {
        n.store.remove_segment(d);
    }
}

/// Encoded size of a fraud proof from a source half (1 MiB of chunks, the path and `y`).
const FRAUD_PROOF_BYTES: u64 = 1_057_036;

async fn run(
    args: Args,
    _setup: Arc<DasSetup>,
    segments: Vec<SegmentData>,
    inconsistent: SegmentData,
    mut out: Out,
) {
    let cpu = Arc::new(Semaphore::new(args.cpu));
    let start = Instant::now();
    let config = DasConfig {
        cpu: Arc::clone(&cpu),
        // Sample checks have their own permits, so that the custody intake of a handover
        // (hundreds of row checks on the shared cores) does not queue every node's samples.
        verify_cpu: Some(Arc::new(Semaphore::new(args.cpu))),
        extended_cache_rows: 160,
        // Long enough for the CPU-bound handover of the test network; the harness ends the
        // overlap once custody is refilled.
        handover_overlap: Duration::from_secs(1800),
        dial_lookup_addresses: args.lookup_addresses,
        ..DasConfig::default()
    };
    let net = start_net(
        args.nodes,
        args.seed,
        config,
        args.lookup_dht,
        args.max_connections,
    )
    .await;
    out.line(&format!(
        "# DAS test network: {} nodes + writer, {} segment(s), lookup {}, {} shared CPU permits, {} threads, connection limit {}\n\nnetwork up in {:.1} s",
        args.nodes,
        args.segments,
        if args.lookup_dht { "Kademlia get_closest_peers" } else { "known peer set" },
        args.cpu,
        std::thread::available_parallelism().map_or(1, |n| n.get()),
        args.max_connections.map_or("default (100)".to_string(), |c| c.to_string()),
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
        let pending: Vec<DataIndex> = net.feed.pending().iter().map(|s| s.data_index).collect();
        if era == 0 {
            push_round(&net, &label, &data, params, &mut out).await;
        } else {
            let previous = !args.no_previous_eras.contains(&era);
            handover_round(
                &net,
                &format!("handover-s{strata}"),
                params,
                previous,
                &mut out,
            )
            .await;
        }
        let indices: Vec<DataIndex> = if era == 0 { indices.clone() } else { pending };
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
            // Bound memory: the adversarial segments below are served from new extensions.
            for n in &net.nodes {
                n.store.clear_extended();
            }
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

            // An inconsistent writer, on a quiet network and while every node samples.
            fraud_round(
                &net,
                "quiet",
                DataIndex(1002),
                &inconsistent,
                None,
                &mut out,
            )
            .await;
            fraud_round(
                &net,
                "loaded",
                DataIndex(1003),
                &inconsistent,
                Some(&indices),
                &mut out,
            )
            .await;
        }
        if era == 0 {
            // The writer leaves (from now on custody is handed over between custodians), and
            // segments beyond `--handover-segments` become `Live` (dropped), which bounds the
            // memory of two eras' custody during the overlap.
            net.writer.store.clear();
            for (d, _) in data.iter().skip(args.handover_segments) {
                net.feed.remove(*d);
                for n in &net.nodes {
                    n.store.remove_segment(*d);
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
