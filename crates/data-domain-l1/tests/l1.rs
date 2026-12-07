//! PoC-5 step 5: the L1 scenarios of the PoC-5 design (Section 8.2) on the farmerless
//! development chain: `pallet-data-domain` in `subspace-test-runtime`, executed in Wasm by a
//! `MockConsensusNode`, with signed extrinsics, fees and the transaction pool; operators and
//! clients in process with real `sp-data-domain` cryptography on full 1 MiB records.
//!
//! Records are checked by Fiat–Shamir openings (AIP-4's mode) except where a test says
//! otherwise. With `L1_STATS_DIR` set, each test writes the measurements of every extrinsic and
//! block to `<dir>/<test>_calls.csv` and `<dir>/<test>_blocks.csv`.

mod common;

use common::*;
use data_domain_client::chain::{Chain, account_of};
use data_domain_client::challenger::{Challenger, ChallengerMode};
use data_domain_client::reader::RecordFault;
use data_domain_client::records::{RECORD_PAYLOAD, VerifyMode};
use data_domain_client::transport::TransportError;
use data_domain_client::types::*;
use data_domain_client::writer::ClientError;
use std::io::Write;

/// Writes the chain's measurements if `L1_STATS_DIR` is set.
pub fn dump(sim: &Sim, label: &str) {
    report(sim, label);
    let Some(dir) = std::env::var_os("L1_STATS_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut f = std::fs::File::create(dir.join(format!("{label}_calls.csv"))).unwrap();
    writeln!(
        f,
        "block,call,len_bytes,apply_us,validate_us,declared_weight_ps,fee,error"
    )
    .unwrap();
    for c in sim.chain.call_stats() {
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
            c.error.unwrap_or_default()
        )
        .unwrap();
    }
    let mut f = std::fs::File::create(dir.join(format!("{label}_blocks.csv"))).unwrap();
    writeln!(f, "block,extrinsics,length_bytes,weight_ps,import_us").unwrap();
    for b in sim.chain.block_stats() {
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

fn spare_of(obj: &ObjectInfo, n: u32) -> OperatorId {
    (0..n).find(|o| obj.replica(*o).is_none()).unwrap()
}

/// Create → upload with signed receipts → on-chain receipts → ingestion challenges → `Live`;
/// tampered and unassigned uploads rejected; a verified read returns the payload.
fn ingest_receipts_and_live(mode: VerifyMode, label: &str) {
    let dir = tempfile::tempdir().unwrap();
    let mut sim = Sim::with(4, Some(dir.path()), mode, |_| {});
    let len = RECORD_PAYLOAD + 12_345;
    let data = payload(len, 1);
    let prepared = sim.prepare(&data, 2);
    let commitments = prepared.commitments.clone();
    let opening0 = prepared.opening(0);
    let id = sim
        .writer
        .create(
            H256::repeat_byte(1),
            ObjectKind::Mutable,
            prepared,
            VALUE_AT_RISK,
            10,
        )
        .unwrap();
    // The commitment list is read from the block body (of the pending block here).
    assert_eq!(sim.chain.commitments(id).unwrap(), commitments);
    let obj = sim.object(id);
    assert!(matches!(obj.state, ObjectState::Pending { .. }));
    assert_eq!(obj.replicas.len(), 3);

    let up = sim.writer.upload(id).unwrap();
    assert_eq!(up.receipts.len(), 2 * 3);
    assert!(up.receipts.iter().all(|r| r.verify()));
    let assigned = obj.replicas[0].operator;
    let endpoint = sim.chain.operator(assigned).unwrap().endpoint;
    let mut bad = data_domain_client::records::split(&data).remove(0);
    bad[7] ^= 1;
    use data_domain_client::transport::Transport;
    assert!(matches!(
        sim.net.put_record(&endpoint, id, 0, bad, opening0),
        Err(TransportError::Rejected(_))
    ));
    let spare_ep = sim.chain.operator(spare_of(&obj, 4)).unwrap().endpoint;
    assert!(matches!(
        sim.net
            .put_record(&spare_ep, id, 0, vec![0; RECORD_PAYLOAD], None),
        Err(TransportError::Refused(_))
    ));

    let blocks = sim.run_until(60, |s| s.object(id).is_live()).unwrap();
    println!("[{label}] Live after {blocks} blocks");
    // The commitment list is still there once the block is imported (from its body).
    assert_eq!(sim.chain.commitments(id).unwrap(), commitments);
    let ev = sim.events();
    let receipts = ev
        .iter()
        .filter(|e| matches!(e, Event::ReceiptAccepted { object, .. } if *object == id))
        .count();
    assert_eq!(receipts, 3);
    let passed = sim
        .writer
        .challenger
        .resolved
        .iter()
        .filter(|r| r.kind == ChallengeKind::Ingestion && r.outcome == Outcome::Passed)
        .count();
    assert_eq!(passed, 3, "one passed ingestion challenge per replica");
    for rep in &sim.object(id).replicas {
        assert_eq!(rep.state, ReplicaState::Live);
        assert_eq!(sim.op(rep.operator).store().len(), 2);
    }
    let read = sim.reader.read(id).unwrap();
    assert_eq!(read.data, data);
    assert!(read.rejected.is_empty());
    dump(&sim, label);
}

#[test]
fn ingest_receipts_and_live_opening() {
    ingest_receipts_and_live(VerifyMode::Opening, "ingest_opening");
}

#[test]
fn ingest_receipts_and_live_recompute() {
    ingest_receipts_and_live(VerifyMode::Recompute, "ingest_recompute");
}

/// Design 8.2 "Happy path" (with a small object; 1 GiB in `measure.rs`): `Live` on three
/// independent operators, reads verify, audits pass in every era, the lease is paid, release
/// refunds the remainder.
#[test]
fn happy_path() {
    let mut sim = Sim::new(3);
    let (id, data) = sim.live_object(2 * RECORD_PAYLOAD, 21);
    let owners: Vec<_> = sim
        .object(id)
        .replicas
        .iter()
        .map(|r| sim.chain.operator(r.operator).unwrap().profile)
        .collect();
    for (i, a) in owners.iter().enumerate() {
        for b in &owners[i + 1..] {
            assert_ne!(a.beneficial_owner, b.beneficial_owner);
            assert_ne!(a.provider, b.provider);
        }
    }
    assert_eq!(sim.reader.read(id).unwrap().data, data);
    // Two full eras (100 blocks each).
    let era = sim.chain.params().era_length;
    let start = sim.chain.best_number();
    let end = (start / era + 3) * era;
    sim.run_until(end - start + 15, |s| s.chain.best_number() > end + 12);
    let audits: Vec<_> = sim
        .ops
        .iter()
        .flat_map(|o| o.challenger.resolved.clone())
        .filter(|r| r.kind == ChallengeKind::Audit)
        .collect();
    assert!(audits.iter().all(|r| r.outcome == Outcome::Passed));
    let eras = end / era - start / era;
    println!(
        "[happy] {} audits passed over {eras} eras (blocks {start}..{end})",
        audits.len()
    );
    assert!(
        audits.len() as u64 >= 3 * (eras - 1),
        "every replica audited in every full era"
    );
    let paid: Balance = sim
        .events()
        .iter()
        .filter_map(|e| match e {
            Event::LeasePaid { object, amount } if *object == id => Some(*amount),
            _ => None,
        })
        .sum();
    assert!(paid > 0, "lease paid");
    let writer = sim.writer.account().clone();
    let before = sim.chain.free_balance(&writer);
    let fees_before = sim.chain.fees_paid(&writer);
    sim.writer.release(id).unwrap();
    let refund = sim
        .events()
        .iter()
        .find_map(|e| match e {
            Event::ObjectReleased { object, refund } if *object == id => Some(*refund),
            _ => None,
        })
        .unwrap();
    let fee = sim.chain.fees_paid(&writer) - fees_before;
    assert!(refund > 0);
    assert_eq!(sim.chain.free_balance(&writer), before + refund - fee);
    println!("[happy] lease paid {paid}, refund {refund}, release fee {fee}");
    sim.step();
    assert!(sim.ops.iter().all(|o| o.store().is_empty()));
    dump(&sim, "happy");
}

/// Design 8.2 "Lost data": a replica deletes its data, fails audits in two eras (slash and
/// strike each), is dropped at `MaxStrikes`, and the spare repairs through publish challenges
/// (the survivors also withhold reads) and passes a repair challenge: three replicas again.
#[test]
fn lost_data_slash_and_repair() {
    let mut sim = Sim::new(4);
    let (id, data) = sim.live_object(RECORD_PAYLOAD + 1, 2);
    let obj = sim.object(id);
    let bad = obj.replicas[1].operator;
    let spare = spare_of(&obj, 4);
    sim.op(bad).delete_object_data(id);
    let bond_before = sim.chain.operator(bad).unwrap().bond;
    for rep in &obj.replicas {
        if rep.operator != bad {
            sim.op(rep.operator).faults.lock().refuse_reads = true;
        }
    }
    let blocks = sim
        .run_until(400, |s| {
            let o = s.object(id);
            o.replica(bad).is_none()
                && o.serving().len() == 3
                && o.replica(spare)
                    .is_some_and(|r| r.state == ReplicaState::Live)
        })
        .expect("repaired");
    println!("[lost] dropped and repaired after {blocks} blocks");
    let ev = sim.events();
    let strikes: Vec<u8> = ev
        .iter()
        .filter_map(|e| match e {
            Event::ReplicaSlashed {
                operator, strikes, ..
            } if *operator == bad => Some(*strikes),
            _ => None,
        })
        .collect();
    assert_eq!(strikes, vec![1, 2]);
    assert!(ev.contains(&Event::ReplicaDropped {
        object: id,
        operator: bad
    }));
    assert!(ev.contains(&Event::RepairAssigned {
        object: id,
        operator: spare,
        replaces: None
    }));
    assert!(sim.chain.operator(bad).unwrap().bond < bond_before);
    let repair = sim.op(spare).stats();
    assert_eq!(repair.repair_publish_opened, 2, "both records via publish");
    assert_eq!(repair.repair_records_fetched, 2);
    let repair_passed = sim
        .ops
        .iter()
        .flat_map(|o| o.challenger.resolved.clone())
        .filter(|r| r.kind == ChallengeKind::Repair && r.outcome == Outcome::Passed)
        .count();
    assert_eq!(repair_passed, 1);
    for op in &sim.ops {
        op.faults.lock().refuse_reads = false;
    }
    assert_eq!(sim.reader.read(id).unwrap().data, data);
    dump(&sim, "lost");
}

/// Design 8.2 "Withheld reads": a replica that refuses reads must publish the record on
/// chain (a 1 MiB extrinsic); one that ignores the publish challenge is slashed and the reader
/// gets its deposit back with half the slash.
#[test]
fn withheld_reads_publish_challenges() {
    let mut sim = Sim::new(3);
    let (id, data) = sim.live_object(RECORD_PAYLOAD / 2, 3);
    let obj = sim.object(id);
    let (a, b) = (obj.replicas[0].operator, obj.replicas[1].operator);
    sim.op(a).faults.lock().refuse_reads = true;
    assert!(matches!(
        sim.reader.read_record_from(id, a, 0),
        Err(ClientError::Transport {
            error: TransportError::Refused(_),
            ..
        })
    ));
    let reader_acct = account_of(&sim.reader_pair);
    let before = sim.chain.free_balance(&reader_acct);
    let fees0 = sim.chain.fees_paid(&reader_acct);
    let pid = sim.reader.publish_open(id, a, 0).unwrap();
    sim.run_until(5, |s| s.chain.publish_challenge(pid).is_none())
        .expect("answered");
    assert!(
        sim.events()
            .contains(&Event::PublishChallengeAnswered { id: pid })
    );
    let rec = sim
        .reader
        .published(id, 0, pid)
        .expect("record from the block body");
    assert_eq!(&rec[..data.len()], &data[..]);
    let deposit = sim.chain.params().publish_deposit;
    let fees = sim.chain.fees_paid(&reader_acct) - fees0;
    assert_eq!(
        sim.chain.free_balance(&reader_acct),
        before - deposit - fees
    );

    sim.op(b).faults.lock().ignore_publish = true;
    let pid2 = sim.reader.publish_open(id, b, 0).unwrap();
    let window = sim.chain.params().publish_challenge_window;
    assert!(sim.reader.publish_resolve(pid2).is_err(), "not yet");
    sim.run_until(window + 2, |_| false);
    let ev = sim.reader.publish_resolve(pid2).unwrap();
    let slashed = ev
        .iter()
        .find_map(|e| match e {
            Event::ReplicaSlashed {
                operator, amount, ..
            } if *operator == b => Some(*amount),
            _ => None,
        })
        .expect("slashed");
    assert!(ev.contains(&Event::PublishChallengeFailed { id: pid2 }));
    let fees = sim.chain.fees_paid(&reader_acct) - fees0;
    assert_eq!(
        sim.chain.free_balance(&reader_acct),
        before - deposit - fees + slashed / 2
    );
    dump(&sim, "withheld");
}

/// A replica serving a corrupted record is caught by the reader; the read completes from
/// another replica.
#[test]
fn read_rejects_corrupted_record() {
    let mut sim = Sim::new(3);
    let (id, data) = sim.live_object(2 * RECORD_PAYLOAD, 4);
    let first = sim.object(id).serving()[0];
    sim.op(first).faults.lock().corrupt_reads = true;
    assert!(matches!(
        sim.reader.read_record_from(id, first, 1),
        Err(ClientError::Corrupt { index: 1, .. })
    ));
    let read = sim.reader.read(id).unwrap();
    assert_eq!(read.data, data);
    assert_eq!(read.rejected.len(), 2);
    assert!(
        read.rejected
            .iter()
            .all(|(op, _, f)| *op == first && *f == RecordFault::BadOpening)
    );
}

/// Design 8.2 "Operator exit": its replica is migrated before its bond is released.
#[test]
fn operator_exit() {
    let mut sim = Sim::new(4);
    let (id, data) = sim.live_object(RECORD_PAYLOAD, 5);
    let obj = sim.object(id);
    let exiting = obj.replicas[2].operator;
    let spare = spare_of(&obj, 4);
    let acct = sim.op(exiting).account().clone();
    let before = sim.chain.free_balance(&acct);
    let fees0 = sim.chain.fees_paid(&acct);
    sim.op_mut(exiting).request_exit().unwrap();
    let blocks = sim
        .run_until(200, |s| s.op(exiting).withdrawn())
        .expect("withdrawn");
    println!("[exit] exit completed after {blocks} blocks");
    let o = sim.object(id);
    assert!(o.replica(exiting).is_none());
    assert_eq!(o.serving().len(), 3);
    assert!(sim.events().contains(&Event::RepairAssigned {
        object: id,
        operator: spare,
        replaces: Some(exiting)
    }));
    // The replacement served before the bond came back.
    let ev = sim.chain.all_events();
    let live_at = ev
        .iter()
        .find(|e| {
            e.event
                == Event::ReplicaLive {
                    object: id,
                    operator: spare,
                }
        })
        .unwrap()
        .block;
    let withdrawn_at = ev
        .iter()
        .find(
            |e| matches!(e.event, Event::OperatorWithdrawn { operator, .. } if operator == exiting),
        )
        .unwrap()
        .block;
    assert!(live_at < withdrawn_at);
    assert!(sim.op(exiting).store().is_empty());
    assert!(sim.chain.operator(exiting).is_none());
    let fees = sim.chain.fees_paid(&acct) - fees0;
    assert!(sim.chain.free_balance(&acct) + fees >= before + OPERATOR_BOND);
    assert_eq!(sim.reader.read(id).unwrap().data, data);
    dump(&sim, "exit");
}

/// Design 8.2 "Malicious challenger" and "Abandoned challenge": wrong `β` (D1 upheld), wrong
/// key hash (D2 upheld), no publication (`Abandoned`), then an honest permissionless challenge
/// (`Passed`). The faulty challenger's bond is forfeited and the replica compensated.
#[test]
fn malicious_and_abandoned_challenges() {
    let mut sim = Sim::new(3);
    let (id, _) = sim.live_object(RECORD_PAYLOAD, 6);
    let replicas = sim.object(id).serving();
    let p = sim.chain.params();
    let mut eve = Challenger::new(pair("Eve"));
    let eve_acct = eve.account().clone();
    let cases = [
        (ChallengerMode::WrongBeta, Outcome::ChallengerFault),
        (ChallengerMode::WrongKeyHash, Outcome::ChallengerFault),
        (ChallengerMode::NoPublish, Outcome::Abandoned),
        (ChallengerMode::Honest, Outcome::Passed),
    ];
    let mut cursor = sim.chain.events_since(u64::MAX).1;
    for (n, (mode, expected)) in cases.into_iter().enumerate() {
        let target = replicas[n % replicas.len()];
        let target_acct = sim.chain.operator(target).unwrap().owner;
        eve.mode = mode;
        let (eve0, eve_fees0) = (
            sim.chain.free_balance(&eve_acct),
            sim.chain.fees_paid(&eve_acct),
        );
        let (op0, op_fees0) = (
            sim.chain.free_balance(&target_acct),
            sim.chain.fees_paid(&target_acct),
        );
        let cid = loop {
            match eve.commit(&*sim.chain, id, target) {
                Ok(c) => break c,
                Err(e) if e.is("ChallengeOpen") => sim.step(),
                Err(e) => panic!("{e}"),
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
        assert_eq!(eve.outcome(&cid), Some(expected), "{mode:?}");
        let eve_delta = (sim.chain.free_balance(&eve_acct)
            + (sim.chain.fees_paid(&eve_acct) - eve_fees0)) as i128
            - eve0 as i128;
        let op_delta = (sim.chain.free_balance(&target_acct)
            + (sim.chain.fees_paid(&target_acct) - op_fees0)) as i128
            - op0 as i128;
        println!(
            "[challengers] {mode:?}: {expected:?}; challenger {eve_delta}, replica owner {op_delta} (net of fees)"
        );
        match expected {
            Outcome::ChallengerFault => {
                assert_eq!(eve_delta, -(p.challenge_bond as i128), "bond forfeited");
                assert!(
                    op_delta >= (p.challenge_bond * 3 / 10) as i128,
                    "compensated"
                );
            }
            Outcome::Abandoned => assert!(eve_delta < 0, "part of the bond forfeited"),
            _ => {}
        }
    }
    let d1: u32 = sim.ops.iter().map(|o| o.stats().disputes_d1).sum();
    let d2: u32 = sim.ops.iter().map(|o| o.stats().disputes_d2).sum();
    assert_eq!((d1, d2), (1, 1));
    dump(&sim, "challengers");
}

/// Design 8.2 "Mutable update": version 2 goes `Live`, the handle moves, version 1's replicas
/// are released and drop it; releasing version 2 refunds the unearned lease.
#[test]
fn mutable_update_and_release() {
    let mut sim = Sim::new(4);
    let key = H256::repeat_byte(7);
    let (v1, _) = sim.live_object(RECORD_PAYLOAD / 4, 7);
    let data2 = payload(RECORD_PAYLOAD / 3, 8);
    let prepared = sim.prepare(&data2, 2);
    let v2 = sim.writer.update(key, prepared, 10).unwrap();
    sim.writer.upload(v2).unwrap();
    sim.run_until(60, |s| s.object(v2).is_live())
        .expect("v2 Live");
    let writer = sim.writer.account().clone();
    assert_eq!(sim.chain.handle(&writer, &key), Some(v2));
    assert_eq!(sim.object(v1).state, ObjectState::Released);
    sim.step();
    assert!(sim.ops.iter().all(|o| !o.store().has(v1, 0)));
    assert_eq!(sim.reader.read(v2).unwrap().data, data2);
    let before = sim.chain.free_balance(&writer);
    let fees0 = sim.chain.fees_paid(&writer);
    sim.writer.release(v2).unwrap();
    let refund = sim
        .events()
        .iter()
        .find_map(|e| match e {
            Event::ObjectReleased { object, refund } if *object == v2 => Some(*refund),
            _ => None,
        })
        .unwrap();
    assert!(refund > 0);
    let fee = sim.chain.fees_paid(&writer) - fees0;
    assert_eq!(sim.chain.free_balance(&writer), before + refund - fee);
    sim.step();
    assert!(sim.ops.iter().all(|o| o.store().is_empty()));
    dump(&sim, "update");
}

/// Design 8.2 "Sealed `AtHeight`": nobody, the owner included, can release before the
/// height; anyone can at the height; the refund goes to `refund_to`.
#[test]
fn sealed_at_height() {
    let mut sim = Sim::new(3);
    let h = sim.chain.best_number() + 40;
    let kind = ObjectKind::Sealed(ReleaseCondition::AtHeight(h));
    let (id, _) = sim.live_object_of(RECORD_PAYLOAD / 8, 9, kind);
    assert!(sim.chain.best_number() < h);
    let early = sim.writer.release(id);
    assert!(
        matches!(&early, Err(ClientError::Chain(e)) if e.is("CannotReleaseYet")),
        "{early:?}"
    );
    let eve = pair("Eve");
    assert!(
        sim.chain
            .submit(&eve, Call::Release { object: id })
            .unwrap_err()
            .is("CannotReleaseYet")
    );
    sim.run_until(60, |s| s.chain.best_number() >= h);
    let writer = sim.writer.account().clone();
    let before = sim.chain.free_balance(&writer);
    let ev = sim
        .chain
        .submit(&eve, Call::Release { object: id })
        .unwrap();
    let refund = ev
        .iter()
        .find_map(|e| match e {
            Event::ObjectReleased { object, refund } if *object == id => Some(*refund),
            _ => None,
        })
        .expect("released at the height");
    assert!(refund > 0);
    assert_eq!(sim.chain.free_balance(&writer), before + refund);
    sim.step();
    assert!(sim.ops.iter().all(|o| o.store().is_empty()));
    dump(&sim, "sealed");
}

/// Design 8.2 "Slash breaks a cap": a replica whose operator has no free bond left fails one
/// audit; the 10% slash cannot be topped up, so the replica is dropped at its first strike and
/// the object is re-replicated on an operator with enough bond; the cap holds again.
#[test]
fn slash_breaks_a_cap() {
    let mut sim = Sim::new(4);
    let (id, data) = sim.live_object(RECORD_PAYLOAD, 10);
    let obj = sim.object(id);
    let bad = obj.replicas[0].operator;
    let spare = spare_of(&obj, 4);
    let op = sim.chain.operator(bad).unwrap();
    let free = op.bond - op.reserved;
    let owner = pair(&format!(
        "Op{}",
        sim.ops.iter().position(|o| o.id() == Some(bad)).unwrap()
    ));
    sim.chain
        .submit(&owner, Call::BondLess { amount: free })
        .unwrap();
    let op = sim.chain.operator(bad).unwrap();
    assert_eq!(op.bond, op.reserved, "no free bond");
    sim.op(bad).delete_object_data(id);
    let cap = |o: &ObjectInfo| {
        let min = o.replicas.iter().map(|r| r.reserved).min().unwrap();
        3 * min / 2
    };
    assert!(cap(&obj) >= VALUE_AT_RISK);
    let blocks = sim
        .run_until(300, |s| {
            let o = s.object(id);
            o.replica(bad).is_none()
                && o.replica(spare)
                    .is_some_and(|r| r.state == ReplicaState::Live)
        })
        .expect("re-replicated");
    println!("[cap] re-replicated after {blocks} blocks");
    let ev = sim.events();
    let strikes: Vec<u8> = ev
        .iter()
        .filter_map(|e| match e {
            Event::ReplicaSlashed {
                operator, strikes, ..
            } if *operator == bad => Some(*strikes),
            _ => None,
        })
        .collect();
    assert_eq!(strikes, vec![1], "dropped at its first strike");
    assert!(ev.contains(&Event::ReplicaDropped {
        object: id,
        operator: bad
    }));
    let o = sim.object(id);
    assert_eq!(o.serving().len(), 3);
    assert!(cap(&o) >= VALUE_AT_RISK, "cap restored");
    assert_eq!(sim.reader.read(id).unwrap().data, data);
    dump(&sim, "cap");
}

/// Design 8.2 "Self-challenge": a challenger that shares a beneficial owner with the replica
/// (another operator of the same owner) or is its owner is rejected at commit; an
/// independent challenger is not.
#[test]
fn self_challenge_rejected() {
    // Operator 3 has operator 0's beneficial owner (and its own provider).
    let mut sim = Sim::with(4, None, VerifyMode::Opening, |(i, cfg)| {
        if *i == 3 {
            cfg.profile.beneficial_owner = profile(0).beneficial_owner;
        }
    });
    let (id, _) = sim.live_object(RECORD_PAYLOAD / 8, 12);
    let obj = sim.object(id);
    let ids: Vec<OperatorId> = sim.ops.iter().map(|o| o.id().unwrap()).collect();
    let (op0, op3) = (ids[0], ids[3]);
    assert!(
        obj.replica(op0).is_none() || obj.replica(op3).is_none(),
        "never both replicas"
    );
    let (target, sibling) = if obj.replica(op0).is_some() {
        (op0, 3)
    } else {
        (op3, 0)
    };
    let mut sib = Challenger::new(pair(&format!("Op{sibling}")));
    assert!(
        sib.commit(&*sim.chain, id, target)
            .unwrap_err()
            .is("SelfChallenge")
    );
    let target_idx = if target == op0 { 0 } else { 3 };
    let mut own = Challenger::new(pair(&format!("Op{target_idx}")));
    assert!(
        own.commit(&*sim.chain, id, target)
            .unwrap_err()
            .is("SelfChallenge")
    );
    let mut eve = Challenger::new(pair("Eve"));
    eve.commit(&*sim.chain, id, target)
        .expect("an independent challenger may challenge");
    dump(&sim, "self");
}
