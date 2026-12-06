//! PoC-5 step 4: end-to-end scenarios with operators and clients in process, real
//! `sp-data-domain` cryptography (full 1 MiB records, KZG witness encryption, publish checks),
//! and `pallet-data-domain` in `MockChain`.

mod common;

use common::*;
use data_domain_client::chain::Chain;
use data_domain_client::challenger::{Challenger, ChallengerMode};
use data_domain_client::reader::RecordFault;
use data_domain_client::records::RECORD_PAYLOAD;
use data_domain_client::transport::TransportError;
use data_domain_client::types::*;
use data_domain_client::writer::ClientError;

fn report(sim: &Sim, label: &str) {
    for op in &sim.ops {
        let s = op.stats();
        println!(
            "[{label}] op {:?}: ingested {}, receipts {}, answers {} (answer {:.0} ms, opening {:.0} ms mean), \
             unanswerable {}, D1 {}, D2 {}, publish answers {} ({:.0} ms mean), audits {}, repair challenges {}, \
             repair records {}, repair publish {}, migrations {}",
            op.id(),
            s.records_ingested,
            s.receipts,
            s.answers,
            mean_ms(&s.answer_times),
            mean_ms(&s.opening_times),
            s.unanswerable,
            s.disputes_d1,
            s.disputes_d2,
            s.publish_answers,
            mean_ms(&s.publish_answer_times),
            s.audits_committed,
            s.repair_challenges_committed,
            s.repair_records_fetched,
            s.repair_publish_opened,
            s.migrations_requested,
        );
    }
}

/// Create → upload with signed receipts → on-chain receipts → ingestion challenges → `Live`;
/// records kept on disk; a verified read returns the payload.
#[test]
fn ingest_receipts_and_live() {
    let dir = tempfile::tempdir().unwrap();
    let mut sim = Sim::new(4, Some(dir.path()));
    let len = RECORD_PAYLOAD + 12_345;
    let data = payload(len, 1);
    let prepared = data_domain_client::records::PreparedObject::new(&data, 4).unwrap();
    let commitments = prepared.commitments.clone();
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
    assert_eq!(sim.chain.commitments(id).unwrap(), commitments);
    let obj = sim.object(id);
    assert!(matches!(obj.state, ObjectState::Pending { .. }));
    assert_eq!(obj.replicas.len(), 3);

    let report_up = sim.writer.upload(id).unwrap();
    assert_eq!(report_up.receipts.len(), 2 * 3);
    for r in &report_up.receipts {
        assert!(r.verify());
        assert!(
            obj.replicas
                .iter()
                .any(|rep| sim.chain.operator(rep.operator).unwrap().owner == r.signer),
            "signed by an assigned operator"
        );
        assert_eq!(r.commitment, commitments[r.record_index as usize]);
    }
    // A record that does not match its commitment is rejected at ingestion.
    let assigned = obj.replicas[0].operator;
    let endpoint = sim.chain.operator(assigned).unwrap().endpoint;
    let mut bad = data_domain_client::records::split(&data).remove(0);
    bad[7] ^= 1;
    use data_domain_client::transport::Transport;
    assert!(matches!(
        sim.net.put_record(&endpoint, id, 0, bad),
        Err(TransportError::Rejected(_))
    ));
    // An operator that is not assigned refuses.
    let spare = (0..4u32).find(|o| obj.replica(*o).is_none()).unwrap();
    let spare_ep = sim.chain.operator(spare).unwrap().endpoint;
    assert!(matches!(
        sim.net
            .put_record(&spare_ep, id, 0, vec![0; RECORD_PAYLOAD]),
        Err(TransportError::Refused(_))
    ));

    let blocks = sim.run_until(60, |s| s.object(id).is_live()).unwrap();
    println!("Live after {blocks} blocks");
    let ev = sim.events();
    let receipts = ev
        .iter()
        .filter(|e| matches!(e, Event::ReceiptAccepted { object, .. } if *object == id))
        .count();
    assert_eq!(receipts, 3);
    let passed: Vec<_> = sim
        .writer
        .challenger
        .resolved
        .iter()
        .filter(|r| r.kind == ChallengeKind::Ingestion && r.outcome == Outcome::Passed)
        .collect();
    assert_eq!(
        passed.len(),
        3,
        "one passed ingestion challenge per replica"
    );
    for rep in &sim.object(id).replicas {
        assert_eq!(rep.state, ReplicaState::Live);
        let op = sim.op(rep.operator);
        assert_eq!(op.store().len(), 2);
    }
    let read = sim.reader.read(id).unwrap();
    assert_eq!(read.data, data);
    assert!(read.rejected.is_empty());
    report(&sim, "ingest");
}

