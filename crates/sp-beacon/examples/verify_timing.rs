//! Native cost of verifying quicknet entries: one per block (`verify_entry`), and batched for
//! sync (`verify_entries_batch`), on the 300 recorded rounds.
//!
//! cargo run --release -p sp-beacon --example verify_timing

use sp_beacon::*;
use std::time::Instant;

fn main() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../aip/aip-2-analysis/drand_sp1/quicknet_34537000_300.jsonl"
    );
    let entries: Vec<BeaconEntry> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            let sig = hex::decode(v["signature"].as_str().unwrap()).unwrap();
            BeaconEntry {
                round: v["round"].as_u64().unwrap(),
                signature: sig.try_into().unwrap(),
            }
        })
        .collect();
    let pk = QUICKNET.public_key;
    // warm-up
    for e in entries.iter().take(10) {
        verify_entry(&pk, e).unwrap();
    }
    let reps = 3;
    let start = Instant::now();
    for _ in 0..reps {
        for e in &entries {
            verify_entry(&pk, e).unwrap();
        }
    }
    let single = start.elapsed().as_secs_f64() / (reps * entries.len()) as f64;
    println!(
        "verify_entry: {:.3} ms per entry ({} entries x {reps})",
        single * 1e3,
        entries.len()
    );
    for n in [10usize, 100, 300] {
        let start = Instant::now();
        for _ in 0..reps {
            verify_entries_batch(&pk, &entries[..n]).unwrap();
        }
        let t = start.elapsed().as_secs_f64() / reps as f64;
        println!(
            "verify_entries_batch({n}): {:.2} ms total, {:.3} ms per entry ({:.1}x faster)",
            t * 1e3,
            t * 1e3 / n as f64,
            single * n as f64 / t
        );
    }
    let start = Instant::now();
    let n = 100_000u64;
    let mut acc = 0u8;
    for s in 0..n {
        acc ^= global_challenge(&entries[0].signature, &[7; 32], s)[0];
    }
    println!(
        "global_challenge: {:.0} ns each (checksum {acc})",
        start.elapsed().as_secs_f64() * 1e9 / n as f64
    );
    // One era of beacon entries: 2,016 blocks at about 6.1 s is 4,100 rounds.
    println!(
        "one era (about 4,100 rounds) batched: about {:.2} s",
        4100.0 * 1e-3 * {
            let start = Instant::now();
            verify_entries_batch(&pk, &entries).unwrap();
            start.elapsed().as_secs_f64() * 1e3 / entries.len() as f64
        }
    );
}
