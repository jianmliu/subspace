//! Step 3: challenges on chain, with real records, real KZG openings and real witness
//! encryption (`sp-data-domain`).

use crate::challenges::{ChallengeKind, Outcome, PublishAnswer};
use crate::mock::*;
use crate::pallet::*;
use frame_support::{BoundedVec, assert_noop, assert_ok};
use kzg::Fr as _;
use sp_core::H256;
use sp_data_domain::{RECORD_SCALARS, Record, Setup, challenge as ch, publish};
use std::sync::{Arc, OnceLock};

const BOND: Balance = 1_000;
const C_ANS: Balance = 100;
const G_RESP: Balance = 300;

thread_local! {
    /// The record objects are made of, if not the default one (see `all_zero_record_challenges`).
    static RECORD: std::cell::RefCell<Option<Arc<Record>>> = const { std::cell::RefCell::new(None) };
}

fn record() -> Arc<Record> {
    if let Some(r) = RECORD.with(|r| r.borrow().clone()) {
        return r;
    }
    static R: OnceLock<Arc<Record>> = OnceLock::new();
    R.get_or_init(|| {
        let setup = Setup::get();
        let payload: Vec<u8> = (0..RECORD_SCALARS * 31)
            .map(|i| (i * 7 % 251) as u8)
            .collect();
        Arc::new(Record::from_payload(&setup, &payload).unwrap())
    })
    .clone()
}

fn profile(n: u8) -> IndependenceProfile {
    IndependenceProfile {
        beneficial_owner: H256([n; 32]),
        provider: H256([n; 32]),
        jurisdiction: H256::zero(),
    }
}

/// Operators 0.. owned by accounts 1..=n; an object of one real record owned by account 50.
fn setup_object(operators: u64, var: Balance) -> ObjectId {
    for a in 1..=operators {
        assert_ok!(DataDomain::register(
            RuntimeOrigin::signed(a),
            100_000,
            profile(a as u8),
            BoundedVec::new(),
            1
        ));
    }
    let com = record().commitment_bytes();
    let id = NextObjectId::<Test>::get();
    assert_ok!(DataDomain::create(
        RuntimeOrigin::signed(50),
        H256([1; 32]),
        ObjectKind::Mutable,
        vec![com],
        1_015_808,
        var,
        10,
        50
    ));
    id
}

fn owner(op: OperatorId) -> u64 {
    Operators::<Test>::get(op).unwrap().owner
}

fn replicas(o: ObjectId) -> Vec<OperatorId> {
    Objects::<Test>::get(o)
        .unwrap()
        .replicas
        .iter()
        .map(|r| r.operator)
        .collect()
}

fn go_to(n: u64) {
    System::set_block_number(n);
    frame_system::BlockHash::<Test>::insert(n, H256::repeat_byte((n % 250 + 1) as u8));
}

/// Commit, wait for the beacon, and publish an honest (or tampered) challenge. Returns the id
/// and the key the challenger holds.
fn challenge(
    challenger: u64,
    o: ObjectId,
    op: OperatorId,
    nonce: u64,
    tamper: impl FnOnce(&mut ch::Published),
) -> ([u8; 32], [u8; 32]) {
    let salt = [nonce as u8; 32];
    assert_ok!(DataDomain::challenge_commit(
        RuntimeOrigin::signed(challenger),
        o,
        op,
        nonce,
        ch::salt_commit(&salt),
        1
    ));
    let id = OpenChallenge::<Test>::get((o, op)).unwrap();
    let c = Challenges::<Test>::get(id).unwrap();
    let beacon_height = c.commit.commit_height + 2;
    go_to(beacon_height);
    go_to(beacon_height + 1);
    let beacon = DataDomain::beacon_at(beacon_height).unwrap();
    let d = ch::derive(&id, &beacon, &salt, 1, 1);
    let setup = Setup::get();
    let mut rnd = [0u8; 64];
    rnd[..8].copy_from_slice(&nonce.to_le_bytes());
    rnd[63] = 1;
    let (mut published, key) = ch::encapsulate(&setup, &id, &record(), &d.alphas, &[rnd]);
    tamper(&mut published);
    assert_ok!(DataDomain::challenge_publish(
        RuntimeOrigin::signed(challenger),
        id,
        salt,
        published.com,
        vec![],
        published.betas,
        published.cts,
        published.key_hash
    ));
    (id, key)
}

