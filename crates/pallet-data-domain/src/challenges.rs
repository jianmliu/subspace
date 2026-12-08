//! PoC-5 step 3: retrieval challenges (`aigg:storage:kzg-we-challenge:v1`), protocol audits by
//! volume, publish challenges, slashing, repair, and migration of an exiting operator's
//! replicas (AIP-4 Sections 4–6).
//!
//! Every deadline is resolved lazily: anyone may call `challenge_resolve` or `publish_resolve`
//! once a deadline has passed, so nothing is iterated per block.

use crate::pallet::*;
use alloc::vec::Vec;
use frame_support::pallet_prelude::*;
use frame_support::traits::Randomness;
use frame_support::traits::fungible::Mutate;
use frame_support::traits::tokens::Preservation;
use frame_system::pallet_prelude::*;
use parity_scale_codec::DecodeWithMemTracking;
use sp_core::H256;
use sp_data_domain::challenge::{self as ch, Commit, Published};
use sp_data_domain::{RECORD_SCALARS, Verifier, curve, publish};
use sp_runtime::SaturatedConversion;
use sp_runtime::traits::{Saturating, Zero};

/// Who challenges, and therefore who pays and what passing means.
#[derive(
    Clone,
    Copy,
    PartialEq,
    Eq,
    Encode,
    Decode,
    MaxEncodedLen,
    TypeInfo,
    Debug,
    DecodeWithMemTracking,
)]
pub enum ChallengeKind {
    /// The owner challenges a `Received` replica of its `Pending` object; passing makes it serve.
    Ingestion,
    /// A serving replica challenges a `Received` replacement; passing makes it serve.
    Repair,
    /// A serving replica of the same object, with another beneficial owner, audits a serving
    /// replica, within the audited operator's quota for the era (one per `G_c` held).
    Audit,
    /// Anyone else; pays `C_ans` when the replica answers.
    Permissionless,
}

#[derive(
    Clone,
    Copy,
    PartialEq,
    Eq,
    Encode,
    Decode,
    MaxEncodedLen,
    TypeInfo,
    Debug,
    DecodeWithMemTracking,
)]
pub enum Outcome {
    Passed,
    Failed,
    ChallengerFault,
    Malformed,
    Abandoned,
    Void,
}

/// What the challenger published.
#[derive(
    frame_support::CloneNoBound,
    frame_support::PartialEqNoBound,
    frame_support::EqNoBound,
    frame_support::DebugNoBound,
    Encode,
    Decode,
    MaxEncodedLen,
    TypeInfo,
)]
#[scale_info(skip_type_params(T))]
pub struct PublishedData<T: Config> {
    pub publish_height: BlockNumberFor<T>,
    pub beacon: [u8; 32],
    pub salt: [u8; 32],
    pub record_index: u32,
    pub com: [u8; 48],
    pub betas: BoundedVec<[u8; 32], T::MaxWidth>,
    pub cts: BoundedVec<[u8; 96], T::MaxWidth>,
    pub key_hash: [u8; 32],
}

#[derive(
    frame_support::CloneNoBound,
    frame_support::PartialEqNoBound,
    frame_support::EqNoBound,
    frame_support::DebugNoBound,
    Encode,
    Decode,
    MaxEncodedLen,
    TypeInfo,
)]
#[scale_info(skip_type_params(T))]
pub struct Challenge<T: Config> {
    pub object: ObjectId,
    pub operator: OperatorId,
    pub challenger: T::AccountId,
    pub kind: ChallengeKind,
    pub commit: CommitFields<BlockNumberFor<T>>,
    pub bond: BalanceOf<T>,
    pub published: Option<PublishedData<T>>,
}

/// The commit fields kept to recompute `challenge_id` and the derivations.
#[derive(
    Clone,
    Copy,
    PartialEq,
    Eq,
    Encode,
    Decode,
    MaxEncodedLen,
    TypeInfo,
    Debug,
    DecodeWithMemTracking,
)]
pub struct CommitFields<BlockNumber> {
    pub challenger_id: [u8; 32],
    pub nonce: u64,
    pub salt_commit: [u8; 32],
    pub width: u32,
    pub commit_height: BlockNumber,
}

