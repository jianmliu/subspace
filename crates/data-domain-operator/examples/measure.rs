//! PoC-5 step 4 measurements, in process with `MockChain`:
//!
//! - the client's ingest path: chunking and commitments on 1 and on `THREADS` threads, upload to
//!   three operators (each verifying every record against its commitment), and blocks and wall
//!   time to `Live` (receipts and one ingestion challenge per replica);
//! - the operator's time per retrieval challenge (record load, inverse FFT, opening at a fresh
//!   point, pairing, key) and per publish answer, over `CHALLENGES` permissionless challenges.
//!
//! ```bash
//! RECORDS=16 CHALLENGES=10 cargo run --release -p data-domain-operator --example measure
//! ```

#[path = "../tests/common/mod.rs"]
mod common;

use common::*;
use data_domain_client::chain::Chain;
use data_domain_client::challenger::Challenger;
use data_domain_client::records::{PreparedObject, RECORD_PAYLOAD};
use data_domain_client::types::*;
use std::time::Instant;

fn env(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn main() {
    let n = env("RECORDS", 16);
    let threads = env("THREADS", 4);
    let challenges = env("CHALLENGES", 10);
    let publishes = env("PUBLISHES", 3);
    let cores = std::thread::available_parallelism().map_or(1, |c| c.get());
    println!(
        "records {n} ({:.1} MiB payload), threads {threads}, cores {cores}",
        (n * RECORD_PAYLOAD) as f64 / (1 << 20) as f64
    );
    // Load the reference string outside the timings.
    let _ = sp_data_domain::Setup::get();

    let data = payload(n * RECORD_PAYLOAD, 42);
    let p1 = PreparedObject::new(&data, 1).unwrap();
    println!(
        "commitments, 1 thread: {:.0} ms total, {:.1} ms/record, {:.2} records/s",
        ms(p1.commit_time),
        ms(p1.commit_time) / n as f64,
        n as f64 / p1.commit_time.as_secs_f64()
    );
    let pt = PreparedObject::new(&data, threads).unwrap();
    assert_eq!(p1.commitments, pt.commitments);
    println!(
        "commitments, {threads} threads: {:.0} ms total, {:.2} records/s, {:.1} MiB/s",
        ms(pt.commit_time),
        n as f64 / pt.commit_time.as_secs_f64(),
        (n * RECORD_PAYLOAD) as f64 / (1 << 20) as f64 / pt.commit_time.as_secs_f64()
    );

    let mut sim = Sim::new(3, None);
    let t0 = Instant::now();
    let id = sim
        .writer
        .create(
            H256::repeat_byte(9),
            ObjectKind::Mutable,
            pt,
            VALUE_AT_RISK,
            10,
        )
        .unwrap();
    let up = sim.writer.upload(id).unwrap();
    println!(
        "upload to 3 operators (one thread each; each verifies every record): {:.0} ms, {:.2} records/s per replica, {} signed receipts",
        ms(up.elapsed),
        n as f64 / up.elapsed.as_secs_f64(),
        up.receipts.len()
    );
    let verify: Vec<_> = sim
        .ops
        .iter()
        .flat_map(|o| o.stats().ingest_verify_times)
        .collect();
    println!(
        "operator verification per record: {:.1} ms mean",
        mean_ms(&verify)
    );
    let blocks = sim.run_until(60, |s| s.object(id).is_live()).unwrap();
    println!(
        "create to Live: {:.0} ms wall, {blocks} blocks (receipts and 3 ingestion challenges)",
        ms(t0.elapsed())
    );

    // Permissionless challenges by a holder of the data, against each replica in turn.
    let replicas = sim.object(id).serving();
    let mut eve = Challenger::new(pair("Eve"));
    let mut cursor = sim.chain.events_since(u64::MAX).1;
    let mut done = 0;
    let before: usize = sim.ops.iter().map(|o| o.stats().answer_times.len()).sum();
    while done < challenges {
        let target = replicas[done % replicas.len()];
        let cid = match eve.commit(&*sim.chain, id, target) {
            Ok(c) => c,
            Err(_) => {
                sim.step();
                continue;
            }
        };
        for _ in 0..40 {
            if eve.outcome(&cid).is_some() {
                break;
            }
            sim.step();
            let (events, c) = sim.chain.events_since(cursor);
            cursor = c;
            eve.poll(&*sim.chain, &sim.writer.held, &events);
        }
        assert_eq!(eve.outcome(&cid), Some(Outcome::Passed));
        done += 1;
    }
    let answers: Vec<_> = sim
        .ops
        .iter()
        .flat_map(|o| o.stats().answer_times)
        .collect();
    let openings: Vec<_> = sim
        .ops
        .iter()
        .flat_map(|o| o.stats().opening_times)
        .collect();
    let mut sorted: Vec<f64> = answers.iter().map(|d| ms(*d)).collect();
    sorted.sort_by(f64::total_cmp);
    println!(
        "operator per challenge (ℓ = 1, {} answers: {} ingestion, then audits and permissionless): mean {:.0} ms, median {:.0} ms, min {:.0}, max {:.0}; of which decapsulation (opening + pairing) {:.0} ms mean",
        answers.len(),
        before,
        mean_ms(&answers),
        sorted[sorted.len() / 2],
        sorted[0],
        sorted[sorted.len() - 1],
        mean_ms(&openings)
    );
    println!(
        "challenger encapsulation per challenge (record load, inverse FFT, f(α), encapsulation): {:.1} ms mean",
        mean_ms(&eve.encapsulation_times)
    );

    for k in 0..publishes {
        let target = replicas[k % replicas.len()];
        let pid = sim.reader.publish_open(id, target, (k % n) as u32).unwrap();
        sim.run_until(5, |s| s.chain.publish_challenge(pid).is_none())
            .unwrap();
    }
    let pubs: Vec<_> = sim
        .ops
        .iter()
        .flat_map(|o| o.stats().publish_answer_times)
        .collect();
    println!(
        "operator per publish answer (inverse FFT, Fiat–Shamir point, f(z), opening): {:.0} ms mean over {}",
        mean_ms(&pubs),
        pubs.len()
    );
}