/// The replica's honest response: decapsulate with the record it holds.
fn decapsulate(id: [u8; 32]) -> ([u8; 32], Vec<[u8; 48]>) {
    let c = Challenges::<Test>::get(id).unwrap();
    let p = c.published.unwrap();
    let d = ch::derive(&id, &p.beacon, &p.salt, 1, 1);
    let checked = ch::check_published(
        &ch::Published {
            com: p.com,
            betas: p.betas.to_vec(),
            cts: p.cts.to_vec(),
            key_hash: p.key_hash,
        },
        1,
    )
    .unwrap();
    let (k, proofs) = ch::decapsulate(&Setup::get(), &id, &record(), &d.alphas, &checked.cts);
    (k, proofs.iter().map(kzg::G1::to_bytes).collect())
}

fn outcome_of(id: [u8; 32]) -> Option<Outcome> {
    System::events().iter().rev().find_map(|r| match r.event {
        RuntimeEvent::DataDomain(Event::ChallengeResolved { id: i, outcome }) if i == id => {
            Some(outcome)
        }
        _ => None,
    })
}

#[test]
fn ingestion_challenges_gate_serving() {
    set_ingestion_challenges(true);
    new_test_ext(60, 1_000_000_000).execute_with(|| {
        let o = setup_object(3, 3_000);
        for op in replicas(o) {
            assert_ok!(DataDomain::receipt(RuntimeOrigin::signed(owner(op)), o));
        }
        // Received, not yet serving
        assert!(matches!(
            Objects::<Test>::get(o).unwrap().state,
            ObjectState::Pending { .. }
        ));
        for (n, op) in replicas(o).into_iter().enumerate() {
            let before = Balances::free_balance(owner(op));
            let (id, _) = challenge(50, o, op, n as u64, |_| {});
            assert_eq!(
                Challenges::<Test>::get(id).unwrap().kind,
                ChallengeKind::Ingestion
            );
            let (k, _) = decapsulate(id);
            assert_ok!(DataDomain::challenge_answer(
                RuntimeOrigin::signed(owner(op)),
                id,
                k
            ));
            assert_eq!(outcome_of(id), Some(Outcome::Passed));
            assert_eq!(Balances::free_balance(owner(op)), before + C_ANS);
        }
        assert!(matches!(
            Objects::<Test>::get(o).unwrap().state,
            ObjectState::Live { .. }
        ));
    });
    set_ingestion_challenges(false);
}

