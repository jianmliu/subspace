//! Conversions between the plain types of [`crate::types`] and `pallet-data-domain` in any
//! runtime, and state reads. The read functions must run where the runtime's storage is
//! available (inside `TestExternalities::execute_with` in process; a node's runtime-API or
//! storage RPC in step 5 decodes the same items).

use crate::types::*;
use frame_system::pallet_prelude::BlockNumberFor;
use pallet_data_domain::{self as pallet, BalanceOf, Config, OperatorStatus};
use sp_runtime::{DispatchError, SaturatedConversion};

fn bal<T: Config>(b: BalanceOf<T>) -> Balance {
    b.saturated_into()
}

fn to_bal<T: Config>(b: Balance) -> BalanceOf<T> {
    b.saturated_into()
}

fn bn<T: Config>(n: BlockNumberFor<T>) -> BlockNumber {
    n.saturated_into()
}

fn to_bn<T: Config>(n: BlockNumber) -> BlockNumberFor<T> {
    n.saturated_into()
}

fn kind_to<T: Config>(k: ObjectKind) -> pallet::ObjectKind<BlockNumberFor<T>> {
    match k {
        ObjectKind::Mutable => pallet::ObjectKind::Mutable,
        ObjectKind::Sealed(ReleaseCondition::OnRelease) => {
            pallet::ObjectKind::Sealed(ReleaseCondition::OnRelease)
        }
        ObjectKind::Sealed(ReleaseCondition::AtHeight(h)) => {
            pallet::ObjectKind::Sealed(ReleaseCondition::AtHeight(to_bn::<T>(h)))
        }
    }
}

fn kind_from<T: Config>(k: pallet::ObjectKind<BlockNumberFor<T>>) -> ObjectKind {
    match k {
        pallet::ObjectKind::Mutable => ObjectKind::Mutable,
        pallet::ObjectKind::Sealed(ReleaseCondition::OnRelease) => {
            ObjectKind::Sealed(ReleaseCondition::OnRelease)
        }
        pallet::ObjectKind::Sealed(ReleaseCondition::AtHeight(h)) => {
            ObjectKind::Sealed(ReleaseCondition::AtHeight(bn::<T>(h)))
        }
    }
}

fn state_from<T: Config>(s: pallet::ObjectState<BlockNumberFor<T>>) -> ObjectState {
    match s {
        pallet::ObjectState::Pending { deadline } => ObjectState::Pending {
            deadline: bn::<T>(deadline),
        },
        pallet::ObjectState::Live { since } => ObjectState::Live {
            since: bn::<T>(since),
        },
        pallet::ObjectState::Released => ObjectState::Released,
        pallet::ObjectState::Cancelled => ObjectState::Cancelled,
    }
}

/// A plain call as the pallet's call.
pub fn to_pallet_call<T>(call: Call) -> pallet::Call<T>
where
    T: Config,
    T::AccountId: From<AccountId>,
{
    use pallet::Call as P;
    match call {
        Call::Register {
            bond,
            profile,
            endpoint,
            price_per_mib_era,
        } => P::register {
            bond: to_bal::<T>(bond),
            profile,
            endpoint: frame_support::BoundedVec::truncate_from(endpoint),
            price_per_mib_era: to_bal::<T>(price_per_mib_era),
        },
        Call::BondMore { amount } => P::bond_more {
            amount: to_bal::<T>(amount),
        },
        Call::BondLess { amount } => P::bond_less {
            amount: to_bal::<T>(amount),
        },
        Call::RequestExit => P::request_exit {},
        Call::Withdraw => P::withdraw {},
        Call::Create {
            key,
            kind,
            commitments,
            size,
            value_at_risk,
            lease_eras,
            refund_to,
        } => P::create {
            key,
            kind: kind_to::<T>(kind),
            commitments,
            size,
            value_at_risk: to_bal::<T>(value_at_risk),
            lease_eras,
            refund_to: refund_to.into(),
        },
        Call::Receipt { object } => P::receipt { object },
        Call::Update {
            key,
            commitments,
            size,
            lease_eras,
        } => P::update {
            key,
            commitments,
            size,
            lease_eras,
        },
        Call::Release { object } => P::release { object },
        Call::Claim { object } => P::claim { object },
        Call::CancelExpired { object } => P::cancel_expired { object },
        Call::ChallengeCommit {
            object,
            operator,
            nonce,
            salt_commit,
            width,
        } => P::challenge_commit {
            object,
            operator,
            nonce,
            salt_commit,
            width,
        },
        Call::ChallengePublish {
            id,
            salt,
            com,
            path,
            betas,
            cts,
            key_hash,
        } => P::challenge_publish {
            id,
            salt,
            com,
            path,
            betas,
            cts,
            key_hash,
        },
        Call::ChallengeAnswer { id, key } => P::challenge_answer { id, key },
        Call::ChallengeDisputeValue { id, j, beta, proof } => {
            P::challenge_dispute_value { id, j, beta, proof }
        }
        Call::ChallengeDisputeKey { id, proofs } => P::challenge_dispute_key { id, proofs },
        Call::ChallengeResolve { id } => P::challenge_resolve { id },
        Call::Migrate { operator, object } => P::migrate { operator, object },
        Call::PublishOpen {
            object,
            operator,
            record_index,
        } => P::publish_open {
            object,
            operator,
            record_index,
        },
        Call::PublishAnswer { id, answer } => P::publish_answer { id, answer },
        Call::PublishResolve { id } => P::publish_resolve { id },
    }
}