/// A reader's publish challenge (AIP-4 Section 5a).
#[derive(
    frame_support::CloneNoBound,
    frame_support::PartialEqNoBound,
    frame_support::EqNoBound,
    frame_support::DebugNoBound,
    Encode,
    Decode,
    MaxEncodedLen,
    TypeInfo,
)]
#[scale_info(skip_type_params(T))]
pub struct PublishChallenge<T: Config> {
    pub reader: T::AccountId,
    pub object: ObjectId,
    pub operator: OperatorId,
    pub record_index: u32,
    pub deposit: BalanceOf<T>,
    pub deadline: BlockNumberFor<T>,
}

/// The data a publish answer carries.
#[derive(Clone, PartialEq, Eq, Encode, Decode, TypeInfo, Debug, DecodeWithMemTracking)]
pub struct PublishAnswer {
    pub data: Vec<[u8; 32]>,
    pub com: [u8; 48],
    pub path: Vec<[u8; 32]>,
    pub y: [u8; 32],
    pub proof: [u8; 48],
}

fn tagged(tag: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(tag);
    for p in parts {
        h.update(p);
    }
    *h.finalize().as_bytes()
}

fn per_mille<T: Config>(amount: BalanceOf<T>, pm: u32) -> BalanceOf<T> {
    let a: u128 = amount.saturated_into();
    (a * u128::from(pm) / 1000).saturated_into()
}

impl<T: Config> Pallet<T> {
    pub fn deployment_id() -> [u8; 32] {
        tagged(b"autonomys-data-domain-poc5", &[&T::PalletId::get().0])
    }

    pub fn object_challenge_id(object: ObjectId) -> [u8; 32] {
        tagged(b"object", &[&object.to_le_bytes()])
    }

    pub fn operator_challenge_id(operator: OperatorId) -> [u8; 32] {
        tagged(b"operator", &[&operator.to_le_bytes()])
    }

    pub fn account_challenge_id(who: &T::AccountId) -> [u8; 32] {
        tagged(b"account", &[&who.encode()])
    }

    /// The scheme's `challenge_id` for stored commit fields.
    pub fn challenge_id(
        object: ObjectId,
        operator: OperatorId,
        c: &CommitFields<BlockNumberFor<T>>,
    ) -> [u8; 32] {
        Commit {
            deployment_id: Self::deployment_id(),
            object_id: Self::object_challenge_id(object),
            respondent_id: Self::operator_challenge_id(operator),
            challenger_id: c.challenger_id,
            nonce: c.nonce,
            salt_commit: c.salt_commit,
            width: c.width,
            commit_height: c.commit_height.saturated_into(),
        }
        .id()
    }

    /// The beacon value of a block: from its hash, unknown at commit time.
    pub fn beacon_at(height: BlockNumberFor<T>) -> Option<[u8; 32]> {
        let hash = frame_system::Pallet::<T>::block_hash(height);
        let bytes = hash.as_ref();
        if bytes.iter().all(|b| *b == 0) {
            return None;
        }
        Some(tagged(b"autonomys-data-domain-beacon", &[bytes]))
    }

    fn era_of(n: BlockNumberFor<T>) -> u32 {
        let era: u128 = T::EraLength::get().saturated_into();
        (n.saturated_into::<u128>() / era.max(1)) as u32
    }

    fn owner_of(operator: OperatorId) -> Option<T::AccountId> {
        Operators::<T>::get(operator).map(|op| op.owner)
    }

