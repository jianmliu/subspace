//! `poc5_fs_ingest` measurements: checking records by Fiat–Shamir openings instead of
//! recomputing their commitments.
//!
//! 1. Per record, on the calling thread (pin it with `taskset -c N` for one-core figures):
//!    the check by recomputation (inverse FFT and a 2^15-point MSM), the check by opening (with
//!    its parts: scalars and BLAKE3 hash for `z`, barycentric evaluation, pairing check), and
//!    the writer's cost (commitment alone; commitment and opening sharing one inverse FFT).
//! 2. End to end in process (`MockChain`, three operators in memory), for each mode: prepare
//!    (commitments, and openings in Opening mode) on `THREADS` threads, upload to three
//!    operators (one thread per replica), create to `Live`, and a verified read of the object.
//!
//! ```bash
//! RECORDS=16 REPS=8 MODES=recompute,opening \
//!   cargo run --release -p data-domain-operator --example fs_ingest
//! ```

#[path = "../tests/common/mod.rs"]
mod common;

use common::*;
use data_domain_client::chain::Chain;
use data_domain_client::records::{self, RECORD_PAYLOAD, VerifyMode};
use data_domain_client::types::*;
use sp_data_domain::{Record, Setup, check_opening, curve, publish};
use std::time::{Duration, Instant};

