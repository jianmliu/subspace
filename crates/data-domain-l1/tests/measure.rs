//! PoC-5 step 5 measurements on the development chain (design Section 7), `#[ignore]`d:
//!
//! - `wasm_costs`: the Wasm cost, length, declared weight and fee of every call kind, with a
//!   `System::remark` baseline; D1 and D2 at `ℓ` = 1 and 4; 1 MiB publish answers against the
//!   block length (six answers due in one block).
//! - `create_at_scale`: `create` with 100 operators and up to 2,000 objects; state per object
//!   and per operator.
//! - `one_gib_live_and_migration`: time to `Live` of a 1 GiB object on three operators, and
//!   migration (repair) throughput to a fourth.
//!
//! ```bash
//! L1_STATS_DIR=aip/aip-4-analysis/poc5_step5/data \
//!   cargo test --release -p data-domain-l1 --test measure -- --ignored --nocapture --test-threads 1
//! ```

mod common;

use common::*;
use data_domain_client::chain::{Chain, account_of};
use data_domain_client::challenger::{Challenger, ChallengerMode};
use data_domain_client::records::{RECORD_PAYLOAD, VerifyMode};
use data_domain_client::types::*;
use data_domain_l1::CallStat;
use parity_scale_codec::Encode;
use std::collections::BTreeMap;
use std::io::Write;
use std::time::Instant;
use subspace_runtime_primitives::AI3;
use subspace_test_runtime::{Runtime, RuntimeCall};

fn stats_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("L1_STATS_DIR").map(std::path::PathBuf::from)
}

fn uptime() -> String {
    std::fs::read_to_string("/proc/loadavg").unwrap_or_default()
}

fn write_calls(label: &str, calls: &[CallStat]) {
    let Some(dir) = stats_dir() else { return };
    std::fs::create_dir_all(&dir).unwrap();
    let mut f = std::fs::File::create(dir.join(format!("{label}_calls.csv"))).unwrap();
    writeln!(
        f,
        "block,call,len_bytes,apply_us,validate_us,declared_weight_ps,fee,error"
    )
    .unwrap();
    for c in calls {
        writeln!(
            f,
            "{},{},{},{},{},{},{},{}",
            c.block,
            c.name,
            c.len,
            c.apply.as_micros(),
            c.validate.as_micros(),
            c.weight,
            c.fee,
            c.error.clone().unwrap_or_default()
        )
        .unwrap();
    }
}

/// Per call name: count, median and max apply time (µs), mean length, declared weight, mean fee.
fn summarize(label: &str, calls: &[CallStat]) -> String {
    let mut by: BTreeMap<String, Vec<&CallStat>> = BTreeMap::new();
    for c in calls.iter().filter(|c| c.error.is_none()) {
        by.entry(c.name.clone()).or_default().push(c);
    }
    let mut out = format!(
        "[{label}] call | n | apply median µs | apply max µs | validate median µs | len bytes | declared weight µs | fee (AI3)\n"
    );
    for (name, v) in by {
        let mut t: Vec<u128> = v.iter().map(|c| c.apply.as_micros()).collect();
        t.sort();
        let mut val: Vec<u128> = v.iter().map(|c| c.validate.as_micros()).collect();
        val.sort();
        let len = v.iter().map(|c| c.len).sum::<usize>() / v.len();
        let w = v.iter().map(|c| c.weight).max().unwrap() as f64 / 1e6;
        let fee = v.iter().map(|c| c.fee).sum::<u128>() as f64 / v.len() as f64 / AI3 as f64;
        out += &format!(
            "[{label}] {name} | {} | {} | {} | {} | {len} | {w:.0} | {fee:.6}\n",
            v.len(),
            t[t.len() / 2],
            t[t.len() - 1],
            val[val.len() / 2],
        );
    }
    out
}