    /// A replica starts serving. If it replaces an exiting operator's replica, that one is
    /// released (no slash). An object whose replicas all serve goes `Live`.
    pub(crate) fn replica_live(
        id: ObjectId,
        obj: &mut Object<T>,
        operator: OperatorId,
    ) -> DispatchResult {
        let now = frame_system::Pallet::<T>::block_number();
        Self::settle_object(id, obj, now)?;
        let Some(rep) = obj.replicas.iter_mut().find(|r| r.operator == operator) else {
            return Ok(());
        };
        rep.state = ReplicaState::Live;
        let replaces = rep.replaces.take();
        Self::deposit_event(Event::ReplicaLive {
            object: id,
            operator,
        });
        if let Some(old) = replaces {
            Self::remove_replica(id, obj, old, false);
        }
        if matches!(obj.state, ObjectState::Pending { .. })
            && obj.replicas.iter().all(|r| r.state == ReplicaState::Live)
        {
            obj.state = ObjectState::Live { since: now };
            obj.paid_until = now;
            Self::deposit_event(Event::ObjectLive { object: id });
            if let Some(old) = obj.replaces.take() {
                if let Some(mut prev) = Objects::<T>::get(old) {
                    let refund = Self::end_object(old, &mut prev, ObjectState::Released)?;
                    Objects::<T>::insert(old, prev);
                    Self::deposit_event(Event::ObjectReleased {
                        object: old,
                        refund,
                    });
                }
                Handles::<T>::insert(Self::handle(&obj.owner, &obj.key), id);
            }
        }
        Ok(())
    }

    /// Removes a replica, freeing what is left of its reservation (after any slash).
    fn remove_replica(id: ObjectId, obj: &mut Object<T>, operator: OperatorId, dropped: bool) {
        let Some(pos) = obj.replicas.iter().position(|r| r.operator == operator) else {
            return;
        };
        let rep = obj.replicas.remove(pos);
        let size = obj.size;
        Self::update_operator_pub(operator, |op| {
            op.reserved = op.reserved.saturating_sub(rep.reserved);
            op.replicas_held = op.replicas_held.saturating_sub(1);
            op.held_bytes = op.held_bytes.saturating_sub(size);
        });
        OperatorObjects::<T>::remove(operator, id);
        OpenChallenge::<T>::remove((id, operator));
        if dropped {
            Self::deposit_event(Event::ReplicaDropped {
                object: id,
                operator,
            });
        }
    }

    /// Assigns one replacement replica, independent of the others and of `excluded` (a replica
    /// just dropped for failing, which must not be drawn again as its own replacement).
    fn assign_replacement(
        id: ObjectId,
        obj: &mut Object<T>,
        replaces: Option<OperatorId>,
        excluded: Option<OperatorId>,
    ) -> DispatchResult {
        let now = frame_system::Pallet::<T>::block_number();
        let (rand, _) = T::Randomness::random(&(b"data-domain-repair", id, now).encode());
        let seed = H256(*blake3::hash(&rand.encode()).as_bytes());
        let mut existing: Vec<OperatorId> = obj.replicas.iter().map(|r| r.operator).collect();
        existing.extend(excluded);
        let reservation = Self::reservation(obj.value_at_risk);
        match Self::assign(seed, reservation, 1, &existing) {
            Ok(picks) => {
                let (op_id, price) = picks[0];
                let size = obj.size;
                Self::update_operator_pub(op_id, |op| {
                    op.reserved = op.reserved.saturating_add(reservation);
                    op.replicas_held += 1;
                    op.held_bytes = op.held_bytes.saturating_add(size);
                });
                OperatorObjects::<T>::insert(op_id, id, ());
                obj.replicas
                    .try_push(Replica {
                        operator: op_id,
                        reserved: reservation,
                        price,
                        state: ReplicaState::Assigned,
                        strikes: 0,
                        replaces,
                    })
                    .map_err(|_| Error::<T>::NotEnoughEligibleOperators)?;
                Self::deposit_event(Event::RepairAssigned {
                    object: id,
                    operator: op_id,
                    replaces,
                });
            }
            Err(_) => Self::deposit_event(Event::RepairPending { object: id }),
        }
        Ok(())
    }