#[test]
fn audits_failures_slashing_and_repair() {
    new_test_ext(60, 1_000_000_000).execute_with(|| {
        let o = setup_object(4, 3_000); // reservation 2,000 per replica; one spare operator
        for op in replicas(o) {
            assert_ok!(DataDomain::receipt(RuntimeOrigin::signed(owner(op)), o));
        }
        let reps = replicas(o);
        let (auditor, target) = (reps[0], reps[1]);
        // An audit by another serving replica
        let (id, _) = challenge(owner(auditor), o, target, 1, |_| {});
        assert_eq!(
            Challenges::<Test>::get(id).unwrap().kind,
            ChallengeKind::Audit
        );
        // One audit per GiB held per era: the target holds 1 MiB, so a second must wait
        assert_noop!(
            DataDomain::challenge_commit(
                RuntimeOrigin::signed(owner(reps[2])),
                o,
                target,
                9,
                [0; 32],
                1
            ),
            Error::<Test>::AuditQuotaReached
        );
        // The target lost the data: it cannot answer, and the deadline passes
        assert_noop!(
            DataDomain::challenge_answer(RuntimeOrigin::signed(owner(target)), id, [0; 32]),
            Error::<Test>::WrongAnswer
        );
        assert_noop!(
            DataDomain::challenge_resolve(RuntimeOrigin::signed(99), id),
            Error::<Test>::NotYetResolvable
        );
        let auditor_before = Balances::free_balance(owner(auditor));
        go_to(System::block_number() + 11);
        assert_ok!(DataDomain::challenge_resolve(RuntimeOrigin::signed(99), id));
        assert_eq!(outcome_of(id), Some(Outcome::Failed));
        // 10% of 2,000 slashed; half to the auditor; the reservation is topped up from free bond
        let op = Operators::<Test>::get(target).unwrap();
        assert_eq!(op.bond, 100_000 - 200);
        assert_eq!(op.reserved, 2_000);
        assert_eq!(
            Balances::free_balance(owner(auditor)),
            auditor_before + BOND + 100
        );
        assert_eq!(SlashedTotal::<Test>::get(), 100);

        // Next era, a second failure: out of strikes, fully slashed, dropped and replaced
        go_to(System::block_number() + 100);
        let (id2, _) = challenge(owner(auditor), o, target, 2, |_| {});
        go_to(System::block_number() + 11);
        assert_ok!(DataDomain::challenge_resolve(
            RuntimeOrigin::signed(99),
            id2
        ));
        assert!(!replicas(o).contains(&target));
        let op = Operators::<Test>::get(target).unwrap();
        assert_eq!(op.bond, 100_000 - 200 - 2_000);
        assert_eq!((op.reserved, op.replicas_held), (0, 0));
        let spare = *replicas(o).iter().find(|r| !reps.contains(r)).unwrap();
        // The replacement fetches, submits a receipt, and passes a repair challenge from a
        // serving replica
        set_ingestion_challenges(true);
        assert_ok!(DataDomain::receipt(RuntimeOrigin::signed(owner(spare)), o));
        let (id3, _) = challenge(owner(auditor), o, spare, 3, |_| {});
        assert_eq!(
            Challenges::<Test>::get(id3).unwrap().kind,
            ChallengeKind::Repair
        );
        let (k, _) = decapsulate(id3);
        assert_ok!(DataDomain::challenge_answer(
            RuntimeOrigin::signed(owner(spare)),
            id3,
            k
        ));
        let obj = Objects::<Test>::get(o).unwrap();
        assert_eq!(obj.replicas.len(), 3);
        assert!(obj.replicas.iter().all(|r| r.state == ReplicaState::Live));
        assert!(DataDomain::cap(&obj) >= obj.value_at_risk);
        set_ingestion_challenges(false);
    });
}

#[test]
fn disputes_protect_honest_replicas() {
    new_test_ext(60, 1_000_000_000).execute_with(|| {
        let o = setup_object(3, 3_000);
        for op in replicas(o) {
            assert_ok!(DataDomain::receipt(RuntimeOrigin::signed(owner(op)), o));
        }
        let target = replicas(o)[0];
        let outsider = 40;

        // D1: a wrong β
        let (id, _) = challenge(outsider, o, target, 1, |p| {
            p.betas[0][31] ^= 1;
        });
        assert_eq!(
            Challenges::<Test>::get(id).unwrap().kind,
            ChallengeKind::Permissionless
        );
        // (β was changed after encapsulation, so the replica could still answer; a wrong β is
        // a fault in itself, and D1 shows it)
        let c = Challenges::<Test>::get(id).unwrap();
        let p = c.published.unwrap();
        let d = ch::derive(&id, &p.beacon, &p.salt, 1, 1);
        let rec = record();
        let beta = rec.evaluate(&d.alphas[0]).to_bytes();
        let proof = kzg::G1::to_bytes(&rec.open(&Setup::get(), &d.alphas[0]));
        let before = Balances::free_balance(owner(target));
        let start = std::time::Instant::now();
        assert_ok!(DataDomain::challenge_dispute_value(
            RuntimeOrigin::signed(owner(target)),
            id,
            0,
            beta,
            proof
        ));
        println!(
            "D1 in the pallet (native): {:.2} ms",
            start.elapsed().as_secs_f64() * 1e3
        );
        assert_eq!(outcome_of(id), Some(Outcome::ChallengerFault));
        assert_eq!(Balances::free_balance(owner(target)), before + G_RESP);

        // D2: an arbitrary key hash
        let (id, _) = challenge(outsider, o, target, 2, |p| p.key_hash = [7; 32]);
        let (_, proofs) = decapsulate(id);
        let start = std::time::Instant::now();
        assert_ok!(DataDomain::challenge_dispute_key(
            RuntimeOrigin::signed(owner(target)),
            id,
            proofs
        ));
        println!(
            "D2 in the pallet (native): {:.2} ms",
            start.elapsed().as_secs_f64() * 1e3
        );
        assert_eq!(outcome_of(id), Some(Outcome::ChallengerFault));

        // D2 on a well-formed challenge: Passed
        let (id, _) = challenge(outsider, o, target, 3, |_| {});
        let (_, proofs) = decapsulate(id);
        assert_ok!(DataDomain::challenge_dispute_key(
            RuntimeOrigin::signed(owner(target)),
            id,
            proofs.clone()
        ));
        assert_eq!(outcome_of(id), Some(Outcome::Passed));

        // A dispute with a bad opening is rejected and changes nothing
        let (id, key) = challenge(outsider, o, target, 4, |_| {});
        let mut bad = decapsulate(id).1;
        bad[0][47] ^= 1;
        assert!(
            DataDomain::challenge_dispute_key(RuntimeOrigin::signed(owner(target)), id, bad)
                .is_err()
        );
        assert_ok!(DataDomain::challenge_answer(
            RuntimeOrigin::signed(owner(target)),
            id,
            key
        ));
    });
}

