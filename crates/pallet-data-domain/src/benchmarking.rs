//! Benchmarks of `pallet-data-domain` (PoC-5), run in Wasm against `subspace-test-runtime` by
//! `scripts/poc5-runtime-benchmark.sh` (see `weights.rs` for the command).
//!
//! Each benchmark sets up the most expensive branch of its call:
//!
//! - **Assignment** (`create`, `update`, `migrate`, and the slashing paths of `challenge_resolve`
//!   and `publish_resolve`, which replace a dropped replica): [`rig`] registers operators so that
//!   every one of the `MaxAssignmentAttempts` draws is made, all but the last ones landing on
//!   operators whose free bond is below the reservation.
//! - **Fenwick tree**: a change to operator 0's assignable bond updates `log2(MaxOperators) + 1`
//!   nodes, the longest path (the path depends on the id only, not on how many operators exist).
//! - **Objects** hold `MaxReplicas` replicas (an object has `Replicas`, plus replacements while
//!   they are not serving), all of them paid when a lease is settled.
//! - **A replica going `Live`** (`challenge_answer`, `challenge_dispute_key`, and `receipt` without
//!   ingestion challenges): the last replica of a `Pending` update, replacing an exiting
//!   operator's replica, so the replaced replica is removed, the update goes `Live` and the old
//!   version is released.
//! - **Cryptography** (`challenge_publish`, the disputes, `publish_answer`) uses real records,
//!   commitments, openings and witness encryption from `fixtures/challenges.data`, generated
//!   natively (they need `std`) by the ignored test below:
//!
//! ```bash
//! SKIP_WASM_BUILD=1 cargo test -p pallet-data-domain --features runtime-benchmarks \
//!     generate_poc5_fixtures -- --ignored
//! ```
//!
//! The fixture holds, for one record whose 2^15 scalars [`record_scalar`] derives (so that the
//! 1 MiB record itself is not stored), its commitment and its publish answer `(y, π)`, and for
//! each width `ℓ` up to [`MAX_FIXTURE_WIDTH`] a retrieval challenge of that record: the
//! published `β`s, ciphertexts and key hash, and the replica's openings at every point. The
//! challenge is fixed by the constants below (object, operator, commit fields, beacon) and the
//! pallet id, which the benchmarks check. Regenerate it after a change to any of them or to the
//! scheme's derivations.

use crate::challenges::{
    Challenge, ChallengeKind, CommitFields, PublishAnswer, PublishChallenge, PublishedData,
};
use crate::pallet::*;
use crate::{BenchmarkHelper, merkle};
use alloc::vec;
use alloc::vec::Vec;
use frame_benchmarking::v2::*;
use frame_support::BoundedVec;
use frame_support::traits::fungible::Mutate;
use frame_support::traits::{ConstU32, Get, Randomness};
use frame_system::RawOrigin;
use frame_system::pallet_prelude::BlockNumberFor;
use parity_scale_codec::{Decode, Encode};
use sp_core::H256;
use sp_data_domain::{RECORD_SCALARS, challenge as ch};
use sp_runtime::SaturatedConversion;
use sp_runtime::traits::{Hash, Saturating, Zero};

const SEED: u32 = 0;

/// Widths `ℓ` the fixture has a challenge for (`MaxWidth` must not exceed it).
pub(crate) const MAX_FIXTURE_WIDTH: u32 = 8;
/// The fixture's challenge: object 1 (an update of object 0), operator 0.
const FIXTURE_OBJECT: ObjectId = 1;
const FIXTURE_OPERATOR: OperatorId = 0;
const CHALLENGER_ID: [u8; 32] = [0xc1; 32];
const NONCE: u64 = 7;
const SALT: [u8; 32] = [0x5a; 32];
const COMMIT_HEIGHT: u32 = 1_000;
const BEACON: [u8; 32] = [0xbe; 32];
/// Block the benchmarks without a fixed challenge run at.
const NOW: u32 = 10_000;
/// Operators' price per MiB per era.
const PRICE: u128 = 1_000_000;
/// The key of the objects' handle.
const KEY: H256 = H256([0xee; 32]);
/// The key a retrieval challenge's answer opens.
const ANSWER_KEY: [u8; 32] = [0xa5; 32];

/// The recorded challenges (see the module documentation).
#[derive(Encode, Decode)]
pub(crate) struct Fixture {
    /// `Pallet::deployment_id()` the challenges were made for.
    pub deployment_id: [u8; 32],
    /// The record's commitment.
    pub record_com: [u8; 48],
    /// Its publish answer.
    pub publish_y: [u8; 32],
    pub publish_proof: [u8; 48],
    /// The challenge of width `w` at index `w - 1`.
    pub widths: Vec<WidthFixture>,
}

#[derive(Encode, Decode, Clone)]
pub(crate) struct WidthFixture {
    pub betas: Vec<[u8; 32]>,
    pub cts: Vec<[u8; 96]>,
    pub key_hash: [u8; 32],
    /// The replica's openings at every point (a dispute D2 that passes).
    pub proofs: Vec<[u8; 48]>,
}

fn fixture<T: Config>() -> Fixture {
    let fixture = Fixture::decode(&mut &include_bytes!("./fixtures/challenges.data")[..])
        .expect("valid fixture; regenerate it (see the module documentation)");
    assert_eq!(
        fixture.deployment_id,
        Pallet::<T>::deployment_id(),
        "the fixture is for another pallet id; regenerate it"
    );
    assert!(T::MaxWidth::get() <= MAX_FIXTURE_WIDTH);
    fixture
}