/// A pallet event as a plain event.
pub fn event<T>(e: pallet::Event<T>) -> Option<Event>
where
    T: Config,
    T::AccountId: Into<AccountId>,
{
    use pallet::Event as P;
    Some(match e {
        P::OperatorRegistered {
            operator,
            owner,
            bond,
        } => Event::OperatorRegistered {
            operator,
            owner: owner.into(),
            bond: bal::<T>(bond),
        },
        P::BondChanged { operator, bond } => Event::BondChanged {
            operator,
            bond: bal::<T>(bond),
        },
        P::OperatorExiting { operator } => Event::OperatorExiting { operator },
        P::OperatorWithdrawn { operator, bond } => Event::OperatorWithdrawn {
            operator,
            bond: bal::<T>(bond),
        },
        P::ObjectCreated {
            object,
            owner,
            key,
            version,
            replicas,
            lease,
        } => Event::ObjectCreated {
            object,
            owner: owner.into(),
            key,
            version,
            replicas,
            lease: bal::<T>(lease),
        },
        P::ReceiptAccepted { object, operator } => Event::ReceiptAccepted { object, operator },
        P::ObjectLive { object } => Event::ObjectLive { object },
        P::LeasePaid { object, amount } => Event::LeasePaid {
            object,
            amount: bal::<T>(amount),
        },
        P::ObjectReleased { object, refund } => Event::ObjectReleased {
            object,
            refund: bal::<T>(refund),
        },
        P::ChallengeCommitted {
            id,
            object,
            operator,
            kind,
        } => Event::ChallengeCommitted {
            id,
            object,
            operator,
            kind,
        },
        P::ChallengePublished { id, record_index } => {
            Event::ChallengePublished { id, record_index }
        }
        P::ChallengeResolved { id, outcome } => Event::ChallengeResolved { id, outcome },
        P::ReplicaSlashed {
            object,
            operator,
            amount,
            strikes,
        } => Event::ReplicaSlashed {
            object,
            operator,
            amount: bal::<T>(amount),
            strikes,
        },
        P::ReplicaDropped { object, operator } => Event::ReplicaDropped { object, operator },
        P::ReplicaLive { object, operator } => Event::ReplicaLive { object, operator },
        P::RepairAssigned {
            object,
            operator,
            replaces,
        } => Event::RepairAssigned {
            object,
            operator,
            replaces,
        },
        P::RepairPending { object } => Event::RepairPending { object },
        P::PublishChallengeOpened {
            id,
            object,
            operator,
            record_index,
        } => Event::PublishChallengeOpened {
            id,
            object,
            operator,
            record_index,
        },
        P::PublishChallengeAnswered { id } => Event::PublishChallengeAnswered { id },
        P::PublishChallengeFailed { id } => Event::PublishChallengeFailed { id },
        P::ObjectCancelled { object, refund } => Event::ObjectCancelled {
            object,
            refund: bal::<T>(refund),
        },
        _ => return None,
    })
}

/// The name of a pallet error, or the error's debug form.
pub fn error_name(e: &DispatchError) -> String {
    match e {
        DispatchError::Module(m) => m
            .message
            .map(str::to_string)
            .unwrap_or_else(|| format!("{e:?}")),
        other => format!("{other:?}"),
    }
}