#[test]
fn malformed_abandoned_void_and_self_challenges() {
    new_test_ext(60, 1_000_000_000).execute_with(|| {
        let o = setup_object(3, 3_000);
        for op in replicas(o) {
            assert_ok!(DataDomain::receipt(RuntimeOrigin::signed(owner(op)), o));
        }
        let target = replicas(o)[0];
        // Self-challenge: the replica's own owner
        assert_noop!(
            DataDomain::challenge_commit(
                RuntimeOrigin::signed(owner(target)),
                o,
                target,
                1,
                [0; 32],
                1
            ),
            Error::<Test>::SelfChallenge
        );
        // Malformed: a ciphertext that is not a G2 point
        let before = Balances::free_balance(40);
        let (id, _) = challenge(40, o, target, 1, |p| p.cts[0][3] ^= 0x10);
        assert_eq!(outcome_of(id), Some(Outcome::Malformed));
        assert_eq!(Balances::free_balance(40), before - BOND);
        // Nonces cannot be reused
        assert_noop!(
            DataDomain::challenge_commit(RuntimeOrigin::signed(40), o, target, 1, [0; 32], 1),
            Error::<Test>::NonceUsed
        );
        // Abandoned: committed, never published
        let before = Balances::free_balance(41);
        assert_ok!(DataDomain::challenge_commit(
            RuntimeOrigin::signed(41),
            o,
            target,
            1,
            [5; 32],
            1
        ));
        let id = OpenChallenge::<Test>::get((o, target)).unwrap();
        // One open challenge per replica
        assert_noop!(
            DataDomain::challenge_commit(RuntimeOrigin::signed(42), o, target, 1, [6; 32], 1),
            Error::<Test>::ChallengeOpen
        );
        go_to(System::block_number() + 13);
        assert_ok!(DataDomain::challenge_resolve(RuntimeOrigin::signed(99), id));
        assert_eq!(outcome_of(id), Some(Outcome::Abandoned));
        assert_eq!(Balances::free_balance(41), before - BOND / 10);
        // Void: the object is released during the challenge
        let before = Balances::free_balance(42);
        let (id, _) = challenge(42, o, target, 1, |_| {});
        assert_ok!(DataDomain::release(RuntimeOrigin::signed(50), o));
        assert_ok!(DataDomain::challenge_resolve(RuntimeOrigin::signed(99), id));
        assert_eq!(outcome_of(id), Some(Outcome::Void));
        assert_eq!(Balances::free_balance(42), before);
    });
}