/// Runs one challenge by `eve` against `target` to its outcome.
fn run_challenge(
    sim: &mut Sim,
    eve: &mut Challenger,
    cursor: &mut u64,
    id: ObjectId,
    target: OperatorId,
) -> Outcome {
    let cid = loop {
        match eve.commit(&*sim.chain, id, target) {
            Ok(c) => break c,
            Err(e) if e.is("ChallengeOpen") => sim.step(),
            Err(e) => panic!("{e}"),
        }
    };
    for _ in 0..40 {
        if let Some(o) = eve.outcome(&cid) {
            return o;
        }
        sim.step();
        let (events, c) = sim.chain.events_since(*cursor);
        *cursor = c;
        eve.poll(&*sim.chain, &sim.writer.held, &events);
    }
    panic!("no outcome");
}

#[test]
#[ignore]
fn wasm_costs() {
    println!("load: {}", uptime());
    let mut sim = Sim::new(3);
    let (id, _) = sim.live_object(2 * RECORD_PAYLOAD, 31);
    let eve_pair = pair("Eve");
    // Baseline: an empty remark, 5 per block.
    for _ in 0..4 {
        for _ in 0..5 {
            sim.chain
                .submit_runtime_call(
                    &eve_pair,
                    RuntimeCall::System(frame_system::Call::remark { remark: vec![] }),
                )
                .unwrap();
        }
        sim.step();
    }
    // Challenges by width: honest, D1, D2, abandoned.
    let replicas = sim.object(id).serving();
    let mut eve = Challenger::new(eve_pair.clone());
    let mut cursor = sim.chain.events_since(u64::MAX).1;
    let mut n = 0;
    for width in [1u32, 4] {
        eve.width = width;
        for (mode, expected) in [
            (ChallengerMode::Honest, Outcome::Passed),
            (ChallengerMode::WrongBeta, Outcome::ChallengerFault),
            (ChallengerMode::WrongKeyHash, Outcome::ChallengerFault),
            (ChallengerMode::Honest, Outcome::Passed),
            (ChallengerMode::WrongKeyHash, Outcome::ChallengerFault),
        ] {
            eve.mode = mode;
            let target = replicas[n % replicas.len()];
            n += 1;
            let got = run_challenge(&mut sim, &mut eve, &mut cursor, id, target);
            assert_eq!(got, expected, "{mode:?} at width {width}");
        }
    }
    // Publish challenges: two records from each of the three replicas, all opened in one
    // block, so six 1 MiB answers are due in the next one (3.75 MiB for normal extrinsics).
    let mut pids = Vec::new();
    for &op in &replicas {
        for index in 0..2 {
            pids.push(sim.reader.publish_open(id, op, index).unwrap());
        }
    }
    let opened_at = sim.chain.best_number();
    sim.run_until(10, |s| {
        pids.iter().all(|p| s.chain.publish_challenge(*p).is_none())
    })
    .expect("all answered");
    let answered: Vec<(BlockNumber, PublishId)> = sim
        .chain
        .all_events()
        .into_iter()
        .filter_map(|e| match e.event {
            Event::PublishChallengeAnswered { id } if pids.contains(&id) => Some((e.block, id)),
            _ => None,
        })
        .collect();
    println!("[wasm] publish challenges opened in block {opened_at}, answered: {answered:?}");
    let rejected = sim
        .chain
        .call_stats()
        .iter()
        .filter(|c| c.name.ends_with("publish_answer") && c.error.is_some())
        .count();
    println!("[wasm] publish answers that failed dispatch: {rejected}");
    for b in sim
        .chain
        .block_stats()
        .iter()
        .filter(|b| b.number > opened_at && b.number <= opened_at + 3)
    {
        println!(
            "[wasm] block {}: {} extrinsics, {} bytes, weight {:.1} ms, build+import {:.0} ms",
            b.number,
            b.extrinsics,
            b.length,
            b.weight as f64 / 1e9,
            ms(b.import)
        );
    }
    // Fees the runtime charges (query_info), for the record of each call kind.
    let calls = sim.chain.call_stats();
    println!("{}", summarize("wasm", &calls));
    write_calls("wasm", &calls);
    let blocks = sim.chain.block_stats();
    if let Some(dir) = stats_dir() {
        let mut f = std::fs::File::create(dir.join("wasm_blocks.csv")).unwrap();
        writeln!(f, "block,extrinsics,length_bytes,weight_ps,import_us").unwrap();
        for b in blocks {
            writeln!(
                f,
                "{},{},{},{},{}",
                b.number,
                b.extrinsics,
                b.length,
                b.weight,
                b.import.as_micros()
            )
            .unwrap();
        }
    }
    let p = sim.chain.with_state(|| {
        (
            pallet_transaction_payment::NextFeeMultiplier::<Runtime>::get(),
            subspace_test_runtime::TransactionFees::transaction_byte_fee(),
        )
    });
    println!("[wasm] fee multiplier {:?}, byte fee {}", p.0, p.1);
    println!("load: {}", uptime());
}

