//! PoC-5 for AIP-4, step 2: the Data Domain control plane.
//!
//! - **Storage operators** register with a bond (held in the pallet's account), an independence
//!   profile, an endpoint, and a price per MiB per era. Only free bond (`bond − reserved`) can be
//!   withdrawn, so a cap can break only through slashing (step 3).
//! - **Objects** are created with their record commitments (the registry keeps a BLAKE3 Merkle
//!   root, as `sp-data-domain::merkle`), a kind (Mutable or Sealed), a value at risk, and a
//!   prepaid lease. `r` replicas are assigned at once.
//! - **Assignment** samples operators by free bond with a Fenwick tree in storage: `O(r · log n)`
//!   reads, never a scan. Replicas of one object never share a beneficial owner or a hosting
//!   provider, and each reserves `value_at_risk · margin / r` of its operator's free bond, so
//!   `cap = r · min_i reserved_i / margin ≥ value_at_risk` (AIP-4 Section 3).
//! - **Leases** are settled lazily: each replica accrues its price per era while the object is
//!   `Live`, `claim` pays what has accrued, and release refunds the unearned rest. Nothing is
//!   iterated per era.
//!
//! Challenges, publish challenges, audits, repair and slashing are step 3. Here an object goes
//! `Live` when all its replicas have submitted receipts.

#![cfg_attr(not(feature = "std"), no_std)]
// The event macro clones `Copy` fields in generated code.
#![allow(clippy::clone_on_copy)]

extern crate alloc;

#[cfg(feature = "runtime-benchmarks")]
mod benchmarking;
pub mod challenges;
pub mod merkle;
#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_challenges;
pub mod weights;

pub use pallet::*;
pub use weights::WeightInfo;

/// What a runtime prepares for the benchmarks. Always part of `Config` (not only with
/// `runtime-benchmarks`), so that crates implementing `Config` do not need the feature when
/// another crate turns it on.
pub trait BenchmarkHelper {
    /// Makes `Config::Randomness` usable in a benchmark's empty state (for example, sets the
    /// block randomness it reads).
    fn prepare_randomness();
}

impl BenchmarkHelper for () {
    fn prepare_randomness() {}
}

#[frame_support::pallet]
pub mod pallet {
    use crate::{WeightInfo, merkle};
    use alloc::vec::Vec;
    use frame_support::PalletId;
    use frame_support::pallet_prelude::*;
    use frame_support::traits::Randomness;
    use frame_support::traits::fungible::{Inspect, Mutate};
    use frame_support::traits::tokens::Preservation;
    use frame_system::pallet_prelude::*;
    use parity_scale_codec::DecodeWithMemTracking;
    use sp_core::H256;
    use sp_runtime::SaturatedConversion;
    use sp_runtime::traits::{AccountIdConversion, Saturating, Zero};

    pub type BalanceOf<T> =
        <<T as Config>::Currency as Inspect<<T as frame_system::Config>::AccountId>>::Balance;
    pub type OperatorId = u32;
    pub type ObjectId = u64;

    /// Payload bytes per record (2^15 chunks of 31 bytes).
    pub const RECORD_PAYLOAD: u64 = 1_015_808;
    /// Bytes per MiB, the lease unit.
    pub const MIB: u64 = 1 << 20;

    /// Declared independence profile (hashes of the declared strings).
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
    pub struct IndependenceProfile {
        pub beneficial_owner: H256,
        pub provider: H256,
        pub jurisdiction: H256,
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
    pub enum OperatorStatus<BlockNumber> {
        Active,
        Exiting { since: BlockNumber },
    }