#[test]
fn publish_challenges() {
    new_test_ext(60, 1_000_000_000).execute_with(|| {
        let o = setup_object(3, 3_000);
        for op in replicas(o) {
            assert_ok!(DataDomain::receipt(RuntimeOrigin::signed(owner(op)), o));
        }
        let (a, b) = (replicas(o)[0], replicas(o)[1]);
        let rec = record();
        let data: Vec<[u8; 32]> = rec.values.iter().map(|v| v.to_bytes()).collect();
        let (y, pi) = publish::answer(&Setup::get(), &rec);
        // Answered in time: the reader's deposit pays the replica
        assert_ok!(DataDomain::publish_open(RuntimeOrigin::signed(45), o, a, 0));
        let before = Balances::free_balance(owner(a));
        let answer = PublishAnswer {
            data: data.clone(),
            com: rec.commitment_bytes(),
            path: vec![],
            y: y.to_bytes(),
            proof: kzg::G1::to_bytes(&pi),
        };
        // Wrong data is refused
        let mut wrong = answer.clone();
        wrong.data[7][31] ^= 1;
        assert_noop!(
            DataDomain::publish_answer(RuntimeOrigin::signed(owner(a)), 0, wrong),
            Error::<Test>::BadPublishAnswer
        );
        let start = std::time::Instant::now();
        assert_ok!(DataDomain::publish_answer(
            RuntimeOrigin::signed(owner(a)),
            0,
            answer
        ));
        println!(
            "publish answer in the pallet (native, 1 MiB record): {:.1} ms",
            start.elapsed().as_secs_f64() * 1e3
        );
        assert_eq!(Balances::free_balance(owner(a)), before + 50);
        // Not answered: slashed, and the reader gets its deposit back with the share
        assert_ok!(DataDomain::publish_open(RuntimeOrigin::signed(45), o, b, 0));
        let reader = Balances::free_balance(45);
        go_to(System::block_number() + 11);
        assert_ok!(DataDomain::publish_resolve(RuntimeOrigin::signed(99), 1));
        assert_eq!(Balances::free_balance(45), reader + 50 + 100);
        assert_eq!(Operators::<Test>::get(b).unwrap().bond, 100_000 - 200);
    });
}

/// At most `MaxOpenPublishChallenges` (15 in the mock) are open at once (AIP-4 Section 5a): a
/// further opening is refused without taking the deposit, and an answer or a resolution makes
/// room again. The counter always equals the number of open challenges.
#[test]
fn publish_challenge_cap() {
    new_test_ext(60, 1_000_000_000).execute_with(|| {
        let o = setup_object(3, 3_000);
        for op in replicas(o) {
            assert_ok!(DataDomain::receipt(RuntimeOrigin::signed(owner(op)), o));
        }
        let (a, b, c) = (replicas(o)[0], replicas(o)[1], replicas(o)[2]);
        let open = || {
            let n = PublishChallenges::<Test>::iter().count() as u32;
            assert_eq!(OpenPublishChallenges::<Test>::get(), n);
            n
        };
        let cap =
            <<Test as Config>::MaxOpenPublishChallenges as frame_support::traits::Get<u32>>::get();
        for i in 0..cap {
            let op = if i % 2 == 0 { a } else { b };
            assert_ok!(DataDomain::publish_open(
                RuntimeOrigin::signed(45),
                o,
                op,
                0
            ));
        }
        assert_eq!(open(), cap);
        let reader = Balances::free_balance(45);
        assert_noop!(
            DataDomain::publish_open(RuntimeOrigin::signed(45), o, a, 0),
            Error::<Test>::TooManyPublishChallenges
        );
        assert_eq!(Balances::free_balance(45), reader);
        // An answer makes room for one more
        let rec = record();
        let (y, pi) = publish::answer(&Setup::get(), &rec);
        assert_ok!(DataDomain::publish_answer(
            RuntimeOrigin::signed(owner(a)),
            0,
            PublishAnswer {
                data: rec.values.iter().map(|v| v.to_bytes()).collect(),
                com: rec.commitment_bytes(),
                path: vec![],
                y: y.to_bytes(),
                proof: kzg::G1::to_bytes(&pi),
            }
        ));
        assert_eq!(open(), cap - 1);
        assert_ok!(DataDomain::publish_open(RuntimeOrigin::signed(45), o, a, 0));
        assert_eq!(open(), cap);
        // Resolutions after the deadline make room for the rest
        go_to(System::block_number() + 11);
        for id in 1..cap as u64 {
            assert_ok!(DataDomain::publish_resolve(RuntimeOrigin::signed(99), id));
        }
        assert_eq!(open(), 1);
        // (a and b were slashed out by the resolutions; c was never challenged)
        assert_ok!(DataDomain::publish_open(RuntimeOrigin::signed(45), o, c, 0));
        assert_eq!(open(), 2);
    });
}