/// Scalar `i` of the fixture's record: canonical (big-endian, top byte zero).
pub(crate) fn record_scalar(i: usize) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(b"data-domain-benchmark-record");
    h.update(&(i as u32).to_le_bytes());
    let mut s = *h.finalize().as_bytes();
    s[0] = 0;
    s
}

fn balance<T: Config>(x: u128) -> BalanceOf<T> {
    x.saturated_into()
}

fn min_bond<T: Config>() -> u128 {
    T::MinBond::get().saturated_into()
}

/// The value at risk of the benchmarks' objects: a reservation of about 1,000 minimum bonds.
fn value_at_risk<T: Config>() -> u128 {
    min_bond::<T>()
        * 1_000
        * u128::from(T::Replicas::get())
        * u128::from(T::MarginDenominator::get())
        / u128::from(T::MarginNumerator::get())
}

/// Per-replica reservation of the benchmarks' objects.
fn reservation<T: Config>() -> u128 {
    Pallet::<T>::reservation(balance::<T>(value_at_risk::<T>())).saturated_into()
}

fn set_block<T: Config>(n: u32) {
    frame_system::Pallet::<T>::set_block_number(n.into());
}

/// An account with plenty of funds.
fn funded<T: Config>(name: &'static str, i: u32) -> T::AccountId {
    let who: T::AccountId = account(name, i, SEED);
    T::Currency::set_balance(&who, balance::<T>(min_bond::<T>() * 1_000_000_000));
    who
}

/// Funds the pallet account for payouts.
fn fund_pallet<T: Config>() {
    T::Currency::set_balance(
        &Pallet::<T>::account_id(),
        balance::<T>(min_bond::<T>() * 1_000_000_000_000),
    );
}

fn hash32(tag: &[u8], i: u32) -> H256 {
    let mut h = blake3::Hasher::new();
    h.update(tag);
    h.update(&i.to_le_bytes());
    H256(*h.finalize().as_bytes())
}

fn profile(i: u32) -> IndependenceProfile {
    IndependenceProfile {
        beneficial_owner: hash32(b"owner", i),
        provider: hash32(b"provider", i),
        jurisdiction: hash32(b"jurisdiction", i),
    }
}

/// The longest endpoint.
fn endpoint() -> BoundedVec<u8, ConstU32<128>> {
    BoundedVec::truncate_from(vec![b'x'; 128])
}

/// Registers account `(name, i)` as an operator (profile `profile_index`) with `bond`.
fn register_as<T: Config>(
    name: &'static str,
    i: u32,
    profile_index: u32,
    bond: u128,
) -> (OperatorId, T::AccountId) {
    let who = funded::<T>(name, i);
    let id = NextOperatorId::<T>::get();
    Pallet::<T>::register(
        RawOrigin::Signed(who.clone()).into(),
        balance::<T>(bond),
        profile(profile_index),
        endpoint(),
        balance::<T>(PRICE),
    )
    .expect("registers");
    (id, who)
}

fn register_op<T: Config>(i: u32, bond: u128) -> (OperatorId, T::AccountId) {
    register_as::<T>("operator", i, i, bond)
}

/// `count` operators `first..`, each with exactly the reservation as bond: once they hold a
/// replica of a benchmark object they have no assignable bond, as [`rig`] needs.
fn register_reserved<T: Config>(first: u32, count: u32) -> Vec<OperatorId> {
    (first..first + count)
        .map(|i| register_op::<T>(i, reservation::<T>()).0)
        .collect()
}

/// Bond enough for many replicas.
fn large_bond<T: Config>() -> u128 {
    reservation::<T>() * 100
}

// ---- assignment ----

/// The seed `do_create` draws object `object`'s replicas with.
fn assign_seed<T: Config>(object: ObjectId) -> H256 {
    let (rand, _) = T::Randomness::random(&(b"data-domain-assign", object).encode());
    H256(*blake3::hash(&rand.encode()).as_bytes())
}

/// The seed `assign_replacement` draws a replacement for `object` with, at the current block.
fn repair_seed<T: Config>(object: ObjectId) -> H256 {
    let now = frame_system::Pallet::<T>::block_number();
    let (rand, _) = T::Randomness::random(&(b"data-domain-repair", object, now).encode());
    H256(*blake3::hash(&rand.encode()).as_bytes())
}

/// Draw `attempt` of `assign` (the same computation).
fn draw(seed: &H256, attempt: u32, total: u128) -> u128 {
    let mut h = blake3::Hasher::new();
    h.update(seed.as_bytes());
    h.update(&attempt.to_le_bytes());
    let d = h.finalize();
    u128::from_le_bytes(d.as_bytes()[..16].try_into().expect("16 bytes")) % total
}

/// Registers operators with bonds summing to `len`, each below `r` (so not eligible) and at
/// least the minimum bond.
fn fill<T: Config>(len: u128, r: u128, next: &mut u32) {
    if len == 0 {
        return;
    }
    let k = len.div_ceil(r - 1);
    for p in 0..k {
        let piece = len / k + u128::from(p < len % k);
        register_as::<T>("rig", *next, 100_000 + *next, piece);
        *next += 1;
    }
}

