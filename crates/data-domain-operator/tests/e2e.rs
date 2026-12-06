//! PoC-5 step 4: end-to-end scenarios with operators and clients in process, real
//! `sp-data-domain` cryptography (full 1 MiB records, KZG witness encryption, publish checks),
//! and `pallet-data-domain` in `MockChain`.
//!
//! Every scenario runs twice: with records checked by recomputing their commitments
//! (`recompute::*`, the step-4 path) and by Fiat–Shamir openings sent with them
//! (`opening::*`, `poc5_fs_ingest`).

mod common;

use common::*;
use data_domain_client::chain::Chain;
use data_domain_client::challenger::{Challenger, ChallengerMode};
use data_domain_client::reader::RecordFault;
use data_domain_client::records::{RECORD_PAYLOAD, RecordOpening, VerifyMode};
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
fn ingest_receipts_and_live(mode: VerifyMode) {
    let dir = tempfile::tempdir().unwrap();
    let mut sim = Sim::with_mode(4, Some(dir.path()), mode);
    let len = RECORD_PAYLOAD + 12_345;
    let data = payload(len, 1);
    let prepared = sim.prepare(&data, 4);
    let commitments = prepared.commitments.clone();
    let opening0 = prepared.opening(0);
    assert_eq!(opening0.is_some(), mode == VerifyMode::Opening);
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
        sim.net.put_record(&endpoint, id, 0, bad, opening0),
        Err(TransportError::Rejected(_))
    ));
    // An operator that is not assigned refuses.
    let spare = (0..4u32).find(|o| obj.replica(*o).is_none()).unwrap();
    let spare_ep = sim.chain.operator(spare).unwrap().endpoint;
    assert!(matches!(
        sim.net
            .put_record(&spare_ep, id, 0, vec![0; RECORD_PAYLOAD], None),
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
        let s = op.stats();
        match mode {
            // Accepted by their openings, which are stored on disk with the records.
            VerifyMode::Opening => {
                assert_eq!((s.ingest_by_opening, s.ingest_by_recompute), (2, 0));
                assert!(op.store().get_opening(id, 1).is_some());
            }
            VerifyMode::Recompute => {
                assert_eq!((s.ingest_by_opening, s.ingest_by_recompute), (0, 2));
            }
        }
    }
    let read = sim.reader.read(id).unwrap();
    assert_eq!(read.data, data);
    assert!(read.rejected.is_empty());
    match mode {
        VerifyMode::Opening => assert_eq!((read.by_opening, read.by_recompute), (2, 0)),
        VerifyMode::Recompute => assert_eq!((read.by_opening, read.by_recompute), (0, 2)),
    }
    // Serving reads computed no opening: the stored ones were returned.
    assert!(sim.ops.iter().all(|o| o.stats().openings_computed == 0));
    report(&sim, "ingest");
}