#[test]
#[ignore]
fn create_at_scale() {
    println!("load: {}", uptime());
    let n_ops = 100usize;
    let mut accounts: Vec<(AccountId, Balance)> = (0..n_ops)
        .map(|i| (account_of(&pair(&format!("Op{i}"))), ENDOWMENT))
        .collect();
    accounts.push((account_of(&pair("Writer")), 1_000_000 * AI3));
    let chain = data_domain_l1::DevChain::new(&accounts);
    for i in 0..n_ops {
        chain
            .submit(
                &pair(&format!("Op{i}")),
                Call::Register {
                    bond: OPERATOR_BOND,
                    profile: profile(i),
                    endpoint: format!("local://op{i}").into_bytes(),
                    price_per_mib_era: PRICE_PER_MIB_ERA,
                },
            )
            .unwrap();
        if i % 25 == 24 {
            chain.advance();
        }
    }
    chain.advance();
    let writer = pair("Writer");
    let com = [0u8; 48];
    let mut com = com;
    // The identity's compressed encoding: a valid point.
    com[0] = 0xc0;
    let mut created = 0u32;
    let mut rows = Vec::new();
    let per_block = 20;
    for target in [10u32, 100, 1_000, 2_000] {
        while created < target {
            for _ in 0..per_block.min(target - created) {
                chain
                    .submit(
                        &writer,
                        Call::Create {
                            key: H256::from_low_u64_be(created as u64),
                            kind: ObjectKind::Mutable,
                            commitments: vec![com],
                            size: RECORD_PAYLOAD as u64,
                            value_at_risk: AI3 / 1_000,
                            lease_eras: 1,
                            refund_to: account_of(&writer),
                        },
                    )
                    .unwrap();
                created += 1;
            }
            chain.advance();
        }
        let calls: Vec<_> = chain
            .call_stats()
            .into_iter()
            .filter(|c| c.name.ends_with("::create"))
            .collect();
        let last: Vec<u128> = calls
            .iter()
            .rev()
            .take(per_block as usize)
            .map(|c| c.apply.as_micros())
            .collect();
        let mut sorted = last.clone();
        sorted.sort();
        rows.push((target, sorted[sorted.len() / 2]));
        println!(
            "[scale] {n_ops} operators, {target} objects: create apply median {} µs (last {} calls)",
            sorted[sorted.len() / 2],
            last.len()
        );
    }
    // State per object and per operator (encoded values; keys add 16+16+8+8 bytes each).
    let (obj_bytes, op_bytes, handle_bytes) = chain.with_state(|| {
        (
            pallet_data_domain::Objects::<Runtime>::get(0)
                .unwrap()
                .encoded_size(),
            pallet_data_domain::Operators::<Runtime>::get(0)
                .unwrap()
                .encoded_size(),
            pallet_data_domain::Handles::<Runtime>::iter().count(),
        )
    });
    println!(
        "[scale] state: object {obj_bytes} bytes (1 record, 3 replicas), operator {op_bytes} bytes, {handle_bytes} handles"
    );
    let calls = chain.call_stats();
    println!("{}", summarize("scale", &calls));
    write_calls("scale", &calls);
    if let Some(dir) = stats_dir() {
        let mut f = std::fs::File::create(dir.join("scale_create.csv")).unwrap();
        writeln!(f, "operators,objects,create_apply_median_us").unwrap();
        for (objects, t) in rows {
            writeln!(f, "{n_ops},{objects},{t}").unwrap();
        }
    }
    println!("load: {}", uptime());
}