/// An all-zero record commits to the identity and opens to the identity at every point: its
/// publish answer is accepted (it used to be refused, so a replica holding such a record could
/// not answer a publish challenge and was slashed).
#[test]
fn publish_answer_for_all_zero_record() {
    new_test_ext(60, 1_000_000_000).execute_with(|| {
        for a in 1..=3 {
            assert_ok!(DataDomain::register(
                RuntimeOrigin::signed(a),
                100_000,
                profile(a as u8),
                BoundedVec::new(),
                1
            ));
        }
        let rec = Record::from_payload(&Setup::get(), &[]).unwrap();
        let com = rec.commitment_bytes();
        assert_eq!(com[0], 0xc0, "the identity");
        let o = NextObjectId::<Test>::get();
        assert_ok!(DataDomain::create(
            RuntimeOrigin::signed(50),
            H256([2; 32]),
            ObjectKind::Mutable,
            vec![com],
            1_015_808,
            3_000,
            10,
            50
        ));
        for op in replicas(o) {
            assert_ok!(DataDomain::receipt(RuntimeOrigin::signed(owner(op)), o));
        }
        let a = replicas(o)[0];
        let (y, pi) = publish::answer(&Setup::get(), &rec);
        assert_ok!(DataDomain::publish_open(RuntimeOrigin::signed(45), o, a, 0));
        assert_ok!(DataDomain::publish_answer(
            RuntimeOrigin::signed(owner(a)),
            0,
            PublishAnswer {
                data: vec![[0; 32]; RECORD_SCALARS],
                com,
                path: vec![],
                y: y.to_bytes(),
                proof: kzg::G1::to_bytes(&pi),
            }
        ));
    });
}

/// A retrieval challenge on an all-zero record: the commitment is the identity, every share is
/// the unit of GT and every honest opening is the identity. It used to be `Malformed`
/// (`check_published` refused the identity) and the disputes refused identity openings, so a
/// challenger that published a wrong β on such a record could not be disputed.
#[test]
fn all_zero_record_challenges() {
    let zero = Arc::new(Record::from_payload(&Setup::get(), &[]).unwrap());
    assert_eq!(zero.commitment_bytes()[0], 0xc0, "the identity");
    RECORD.with(|r| *r.borrow_mut() = Some(zero.clone()));
    new_test_ext(60, 1_000_000_000).execute_with(|| {
        let o = setup_object(3, 3_000);
        for op in replicas(o) {
            assert_ok!(DataDomain::receipt(RuntimeOrigin::signed(owner(op)), o));
        }
        let target = replicas(o)[0];
        let outsider = 40;

        // An honest challenge is published and answered
        let (id, key) = challenge(outsider, o, target, 1, |_| {});
        assert!(Challenges::<Test>::get(id).unwrap().published.is_some());
        let (k, proofs) = decapsulate(id);
        assert_eq!(k, key);
        assert!(proofs.iter().all(|p| p[0] == 0xc0));
        assert_ok!(DataDomain::challenge_answer(
            RuntimeOrigin::signed(owner(target)),
            id,
            k
        ));
        assert_eq!(outcome_of(id), Some(Outcome::Passed));

        // D1: a wrong β, shown with the identity opening
        let (id, _) = challenge(outsider, o, target, 2, |p| p.betas[0][31] ^= 1);
        let c = Challenges::<Test>::get(id).unwrap();
        let p = c.published.unwrap();
        let d = ch::derive(&id, &p.beacon, &p.salt, 1, 1);
        let beta = zero.evaluate(&d.alphas[0]).to_bytes();
        let proof = kzg::G1::to_bytes(&zero.open(&Setup::get(), &d.alphas[0]));
        assert_ok!(DataDomain::challenge_dispute_value(
            RuntimeOrigin::signed(owner(target)),
            id,
            0,
            beta,
            proof
        ));
        assert_eq!(outcome_of(id), Some(Outcome::ChallengerFault));

        // D2: an arbitrary key hash
        let (id, _) = challenge(outsider, o, target, 3, |p| p.key_hash = [7; 32]);
        let (_, proofs) = decapsulate(id);
        assert_ok!(DataDomain::challenge_dispute_key(
            RuntimeOrigin::signed(owner(target)),
            id,
            proofs
        ));
        assert_eq!(outcome_of(id), Some(Outcome::ChallengerFault));
    });
    RECORD.with(|r| *r.borrow_mut() = None);
}