/// Registers operators so that assigning `count` replicas with `seed` (at the benchmarks'
/// reservation) makes every one of the `MaxAssignmentAttempts` draws: the draws land in the
/// Fenwick tree's intervals of operators whose free bond is below the reservation, except the
/// last `count`, which land each on its own eligible operator (independent of every other).
/// Operators already registered must have no assignable bond. Returns the eligible operators,
/// in draw order.
///
/// The total assignable bond `B` is chosen first, which fixes the draws `x_a = H(seed, a) mod
/// B`; an eligible operator gets the interval `[x, x + r)` of each of the last draws `x`, if no
/// other draw falls in it, and operators with bonds below `r` fill the rest. A `B` for which
/// that fails is replaced by another.
fn rig<T: Config>(seed: H256, count: u32) -> Vec<OperatorId> {
    assert!(
        TotalFreeBond::<T>::get().is_zero(),
        "other operators would take draws"
    );
    let attempts = T::MaxAssignmentAttempts::get();
    assert!(count >= 1 && count <= attempts);
    let r = reservation::<T>();
    let m = min_bond::<T>();
    assert!(r > 2 * m + 2);
    let mut total = r * 4 * u128::from(attempts);
    for _ in 0..1_000 {
        let xs: Vec<u128> = (0..attempts).map(|a| draw(&seed, a, total)).collect();
        let targets = &xs[(attempts - count) as usize..];
        let mut starts = targets.to_vec();
        starts.sort_unstable();
        let mut ok = true;
        let mut cursor = 0u128;
        for &s in &starts {
            let alone = s + r <= total && xs.iter().filter(|&&x| x >= s && x < s + r).count() == 1;
            let gap = s.checked_sub(cursor);
            ok &= alone && gap.is_some_and(|g| g == 0 || g >= m);
            cursor = s + r;
        }
        ok &= total.checked_sub(cursor).is_some_and(|g| g == 0 || g >= m);
        if !ok {
            total += r / 7 + 1;
            continue;
        }
        let mut next = 0;
        let mut cursor = 0u128;
        let mut eligible: Vec<(u128, OperatorId)> = Vec::new();
        for &s in &starts {
            fill::<T>(s - cursor, r, &mut next);
            let (id, _) = register_as::<T>("rig", next, 100_000 + next, r);
            next += 1;
            eligible.push((s, id));
            cursor = s + r;
        }
        fill::<T>(total - cursor, r, &mut next);
        assert_eq!(TotalFreeBond::<T>::get().saturated_into::<u128>(), total);
        // Check where every draw lands
        let skipped = (attempts - count) as usize;
        for (a, &x) in xs.iter().enumerate() {
            let id = Pallet::<T>::tree_find(x);
            let op = Operators::<T>::get(id).expect("draws land on operators");
            if a < skipped {
                assert!(op.free_bond().saturated_into::<u128>() < r);
            } else {
                assert!(eligible.iter().any(|(s, e)| *e == id && *s == x));
            }
        }
        return targets
            .iter()
            .map(|x| eligible.iter().find(|(s, _)| s == x).expect("registered").1)
            .collect();
    }
    panic!("no layout of operators found for the draws");
}

// ---- objects ----

struct Rep {
    op: OperatorId,
    state: ReplicaState,
    replaces: Option<OperatorId>,
    strikes: u8,
}

fn rep(op: OperatorId, state: ReplicaState) -> Rep {
    Rep {
        op,
        state,
        replaces: None,
        strikes: 0,
    }
}

fn live_reps(ops: &[OperatorId]) -> Vec<Rep> {
    ops.iter().map(|op| rep(*op, ReplicaState::Live)).collect()
}

/// Inserts object `id` of `n_records` records, holding `reps`, each reserving the benchmarks'
/// reservation of its operator, with a lease paid up to block 1.
fn insert_object<T: Config>(
    id: ObjectId,
    owner: &T::AccountId,
    state: ObjectState<BlockNumberFor<T>>,
    n_records: u32,
    commitments_root: [u8; 32],
    reps: &[Rep],
    replaces: Option<ObjectId>,
) {
    let reserved = balance::<T>(reservation::<T>());
    let size = u64::from(n_records) * RECORD_PAYLOAD;
    for r in reps {
        Pallet::<T>::update_operator_pub(r.op, |op| {
            op.reserved = op.reserved.saturating_add(reserved);
            op.replicas_held += 1;
            op.held_bytes = op.held_bytes.saturating_add(size);
        });
        OperatorObjects::<T>::insert(r.op, id, ());
    }
    let replicas: Vec<Replica<BalanceOf<T>>> = reps
        .iter()
        .map(|r| Replica {
            operator: r.op,
            reserved,
            price: balance::<T>(PRICE),
            state: r.state,
            strikes: r.strikes,
            replaces: r.replaces,
        })
        .collect();
    Objects::<T>::insert(
        id,
        Object::<T> {
            owner: owner.clone(),
            key: KEY,
            version: if replaces.is_some() { 2 } else { 1 },
            kind: ObjectKind::Mutable,
            n_records,
            commitments_root,
            size,
            value_at_risk: balance::<T>(value_at_risk::<T>()),
            refund_to: owner.clone(),
            state,
            replicas: BoundedVec::try_from(replicas).expect("at most MaxReplicas"),
            lease_left: balance::<T>(min_bond::<T>() * 1_000_000),
            lease_eras: 1_000,
            paid_until: 1u32.into(),
            replaces,
        },
    );
    if replaces.is_none() {
        Handles::<T>::insert(Pallet::<T>::handle(owner, &KEY), id);
    }
    NextObjectId::<T>::mutate(|n| *n = (*n).max(id + 1));
}