#[test]
#[ignore]
fn one_gib_live_and_migration() {
    println!("load: {}", uptime());
    let threads: usize = std::env::var("THREADS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2);
    let mib: usize = std::env::var("MIB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1024);
    let dir = tempfile::tempdir().unwrap();
    let mut sim = Sim::with(4, Some(dir.path()), VerifyMode::Opening, |_| {});
    let data = payload(mib << 20, 41);
    let n = records(data.len());
    let t0 = Instant::now();
    let prepared = sim.prepare(&data, threads);
    let t_prepare = t0.elapsed();
    drop(data);
    println!(
        "[gib] {mib} MiB, {n} records: commitments and openings on {threads} threads {:.1} s ({:.0} ms per record per thread)",
        t_prepare.as_secs_f64(),
        ms(t_prepare) * threads as f64 / n as f64
    );
    let t1 = Instant::now();
    let id = sim
        .writer
        .create(
            H256::repeat_byte(41),
            ObjectKind::Mutable,
            prepared,
            VALUE_AT_RISK,
            10,
        )
        .unwrap();
    let created_at = sim.chain.best_number();
    let up = sim.writer.upload(id).unwrap();
    let t_upload = t1.elapsed();
    println!(
        "[gib] upload to 3 operators: {:.1} s ({} receipts)",
        t_upload.as_secs_f64(),
        up.receipts.len()
    );
    let blocks = sim
        .run_until(100, |s| s.object(id).is_live())
        .expect("Live");
    let t_live = t1.elapsed();
    println!(
        "[gib] create to Live: {:.1} s, {} blocks after the create block {created_at}",
        t_live.as_secs_f64(),
        blocks
    );
    for op in &sim.ops {
        let s = op.stats();
        if s.records_ingested > 0 {
            println!(
                "[gib] op {:?}: ingested {} records, verify {:.1} ms mean",
                op.id(),
                s.records_ingested,
                mean_ms(&s.ingest_verify_times)
            );
        }
    }
    // Migration to the spare: records fetched from serving replicas, checked by opening.
    let obj = sim.object(id);
    let exiting = obj.replicas[0].operator;
    let spare = (0..4u32).find(|o| obj.replica(*o).is_none()).unwrap();
    sim.op_mut(exiting).request_exit().unwrap();
    let t2 = Instant::now();
    let mut fetched_at = None;
    let blocks = sim
        .run_until(200, |s| {
            if fetched_at.is_none() && s.op(spare).stats().repair_records_fetched == n {
                fetched_at = Some(t2.elapsed());
            }
            s.object(id)
                .replica(spare)
                .is_some_and(|r| r.state == ReplicaState::Live)
        })
        .expect("migrated");
    let t_mig = t2.elapsed();
    let fetched = fetched_at.unwrap_or(t_mig);
    println!(
        "[gib] migration: {n} records fetched in {:.1} s ({:.1} records/s, {:.1} MiB/s); replacement Live after {:.1} s, {blocks} blocks",
        fetched.as_secs_f64(),
        n as f64 / fetched.as_secs_f64(),
        n as f64 * RECORD_PAYLOAD as f64 / (1 << 20) as f64 / fetched.as_secs_f64(),
        t_mig.as_secs_f64()
    );
    let calls = sim.chain.call_stats();
    println!("{}", summarize("gib", &calls));
    write_calls("gib", &calls);
    println!("load: {}", uptime());
}