#[test]
fn exiting_operator_is_migrated() {
    new_test_ext(60, 1_000_000_000).execute_with(|| {
        let o = setup_object(4, 3_000);
        for op in replicas(o) {
            assert_ok!(DataDomain::receipt(RuntimeOrigin::signed(owner(op)), o));
        }
        let leaving = replicas(o)[0];
        assert_noop!(
            DataDomain::migrate(RuntimeOrigin::signed(99), leaving, o),
            Error::<Test>::NotExiting
        );
        assert_ok!(DataDomain::request_exit(RuntimeOrigin::signed(owner(
            leaving
        ))));
        assert_ok!(DataDomain::migrate(RuntimeOrigin::signed(99), leaving, o));
        assert_noop!(
            DataDomain::migrate(RuntimeOrigin::signed(99), leaving, o),
            Error::<Test>::NothingToMigrate
        );
        let obj = Objects::<Test>::get(o).unwrap();
        let newcomer = obj
            .replicas
            .iter()
            .find(|r| r.replaces == Some(leaving))
            .unwrap()
            .operator;
        assert_noop!(
            DataDomain::withdraw(RuntimeOrigin::signed(owner(leaving))),
            Error::<Test>::OperatorHoldsReplicas
        );
        // The replacement serves (receipts suffice here); the leaving replica is released
        assert_ok!(DataDomain::receipt(
            RuntimeOrigin::signed(owner(newcomer)),
            o
        ));
        assert!(!replicas(o).contains(&leaving));
        assert_eq!(replicas(o).len(), 3);
        let op = Operators::<Test>::get(leaving).unwrap();
        assert_eq!((op.reserved, op.replicas_held, op.bond), (0, 0, 100_000));
        assert_noop!(
            DataDomain::withdraw(RuntimeOrigin::signed(owner(leaving))),
            Error::<Test>::ExitDelayNotPassed
        );
        go_to(System::block_number() + 20);
        assert_ok!(DataDomain::withdraw(RuntimeOrigin::signed(owner(leaving))));
    });
}

/// Step 4 regression: a replica dropped for failing is not drawn again as its own replacement.
/// With no other independent operator, repair waits (`RepairPending`).
#[test]
fn dropped_replica_is_not_its_own_replacement() {
    new_test_ext(60, 1_000_000_000).execute_with(|| {
        let o = setup_object(3, 3_000);
        for op in replicas(o) {
            assert_ok!(DataDomain::receipt(RuntimeOrigin::signed(owner(op)), o));
        }
        let reps = replicas(o);
        let (auditor, target) = (reps[0], reps[1]);
        for nonce in 1..=2 {
            let (id, _) = challenge(owner(auditor), o, target, nonce, |_| {});
            go_to(System::block_number() + 11);
            assert_ok!(DataDomain::challenge_resolve(RuntimeOrigin::signed(99), id));
            assert_eq!(outcome_of(id), Some(Outcome::Failed));
            go_to(System::block_number() + 100);
        }
        assert!(!replicas(o).contains(&target));
        assert_eq!(replicas(o).len(), 2);
        assert!(System::events().iter().any(|r| matches!(
            r.event,
            RuntimeEvent::DataDomain(Event::RepairPending { object }) if object == o
        )));
    });
}