fn live<T: Config>() -> ObjectState<BlockNumberFor<T>> {
    ObjectState::Live { since: 1u32.into() }
}

/// A commitment for the record count component (the registry only hashes it).
fn commitment(i: u32) -> [u8; 48] {
    let mut c = [0u8; 48];
    c[..4].copy_from_slice(&i.to_le_bytes());
    c
}

/// `MaxRecords` copies of `com`, and their root: the deepest registry path.
fn full_commitments<T: Config>(com: [u8; 48]) -> (Vec<[u8; 48]>, [u8; 32]) {
    let commitments = vec![com; T::MaxRecords::get() as usize];
    let root = merkle::root(&commitments);
    (commitments, root)
}

/// A `Live` object 0 owned by `("owner", 0)` with `MaxReplicas` serving replicas of operators
/// with large bonds, the last ones `ops[..]` given back in replica order.
fn live_object<T: Config>(n_records: u32, root: [u8; 32]) -> (T::AccountId, Vec<OperatorId>) {
    let ops: Vec<OperatorId> = (0..T::MaxReplicas::get())
        .map(|i| register_op::<T>(i, large_bond::<T>()).0)
        .collect();
    let owner = funded::<T>("owner", 0);
    insert_object::<T>(
        0,
        &owner,
        live::<T>(),
        n_records,
        root,
        &live_reps(&ops),
        None,
    );
    (owner, ops)
}

/// The state in which a replica going `Live` does the most: object 0 is a `Live` version with
/// `MaxReplicas` serving replicas; object 1 its `Pending` update, whose replicas all serve
/// except the last, operator 0's (in `target_state`), which replaces the exiting operator 1's
/// (still serving). When operator 0's replica goes `Live`, operator 1's is removed, the update
/// goes `Live`, and the old version is released: settled (every replica paid) and every
/// reservation freed. Returns the owner and operator 0's owner.
fn pending_update<T: Config>(target_state: ReplicaState) -> (T::AccountId, T::AccountId) {
    let mr = T::MaxReplicas::get();
    assert!(mr >= 2);
    let bond = large_bond::<T>();
    let (target, target_owner) = register_op::<T>(0, bond);
    assert_eq!(target, FIXTURE_OPERATOR);
    let (ex, ex_owner) = register_op::<T>(1, bond);
    Pallet::<T>::request_exit(RawOrigin::Signed(ex_owner).into()).expect("registered");
    let others: Vec<OperatorId> = (2..mr).map(|i| register_op::<T>(i, bond).0).collect();
    let old_ops: Vec<OperatorId> = (mr..2 * mr).map(|i| register_op::<T>(i, bond).0).collect();
    let owner = funded::<T>("owner", 0);
    let root = merkle::root(&[commitment(0)]);
    insert_object::<T>(0, &owner, live::<T>(), 1, root, &live_reps(&old_ops), None);
    let mut reps = vec![rep(ex, ReplicaState::Live)];
    reps.extend(live_reps(&others));
    reps.push(Rep {
        op: target,
        state: target_state,
        replaces: Some(ex),
        strikes: 0,
    });
    let now = frame_system::Pallet::<T>::block_number();
    insert_object::<T>(
        FIXTURE_OBJECT,
        &owner,
        ObjectState::Pending {
            deadline: now + T::IngestionWindow::get(),
        },
        1,
        root,
        &reps,
        Some(0),
    );
    (owner, target_owner)
}

/// The fixture's commit fields at width `width`.
fn fixture_commit<T: Config>(width: u32) -> CommitFields<BlockNumberFor<T>> {
    CommitFields {
        challenger_id: CHALLENGER_ID,
        nonce: NONCE,
        salt_commit: ch::salt_commit(&SALT),
        width,
        commit_height: COMMIT_HEIGHT.into(),
    }
}

/// Inserts the fixture's challenge of operator 0's replica of object 1, published at the
/// current block with `betas`, `cts` and `key_hash` (no check of them here).
fn insert_published<T: Config>(
    challenger: &T::AccountId,
    kind: ChallengeKind,
    width: u32,
    com: [u8; 48],
    betas: Vec<[u8; 32]>,
    cts: Vec<[u8; 96]>,
    key_hash: [u8; 32],
) -> [u8; 32] {
    let commit = fixture_commit::<T>(width);
    let id = Pallet::<T>::challenge_id(FIXTURE_OBJECT, FIXTURE_OPERATOR, &commit);
    Challenges::<T>::insert(
        id,
        Challenge::<T> {
            object: FIXTURE_OBJECT,
            operator: FIXTURE_OPERATOR,
            challenger: challenger.clone(),
            kind,
            commit,
            bond: T::ChallengeBond::get(),
            published: Some(PublishedData {
                publish_height: frame_system::Pallet::<T>::block_number(),
                beacon: BEACON,
                salt: SALT,
                record_index: 0,
                com,
                betas: BoundedVec::try_from(betas).expect("width ≤ MaxWidth"),
                cts: BoundedVec::try_from(cts).expect("width ≤ MaxWidth"),
                key_hash,
            }),
        },
    );
    OpenChallenge::<T>::insert((FIXTURE_OBJECT, FIXTURE_OPERATOR), id);
    id
}

/// The block the fixture's challenge is published at.
fn publish_block<T: Config>() -> u32 {
    COMMIT_HEIGHT + T::BeaconDelay::get().saturated_into::<u32>() + 1
}