    /// A failed challenge: slash `s` of the reservation (all of it at `MaxStrikes`), pay the
    /// challenger its share, and drop and replace the replica if it is out of strikes or its
    /// reservation can no longer cover the object. Returns the challenger's share.
    fn slash_replica(
        id: ObjectId,
        obj: &mut Object<T>,
        operator: OperatorId,
    ) -> Result<BalanceOf<T>, DispatchError> {
        let Some(rep) = obj.replicas.iter_mut().find(|r| r.operator == operator) else {
            return Ok(Zero::zero());
        };
        rep.strikes = rep.strikes.saturating_add(1);
        let full = rep.strikes >= T::MaxStrikes::get();
        let amount = if full {
            rep.reserved
        } else {
            per_mille::<T>(rep.reserved, T::SlashPerMille::get())
        };
        rep.reserved = rep.reserved.saturating_sub(amount);
        let strikes = rep.strikes;
        Self::update_operator_pub(operator, |op| {
            op.bond = op.bond.saturating_sub(amount);
            op.reserved = op.reserved.saturating_sub(amount);
        });
        let share = per_mille::<T>(amount, T::ChallengerSharePerMille::get());
        SlashedTotal::<T>::mutate(|t| *t = t.saturating_add(amount.saturating_sub(share)));
        Self::deposit_event(Event::ReplicaSlashed {
            object: id,
            operator,
            amount,
            strikes,
        });
        // Top the reservation back up from free bond, or replace the replica
        let need = Self::reservation(obj.value_at_risk);
        let rep = obj
            .replicas
            .iter_mut()
            .find(|r| r.operator == operator)
            .expect("found above");
        let missing = need.saturating_sub(rep.reserved);
        let free = Operators::<T>::get(operator)
            .map(|op| op.free_bond())
            .unwrap_or_default();
        if !full && free >= missing {
            rep.reserved = need;
            Self::update_operator_pub(operator, |op| {
                op.reserved = op.reserved.saturating_add(missing)
            });
        } else {
            Self::settle_object(id, obj, frame_system::Pallet::<T>::block_number())?;
            Self::remove_replica(id, obj, operator, true);
            Self::assign_replacement(id, obj, None, Some(operator))?;
        }
        Ok(share)
    }

    fn pay(to: &T::AccountId, amount: BalanceOf<T>) -> DispatchResult {
        if !amount.is_zero() {
            T::Currency::transfer(&Self::account_id(), to, amount, Preservation::Expendable)?;
        }
        Ok(())
    }

    // ---- retrieval challenges ----