    #[derive(
        Clone, PartialEq, Eq, Encode, Decode, MaxEncodedLen, TypeInfo, Debug, DecodeWithMemTracking,
    )]
    #[scale_info(skip_type_params(T))]
    pub struct StorageOperator<T: Config> {
        pub owner: T::AccountId,
        pub bond: BalanceOf<T>,
        pub reserved: BalanceOf<T>,
        pub profile: IndependenceProfile,
        pub endpoint: BoundedVec<u8, ConstU32<128>>,
        pub price_per_mib_era: BalanceOf<T>,
        pub status: OperatorStatus<BlockNumberFor<T>>,
        /// Replicas currently held (`Pending` or `Live` objects).
        pub replicas_held: u32,
        /// Bytes of the objects it holds replicas of (protocol audits by volume).
        pub held_bytes: u64,
    }

    impl<T: Config> StorageOperator<T> {
        pub fn free_bond(&self) -> BalanceOf<T> {
            self.bond.saturating_sub(self.reserved)
        }
    }

    /// When a Sealed object may be released (AIP-4 Section 2).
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
    pub enum ReleaseCondition<BlockNumber> {
        /// By anyone once the height is reached.
        AtHeight(BlockNumber),
        /// By the owner's key.
        OnRelease,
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
    pub enum ObjectKind<BlockNumber> {
        Mutable,
        Sealed(ReleaseCondition<BlockNumber>),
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
    pub enum ObjectState<BlockNumber> {
        Pending { deadline: BlockNumber },
        Live { since: BlockNumber },
        Released,
        Cancelled,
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
    pub enum ReplicaState {
        /// Assigned; no receipt yet.
        Assigned,
        /// Receipt submitted; waiting for its first passed challenge (ingestion or repair).
        Received,
        /// Serving: counted for the lease and audited.
        Live,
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
    #[scale_info(skip_type_params(T))]
    pub struct Replica<Balance> {
        pub operator: OperatorId,
        pub reserved: Balance,
        /// Price per MiB per era, fixed at assignment.
        pub price: Balance,
        pub state: ReplicaState,
        /// Failed challenges so far.
        pub strikes: u8,
        /// The exiting operator whose replica this one replaces once `Live`.
        pub replaces: Option<OperatorId>,
    }

    #[derive(
        Clone, PartialEq, Eq, Encode, Decode, MaxEncodedLen, TypeInfo, Debug, DecodeWithMemTracking,
    )]
    #[scale_info(skip_type_params(T))]
    pub struct Object<T: Config> {
        pub owner: T::AccountId,
        pub key: H256,
        pub version: u32,
        pub kind: ObjectKind<BlockNumberFor<T>>,
        pub n_records: u32,
        pub commitments_root: [u8; 32],
        pub size: u64,
        pub value_at_risk: BalanceOf<T>,
        pub refund_to: T::AccountId,
        pub state: ObjectState<BlockNumberFor<T>>,
        pub replicas: BoundedVec<Replica<BalanceOf<T>>, T::MaxReplicas>,
        /// Lease: prepaid amount left in the pallet account, length, and settlement point.
        pub lease_left: BalanceOf<T>,
        pub lease_eras: u32,
        /// Block up to which replicas have been paid (the lease runs from `Live` for
        /// `lease_eras` eras).
        pub paid_until: BlockNumberFor<T>,
        /// The version this one replaces when it goes `Live` (Mutable update).
        pub replaces: Option<ObjectId>,
    }

    #[pallet::config]
    pub trait Config: frame_system::Config<RuntimeEvent: From<Event<Self>>> {
        type Currency: Mutate<Self::AccountId>;
        type Randomness: Randomness<Self::Hash, BlockNumberFor<Self>>;
        #[pallet::constant]
        type PalletId: Get<PalletId>;
        /// `r`.
        #[pallet::constant]
        type Replicas: Get<u32>;
        /// Upper bound on `r`, for storage.
        type MaxReplicas: Get<u32>;
        /// `margin`, as a numerator over `MarginDenominator`.
        #[pallet::constant]
        type MarginNumerator: Get<u32>;
        #[pallet::constant]
        type MarginDenominator: Get<u32>;
        #[pallet::constant]
        type MinBond: Get<BalanceOf<Self>>;
        /// Largest object, in records.
        #[pallet::constant]
        type MaxRecords: Get<u32>;
        /// Capacity of the Fenwick tree, a power of two: the most operators ever registered.
        #[pallet::constant]
        type MaxOperators: Get<u32>;
        /// Blocks per era (lease unit).
        #[pallet::constant]
        type EraLength: Get<BlockNumberFor<Self>>;
        /// Blocks for all receipts after creation.
        #[pallet::constant]
        type IngestionWindow: Get<BlockNumberFor<Self>>;
        /// Draws before assignment gives up.
        #[pallet::constant]
        type MaxAssignmentAttempts: Get<u32>;

        // ---- Step 3: challenges (AIP-4 Sections 5, 5a, 6) ----
        /// Whether a replica must pass a challenge before it serves (AIP-4 Section 4).
        type IngestionChallenges: Get<bool>;
        /// `B_ch`, the challenger's bond.
        #[pallet::constant]
        type ChallengeBond: Get<BalanceOf<Self>>;
        /// `C_ans`, paid by the challenger to a replica that answers (permissionless and
        /// ingestion challenges).
        #[pallet::constant]
        type AnswerCompensation: Get<BalanceOf<Self>>;
        /// `G_resp`, paid from a faulty challenger's bond to the replica.
        #[pallet::constant]
        type FaultCompensation: Get<BalanceOf<Self>>;
        /// `Δ_beacon`: blocks from commit to the beacon block.
        #[pallet::constant]
        type BeaconDelay: Get<BlockNumberFor<Self>>;
        /// `W_publish`: blocks after the beacon block to publish (well under 250, so the beacon
        /// block's hash is still known).
        #[pallet::constant]
        type PublishWindow: Get<BlockNumberFor<Self>>;
        /// `T_answer`: blocks after publication to answer or dispute.
        #[pallet::constant]
        type AnswerWindow: Get<BlockNumberFor<Self>>;
        /// `s`, slashed per failed challenge, in thousandths of the reservation.
        #[pallet::constant]
        type SlashPerMille: Get<u32>;
        /// `ρ`, the challenger's share of a slash, in thousandths.
        #[pallet::constant]
        type ChallengerSharePerMille: Get<u32>;
        /// Failed challenges after which a replica is dropped and fully slashed.
        #[pallet::constant]
        type MaxStrikes: Get<u8>;
        /// `ℓ_max`.
        type MaxWidth: Get<u32>;
        /// `G_c`: one protocol audit per this many bytes held, per replica, per era.
        #[pallet::constant]
        type AuditVolume: Get<u64>;
        /// `T_pub`: blocks to answer a publish challenge.
        #[pallet::constant]
        type PublishChallengeWindow: Get<BlockNumberFor<Self>>;
        /// `d_pub`, the reader's deposit for a publish challenge.
        #[pallet::constant]
        type PublishDeposit: Get<BalanceOf<Self>>;
        /// Publish challenges open at once, `3 · T_pub / 2` (AIP-4 Section 5a): further
        /// openings are refused until some resolve, so that answers that are due fit in the
        /// blocks before their deadlines.
        #[pallet::constant]
        type MaxOpenPublishChallenges: Get<u32>;
        /// Blocks an exited operator's bond stays locked after its last replica (about `P_c`).
        #[pallet::constant]
        type ExitDelay: Get<BlockNumberFor<Self>>;
        /// Weights of the calls (`weights.rs`, from `benchmarking.rs`).
        type WeightInfo: crate::WeightInfo;
        /// Benchmark set-up the runtime provides (`()` outside benchmarks).
        type BenchmarkHelper: crate::BenchmarkHelper;
    }

    #[pallet::pallet]
    pub struct Pallet<T>(_);

    #[pallet::storage]
    pub type NextOperatorId<T> = StorageValue<_, OperatorId, ValueQuery>;
    #[pallet::storage]
    pub type Operators<T: Config> =
        StorageMap<_, Twox64Concat, OperatorId, StorageOperator<T>, OptionQuery>;
    #[pallet::storage]
    pub type OperatorOf<T: Config> =
        StorageMap<_, Blake2_128Concat, T::AccountId, OperatorId, OptionQuery>;
    /// Fenwick tree over operators' assignable bond (1-based index = operator id + 1).
    #[pallet::storage]
    pub type FreeBondTree<T: Config> = StorageMap<_, Twox64Concat, u32, BalanceOf<T>, ValueQuery>;
    #[pallet::storage]
    pub type TotalFreeBond<T: Config> = StorageValue<_, BalanceOf<T>, ValueQuery>;
    #[pallet::storage]
    pub type NextObjectId<T> = StorageValue<_, ObjectId, ValueQuery>;
    #[pallet::storage]
    pub type Objects<T: Config> = StorageMap<_, Twox64Concat, ObjectId, Object<T>, OptionQuery>;
    /// `(owner, key)` hash → current version.
    #[pallet::storage]
    pub type Handles<T: Config> = StorageMap<_, Identity, H256, ObjectId, OptionQuery>;
    /// Retrieval challenges by id.
    #[pallet::storage]
    pub type Challenges<T: Config> =
        StorageMap<_, Identity, [u8; 32], crate::challenges::Challenge<T>, OptionQuery>;
    /// The open challenge of a replica (`L_open` = 1).
    #[pallet::storage]
    pub type OpenChallenge<T: Config> =
        StorageMap<_, Twox64Concat, (ObjectId, OperatorId), [u8; 32], OptionQuery>;
    /// `(challenger id, nonce)` already used.
    #[pallet::storage]
    pub type UsedNonces<T: Config> = StorageMap<_, Identity, ([u8; 32], u64), (), OptionQuery>;
    /// Protocol audits an operator received in an era.
    #[pallet::storage]
    pub type AuditsDone<T: Config> =
        StorageMap<_, Twox64Concat, (OperatorId, u32), u32, ValueQuery>;
    /// Publish challenges by id.
    #[pallet::storage]
    pub type PublishChallenges<T: Config> =
        StorageMap<_, Twox64Concat, u64, crate::challenges::PublishChallenge<T>, OptionQuery>;
    #[pallet::storage]
    pub type NextPublishChallenge<T> = StorageValue<_, u64, ValueQuery>;
    /// Number of entries in [`PublishChallenges`], at most `MaxOpenPublishChallenges`.
    #[pallet::storage]
    pub type OpenPublishChallenges<T> = StorageValue<_, u32, ValueQuery>;
    /// Slashed and forfeited funds kept in the pallet account (a treasury in a real
    /// deployment).
    #[pallet::storage]
    pub type SlashedTotal<T: Config> = StorageValue<_, BalanceOf<T>, ValueQuery>;
    #[pallet::storage]
    pub type OperatorObjects<T: Config> =
        StorageDoubleMap<_, Twox64Concat, OperatorId, Twox64Concat, ObjectId, (), OptionQuery>;

    #[pallet::event]
    #[pallet::generate_deposit(pub(super) fn deposit_event)]
    pub enum Event<T: Config> {
        OperatorRegistered {
            operator: OperatorId,
            owner: T::AccountId,
            bond: BalanceOf<T>,
        },
        BondChanged {
            operator: OperatorId,
            bond: BalanceOf<T>,
        },
        OperatorExiting {
            operator: OperatorId,
        },
        OperatorWithdrawn {
            operator: OperatorId,
            bond: BalanceOf<T>,
        },
        ObjectCreated {
            object: ObjectId,
            owner: T::AccountId,
            key: H256,
            version: u32,
            replicas: Vec<OperatorId>,
            lease: BalanceOf<T>,
        },
        ReceiptAccepted {
            object: ObjectId,
            operator: OperatorId,
        },
        ObjectLive {
            object: ObjectId,
        },
        LeasePaid {
            object: ObjectId,
            amount: BalanceOf<T>,
        },
        ObjectReleased {
            object: ObjectId,
            refund: BalanceOf<T>,
        },
        ChallengeCommitted {
            id: [u8; 32],
            object: ObjectId,
            operator: OperatorId,
            kind: crate::challenges::ChallengeKind,
        },
        ChallengePublished {
            id: [u8; 32],
            record_index: u32,
        },
        ChallengeResolved {
            id: [u8; 32],
            outcome: crate::challenges::Outcome,
        },
        ReplicaSlashed {
            object: ObjectId,
            operator: OperatorId,
            amount: BalanceOf<T>,
            strikes: u8,
        },
        ReplicaDropped {
            object: ObjectId,
            operator: OperatorId,
        },
        ReplicaLive {
            object: ObjectId,
            operator: OperatorId,
        },
        RepairAssigned {
            object: ObjectId,
            operator: OperatorId,
            replaces: Option<OperatorId>,
        },
        RepairPending {
            object: ObjectId,
        },
        PublishChallengeOpened {
            id: u64,
            object: ObjectId,
            operator: OperatorId,
            record_index: u32,
        },
        PublishChallengeAnswered {
            id: u64,
        },
        PublishChallengeFailed {
            id: u64,
        },
        ObjectCancelled {
            object: ObjectId,
            refund: BalanceOf<T>,
        },
    }

    #[pallet::error]
    pub enum Error<T> {
        BondTooLow,
        AlreadyOperator,
        NotOperator,
        TooManyOperators,
        InsufficientFreeBond,
        OperatorNotActive,
        OperatorHoldsReplicas,
        EmptyObject,
        TooManyRecords,
        SizeMismatch,
        NotEnoughEligibleOperators,
        UnknownObject,
        NotOwner,
        NotAssigned,
        WrongState,
        NotMutable,
        CannotReleaseYet,
        DeadlineNotPassed,
        ExitNotRequested,
        ExitDelayNotPassed,
        // ---- challenges ----
        BadWidth,
        NonceUsed,
        ChallengeOpen,
        SelfChallenge,
        AuditQuotaReached,
        UnknownChallenge,
        BeaconNotReady,
        BeaconUnavailable,
        PublishWindowClosed,
        BadSalt,
        BadCommitmentPath,
        NotRespondent,
        AnswerWindowClosed,
        WrongAnswer,
        DisputeRejected,
        NotYetResolvable,
        NotExiting,
        NothingToMigrate,
        BadPublishAnswer,
        BadRecordIndex,
        /// `MaxOpenPublishChallenges` publish challenges are open; retry after some resolve.
        TooManyPublishChallenges,
    }

    fn mib(size: u64) -> u64 {
        size.div_ceil(MIB)
    }

    impl<T: Config> Pallet<T> {
        pub fn account_id() -> T::AccountId {
            T::PalletId::get().into_account_truncating()
        }

        pub fn handle(owner: &T::AccountId, key: &H256) -> H256 {
            let mut h = blake3::Hasher::new();
            h.update(&owner.encode());
            h.update(key.as_bytes());
            H256(*h.finalize().as_bytes())
        }

        // ---- Fenwick tree over assignable bond ----

        fn tree_add(operator: OperatorId, delta: BalanceOf<T>, add: bool) {
            let cap = T::MaxOperators::get();
            let mut i = operator + 1;
            while i <= cap {
                FreeBondTree::<T>::mutate(i, |v| {
                    *v = if add {
                        v.saturating_add(delta)
                    } else {
                        v.saturating_sub(delta)
                    }
                });
                i += i.isolate_lowest_one();
            }
            TotalFreeBond::<T>::mutate(|t| {
                *t = if add {
                    t.saturating_add(delta)
                } else {
                    t.saturating_sub(delta)
                }
            });
        }

        /// The operator whose cumulative weight interval contains `target` (< total).
        pub(crate) fn tree_find(mut target: u128) -> OperatorId {
            let cap = T::MaxOperators::get();
            let mut pos = 0u32;
            let mut step = cap;
            while step > 0 {
                let next = pos + step;
                if next <= cap {
                    let w: u128 = FreeBondTree::<T>::get(next).saturated_into();
                    if w <= target {
                        target -= w;
                        pos = next;
                    }
                }
                step >>= 1;
            }
            pos // 1-based index pos + 1 holds the target; operator id = pos
        }

        /// The assignable weight of an operator: its free bond while active, else zero.
        fn weight(op: &StorageOperator<T>) -> BalanceOf<T> {
            match op.status {
                OperatorStatus::Active => op.free_bond(),
                OperatorStatus::Exiting { .. } => Zero::zero(),
            }
        }

        /// Applies a change to an operator and keeps the tree in step.
        fn update_operator(
            id: OperatorId,
            f: impl FnOnce(&mut StorageOperator<T>),
        ) -> Option<StorageOperator<T>> {
            let mut op = Operators::<T>::get(id)?;
            let before = Self::weight(&op);
            f(&mut op);
            let after = Self::weight(&op);
            if after > before {
                Self::tree_add(id, after - before, true);
            } else if before > after {
                Self::tree_add(id, before - after, false);
            }
            Operators::<T>::insert(id, &op);
            Some(op)
        }

        pub(crate) fn update_operator_pub(id: OperatorId, f: impl FnOnce(&mut StorageOperator<T>)) {
            Self::update_operator(id, f);
        }

        pub(crate) fn settle_object(
            id: ObjectId,
            object: &mut Object<T>,
            now: BlockNumberFor<T>,
        ) -> DispatchResult {
            Self::settle(id, object, now)
        }

        pub(crate) fn end_object(
            id: ObjectId,
            object: &mut Object<T>,
            state: ObjectState<BlockNumberFor<T>>,
        ) -> Result<BalanceOf<T>, DispatchError> {
            Self::end(id, object, state)
        }

        /// Per-replica reservation: `ceil(value_at_risk · margin / r)`.
        pub fn reservation(value_at_risk: BalanceOf<T>) -> BalanceOf<T> {
            let v: u128 = value_at_risk.saturated_into();
            let num = u128::from(T::MarginNumerator::get());
            let den = u128::from(T::MarginDenominator::get()) * u128::from(T::Replicas::get());
            v.saturating_mul(num).div_ceil(den).saturated_into()
        }

        /// `cap = r · min_i reserved_i / margin`.
        pub fn cap(object: &Object<T>) -> BalanceOf<T> {
            let min: u128 = object
                .replicas
                .iter()
                .map(|r| r.reserved.saturated_into::<u128>())
                .min()
                .unwrap_or(0);
            (min * u128::from(object.replicas.len() as u32)
                * u128::from(T::MarginDenominator::get())
                / u128::from(T::MarginNumerator::get()))
            .saturated_into()
        }

        /// Draws `r` independent, eligible operators by free bond.
        pub(crate) fn assign(
            seed: H256,
            reservation: BalanceOf<T>,
            count: usize,
            existing: &[OperatorId],
        ) -> Result<Vec<(OperatorId, BalanceOf<T>)>, Error<T>> {
            let r = existing.len() + count;
            let mut chosen: Vec<(OperatorId, StorageOperator<T>)> = existing
                .iter()
                .filter_map(|id| Operators::<T>::get(id).map(|op| (*id, op)))
                .collect();
            let fixed = chosen.len();
            for attempt in 0..T::MaxAssignmentAttempts::get() {
                if chosen.len() == r {
                    break;
                }
                let total: u128 = TotalFreeBond::<T>::get().saturated_into();
                if total == 0 {
                    break;
                }
                let mut h = blake3::Hasher::new();
                h.update(seed.as_bytes());
                h.update(&attempt.to_le_bytes());
                let d = h.finalize();
                let x =
                    u128::from_le_bytes(d.as_bytes()[..16].try_into().expect("16 bytes")) % total;
                let id = Self::tree_find(x);
                let Some(op) = Operators::<T>::get(id) else {
                    continue;
                };
                let independent = chosen.iter().all(|(cid, c)| {
                    *cid != id
                        && c.profile.beneficial_owner != op.profile.beneficial_owner
                        && c.profile.provider != op.profile.provider
                });
                if independent
                    && matches!(op.status, OperatorStatus::Active)
                    && op.free_bond() >= reservation
                {
                    chosen.push((id, op));
                }
            }
            if chosen.len() < r {
                return Err(Error::<T>::NotEnoughEligibleOperators);
            }
            Ok(chosen
                .into_iter()
                .skip(fixed)
                .map(|(id, op)| (id, op.price_per_mib_era))
                .collect())
        }

        /// The lease end of a `Live` object.
        fn lease_end(object: &Object<T>) -> Option<BlockNumberFor<T>> {
            match object.state {
                ObjectState::Live { since } => {
                    Some(since + T::EraLength::get() * object.lease_eras.into())
                }
                _ => None,
            }
        }

        /// Pays every replica what it has accrued up to `now` (or the lease end).
        fn settle(id: ObjectId, object: &mut Object<T>, now: BlockNumberFor<T>) -> DispatchResult {
            let Some(end) = Self::lease_end(object) else {
                return Ok(());
            };
            let until = if now < end { now } else { end };
            if until <= object.paid_until {
                return Ok(());
            }
            let blocks: u128 = (until - object.paid_until).saturated_into();
            let era: u128 = T::EraLength::get().saturated_into();
            let units = u128::from(mib(object.size));
            let mut paid: BalanceOf<T> = Zero::zero();
            for rep in object
                .replicas
                .iter()
                .filter(|r| r.state == ReplicaState::Live)
            {
                let price: u128 = rep.price.saturated_into();
                let owed: BalanceOf<T> = (price * units * blocks / era).saturated_into();
                let owed = owed.min(object.lease_left.saturating_sub(paid));
                if owed.is_zero() {
                    continue;
                }
                if let Some(op) = Operators::<T>::get(rep.operator) {
                    T::Currency::transfer(
                        &Self::account_id(),
                        &op.owner,
                        owed,
                        Preservation::Expendable,
                    )?;
                    paid = paid.saturating_add(owed);
                }
            }
            object.lease_left = object.lease_left.saturating_sub(paid);
            object.paid_until = until;
            if !paid.is_zero() {
                Self::deposit_event(Event::LeasePaid {
                    object: id,
                    amount: paid,
                });
            }
            Ok(())
        }

        /// Ends an object: frees reservations and refunds the unearned lease.
        fn end(
            id: ObjectId,
            object: &mut Object<T>,
            state: ObjectState<BlockNumberFor<T>>,
        ) -> Result<BalanceOf<T>, DispatchError> {
            let now = frame_system::Pallet::<T>::block_number();
            Self::settle(id, object, now)?;
            let size = object.size;
            for rep in object.replicas.iter() {
                Self::update_operator(rep.operator, |op| {
                    op.reserved = op.reserved.saturating_sub(rep.reserved);
                    op.replicas_held = op.replicas_held.saturating_sub(1);
                    op.held_bytes = op.held_bytes.saturating_sub(size);
                });
                OperatorObjects::<T>::remove(rep.operator, id);
            }
            let refund = object.lease_left;
            if !refund.is_zero() {
                T::Currency::transfer(
                    &Self::account_id(),
                    &object.refund_to,
                    refund,
                    Preservation::Expendable,
                )?;
            }
            object.lease_left = Zero::zero();
            object.state = state;
            let handle = Self::handle(&object.owner, &object.key);
            if Handles::<T>::get(handle) == Some(id) {
                Handles::<T>::remove(handle);
            }
            Ok(refund)
        }

        #[allow(clippy::too_many_arguments)]
        fn do_create(
            who: T::AccountId,
            key: H256,
            kind: ObjectKind<BlockNumberFor<T>>,
            commitments: Vec<[u8; 48]>,
            size: u64,
            value_at_risk: BalanceOf<T>,
            lease_eras: u32,
            refund_to: T::AccountId,
            version: u32,
            replaces: Option<ObjectId>,
        ) -> Result<ObjectId, DispatchError> {
            ensure!(!commitments.is_empty() && size > 0, Error::<T>::EmptyObject);
            ensure!(
                commitments.len() as u32 <= T::MaxRecords::get(),
                Error::<T>::TooManyRecords
            );
            // records of 2^15 × 31 payload bytes
            ensure!(
                size.div_ceil(RECORD_PAYLOAD) == commitments.len() as u64,
                Error::<T>::SizeMismatch
            );
            let id = NextObjectId::<T>::get();
            let now = frame_system::Pallet::<T>::block_number();
            let (rand, _) = T::Randomness::random(&(b"data-domain-assign", id).encode());
            let seed = H256::from_slice(&blake3::hash(&rand.encode()).as_bytes()[..]);
            let reservation = Self::reservation(value_at_risk);
            let picks = Self::assign(seed, reservation, T::Replicas::get() as usize, &[])?;
            let units = mib(size);
            let mut lease: BalanceOf<T> = Zero::zero();
            let mut replicas: BoundedVec<Replica<BalanceOf<T>>, T::MaxReplicas> = BoundedVec::new();
            for (op_id, price) in &picks {
                let per: u128 =
                    (*price).saturated_into::<u128>() * u128::from(units) * u128::from(lease_eras);
                lease = lease.saturating_add(per.saturated_into());
                replicas
                    .try_push(Replica {
                        operator: *op_id,
                        reserved: reservation,
                        price: *price,
                        state: ReplicaState::Assigned,
                        strikes: 0,
                        replaces: None,
                    })
                    .map_err(|_| Error::<T>::NotEnoughEligibleOperators)?;
            }
            T::Currency::transfer(&who, &Self::account_id(), lease, Preservation::Preserve)?;
            for (op_id, _) in &picks {
                Self::update_operator(*op_id, |op| {
                    op.reserved = op.reserved.saturating_add(reservation);
                    op.replicas_held += 1;
                    op.held_bytes = op.held_bytes.saturating_add(size);
                });
                OperatorObjects::<T>::insert(op_id, id, ());
            }
            let object = Object::<T> {
                owner: who.clone(),
                key,
                version,
                kind,
                n_records: commitments.len() as u32,
                commitments_root: merkle::root(&commitments),
                size,
                value_at_risk,
                refund_to,
                state: ObjectState::Pending {
                    deadline: now + T::IngestionWindow::get(),
                },
                replicas,
                lease_left: lease,
                lease_eras,
                paid_until: now,
                replaces,
            };
            Objects::<T>::insert(id, object);
            NextObjectId::<T>::put(id + 1);
            if replaces.is_none() {
                Handles::<T>::insert(Self::handle(&who, &key), id);
            }
            Self::deposit_event(Event::ObjectCreated {
                object: id,
                owner: who,
                key,
                version,
                replicas: picks.iter().map(|(o, _)| *o).collect(),
                lease,
            });
            Ok(id)
        }
    }

    #[pallet::call]
    impl<T: Config> Pallet<T> {
        /// Registers the caller as a storage operator with `bond`.
        #[pallet::call_index(0)]
        #[pallet::weight(T::WeightInfo::register())]
        pub fn register(
            origin: OriginFor<T>,
            bond: BalanceOf<T>,
            profile: IndependenceProfile,
            endpoint: BoundedVec<u8, ConstU32<128>>,
            price_per_mib_era: BalanceOf<T>,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(bond >= T::MinBond::get(), Error::<T>::BondTooLow);
            ensure!(
                !OperatorOf::<T>::contains_key(&who),
                Error::<T>::AlreadyOperator
            );
            let id = NextOperatorId::<T>::get();
            ensure!(id < T::MaxOperators::get(), Error::<T>::TooManyOperators);
            T::Currency::transfer(&who, &Self::account_id(), bond, Preservation::Preserve)?;
            let op = StorageOperator::<T> {
                owner: who.clone(),
                bond,
                reserved: Zero::zero(),
                profile,
                endpoint,
                price_per_mib_era,
                status: OperatorStatus::Active,
                replicas_held: 0,
                held_bytes: 0,
            };
            Operators::<T>::insert(id, op);
            OperatorOf::<T>::insert(&who, id);
            NextOperatorId::<T>::put(id + 1);
            Self::tree_add(id, bond, true);
            Self::deposit_event(Event::OperatorRegistered {
                operator: id,
                owner: who,
                bond,
            });
            Ok(())
        }

        #[pallet::call_index(1)]
        #[pallet::weight(T::WeightInfo::bond_more())]
        pub fn bond_more(origin: OriginFor<T>, amount: BalanceOf<T>) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let id = OperatorOf::<T>::get(&who).ok_or(Error::<T>::NotOperator)?;
            T::Currency::transfer(&who, &Self::account_id(), amount, Preservation::Preserve)?;
            let op = Self::update_operator(id, |op| op.bond = op.bond.saturating_add(amount))
                .ok_or(Error::<T>::NotOperator)?;
            Self::deposit_event(Event::BondChanged {
                operator: id,
                bond: op.bond,
            });
            Ok(())
        }

        /// Withdraws free bond only, keeping at least the minimum.
        #[pallet::call_index(2)]
        #[pallet::weight(T::WeightInfo::bond_less())]
        pub fn bond_less(origin: OriginFor<T>, amount: BalanceOf<T>) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let id = OperatorOf::<T>::get(&who).ok_or(Error::<T>::NotOperator)?;
            let op = Operators::<T>::get(id).ok_or(Error::<T>::NotOperator)?;
            ensure!(amount <= op.free_bond(), Error::<T>::InsufficientFreeBond);
            ensure!(
                op.bond.saturating_sub(amount) >= T::MinBond::get(),
                Error::<T>::BondTooLow
            );
            let op = Self::update_operator(id, |op| op.bond = op.bond.saturating_sub(amount))
                .ok_or(Error::<T>::NotOperator)?;
            T::Currency::transfer(&Self::account_id(), &who, amount, Preservation::Expendable)?;
            Self::deposit_event(Event::BondChanged {
                operator: id,
                bond: op.bond,
            });
            Ok(())
        }

        /// Stops new assignments. (Repair of held replicas is step 3; until then an exiting
        /// operator withdraws once its objects have ended.)
        #[pallet::call_index(3)]
        #[pallet::weight(T::WeightInfo::request_exit())]
        pub fn request_exit(origin: OriginFor<T>) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let id = OperatorOf::<T>::get(&who).ok_or(Error::<T>::NotOperator)?;
            let now = frame_system::Pallet::<T>::block_number();
            Self::update_operator(id, |op| op.status = OperatorStatus::Exiting { since: now });
            Self::deposit_event(Event::OperatorExiting { operator: id });
            Ok(())
        }

        #[pallet::call_index(4)]
        #[pallet::weight(T::WeightInfo::withdraw())]
        pub fn withdraw(origin: OriginFor<T>) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let id = OperatorOf::<T>::get(&who).ok_or(Error::<T>::NotOperator)?;
            let op = Operators::<T>::get(id).ok_or(Error::<T>::NotOperator)?;
            ensure!(
                matches!(op.status, OperatorStatus::Exiting { .. }),
                Error::<T>::ExitNotRequested
            );
            ensure!(op.replicas_held == 0, Error::<T>::OperatorHoldsReplicas);
            if let OperatorStatus::Exiting { since } = op.status {
                ensure!(
                    frame_system::Pallet::<T>::block_number() >= since + T::ExitDelay::get(),
                    Error::<T>::ExitDelayNotPassed
                );
            }
            T::Currency::transfer(&Self::account_id(), &who, op.bond, Preservation::Expendable)?;
            Operators::<T>::remove(id);
            OperatorOf::<T>::remove(&who);
            Self::deposit_event(Event::OperatorWithdrawn {
                operator: id,
                bond: op.bond,
            });
            Ok(())
        }

        /// Creates an object, assigns `r` replicas, and prepays the lease.
        #[pallet::call_index(5)]
        #[pallet::weight(T::WeightInfo::create(commitments.len() as u32))]
        #[allow(clippy::too_many_arguments)]
        pub fn create(
            origin: OriginFor<T>,
            key: H256,
            kind: ObjectKind<BlockNumberFor<T>>,
            commitments: Vec<[u8; 48]>,
            size: u64,
            value_at_risk: BalanceOf<T>,
            lease_eras: u32,
            refund_to: T::AccountId,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            Self::do_create(
                who,
                key,
                kind,
                commitments,
                size,
                value_at_risk,
                lease_eras,
                refund_to,
                1,
                None,
            )?;
            Ok(())
        }

        /// An assigned operator confirms it holds the data, checked against the commitments.
        #[pallet::call_index(6)]
        #[pallet::weight(T::WeightInfo::receipt())]
        pub fn receipt(origin: OriginFor<T>, object: ObjectId) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let op_id = OperatorOf::<T>::get(&who).ok_or(Error::<T>::NotOperator)?;
            let mut obj = Objects::<T>::get(object).ok_or(Error::<T>::UnknownObject)?;
            ensure!(
                matches!(
                    obj.state,
                    ObjectState::Pending { .. } | ObjectState::Live { .. }
                ),
                Error::<T>::WrongState
            );
            let rep = obj
                .replicas
                .iter_mut()
                .find(|r| r.operator == op_id && r.state == ReplicaState::Assigned)
                .ok_or(Error::<T>::NotAssigned)?;
            rep.state = ReplicaState::Received;
            Self::deposit_event(Event::ReceiptAccepted {
                object,
                operator: op_id,
            });
            // Without ingestion challenges, a receipt is enough to serve
            if !T::IngestionChallenges::get() {
                Self::replica_live(object, &mut obj, op_id)?;
            }
            Objects::<T>::insert(object, obj);
            Ok(())
        }

        /// A new version of a Mutable object; the handle moves when it goes `Live`.
        #[pallet::call_index(7)]
        #[pallet::weight(T::WeightInfo::update(commitments.len() as u32))]
        pub fn update(
            origin: OriginFor<T>,
            key: H256,
            commitments: Vec<[u8; 48]>,
            size: u64,
            lease_eras: u32,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let current =
                Handles::<T>::get(Self::handle(&who, &key)).ok_or(Error::<T>::UnknownObject)?;
            let obj = Objects::<T>::get(current).ok_or(Error::<T>::UnknownObject)?;
            ensure!(obj.kind == ObjectKind::Mutable, Error::<T>::NotMutable);
            ensure!(
                matches!(obj.state, ObjectState::Live { .. }),
                Error::<T>::WrongState
            );
            Self::do_create(
                who,
                key,
                ObjectKind::Mutable,
                commitments,
                size,
                obj.value_at_risk,
                lease_eras,
                obj.refund_to.clone(),
                obj.version + 1,
                Some(current),
            )?;
            Ok(())
        }

        /// Releases an object: by its owner (Mutable, or Sealed `OnRelease`), or by anyone for
        /// Sealed `AtHeight` once the height is reached, or once the lease has run out.
        #[pallet::call_index(8)]
        #[pallet::weight(T::WeightInfo::release())]
        pub fn release(origin: OriginFor<T>, object: ObjectId) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let mut obj = Objects::<T>::get(object).ok_or(Error::<T>::UnknownObject)?;
            ensure!(
                matches!(obj.state, ObjectState::Live { .. }),
                Error::<T>::WrongState
            );
            let now = frame_system::Pallet::<T>::block_number();
            let lease_over = Self::lease_end(&obj).is_some_and(|e| now >= e);
            let allowed = lease_over
                || match obj.kind {
                    ObjectKind::Mutable | ObjectKind::Sealed(ReleaseCondition::OnRelease) => {
                        who == obj.owner
                    }
                    ObjectKind::Sealed(ReleaseCondition::AtHeight(h)) => now >= h,
                };
            ensure!(allowed, Error::<T>::CannotReleaseYet);
            let refund = Self::end(object, &mut obj, ObjectState::Released)?;
            Objects::<T>::insert(object, obj);
            Self::deposit_event(Event::ObjectReleased { object, refund });
            Ok(())
        }

        /// Pays replicas what they have accrued.
        #[pallet::call_index(9)]
        #[pallet::weight(T::WeightInfo::claim())]
        pub fn claim(origin: OriginFor<T>, object: ObjectId) -> DispatchResult {
            ensure_signed(origin)?;
            let mut obj = Objects::<T>::get(object).ok_or(Error::<T>::UnknownObject)?;
            Self::settle(object, &mut obj, frame_system::Pallet::<T>::block_number())?;
            Objects::<T>::insert(object, obj);
            Ok(())
        }

        /// Cancels an object whose receipts did not arrive in time; refunds the whole lease.
        #[pallet::call_index(10)]
        #[pallet::weight(T::WeightInfo::cancel_expired())]
        pub fn cancel_expired(origin: OriginFor<T>, object: ObjectId) -> DispatchResult {
            ensure_signed(origin)?;
            let mut obj = Objects::<T>::get(object).ok_or(Error::<T>::UnknownObject)?;
            let ObjectState::Pending { deadline } = obj.state else {
                return Err(Error::<T>::WrongState.into());
            };
            ensure!(
                frame_system::Pallet::<T>::block_number() > deadline,
                Error::<T>::DeadlineNotPassed
            );
            let refund = Self::end(object, &mut obj, ObjectState::Cancelled)?;
            Objects::<T>::insert(object, obj);
            Self::deposit_event(Event::ObjectCancelled { object, refund });
            Ok(())
        }

        // ---- Step 3: retrieval challenges (aigg:storage:kzg-we-challenge:v1) ----

        /// Commits a retrieval challenge against `operator`'s replica of `object`.
        #[pallet::call_index(11)]
        #[pallet::weight(T::WeightInfo::challenge_commit())]
        pub fn challenge_commit(
            origin: OriginFor<T>,
            object: ObjectId,
            operator: OperatorId,
            nonce: u64,
            salt_commit: [u8; 32],
            width: u32,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            Self::do_challenge_commit(who, object, operator, nonce, salt_commit, width)
        }

        /// Publishes the challenge after the beacon block: salt, the record commitment with
        /// its path, `β`, ciphertexts, and the key hash.
        #[pallet::call_index(12)]
        #[pallet::weight(T::WeightInfo::challenge_publish((betas.len().max(cts.len()) as u32).min(T::MaxWidth::get())))]
        #[allow(clippy::too_many_arguments)]
        pub fn challenge_publish(
            origin: OriginFor<T>,
            id: [u8; 32],
            salt: [u8; 32],
            com: [u8; 48],
            path: Vec<[u8; 32]>,
            betas: Vec<[u8; 32]>,
            cts: Vec<[u8; 96]>,
            key_hash: [u8; 32],
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            Self::do_challenge_publish(who, id, salt, com, path, betas, cts, key_hash)
        }

        /// The replica answers with the key: one hash.
        #[pallet::call_index(13)]
        #[pallet::weight(T::WeightInfo::challenge_answer())]
        pub fn challenge_answer(
            origin: OriginFor<T>,
            id: [u8; 32],
            key: [u8; 32],
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            Self::do_challenge_answer(who, id, key)
        }

        /// D1: the replica shows `f(α_j) = β ≠ β_j`.
        #[pallet::call_index(14)]
        #[pallet::weight(T::WeightInfo::challenge_dispute_value(T::MaxWidth::get()))]
        pub fn challenge_dispute_value(
            origin: OriginFor<T>,
            id: [u8; 32],
            j: u32,
            beta: [u8; 32],
            proof: [u8; 48],
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            Self::do_dispute_value(who, id, j, beta, proof)
        }

        /// D2: the replica submits openings at every point.
        #[pallet::call_index(15)]
        #[pallet::weight(T::WeightInfo::challenge_dispute_key(proofs.len() as u32))]
        pub fn challenge_dispute_key(
            origin: OriginFor<T>,
            id: [u8; 32],
            proofs: Vec<[u8; 48]>,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            Self::do_dispute_key(who, id, proofs)
        }

        /// Anyone, after a deadline: `Abandoned`, `Failed`, or `Void`.
        #[pallet::call_index(16)]
        #[pallet::weight(T::WeightInfo::challenge_resolve())]
        pub fn challenge_resolve(origin: OriginFor<T>, id: [u8; 32]) -> DispatchResult {
            ensure_signed(origin)?;
            Self::do_challenge_resolve(id)
        }

        /// Anyone: assigns a replacement for an exiting operator's replica.
        #[pallet::call_index(17)]
        #[pallet::weight(T::WeightInfo::migrate())]
        pub fn migrate(
            origin: OriginFor<T>,
            operator: OperatorId,
            object: ObjectId,
        ) -> DispatchResult {
            ensure_signed(origin)?;
            Self::do_migrate(operator, object)
        }

        // ---- publish challenges (AIP-4 Section 5a) ----

        #[pallet::call_index(18)]
        #[pallet::weight(T::WeightInfo::publish_open())]
        pub fn publish_open(
            origin: OriginFor<T>,
            object: ObjectId,
            operator: OperatorId,
            record_index: u32,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            Self::do_publish_open(who, object, operator, record_index)
        }

        /// The replica publishes the record in this block, checked against its commitment.
        #[pallet::call_index(19)]
        #[pallet::weight(T::WeightInfo::publish_answer())]
        pub fn publish_answer(
            origin: OriginFor<T>,
            id: u64,
            answer: crate::challenges::PublishAnswer,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            Self::do_publish_answer(who, id, answer)
        }

        #[pallet::call_index(20)]
        #[pallet::weight(T::WeightInfo::publish_resolve())]
        pub fn publish_resolve(origin: OriginFor<T>, id: u64) -> DispatchResult {
            ensure_signed(origin)?;
            Self::do_publish_resolve(id)
        }
    }
}