/// A `Live` object 0 with `MaxReplicas` serving replicas of operators that have no assignable
/// bond (as [`rig`] needs), the last of which has one strike left. Returns that operator.
fn object_to_slash<T: Config>() -> OperatorId {
    let ops = register_reserved::<T>(0, T::MaxReplicas::get());
    let owner = funded::<T>("owner", 0);
    let mut reps = live_reps(&ops);
    let target = reps.last_mut().expect("MaxReplicas ≥ 1");
    target.strikes = T::MaxStrikes::get().saturating_sub(1);
    let target = target.op;
    let root = merkle::root(&[commitment(0)]);
    insert_object::<T>(0, &owner, live::<T>(), 1, root, &reps, None);
    target
}

#[benchmarks]
mod benchmarks {
    use super::*;

    /// Operator 0: the longest Fenwick path.
    #[benchmark]
    fn register() {
        let who = funded::<T>("operator", 0);
        #[extrinsic_call]
        _(
            RawOrigin::Signed(who.clone()),
            balance::<T>(large_bond::<T>()),
            profile(0),
            endpoint(),
            balance::<T>(PRICE),
        );
        assert_eq!(OperatorOf::<T>::get(&who), Some(0));
    }

    #[benchmark]
    fn bond_more() {
        let (_, who) = register_op::<T>(0, large_bond::<T>());
        #[extrinsic_call]
        _(RawOrigin::Signed(who), balance::<T>(min_bond::<T>()));
    }

    #[benchmark]
    fn bond_less() {
        let (_, who) = register_op::<T>(0, large_bond::<T>());
        #[extrinsic_call]
        _(RawOrigin::Signed(who), balance::<T>(min_bond::<T>()));
    }

    #[benchmark]
    fn request_exit() {
        let (_, who) = register_op::<T>(0, large_bond::<T>());
        #[extrinsic_call]
        _(RawOrigin::Signed(who));
    }

    #[benchmark]
    fn withdraw() {
        fund_pallet::<T>();
        set_block::<T>(1);
        let (id, who) = register_op::<T>(0, large_bond::<T>());
        Pallet::<T>::request_exit(RawOrigin::Signed(who.clone()).into()).expect("registered");
        set_block::<T>(1 + T::ExitDelay::get().saturated_into::<u32>());
        #[extrinsic_call]
        _(RawOrigin::Signed(who));
        assert!(!Operators::<T>::contains_key(id));
    }

    /// `n` records; every assignment draw is made.
    #[benchmark]
    fn create(n: Linear<1, { T::MaxRecords::get() }>) {
        T::BenchmarkHelper::prepare_randomness();
        set_block::<T>(NOW);
        let owner = funded::<T>("owner", 0);
        let id = NextObjectId::<T>::get();
        rig::<T>(assign_seed::<T>(id), T::Replicas::get());
        let commitments: Vec<[u8; 48]> = (0..n).map(commitment).collect();
        let refund_to = owner.clone();
        #[extrinsic_call]
        _(
            RawOrigin::Signed(owner),
            KEY,
            ObjectKind::Mutable,
            commitments,
            u64::from(n) * RECORD_PAYLOAD,
            balance::<T>(value_at_risk::<T>()),
            1,
            refund_to,
        );
        let obj = Objects::<T>::get(id).expect("created");
        assert_eq!(obj.replicas.len() as u32, T::Replicas::get());
    }

    /// A version of `n` records of a `Live` object; every assignment draw is made.
    #[benchmark]
    fn update(n: Linear<1, { T::MaxRecords::get() }>) {
        T::BenchmarkHelper::prepare_randomness();
        set_block::<T>(NOW);
        let ops = register_reserved::<T>(0, T::MaxReplicas::get());
        let owner = funded::<T>("owner", 0);
        let root = merkle::root(&[commitment(0)]);
        insert_object::<T>(0, &owner, live::<T>(), 1, root, &live_reps(&ops), None);
        let id = NextObjectId::<T>::get();
        rig::<T>(assign_seed::<T>(id), T::Replicas::get());
        let commitments: Vec<[u8; 48]> = (0..n).map(commitment).collect();
        #[extrinsic_call]
        _(
            RawOrigin::Signed(owner),
            KEY,
            commitments,
            u64::from(n) * RECORD_PAYLOAD,
            1,
        );
        assert_eq!(Objects::<T>::get(id).expect("created").replaces, Some(0));
    }

    /// The last receipt of a `Pending` update whose replica replaces another: without ingestion
    /// challenges it serves at once and does what [`pending_update`] describes; with them (as in
    /// `subspace-test-runtime`) it only records the receipt.
    #[benchmark]
    fn receipt() {
        fund_pallet::<T>();
        set_block::<T>(NOW);
        let (_, target_owner) = pending_update::<T>(ReplicaState::Assigned);
        #[extrinsic_call]
        _(RawOrigin::Signed(target_owner), FIXTURE_OBJECT);
    }

    /// The owner releases a `Live` object: every replica is paid, every reservation freed.
    #[benchmark]
    fn release() {
        fund_pallet::<T>();
        set_block::<T>(NOW);
        let (owner, _) = live_object::<T>(1, [0; 32]);
        #[extrinsic_call]
        _(RawOrigin::Signed(owner), 0);
        assert!(matches!(
            Objects::<T>::get(0).expect("kept").state,
            ObjectState::Released
        ));
    }