/// The pallet's constants.
pub fn params<T: Config>() -> Params {
    use frame_support::traits::Get;
    Params {
        replicas: T::Replicas::get(),
        era_length: bn::<T>(T::EraLength::get()),
        ingestion_window: bn::<T>(T::IngestionWindow::get()),
        ingestion_challenges: T::IngestionChallenges::get(),
        beacon_delay: bn::<T>(T::BeaconDelay::get()),
        publish_window: bn::<T>(T::PublishWindow::get()),
        answer_window: bn::<T>(T::AnswerWindow::get()),
        publish_challenge_window: bn::<T>(T::PublishChallengeWindow::get()),
        audit_volume: T::AuditVolume::get(),
        max_width: T::MaxWidth::get(),
        exit_delay: bn::<T>(T::ExitDelay::get()),
        challenge_bond: bal::<T>(T::ChallengeBond::get()),
        publish_deposit: bal::<T>(T::PublishDeposit::get()),
        max_strikes: T::MaxStrikes::get(),
    }
}

pub fn object<T>(id: ObjectId) -> Option<ObjectInfo>
where
    T: Config,
    T::AccountId: Into<AccountId>,
{
    let o = pallet::Objects::<T>::get(id)?;
    Some(ObjectInfo {
        id,
        owner: o.owner.into(),
        key: o.key,
        version: o.version,
        kind: kind_from::<T>(o.kind),
        n_records: o.n_records,
        commitments_root: o.commitments_root,
        size: o.size,
        value_at_risk: bal::<T>(o.value_at_risk),
        state: state_from::<T>(o.state),
        replicas: o
            .replicas
            .iter()
            .map(|r| ReplicaInfo {
                operator: r.operator,
                reserved: bal::<T>(r.reserved),
                price: bal::<T>(r.price),
                state: r.state,
                strikes: r.strikes,
                replaces: r.replaces,
            })
            .collect(),
        lease_left: bal::<T>(o.lease_left),
        replaces: o.replaces,
    })
}

pub fn operator<T>(id: OperatorId) -> Option<OperatorInfo>
where
    T: Config,
    T::AccountId: Into<AccountId>,
{
    let op = pallet::Operators::<T>::get(id)?;
    Some(OperatorInfo {
        id,
        owner: op.owner.into(),
        bond: bal::<T>(op.bond),
        reserved: bal::<T>(op.reserved),
        profile: op.profile,
        endpoint: op.endpoint.to_vec(),
        price_per_mib_era: bal::<T>(op.price_per_mib_era),
        exiting_since: match op.status {
            OperatorStatus::Active => None,
            OperatorStatus::Exiting { since } => Some(bn::<T>(since)),
        },
        replicas_held: op.replicas_held,
        held_bytes: op.held_bytes,
    })
}

pub fn operator_of<T>(account: &AccountId) -> Option<OperatorId>
where
    T: Config,
    T::AccountId: From<AccountId>,
{
    pallet::OperatorOf::<T>::get(T::AccountId::from(account.clone()))
}

pub fn challenge<T>(id: &ChallengeId) -> Option<ChallengeInfo>
where
    T: Config,
    T::AccountId: Into<AccountId>,
{
    let c = pallet::Challenges::<T>::get(id)?;
    Some(ChallengeInfo {
        id: *id,
        object: c.object,
        operator: c.operator,
        challenger: c.challenger.into(),
        kind: c.kind,
        nonce: c.commit.nonce,
        width: c.commit.width,
        commit_height: bn::<T>(c.commit.commit_height),
        published: c.published.map(|p| PublishedInfo {
            publish_height: bn::<T>(p.publish_height),
            beacon: p.beacon,
            salt: p.salt,
            record_index: p.record_index,
            com: p.com,
            betas: p.betas.to_vec(),
            cts: p.cts.to_vec(),
            key_hash: p.key_hash,
        }),
    })
}

pub fn open_challenge<T: Config>(object: ObjectId, operator: OperatorId) -> Option<ChallengeId> {
    pallet::OpenChallenge::<T>::get((object, operator))
}

pub fn publish_challenge<T>(id: PublishId) -> Option<PublishChallengeInfo>
where
    T: Config,
    T::AccountId: Into<AccountId>,
{
    let p = pallet::PublishChallenges::<T>::get(id)?;
    Some(PublishChallengeInfo {
        id,
        reader: p.reader.into(),
        object: p.object,
        operator: p.operator,
        record_index: p.record_index,
        deposit: bal::<T>(p.deposit),
        deadline: bn::<T>(p.deadline),
    })
}

pub fn handle<T>(owner: &AccountId, key: &H256) -> Option<ObjectId>
where
    T: Config,
    T::AccountId: From<AccountId>,
{
    let h = pallet::Pallet::<T>::handle(&T::AccountId::from(owner.clone()), key);
    pallet::Handles::<T>::get(h)
}

pub fn beacon_at<T: Config>(height: BlockNumber) -> Option<[u8; 32]> {
    pallet::Pallet::<T>::beacon_at(to_bn::<T>(height))
}