/// Honest replicas answer their audits every era; a replica that deleted its data fails two
/// audits, is slashed twice and dropped; its replacement repairs from survivors that withhold
/// reads, through publish challenges, passes a repair challenge, and the object is back to
/// three serving replicas.
fn audits_slashing_and_repair(mode: VerifyMode) {
    let mut sim = Sim::with_mode(4, None, mode);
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
    let from_stored: u32 = sim
        .ops
        .iter()
        .map(|o| o.stats().publish_answers_from_stored)
        .sum();
    // In Opening mode the survivors answer with the openings stored at ingestion, and the
    // replacement keeps the published openings.
    if mode == VerifyMode::Opening {
        assert_eq!(from_stored, 2);
        assert!(sim.op(spare).store().get_opening(id, 1).is_some());
    }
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
fn publish_challenges_force_reads(mode: VerifyMode) {
    let mut sim = Sim::with_mode(3, None, mode);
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
fn read_rejects_corrupted_record(mode: VerifyMode) {
    let mut sim = Sim::with_mode(3, None, mode);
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
    // With an opening, a corrupted record fails the opening check.
    let expected = match mode {
        VerifyMode::Opening => RecordFault::BadOpening,
        VerifyMode::Recompute => RecordFault::Mismatch,
    };
    assert!(
        read.rejected
            .iter()
            .all(|(op, _, f)| *op == first && *f == expected)
    );
}

/// An exiting operator's replicas are migrated (fetched from it and the other replicas,
/// receipted, repair-challenged); it drops its data as each replacement serves and withdraws
/// its bond after the exit delay.
fn operator_exit(mode: VerifyMode) {
    let mut sim = Sim::with_mode(4, None, mode);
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
fn malicious_challengers_are_disputed(mode: VerifyMode) {
    let mut sim = Sim::with_mode(3, None, mode);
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
fn mutable_update_and_release(mode: VerifyMode) {
    let mut sim = Sim::with_mode(4, None, mode);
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

/// Opening mode only: at ingestion, a record with a wrong opening, a record with another
/// record's opening, and a record that does not match its commitment (with the true record's
/// opening, or with a valid opening of its own for another commitment) are each rejected and
/// not stored; on reads, a replica serving a wrong opening is rejected and the read completes
/// from another replica.
#[test]
fn opening_rejects_bad_records() {
    use data_domain_client::transport::Transport;
    let mut sim = Sim::with_mode(3, None, VerifyMode::Opening);
    let data = payload(2 * RECORD_PAYLOAD, 11);
    let prepared = sim.prepare(&data, 4);
    let recs = prepared.records.clone();
    let (o0, o1) = (prepared.opening(0).unwrap(), prepared.opening(1).unwrap());
    let id = sim
        .writer
        .create(
            H256::repeat_byte(11),
            ObjectKind::Mutable,
            prepared,
            VALUE_AT_RISK,
            10,
        )
        .unwrap();
    let target = sim.object(id).replicas[0].operator;
    let ep = sim.chain.operator(target).unwrap().endpoint;
    let put =
        |data: &[u8], o: RecordOpening| sim.net.put_record(&ep, id, 0, data.to_vec(), Some(o));

    // A wrong opening: the right proof with another value, a proof at another point.
    let mut wrong_y = o0;
    wrong_y.y = o1.y;
    let mut wrong_pi = o0;
    wrong_pi.proof = o1.proof;
    // Bytes that are not a canonical scalar / a curve point.
    let mut bad_y = o0;
    bad_y.y = [0xff; 32];
    let mut bad_pi = o0;
    bad_pi.proof = [0; 48];
    // A record that does not match the commitment.
    let mut tampered = recs[0].clone();
    tampered[4242] ^= 1;
    let (_, tampered_own) =
        data_domain_client::records::commit_and_open(&sp_data_domain::Setup::get(), &tampered)
            .unwrap();
    let cases: [(&str, &[u8], RecordOpening); 7] = [
        ("wrong y", &recs[0], wrong_y),
        ("wrong proof", &recs[0], wrong_pi),
        ("non-canonical y", &recs[0], bad_y),
        ("invalid proof point", &recs[0], bad_pi),
        ("another record's opening", &recs[0], o1),
        ("tampered record, true opening", &tampered, o0),
        ("tampered record, its own opening", &tampered, tampered_own),
    ];
    for (what, d, o) in cases {
        assert!(
            matches!(put(d, o), Err(TransportError::Rejected(_))),
            "{what} accepted"
        );
    }
    // Record 1 under index 0 with its own (valid, for record 1) opening.
    assert!(matches!(
        put(&recs[1], o1),
        Err(TransportError::Rejected(_))
    ));
    let s = sim.op(target).stats();
    assert_eq!((s.ingest_rejected, s.records_ingested), (8, 0));
    assert!(!sim.op(target).store().has(id, 0));
    assert!(sim.op(target).store().get_opening(id, 0).is_none());

    // The honest upload goes through, by openings, and the object goes Live.
    sim.writer.upload(id).unwrap();
    sim.run_until(60, |s| s.object(id).is_live())
        .expect("goes Live");
    assert_eq!(sim.op(target).stats().ingest_by_opening, 2);

    // A replica whose stored opening is wrong is rejected on reads; the read completes
    // from another replica.
    let first = sim.object(id).serving()[0];
    sim.op(first).store().put_opening(id, 1, &wrong_pi).unwrap();
    assert!(matches!(
        sim.reader.read_record_from(id, first, 1),
        Err(ClientError::Corrupt { index: 1, .. })
    ));
    let read = sim.reader.read(id).unwrap();
    assert_eq!(read.data, data);
    assert_eq!(read.rejected, vec![(first, 1, RecordFault::BadOpening)]);
    assert_eq!(read.by_opening, 2);
}

macro_rules! in_both_modes {
    ($($name:ident),* $(,)?) => {
        mod recompute {
            $(#[test] fn $name() { super::$name(super::VerifyMode::Recompute) })*
        }
        mod opening {
            $(#[test] fn $name() { super::$name(super::VerifyMode::Opening) })*
        }
    };
}

in_both_modes!(
    ingest_receipts_and_live,
    audits_slashing_and_repair,
    publish_challenges_force_reads,
    read_rejects_corrupted_record,
    operator_exit,
    malicious_challengers_are_disputed,
    mutable_update_and_release,
);