/// Honest replicas answer their audits every era; a replica that deleted its data fails two
/// audits, is slashed twice and dropped; its replacement repairs from survivors that withhold
/// reads, through publish challenges, passes a repair challenge, and the object is back to
/// three serving replicas.
#[test]
fn audits_slashing_and_repair() {
    let mut sim = Sim::new(4, None);
    let (id, data) = sim.live_object(RECORD_PAYLOAD + 1, 2);
    let obj = sim.object(id);
    let bad = obj.replicas[1].operator;
    let spare = (0..4u32).find(|o| obj.replica(*o).is_none()).unwrap();
    sim.op(bad).delete_object_data(id);
    let bond_before = sim.chain.operator(bad).unwrap().bond;
    // The survivors will not serve reads: the replacement must use publish challenges.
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
        .unwrap_or_else(|| {
            for e in sim.chain.all_events() {
                println!("{e:?}");
            }
            panic!("not repaired");
        });
    println!("dropped and repaired after {blocks} blocks");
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
    // Audit outcomes: the deleting replica failed, the honest ones passed.
    let audits: Vec<_> = sim
        .ops
        .iter()
        .flat_map(|o| o.challenger.resolved.clone())
        .filter(|r| r.kind == ChallengeKind::Audit)
        .collect();
    assert!(
        audits
            .iter()
            .filter(|r| r.operator == bad)
            .all(|r| r.outcome == Outcome::Failed)
    );
    assert_eq!(
        audits
            .iter()
            .filter(|r| r.operator == bad && r.outcome == Outcome::Failed)
            .count(),
        2
    );
    let honest_passed = audits
        .iter()
        .filter(|r| r.operator != bad && r.outcome == Outcome::Passed)
        .count();
    assert!(honest_passed >= 2, "honest audits passed: {honest_passed}");
    assert!(sim.op(bad).stats().unanswerable >= 2);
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
    // Reads work again once replicas serve.
    for op in &sim.ops {
        op.faults.lock().refuse_reads = false;
    }
    assert_eq!(sim.reader.read(id).unwrap().data, data);
    report(&sim, "audits+repair");
}

/// A replica that withholds reads must publish the record on chain; one that ignores the
/// publish challenge is slashed and the reader gets its deposit back with a share.
#[test]
fn publish_challenges_force_reads() {
    let mut sim = Sim::new(3, None);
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
    let reader_acct = data_domain_client::chain::account_of(&sim.reader_pair);
    let before = sim.chain.free_balance(&reader_acct);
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
        .expect("record from the block");
    assert_eq!(&rec[..data.len()], &data[..]);
    let deposit = sim.chain.params().publish_deposit;
    assert_eq!(sim.chain.free_balance(&reader_acct), before - deposit);

    sim.op(b).faults.lock().ignore_publish = true;
    let pid2 = sim.reader.publish_open(id, b, 0).unwrap();
    let window = sim.chain.params().publish_challenge_window;
    assert!(
        sim.reader.publish_resolve(pid2).is_err(),
        "not before the deadline"
    );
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
    assert_eq!(
        sim.chain.free_balance(&reader_acct),
        before - deposit + slashed / 2
    );
    report(&sim, "publish");
}