    pub(crate) fn do_challenge_commit(
        who: T::AccountId,
        object: ObjectId,
        operator: OperatorId,
        nonce: u64,
        salt_commit: [u8; 32],
        width: u32,
    ) -> DispatchResult {
        ensure!(
            width >= 1 && width <= T::MaxWidth::get(),
            Error::<T>::BadWidth
        );
        let obj = Objects::<T>::get(object).ok_or(Error::<T>::UnknownObject)?;
        let target = obj
            .replicas
            .iter()
            .find(|r| r.operator == operator)
            .ok_or(Error::<T>::NotAssigned)?;
        let target_op = Operators::<T>::get(operator).ok_or(Error::<T>::NotOperator)?;
        ensure!(who != target_op.owner, Error::<T>::SelfChallenge);
        let challenger_op =
            OperatorOf::<T>::get(&who).and_then(|id| Operators::<T>::get(id).map(|op| (id, op)));
        if let Some((_, op)) = &challenger_op {
            ensure!(
                op.profile.beneficial_owner != target_op.profile.beneficial_owner,
                Error::<T>::SelfChallenge
            );
        }
        let serving_peer = challenger_op.as_ref().is_some_and(|(cid, _)| {
            obj.replicas
                .iter()
                .any(|r| r.operator == *cid && r.state == ReplicaState::Live)
        });
        let now = frame_system::Pallet::<T>::block_number();
        let kind = match (target.state, &obj.state) {
            (ReplicaState::Received, ObjectState::Pending { .. }) if who == obj.owner => {
                ChallengeKind::Ingestion
            }
            (ReplicaState::Received, ObjectState::Live { .. }) if serving_peer => {
                ChallengeKind::Repair
            }
            (ReplicaState::Live, ObjectState::Live { .. }) if serving_peer => {
                let era = Self::era_of(now);
                let quota = target_op
                    .held_bytes
                    .div_ceil(T::AuditVolume::get().max(1))
                    .max(1) as u32;
                let done = AuditsDone::<T>::get((operator, era));
                ensure!(done < quota, Error::<T>::AuditQuotaReached);
                AuditsDone::<T>::insert((operator, era), done + 1);
                ChallengeKind::Audit
            }
            (ReplicaState::Live, ObjectState::Live { .. }) => ChallengeKind::Permissionless,
            _ => return Err(Error::<T>::WrongState.into()),
        };
        ensure!(
            !OpenChallenge::<T>::contains_key((object, operator)),
            Error::<T>::ChallengeOpen
        );
        let challenger_id = Self::account_challenge_id(&who);
        ensure!(
            !UsedNonces::<T>::contains_key((challenger_id, nonce)),
            Error::<T>::NonceUsed
        );
        let bond = T::ChallengeBond::get();
        T::Currency::transfer(&who, &Self::account_id(), bond, Preservation::Preserve)?;
        let commit = CommitFields {
            challenger_id,
            nonce,
            salt_commit,
            width,
            commit_height: now,
        };
        let id = Self::challenge_id(object, operator, &commit);
        UsedNonces::<T>::insert((challenger_id, nonce), ());
        OpenChallenge::<T>::insert((object, operator), id);
        Challenges::<T>::insert(
            id,
            Challenge {
                object,
                operator,
                challenger: who,
                kind,
                commit,
                bond,
                published: None,
            },
        );
        Self::deposit_event(Event::ChallengeCommitted {
            id,
            object,
            operator,
            kind,
        });
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn do_challenge_publish(
        who: T::AccountId,
        id: [u8; 32],
        salt: [u8; 32],
        com: [u8; 48],
        path: Vec<[u8; 32]>,
        betas: Vec<[u8; 32]>,
        cts: Vec<[u8; 96]>,
        key_hash: [u8; 32],
    ) -> DispatchResult {
        let mut c = Challenges::<T>::get(id).ok_or(Error::<T>::UnknownChallenge)?;
        ensure!(c.challenger == who, Error::<T>::UnknownChallenge);
        ensure!(c.published.is_none(), Error::<T>::WrongState);
        let now = frame_system::Pallet::<T>::block_number();
        let beacon_height = c.commit.commit_height + T::BeaconDelay::get();
        ensure!(now > beacon_height, Error::<T>::BeaconNotReady);
        ensure!(
            now <= beacon_height + T::PublishWindow::get(),
            Error::<T>::PublishWindowClosed
        );
        let beacon = Self::beacon_at(beacon_height).ok_or(Error::<T>::BeaconUnavailable)?;
        let obj = Objects::<T>::get(c.object).ok_or(Error::<T>::UnknownObject)?;
        // The scheme's publication checks; failing any of them is `Malformed`
        let malformed = ch::salt_commit(&salt) != c.commit.salt_commit || {
            let d = ch::derive(&id, &beacon, &salt, obj.n_records, c.commit.width);
            !crate::merkle::verify(
                &obj.commitments_root,
                obj.n_records as usize,
                d.record_index as usize,
                &com,
                &path,
            ) || ch::check_published(
                &Published {
                    com,
                    betas: betas.clone(),
                    cts: cts.clone(),
                    key_hash,
                },
                c.commit.width as usize,
            )
            .is_err()
        };
        if malformed {
            return Self::finish(id, c, Outcome::Malformed);
        }
        let d = ch::derive(&id, &beacon, &salt, obj.n_records, c.commit.width);
        c.published = Some(PublishedData {
            publish_height: now,
            beacon,
            salt,
            record_index: d.record_index,
            com,
            betas: BoundedVec::truncate_from(betas),
            cts: BoundedVec::truncate_from(cts),
            key_hash,
        });
        Challenges::<T>::insert(id, c);
        Self::deposit_event(Event::ChallengePublished {
            id,
            record_index: d.record_index,
        });
        Ok(())
    }

    fn published_window(c: &Challenge<T>) -> Result<&PublishedData<T>, DispatchError> {
        let p = c.published.as_ref().ok_or(Error::<T>::WrongState)?;
        let now = frame_system::Pallet::<T>::block_number();
        ensure!(
            now <= p.publish_height + T::AnswerWindow::get(),
            Error::<T>::AnswerWindowClosed
        );
        Ok(p)
    }

    fn ensure_respondent(who: &T::AccountId, c: &Challenge<T>) -> DispatchResult {
        ensure!(
            Self::owner_of(c.operator).as_ref() == Some(who),
            Error::<T>::NotRespondent
        );
        Ok(())
    }

    pub(crate) fn do_challenge_answer(
        who: T::AccountId,
        id: [u8; 32],
        key: [u8; 32],
    ) -> DispatchResult {
        let c = Challenges::<T>::get(id).ok_or(Error::<T>::UnknownChallenge)?;
        Self::ensure_respondent(&who, &c)?;
        let p = Self::published_window(&c)?;
        ensure!(ch::answer_ok(&p.key_hash, &key), Error::<T>::WrongAnswer);
        Self::finish(id, c, Outcome::Passed)
    }

    fn checked_and_alphas(
        c: &Challenge<T>,
        p: &PublishedData<T>,
    ) -> Result<(ch::Checked, Vec<curve::Fr>), DispatchError> {
        let obj = Objects::<T>::get(c.object).ok_or(Error::<T>::UnknownObject)?;
        let id = Self::challenge_id(c.object, c.operator, &c.commit);
        let d = ch::derive(&id, &p.beacon, &p.salt, obj.n_records, c.commit.width);
        let checked = ch::check_published(
            &Published {
                com: p.com,
                betas: p.betas.to_vec(),
                cts: p.cts.to_vec(),
                key_hash: p.key_hash,
            },
            c.commit.width as usize,
        )
        .map_err(|_| Error::<T>::WrongState)?;
        Ok((checked, d.alphas))
    }

    pub(crate) fn do_dispute_value(
        who: T::AccountId,
        id: [u8; 32],
        j: u32,
        beta: [u8; 32],
        proof: [u8; 48],
    ) -> DispatchResult {
        let c = Challenges::<T>::get(id).ok_or(Error::<T>::UnknownChallenge)?;
        Self::ensure_respondent(&who, &c)?;
        let p = Self::published_window(&c)?;
        let (checked, alphas) = Self::checked_and_alphas(&c, p)?;
        let j = j as usize;
        ensure!(j < alphas.len(), Error::<T>::DisputeRejected);
        let beta = curve::fr_decode(&beta).ok_or(Error::<T>::DisputeRejected)?;
        // The identity is a valid opening of an all-zero (or constant) record.
        let proof = curve::g1_decode_or_identity(&proof).ok_or(Error::<T>::DisputeRejected)?;
        ensure!(
            ch::dispute_d1(&Verifier::new(), &checked, &alphas[j], j, &beta, &proof),
            Error::<T>::DisputeRejected
        );
        Self::finish(id, c, Outcome::ChallengerFault)
    }

    pub(crate) fn do_dispute_key(
        who: T::AccountId,
        id: [u8; 32],
        proofs: Vec<[u8; 48]>,
    ) -> DispatchResult {
        let c = Challenges::<T>::get(id).ok_or(Error::<T>::UnknownChallenge)?;
        Self::ensure_respondent(&who, &c)?;
        let p = Self::published_window(&c)?;
        let (checked, alphas) = Self::checked_and_alphas(&c, p)?;
        let proofs = proofs
            .iter()
            .map(curve::g1_decode_or_identity)
            .collect::<Option<Vec<_>>>()
            .ok_or(Error::<T>::DisputeRejected)?;
        match ch::dispute_d2(
            &Verifier::new(),
            &id,
            &checked,
            &alphas,
            &p.key_hash,
            &proofs,
        ) {
            ch::D2::Rejected => Err(Error::<T>::DisputeRejected.into()),
            ch::D2::ChallengerFault => Self::finish(id, c, Outcome::ChallengerFault),
            ch::D2::Passed => Self::finish(id, c, Outcome::Passed),
        }
    }

    /// Anyone, after a deadline: `Abandoned`, `Failed`, or `Void` (the object or the replica is
    /// gone).
    pub(crate) fn do_challenge_resolve(id: [u8; 32]) -> DispatchResult {
        let c = Challenges::<T>::get(id).ok_or(Error::<T>::UnknownChallenge)?;
        let now = frame_system::Pallet::<T>::block_number();
        let gone = Objects::<T>::get(c.object).is_none_or(|o| {
            matches!(o.state, ObjectState::Released | ObjectState::Cancelled)
                || !o.replicas.iter().any(|r| r.operator == c.operator)
        });
        if gone {
            return Self::finish(id, c, Outcome::Void);
        }
        match &c.published {
            None => {
                let beacon_height = c.commit.commit_height + T::BeaconDelay::get();
                ensure!(
                    now > beacon_height + T::PublishWindow::get(),
                    Error::<T>::NotYetResolvable
                );
                Self::finish(id, c, Outcome::Abandoned)
            }
            Some(p) => {
                ensure!(
                    now > p.publish_height + T::AnswerWindow::get(),
                    Error::<T>::NotYetResolvable
                );
                Self::finish(id, c, Outcome::Failed)
            }
        }
    }

    /// Applies an outcome: bonds, compensation, slashing, and the replica's state.
    fn finish(id: [u8; 32], c: Challenge<T>, outcome: Outcome) -> DispatchResult {
        Challenges::<T>::remove(id);
        OpenChallenge::<T>::remove((c.object, c.operator));
        let respondent = Self::owner_of(c.operator);
        let bond = c.bond;
        match outcome {
            Outcome::Passed => {
                let comp = match c.kind {
                    ChallengeKind::Ingestion | ChallengeKind::Permissionless => {
                        T::AnswerCompensation::get().min(bond)
                    }
                    ChallengeKind::Audit | ChallengeKind::Repair => Zero::zero(),
                };
                if let Some(r) = &respondent {
                    Self::pay(r, comp)?;
                }
                Self::pay(&c.challenger, bond.saturating_sub(comp))?;
                if matches!(c.kind, ChallengeKind::Ingestion | ChallengeKind::Repair)
                    && let Some(mut obj) = Objects::<T>::get(c.object)
                {
                    Self::replica_live(c.object, &mut obj, c.operator)?;
                    Objects::<T>::insert(c.object, obj);
                }
            }
            Outcome::Failed => {
                let mut share = Zero::zero();
                if let Some(mut obj) = Objects::<T>::get(c.object) {
                    share = Self::slash_replica(c.object, &mut obj, c.operator)?;
                    Objects::<T>::insert(c.object, obj);
                }
                Self::pay(&c.challenger, bond.saturating_add(share))?;
            }
            Outcome::ChallengerFault => {
                let comp = T::FaultCompensation::get().min(bond);
                if let Some(r) = &respondent {
                    Self::pay(r, comp)?;
                }
                SlashedTotal::<T>::mutate(|t| *t = t.saturating_add(bond.saturating_sub(comp)));
            }
            Outcome::Malformed => SlashedTotal::<T>::mutate(|t| *t = t.saturating_add(bond)),
            Outcome::Abandoned => {
                let kept = per_mille::<T>(bond, 100);
                SlashedTotal::<T>::mutate(|t| *t = t.saturating_add(kept));
                Self::pay(&c.challenger, bond.saturating_sub(kept))?;
            }
            Outcome::Void => Self::pay(&c.challenger, bond)?,
        }
        Self::deposit_event(Event::ChallengeResolved { id, outcome });
        Ok(())
    }

    // ---- exit ----

    /// Assigns a replacement for an exiting operator's replica of `object`; the old replica is
    /// released, unslashed, when the replacement serves.
    pub(crate) fn do_migrate(operator: OperatorId, object: ObjectId) -> DispatchResult {
        let op = Operators::<T>::get(operator).ok_or(Error::<T>::NotOperator)?;
        ensure!(
            matches!(op.status, OperatorStatus::Exiting { .. }),
            Error::<T>::NotExiting
        );
        let mut obj = Objects::<T>::get(object).ok_or(Error::<T>::UnknownObject)?;
        ensure!(
            obj.replicas.iter().any(|r| r.operator == operator)
                && !obj.replicas.iter().any(|r| r.replaces == Some(operator)),
            Error::<T>::NothingToMigrate
        );
        Self::assign_replacement(object, &mut obj, Some(operator), None)?;
        Objects::<T>::insert(object, obj);
        Ok(())
    }

    // ---- publish challenges ----

    pub(crate) fn do_publish_open(
        who: T::AccountId,
        object: ObjectId,
        operator: OperatorId,
        record_index: u32,
    ) -> DispatchResult {
        let obj = Objects::<T>::get(object).ok_or(Error::<T>::UnknownObject)?;
        ensure!(
            matches!(obj.state, ObjectState::Live { .. }),
            Error::<T>::WrongState
        );
        ensure!(
            obj.replicas
                .iter()
                .any(|r| r.operator == operator && r.state == ReplicaState::Live),
            Error::<T>::NotAssigned
        );
        ensure!(record_index < obj.n_records, Error::<T>::BadRecordIndex);
        let open = OpenPublishChallenges::<T>::get();
        ensure!(
            open < T::MaxOpenPublishChallenges::get(),
            Error::<T>::TooManyPublishChallenges
        );
        let deposit = T::PublishDeposit::get();
        T::Currency::transfer(&who, &Self::account_id(), deposit, Preservation::Preserve)?;
        let id = NextPublishChallenge::<T>::get();
        NextPublishChallenge::<T>::put(id + 1);
        OpenPublishChallenges::<T>::put(open + 1);
        let deadline = frame_system::Pallet::<T>::block_number() + T::PublishChallengeWindow::get();
        PublishChallenges::<T>::insert(
            id,
            PublishChallenge {
                reader: who,
                object,
                operator,
                record_index,
                deposit,
                deadline,
            },
        );
        Self::deposit_event(Event::PublishChallengeOpened {
            id,
            object,
            operator,
            record_index,
        });
        Ok(())
    }

    fn remove_publish_challenge(id: u64) {
        PublishChallenges::<T>::remove(id);
        OpenPublishChallenges::<T>::mutate(|n| *n = n.saturating_sub(1));
    }

    /// The replica publishes the record; the reader's deposit pays it for the block space.
    pub(crate) fn do_publish_answer(
        who: T::AccountId,
        id: u64,
        answer: PublishAnswer,
    ) -> DispatchResult {
        let pc = PublishChallenges::<T>::get(id).ok_or(Error::<T>::UnknownChallenge)?;
        ensure!(
            Self::owner_of(pc.operator).as_ref() == Some(&who),
            Error::<T>::NotRespondent
        );
        ensure!(
            frame_system::Pallet::<T>::block_number() <= pc.deadline,
            Error::<T>::AnswerWindowClosed
        );
        let obj = Objects::<T>::get(pc.object).ok_or(Error::<T>::UnknownObject)?;
        ensure!(
            answer.data.len() == RECORD_SCALARS,
            Error::<T>::BadPublishAnswer
        );
        ensure!(
            crate::merkle::verify(
                &obj.commitments_root,
                obj.n_records as usize,
                pc.record_index as usize,
                &answer.com,
                &answer.path
            ),
            Error::<T>::BadCommitmentPath
        );
        let y = curve::fr_decode(&answer.y).ok_or(Error::<T>::BadPublishAnswer)?;
        // The identity is a valid opening (an all-zero record commits and opens to it).
        let proof =
            curve::g1_decode_or_identity(&answer.proof).ok_or(Error::<T>::BadPublishAnswer)?;
        publish::verify(&Verifier::new(), &answer.com, &answer.data, &y, &proof)
            .map_err(|_| Error::<T>::BadPublishAnswer)?;
        Self::remove_publish_challenge(id);
        Self::pay(&who, pc.deposit)?;
        Self::deposit_event(Event::PublishChallengeAnswered { id });
        Ok(())
    }

    /// Anyone, after the deadline: the replica is slashed as for a failed challenge, and the
    /// reader gets its deposit back with the challenger's share.
    pub(crate) fn do_publish_resolve(id: u64) -> DispatchResult {
        let pc = PublishChallenges::<T>::get(id).ok_or(Error::<T>::UnknownChallenge)?;
        ensure!(
            frame_system::Pallet::<T>::block_number() > pc.deadline,
            Error::<T>::NotYetResolvable
        );
        Self::remove_publish_challenge(id);
        let mut share = Zero::zero();
        if let Some(mut obj) = Objects::<T>::get(pc.object) {
            share = Self::slash_replica(pc.object, &mut obj, pc.operator)?;
            Objects::<T>::insert(pc.object, obj);
        }
        Self::pay(&pc.reader, pc.deposit.saturating_add(share))?;
        Self::deposit_event(Event::PublishChallengeFailed { id });
        Ok(())
    }
}