    /// Every replica is paid.
    #[benchmark]
    fn claim() {
        fund_pallet::<T>();
        set_block::<T>(NOW);
        let (owner, _) = live_object::<T>(1, [0; 32]);
        #[extrinsic_call]
        _(RawOrigin::Signed(owner), 0);
    }

    /// Every reservation is freed and the lease refunded.
    #[benchmark]
    fn cancel_expired() {
        fund_pallet::<T>();
        set_block::<T>(1);
        let ops: Vec<OperatorId> = (0..T::MaxReplicas::get())
            .map(|i| register_op::<T>(i, large_bond::<T>()).0)
            .collect();
        let owner = funded::<T>("owner", 0);
        let reps: Vec<Rep> = ops
            .iter()
            .map(|op| rep(*op, ReplicaState::Assigned))
            .collect();
        insert_object::<T>(
            0,
            &owner,
            ObjectState::Pending {
                deadline: 2u32.into(),
            },
            1,
            [0; 32],
            &reps,
            None,
        );
        set_block::<T>(NOW);
        #[extrinsic_call]
        _(RawOrigin::Signed(owner), 0);
    }

    /// An audit by a serving replica (the most reads and writes: the auditor's operator and
    /// the audit quota).
    #[benchmark]
    fn challenge_commit() {
        set_block::<T>(NOW);
        let (_, ops) = live_object::<T>(1, [0; 32]);
        let mr = ops.len();
        let (target, auditor) = (ops[mr - 1], ops[mr - 2]);
        let who = Operators::<T>::get(auditor).expect("registered").owner;
        #[extrinsic_call]
        _(
            RawOrigin::Signed(who),
            0,
            target,
            NONCE,
            [0x11; 32],
            T::MaxWidth::get(),
        );
        let id = OpenChallenge::<T>::get((0, target)).expect("committed");
        assert_eq!(
            Challenges::<T>::get(id).expect("committed").kind,
            ChallengeKind::Audit
        );
    }

    /// A well-formed publication of width `w` of a record of an object of `MaxRecords`
    /// records (the deepest path).
    #[benchmark]
    fn challenge_publish(w: Linear<1, { T::MaxWidth::get() }>) {
        let f = fixture::<T>();
        let wf = f.widths[w as usize - 1].clone();
        let (commitments, root) = full_commitments::<T>(f.record_com);
        set_block::<T>(COMMIT_HEIGHT);
        let (_, ops) = live_object::<T>(T::MaxRecords::get(), root);
        let target = *ops.last().expect("MaxReplicas ≥ 1");
        let who = funded::<T>("challenger", 0);
        let commit = CommitFields {
            challenger_id: Pallet::<T>::account_challenge_id(&who),
            nonce: NONCE,
            salt_commit: ch::salt_commit(&SALT),
            width: w,
            commit_height: COMMIT_HEIGHT.into(),
        };
        let id = Pallet::<T>::challenge_id(0, target, &commit);
        Challenges::<T>::insert(
            id,
            Challenge::<T> {
                object: 0,
                operator: target,
                challenger: who.clone(),
                kind: ChallengeKind::Permissionless,
                commit,
                bond: T::ChallengeBond::get(),
                published: None,
            },
        );
        OpenChallenge::<T>::insert((0, target), id);
        let beacon_height: BlockNumberFor<T> =
            BlockNumberFor::<T>::from(COMMIT_HEIGHT) + T::BeaconDelay::get();
        frame_system::BlockHash::<T>::insert(
            beacon_height,
            <T as frame_system::Config>::Hashing::hash(b"beacon"),
        );
        let beacon = Pallet::<T>::beacon_at(beacon_height).expect("hash set");
        let d = ch::derive(&id, &beacon, &SALT, T::MaxRecords::get(), w);
        let path = merkle::path(&commitments, d.record_index as usize);
        set_block::<T>(publish_block::<T>());
        #[extrinsic_call]
        _(
            RawOrigin::Signed(who),
            id,
            SALT,
            f.record_com,
            path,
            wf.betas,
            wf.cts,
            wf.key_hash,
        );
        assert!(
            Challenges::<T>::get(id)
                .expect("not malformed")
                .published
                .is_some()
        );
    }

    /// A passing answer to an ingestion challenge of the replica [`pending_update`] describes.
    #[benchmark]
    fn challenge_answer() {
        fund_pallet::<T>();
        set_block::<T>(publish_block::<T>());
        let (owner, target_owner) = pending_update::<T>(ReplicaState::Received);
        let id = insert_published::<T>(
            &owner,
            ChallengeKind::Ingestion,
            1,
            [0; 48],
            vec![],
            vec![],
            ch::key_hash(&ANSWER_KEY),
        );
        #[extrinsic_call]
        _(RawOrigin::Signed(target_owner), id, ANSWER_KEY);
        assert!(matches!(
            Objects::<T>::get(FIXTURE_OBJECT).expect("kept").state,
            ObjectState::Live { .. }
        ));
    }