/// A replica serving a corrupted record is caught by the reader's verification; the read
/// completes from another replica.
#[test]
fn read_rejects_corrupted_record() {
    let mut sim = Sim::new(3, None);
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
            .all(|(op, _, f)| *op == first && *f == RecordFault::Mismatch)
    );
}

/// An exiting operator's replicas are migrated (fetched from it and the other replicas,
/// receipted, repair-challenged); it drops its data as each replacement serves and withdraws
/// its bond after the exit delay.
#[test]
fn operator_exit() {
    let mut sim = Sim::new(4, None);
    let (id, data) = sim.live_object(RECORD_PAYLOAD, 5);
    let obj = sim.object(id);
    let exiting = obj.replicas[2].operator;
    let spare = (0..4u32).find(|o| obj.replica(*o).is_none()).unwrap();
    let acct = sim.op(exiting).account().clone();
    let before = sim.chain.free_balance(&acct);
    sim.op_mut(exiting).request_exit().unwrap();
    let blocks = sim
        .run_until(200, |s| s.op(exiting).withdrawn())
        .expect("withdrawn");
    println!("exit completed after {blocks} blocks");
    let o = sim.object(id);
    assert!(o.replica(exiting).is_none());
    assert_eq!(o.serving().len(), 3);
    assert!(o.replica(spare).is_some());
    assert!(sim.events().contains(&Event::RepairAssigned {
        object: id,
        operator: spare,
        replaces: Some(exiting)
    }));
    assert_eq!(sim.op(spare).stats().repair_records_fetched, 1);
    assert!(sim.op(exiting).store().is_empty());
    assert!(sim.chain.operator(exiting).is_none());
    assert!(sim.chain.free_balance(&acct) >= before + OPERATOR_BOND);
    assert_eq!(sim.reader.read(id).unwrap().data, data);
    report(&sim, "exit");
}

/// Challengers that publish a wrong `β` or key hash are disputed (D1, D2: `ChallengerFault`);
/// one that never publishes is `Abandoned`; an honest permissionless challenge passes.
#[test]
fn malicious_challengers_are_disputed() {
    let mut sim = Sim::new(3, None);
    let (id, _) = sim.live_object(RECORD_PAYLOAD, 6);
    let replicas = sim.object(id).serving();
    let mut eve = Challenger::new(pair("Eve"));
    let cases = [
        (ChallengerMode::WrongBeta, Outcome::ChallengerFault),
        (ChallengerMode::WrongKeyHash, Outcome::ChallengerFault),
        (ChallengerMode::NoPublish, Outcome::Abandoned),
        (ChallengerMode::Honest, Outcome::Passed),
    ];
    let mut cursor = sim.chain.events_since(u64::MAX).1;
    for (n, (mode, expected)) in cases.into_iter().enumerate() {
        let target = replicas[n % replicas.len()];
        eve.mode = mode;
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
    }
    let d1: u32 = sim.ops.iter().map(|o| o.stats().disputes_d1).sum();
    let d2: u32 = sim.ops.iter().map(|o| o.stats().disputes_d2).sum();
    assert_eq!((d1, d2), (1, 1));
    report(&sim, "disputes");
}

/// A Mutable update goes `Live` on its own replicas, the handle moves, version 1 is released
/// and its replicas drop the data; releasing version 2 refunds the unearned lease.
#[test]
fn mutable_update_and_release() {
    let mut sim = Sim::new(4, None);
    let key = H256::repeat_byte(7);
    let (v1, _) = sim.live_object(RECORD_PAYLOAD / 4, 7);
    let data2 = payload(RECORD_PAYLOAD / 3, 8);
    let prepared = data_domain_client::records::PreparedObject::new(&data2, 2).unwrap();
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
    assert_eq!(sim.chain.free_balance(&writer), before + refund);
    sim.step();
    assert!(sim.ops.iter().all(|o| o.store().is_empty()));
}