fn env(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn stats(v: &[Duration]) -> String {
    let mut ms: Vec<f64> = v.iter().map(|d| d.as_secs_f64() * 1e3).collect();
    ms.sort_by(f64::total_cmp);
    let mean = ms.iter().sum::<f64>() / ms.len() as f64;
    format!(
        "mean {mean:.1} ms, median {:.1}, min {:.1}, max {:.1} (n = {})",
        ms[ms.len() / 2],
        ms[0],
        ms[ms.len() - 1],
        ms.len()
    )
}

fn timed<T>(f: impl FnOnce() -> T) -> (T, Duration) {
    let s = Instant::now();
    let out = f();
    (out, s.elapsed())
}

fn per_record(reps: usize) {
    let setup = Setup::get();
    let verifier = setup.verifier();
    let recs = records::split(&payload(reps * RECORD_PAYLOAD, 77));
    let mut t_recompute = Vec::new();
    let mut t_opening = Vec::new();
    let mut t_hash = Vec::new();
    let mut t_bary = Vec::new();
    let mut t_pair = Vec::new();
    let mut t_commit = Vec::new();
    let mut t_commit_open = Vec::new();
    let mut t_open_only = Vec::new();
    for r in &recs {
        let (com, tc) = timed(|| records::commit(&setup, r).unwrap());
        t_commit.push(tc);
        let ((com2, opening), tco) = timed(|| records::commit_and_open(&setup, r).unwrap());
        assert_eq!(com, com2);
        t_commit_open.push(tco);
        let (o2, to) = timed(|| records::opening_for(&setup, r, &com).unwrap());
        assert_eq!(o2, opening);
        t_open_only.push(to);

        let (ok, tr) = timed(|| records::verify(&setup, r, &com));
        assert!(ok);
        t_recompute.push(tr);
        let (ok, tv) = timed(|| records::verify_opening(&verifier, r, &com, &opening));
        assert!(ok);
        t_opening.push(tv);

        // The opening check's parts.
        let ((data, z), th) = timed(|| {
            let data = records::scalars(r);
            let z = publish::point(&com, &data);
            (data, z)
        });
        t_hash.push(th);
        let (fz, tb) = timed(|| {
            let values: Vec<_> = data.iter().map(|b| curve::fr_decode(b).unwrap()).collect();
            publish::evaluate_barycentric(&values, &z).unwrap()
        });
        t_bary.push(tb);
        let (ok, tp) = timed(|| {
            let y = curve::fr_decode(&opening.y).unwrap();
            // The identity is allowed, as in `publish::verify` (an all-zero record).
            let proof = curve::g1_decode_or_identity(&opening.proof).unwrap();
            let c = curve::g1_decode_or_identity(&com).unwrap();
            use kzg::Fr as _;
            y.equals(&fz) && check_opening(&verifier, &c, &z, &y, &proof)
        });
        assert!(ok);
        t_pair.push(tp);
    }
    // Sanity: the opening equals the publish answer of the record.
    let rec = Record::from_payload(&setup, &recs[0]).unwrap();
    let (y, _) = publish::answer(&setup, &rec);
    let (_, o) = records::commit_and_open(&setup, &recs[0]).unwrap();
    use kzg::Fr as _;
    assert_eq!(y.to_bytes(), o.y);

    println!("== per record, calling thread ==");
    println!(
        "check by recomputation (iFFT + MSM): {}",
        stats(&t_recompute)
    );
    println!("check by opening (total):            {}", stats(&t_opening));
    println!("  scalars + BLAKE3 + HashToFr (z):   {}", stats(&t_hash));
    println!("  decode + barycentric f(z):         {}", stats(&t_bary));
    println!("  decode + KZG check (2 pairings):   {}", stats(&t_pair));
    println!("writer: commitment only:             {}", stats(&t_commit));
    println!(
        "writer: commitment + opening:        {}",
        stats(&t_commit_open)
    );
    println!(
        "operator: opening of a held record:  {}",
        stats(&t_open_only)
    );
}

fn end_to_end(n: usize, threads: usize, mode: VerifyMode) {
    println!("== end to end, {mode:?}, {n} records, 3 operators in memory ==");
    let mut sim = Sim::with_mode(3, None, mode);
    let data = payload(n * RECORD_PAYLOAD, 42);
    let prepared = sim.prepare(&data, threads);
    let prep = prepared.commit_time;
    println!(
        "writer prepare on {threads} threads: {:.0} ms ({:.2} records/s)",
        ms(prep),
        n as f64 / prep.as_secs_f64()
    );
    let t0 = Instant::now();
    let id = sim
        .writer
        .create(
            H256::repeat_byte(9),
            ObjectKind::Mutable,
            prepared,
            VALUE_AT_RISK,
            10,
        )
        .unwrap();
    let up = sim.writer.upload(id).unwrap();
    let verify: Vec<_> = sim
        .ops
        .iter()
        .flat_map(|o| o.stats().ingest_verify_times)
        .collect();
    println!(
        "upload to 3 operators: {:.0} ms, {:.2} records/s per replica, {:.1} MiB/s per replica; operator check per record {}",
        ms(up.elapsed),
        n as f64 / up.elapsed.as_secs_f64(),
        (n * RECORD_PAYLOAD) as f64 / (1 << 20) as f64 / up.elapsed.as_secs_f64(),
        stats(&verify)
    );
    let t_live = Instant::now();
    let blocks = sim.run_until(60, |s| s.object(id).is_live()).unwrap();
    println!(
        "upload end to Live: {:.0} ms, {blocks} blocks (receipts, 3 ingestion challenges); create to Live {:.0} ms; prepare + create to Live {:.0} ms",
        ms(t_live.elapsed()),
        ms(t0.elapsed()),
        ms(t0.elapsed() + prep)
    );
    let (read, tr) = timed(|| sim.reader.read(id).unwrap());
    assert_eq!(read.data, data);
    let computed: u32 = sim.ops.iter().map(|o| o.stats().openings_computed).sum();
    println!(
        "verified read of the object (one thread): {:.0} ms, of which checks {:.0} ms ({:.1} ms/record); by opening {}, by recomputation {}; openings computed by operators {computed}",
        ms(tr),
        ms(read.verify_time),
        ms(read.verify_time) / n as f64,
        read.by_opening,
        read.by_recompute
    );
    // Publish answers (the reader's deposit pays): from the stored opening in Opening mode.
    let replicas = sim.object(id).serving();
    for k in 0..3usize {
        let pid = sim
            .reader
            .publish_open(id, replicas[k % replicas.len()], (k % n) as u32)
            .unwrap();
        sim.run_until(5, |s| s.chain.publish_challenge(pid).is_none())
            .unwrap();
    }
    let pubs: Vec<_> = sim
        .ops
        .iter()
        .flat_map(|o| o.stats().publish_answer_times)
        .collect();
    let stored: u32 = sim
        .ops
        .iter()
        .map(|o| o.stats().publish_answers_from_stored)
        .sum();
    println!(
        "operator per publish answer: {} ({stored} from a stored opening)",
        stats(&pubs)
    );
}

fn main() {
    let n = env("RECORDS", 16);
    let reps = env("REPS", 8);
    let threads = env("THREADS", 4);
    let modes = std::env::var("MODES").unwrap_or_else(|_| "recompute,opening".into());
    let _ = Setup::get();
    if reps > 0 {
        per_record(reps);
    }
    for m in modes.split(',').filter(|m| !m.is_empty()) {
        let mode = match m {
            "recompute" => VerifyMode::Recompute,
            "opening" => VerifyMode::Opening,
            other => panic!("unknown mode {other}"),
        };
        end_to_end(n, threads, mode);
    }
}