    /// D1 upheld against a publication of width `w` (decoding it and deriving its points grow
    /// with `w`; the call is declared at `MaxWidth`, as its width is not in its arguments).
    #[benchmark]
    fn challenge_dispute_value(w: Linear<1, { T::MaxWidth::get() }>) {
        let f = fixture::<T>();
        let wf = f.widths[w as usize - 1].clone();
        fund_pallet::<T>();
        set_block::<T>(publish_block::<T>());
        let (_, target_owner) = pending_update::<T>(ReplicaState::Live);
        let challenger = funded::<T>("challenger", 0);
        // A wrong β at the first point; the replica shows the right one
        let mut betas = wf.betas.clone();
        betas[0] = [0; 32];
        let id = insert_published::<T>(
            &challenger,
            ChallengeKind::Permissionless,
            w,
            f.record_com,
            betas,
            wf.cts,
            wf.key_hash,
        );
        #[extrinsic_call]
        _(
            RawOrigin::Signed(target_owner),
            id,
            0,
            wf.betas[0],
            wf.proofs[0],
        );
        assert!(!Challenges::<T>::contains_key(id));
    }

    /// D2 with `w` openings that pass, for the replica [`pending_update`] describes (an
    /// ingestion challenge): every opening is checked and every share computed, then the
    /// replica goes `Live`.
    #[benchmark]
    fn challenge_dispute_key(w: Linear<1, { T::MaxWidth::get() }>) {
        let f = fixture::<T>();
        let wf = f.widths[w as usize - 1].clone();
        fund_pallet::<T>();
        set_block::<T>(publish_block::<T>());
        let (owner, target_owner) = pending_update::<T>(ReplicaState::Received);
        let id = insert_published::<T>(
            &owner,
            ChallengeKind::Ingestion,
            w,
            f.record_com,
            wf.betas,
            wf.cts,
            wf.key_hash,
        );
        #[extrinsic_call]
        _(RawOrigin::Signed(target_owner), id, wf.proofs);
        assert!(matches!(
            Objects::<T>::get(FIXTURE_OBJECT).expect("kept").state,
            ObjectState::Live { .. }
        ));
    }

    /// `Failed` at the replica's last strike: fully slashed, the object settled, the replica
    /// dropped and a replacement assigned with every draw made.
    #[benchmark]
    fn challenge_resolve() {
        T::BenchmarkHelper::prepare_randomness();
        fund_pallet::<T>();
        set_block::<T>(NOW);
        let target = object_to_slash::<T>();
        rig::<T>(repair_seed::<T>(0), 1);
        let challenger = funded::<T>("challenger", 0);
        let commit = CommitFields {
            challenger_id: Pallet::<T>::account_challenge_id(&challenger),
            nonce: NONCE,
            salt_commit: [0; 32],
            width: 1,
            commit_height: 1u32.into(),
        };
        let id = Pallet::<T>::challenge_id(0, target, &commit);
        Challenges::<T>::insert(
            id,
            Challenge::<T> {
                object: 0,
                operator: target,
                challenger: challenger.clone(),
                kind: ChallengeKind::Audit,
                commit,
                bond: T::ChallengeBond::get(),
                published: Some(PublishedData {
                    publish_height: 1u32.into(),
                    beacon: BEACON,
                    salt: SALT,
                    record_index: 0,
                    com: [0; 48],
                    betas: BoundedVec::new(),
                    cts: BoundedVec::new(),
                    key_hash: [0; 32],
                }),
            },
        );
        OpenChallenge::<T>::insert((0, target), id);
        #[extrinsic_call]
        _(RawOrigin::Signed(challenger), id);
        let obj = Objects::<T>::get(0).expect("kept");
        assert!(!obj.replicas.iter().any(|r| r.operator == target));
        assert_eq!(obj.replicas.len() as u32, T::MaxReplicas::get());
    }

    /// A replacement for an exiting operator's replica, with every draw made.
    #[benchmark]
    fn migrate() {
        T::BenchmarkHelper::prepare_randomness();
        set_block::<T>(NOW);
        let ops = register_reserved::<T>(0, T::MaxReplicas::get() - 1);
        let owner = funded::<T>("owner", 0);
        insert_object::<T>(0, &owner, live::<T>(), 1, [0; 32], &live_reps(&ops), None);
        let ex = ops[0];
        let ex_owner = Operators::<T>::get(ex).expect("registered").owner;
        Pallet::<T>::request_exit(RawOrigin::Signed(ex_owner).into()).expect("registered");
        rig::<T>(repair_seed::<T>(0), 1);
        #[extrinsic_call]
        _(RawOrigin::Signed(owner), ex, 0);
        let obj = Objects::<T>::get(0).expect("kept");
        assert!(obj.replicas.iter().any(|r| r.replaces == Some(ex)));
    }

    #[benchmark]
    fn publish_open() {
        set_block::<T>(NOW);
        let (_, ops) = live_object::<T>(1, [0; 32]);
        let target = *ops.last().expect("MaxReplicas ≥ 1");
        OpenPublishChallenges::<T>::put(T::MaxOpenPublishChallenges::get().saturating_sub(1));
        let reader = funded::<T>("reader", 0);
        #[extrinsic_call]
        _(RawOrigin::Signed(reader), 0, target, 0);
    }

    /// A full record (2^15 scalars, 1 MiB) of an object of `MaxRecords` records (the deepest
    /// path).
    #[benchmark]
    fn publish_answer() {
        let f = fixture::<T>();
        let (commitments, root) = full_commitments::<T>(f.record_com);
        fund_pallet::<T>();
        set_block::<T>(NOW);
        let (_, ops) = live_object::<T>(T::MaxRecords::get(), root);
        let target = *ops.last().expect("MaxReplicas ≥ 1");
        let who = Operators::<T>::get(target).expect("registered").owner;
        let record_index = T::MaxRecords::get() - 1;
        PublishChallenges::<T>::insert(
            0,
            PublishChallenge::<T> {
                reader: funded::<T>("reader", 0),
                object: 0,
                operator: target,
                record_index,
                deposit: T::PublishDeposit::get(),
                deadline: BlockNumberFor::<T>::from(NOW) + T::PublishChallengeWindow::get(),
            },
        );
        OpenPublishChallenges::<T>::put(1);
        NextPublishChallenge::<T>::put(1);
        let answer = PublishAnswer {
            data: (0..RECORD_SCALARS).map(record_scalar).collect(),
            com: f.record_com,
            path: merkle::path(&commitments, record_index as usize),
            y: f.publish_y,
            proof: f.publish_proof,
        };
        #[extrinsic_call]
        _(RawOrigin::Signed(who), 0, answer);
        assert!(!PublishChallenges::<T>::contains_key(0));
    }

    /// Not answered, at the replica's last strike: as `challenge_resolve`'s `Failed`.
    #[benchmark]
    fn publish_resolve() {
        T::BenchmarkHelper::prepare_randomness();
        fund_pallet::<T>();
        set_block::<T>(NOW);
        let target = object_to_slash::<T>();
        rig::<T>(repair_seed::<T>(0), 1);
        let reader = funded::<T>("reader", 0);
        PublishChallenges::<T>::insert(
            0,
            PublishChallenge::<T> {
                reader: reader.clone(),
                object: 0,
                operator: target,
                record_index: 0,
                deposit: T::PublishDeposit::get(),
                deadline: 1u32.into(),
            },
        );
        OpenPublishChallenges::<T>::put(1);
        NextPublishChallenge::<T>::put(1);
        #[extrinsic_call]
        _(RawOrigin::Signed(reader), 0);
        let obj = Objects::<T>::get(0).expect("kept");
        assert!(!obj.replicas.iter().any(|r| r.operator == target));
        assert_eq!(obj.replicas.len() as u32, T::MaxReplicas::get());
    }

    impl_benchmark_test_suite!(Pallet, crate::mock::new_test_ext(0, 0), crate::mock::Test);
}

/// Generator of `fixtures/challenges.data` (see the module documentation).
#[cfg(test)]
mod fixture_generation {
    use super::*;
    use crate::mock::{Test, new_test_ext};
    use kzg::{Fr as _, G1 as _};
    use sp_data_domain::{Record, Setup, Verifier, curve, publish};

    #[test]
    #[ignore = "writes the benchmark fixture"]
    fn generate_poc5_fixtures() {
        new_test_ext(0, 0).execute_with(|| {
            let setup = Setup::get();
            let scalars: Vec<[u8; 32]> = (0..RECORD_SCALARS).map(record_scalar).collect();
            let record = Record::from_scalars(&setup, &scalars).expect("canonical scalars");
            let record_com = record.commitment_bytes();
            let (y, pi) = publish::answer(&setup, &record);
            let verifier = Verifier::new();
            publish::verify(&verifier, &record_com, &scalars, &y, &pi).expect("valid answer");
            let mut widths = Vec::new();
            for w in 1..=MAX_FIXTURE_WIDTH {
                let commit = fixture_commit::<Test>(w);
                let id = Pallet::<Test>::challenge_id(FIXTURE_OBJECT, FIXTURE_OPERATOR, &commit);
                let d = ch::derive(&id, &BEACON, &SALT, 1, w);
                let randomness: Vec<[u8; 64]> = (0..w)
                    .map(|j| {
                        let mut r = [0u8; 64];
                        r[..4].copy_from_slice(&j.to_le_bytes());
                        r[4..8].copy_from_slice(&w.to_le_bytes());
                        r[63] = 1;
                        r
                    })
                    .collect();
                let (published, key) =
                    ch::encapsulate(&setup, &id, &record, &d.alphas, &randomness);
                assert_eq!(published.com, record_com);
                let checked = ch::check_published(&published, w as usize).expect("well formed");
                let (k, proofs) = ch::decapsulate(&setup, &id, &record, &d.alphas, &checked.cts);
                assert_eq!(k, key);
                assert_eq!(
                    ch::dispute_d2(
                        &verifier,
                        &id,
                        &checked,
                        &d.alphas,
                        &published.key_hash,
                        &proofs
                    ),
                    ch::D2::Passed
                );
                // D1 against a zero β at the first point, as the benchmark publishes
                let mut wrong = published.clone();
                wrong.betas[0] = [0; 32];
                let wrong = ch::check_published(&wrong, w as usize).expect("well formed");
                let beta = curve::fr_decode(&published.betas[0]).expect("canonical");
                assert!(!beta.is_zero());
                assert!(ch::dispute_d1(
                    &verifier,
                    &wrong,
                    &d.alphas[0],
                    0,
                    &beta,
                    &proofs[0]
                ));
                widths.push(WidthFixture {
                    betas: published.betas,
                    cts: published.cts,
                    key_hash: published.key_hash,
                    proofs: proofs.iter().map(|p| p.to_bytes()).collect(),
                });
            }
            let fixture = Fixture {
                deployment_id: Pallet::<Test>::deployment_id(),
                record_com,
                publish_y: y.to_bytes(),
                publish_proof: pi.to_bytes(),
                widths,
            };
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/fixtures/challenges.data");
            std::fs::write(path, fixture.encode()).expect("writes the fixture");
            println!("wrote {path}: {} bytes", fixture.encode().len());
        });
    }
}
