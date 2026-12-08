#![doc = include_str!("../README.md")]
#![cfg_attr(not(feature = "std"), no_std)]
// TODO: Remove once FRAME macros stop generating `.clone()` calls on `Copy` types with user spans
#![expect(clippy::clone_on_copy, reason = "Comes from Substrate")]
#![cfg_attr(test, feature(portable_simd))]
#![warn(unused_must_use, unsafe_code, unused_variables)]

#[cfg(not(feature = "std"))]
extern crate alloc;

#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_live_sum_tree;
#[cfg(test)]
mod tests_poc2;
// PoC-2: bounds of the per-block expiry work and of the active-version lookup
#[cfg(test)]
mod tests_expiry;
// PoC-2 plotting-rate estimator (AIP-6 §6)
#[cfg(test)]
mod tests_plotting_rate;
// PoC-2 storage tickets (AIP-6 §5.4)
#[cfg(test)]
mod tests_tickets;

#[cfg(feature = "runtime-benchmarks")]
mod benchmarking;

// PoC-2: data segments, live-set versions and the φ split (AIP-3, AIP-6)
pub mod data_segments;
// PoC-2: the live-set sum tree of AIP-3 Section 4a
pub mod extensions;
pub mod live_sum_tree;
// PoC-2 plotting-rate estimator (AIP-6 §6)
pub mod plotting_rate;
// PoC-2 storage tickets (AIP-6 §5.4): exact Poisson bounds and the ticket pipeline
pub mod poisson;
pub mod tickets;
pub mod weights;

use crate::extensions::weights::WeightInfo as ExtensionWeightInfo;
#[cfg(not(feature = "std"))]
use alloc::string::String;
use core::num::NonZeroU64;
use frame_support::dispatch::DispatchResult;
use frame_support::pallet_prelude::EnsureOrigin;
use frame_support::traits::Get;
use frame_system::offchain::SubmitTransaction;
use frame_system::pallet_prelude::*;
use log::{debug, error, warn};
pub use pallet::*;
use parity_scale_codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use scale_info::TypeInfo;
use schnorrkel::SignatureError;
use sp_consensus_slots::Slot;
use sp_consensus_subspace::consensus::{is_proof_of_time_valid, verify_solution};
use sp_consensus_subspace::digests::CompatibleDigestItem;
use sp_consensus_subspace::{
    PotParameters, PotParametersChange, SignedVote, Vote, WrappedPotOutput,
};
use sp_runtime::Weight;
use sp_runtime::generic::DigestItem;
use sp_runtime::traits::{BlockNumberProvider, CheckedSub, Hash, One, Zero};
use sp_runtime::transaction_validity::{
    InvalidTransaction, TransactionPriority, TransactionSource, TransactionValidity,
    TransactionValidityError, ValidTransaction,
};
use sp_std::collections::btree_map::BTreeMap;
use sp_std::prelude::*;
use subspace_core_primitives::pieces::PieceOffset;
use subspace_core_primitives::sectors::{SectorId, SectorIndex};
use subspace_core_primitives::segments::{
    ArchivedHistorySegment, HistorySize, SegmentHeader, SegmentIndex,
};
use subspace_core_primitives::solutions::{RewardSignature, SolutionRange};
use subspace_core_primitives::{
    BlockHash, PublicKey, REWARD_SIGNING_CONTEXT, ScalarBytes, SlotNumber,
};
use subspace_runtime_primitives::CreateUnsigned;
use subspace_verification::{
    PieceCheckParams, VerifySolutionParams, check_reward_signature, derive_next_solution_range,
    derive_pot_entropy,
};
pub use weights::WeightInfo;

/// Trigger an era change, if any should take place.
pub trait EraChangeTrigger {
    /// Trigger an era change, if any should take place. This should be called
    /// during every block, after initialization is done.
    fn trigger<T: Config>(block_number: BlockNumberFor<T>);
}

/// A type signifying to Subspace that it should perform era changes with an internal trigger.
pub struct NormalEraChange;

impl EraChangeTrigger for NormalEraChange {
    fn trigger<T: Config>(block_number: BlockNumberFor<T>) {
        if <Pallet<T>>::should_era_change(block_number) {
            <Pallet<T>>::enact_era_change();
        }
    }
}

/// Custom origin for validated unsigned extrinsics.
#[derive(
    PartialEq, Eq, Clone, Encode, Decode, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking,
)]
pub enum RawOrigin {
    ValidatedUnsigned,
}

/// Ensure the subspace origin.
pub struct EnsureSubspaceOrigin;
impl<O: Into<Result<RawOrigin, O>> + From<RawOrigin>> EnsureOrigin<O> for EnsureSubspaceOrigin {
    type Success = ();

    fn try_origin(o: O) -> Result<Self::Success, O> {
        o.into().map(|o| match o {
            RawOrigin::ValidatedUnsigned => (),
        })
    }

    #[cfg(feature = "runtime-benchmarks")]
    fn try_successful_origin() -> Result<O, ()> {
        Ok(O::from(RawOrigin::ValidatedUnsigned))
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Encode, Decode, MaxEncodedLen, TypeInfo)]
struct VoteVerificationData {
    /// Block solution range, vote must not reach it
    solution_range: SolutionRange,
    vote_solution_range: SolutionRange,
    current_slot: Slot,
    parent_slot: Slot,
}

#[frame_support::pallet]
pub mod pallet {
    use super::{EraChangeTrigger, ExtensionWeightInfo, VoteVerificationData};
    use crate::RawOrigin;
    use crate::weights::WeightInfo;
    use frame_support::pallet_prelude::*;
    use frame_system::pallet_prelude::*;
    use sp_consensus_slots::Slot;
    use sp_consensus_subspace::SignedVote;
    use sp_consensus_subspace::digests::CompatibleDigestItem;
    use sp_consensus_subspace::inherents::{INHERENT_IDENTIFIER, InherentError, InherentType};
    use sp_runtime::DigestItem;
    use sp_runtime::traits::One;
    use sp_std::collections::btree_map::BTreeMap;
    use sp_std::num::NonZeroU32;
    use sp_std::prelude::*;
    // PoC-2
    use crate::data_segments::{
        BlobId, BlobInfo, DataSegmentInfo, LiveSetVersionInfo, RetentionPredicate,
    };
    use subspace_core_primitives::data_slots::DataSegmentStatus;
    use subspace_core_primitives::hashes::Blake3Hash;
    use subspace_core_primitives::pieces::PieceOffset;
    use subspace_core_primitives::pot::PotCheckpoints;
    use subspace_core_primitives::sectors::SectorIndex;
    use subspace_core_primitives::segments::{
        DataSegmentIndex, HistorySize, SegmentHeader, SegmentIndex,
    };
    use subspace_core_primitives::solutions::{DataSlotWitness, RewardSignature, SolutionRange};
    use subspace_core_primitives::{PublicKey, Randomness, ScalarBytes};

    pub(super) struct InitialSolutionRanges<T: Config> {
        _config: T,
    }

    impl<T: Config> Get<sp_consensus_subspace::SolutionRanges> for InitialSolutionRanges<T> {
        fn get() -> sp_consensus_subspace::SolutionRanges {
            sp_consensus_subspace::SolutionRanges {
                current: T::InitialSolutionRange::get(),
                next: None,
                voting_current: if T::ShouldAdjustSolutionRange::get() {
                    T::InitialSolutionRange::get()
                        .saturating_mul(u64::from(T::ExpectedVotesPerBlock::get()) + 1)
                } else {
                    T::InitialSolutionRange::get()
                },
                voting_next: None,
            }
        }
    }

    /// Override for next solution range adjustment
    #[derive(Debug, Encode, Decode, TypeInfo)]
    pub(super) struct SolutionRangeOverride {
        /// Value that should be set as solution range
        pub(super) solution_range: SolutionRange,
        /// Value that should be set as voting solution range
        pub(super) voting_solution_range: SolutionRange,
    }

    /// The Subspace Pallet
    #[pallet::pallet]
    #[pallet::without_storage_info]
    pub struct Pallet<T>(_);

    #[pallet::config]
    #[pallet::disable_frame_system_supertrait_check]
    pub trait Config: frame_system::Config<RuntimeEvent: From<Event<Self>>> {
        /// Origin for subspace call.
        type SubspaceOrigin: EnsureOrigin<Self::RuntimeOrigin, Success = ()>;

        /// Number of slots between slot arrival and when corresponding block can be produced.
        ///
        /// Practically this means future proof of time proof needs to be revealed this many slots
        /// ahead before block can be authored even though solution is available before that.
        #[pallet::constant]
        type BlockAuthoringDelay: Get<Slot>;

        /// Interval, in blocks, between blockchain entropy injection into proof of time chain.
        #[pallet::constant]
        type PotEntropyInjectionInterval: Get<BlockNumberFor<Self>>;

        /// Interval, in entropy injection intervals, where to take entropy for injection from.
        #[pallet::constant]
        type PotEntropyInjectionLookbackDepth: Get<u8>;

        /// Delay after block, in slots, when entropy injection takes effect.
        #[pallet::constant]
        type PotEntropyInjectionDelay: Get<Slot>;

        /// The amount of time, in blocks, that each era should last.
        /// NOTE: Currently it is not possible to change the era duration after
        /// the chain has started. Attempting to do so will brick block production.
        #[pallet::constant]
        type EraDuration: Get<BlockNumberFor<Self>>;

        /// Initial solution range used for challenges during the very first era.
        #[pallet::constant]
        type InitialSolutionRange: Get<SolutionRange>;

        /// How often in slots slots (on average, not counting collisions) will have a block.
        ///
        /// Expressed as a rational where the first member of the tuple is the
        /// numerator and the second is the denominator. The rational should
        /// represent a value between 0 and 1.
        #[pallet::constant]
        type SlotProbability: Get<(u64, u64)>;

        /// Depth `K` after which a block enters the recorded history (a global constant, as opposed
        /// to the client-dependent transaction confirmation depth `k`).
        #[pallet::constant]
        type ConfirmationDepthK: Get<BlockNumberFor<Self>>;

        /// Number of latest archived segments that are considered "recent history".
        #[pallet::constant]
        type RecentSegments: Get<HistorySize>;

        /// Fraction of pieces from the "recent history" (`recent_segments`) in each sector.
        #[pallet::constant]
        type RecentHistoryFraction: Get<(HistorySize, HistorySize)>;

        /// Minimum lifetime of a plotted sector, measured in archived segment.
        #[pallet::constant]
        type MinSectorLifetime: Get<HistorySize>;

        /// Number of votes expected per block.
        ///
        /// This impacts solution range for votes in consensus.
        #[pallet::constant]
        type ExpectedVotesPerBlock: Get<u32>;

        /// How many pieces one sector is supposed to contain (max)
        #[pallet::constant]
        type MaxPiecesInSector: Get<u16>;

        type ShouldAdjustSolutionRange: Get<bool>;
        /// Subspace requires some logic to be triggered on every block to query for whether an era
        /// has ended and to perform the transition to the next era.
        ///
        /// Era is normally used to update solution range used for challenges.
        type EraChangeTrigger: EraChangeTrigger;

        /// Weight information for extrinsics in this pallet.
        type WeightInfo: WeightInfo;

        /// Maximum number of block number to block slot mappings to keep (oldest pruned first).
        #[pallet::constant]
        type BlockSlotCount: Get<u32>;

        /// Extension weight information for the pallet's extensions.
        type ExtensionWeightInfo: ExtensionWeightInfo;

        /// PoC-2: `D_v`, the number of blocks after its creation from which a live-set version
        /// applies to verification (AIP-3 Section 4)
        #[pallet::constant]
        type LiveSetActivationDelay: Get<BlockNumberFor<Self>>;

        /// PoC-2: `B_max`, the most segments a blob holds (AIP-6 Section 1)
        #[pallet::constant]
        type MaxBlobSegments: Get<u32>;

        /// PoC-2: `T_open`, blocks within which an opened blob must be closed (AIP-6 Section 2)
        #[pallet::constant]
        type BlobOpenTimeout: Get<BlockNumberFor<Self>>;

        /// PoC-2: `G`, the grace period between soft and hard expiry (AIP-3 Section 4)
        #[pallet::constant]
        type HardExpiryGracePeriod: Get<BlockNumberFor<Self>>;

        /// PoC-2: `x`, the most counting data segments that hard-expire per era, in thousandths
        /// (AIP-3 Section 4)
        #[pallet::constant]
        type HardExpiryRatePermille: Get<u32>;

        /// PoC-2: storage ticket parameters and the `Plotted` / `Recoverable` rules (AIP-6
        /// Sections 5.4 and 8)
        type TicketParams: Get<crate::tickets::TicketParams>;
    }

    #[derive(Debug, Default, Encode, Decode, TypeInfo)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub enum AllowAuthoringBy {
        /// Anyone can author new blocks at genesis.
        #[default]
        Anyone,
        /// Author of the first block will be able to author blocks going forward unless unlocked
        /// for everyone.
        FirstFarmer,
        /// Specified root farmer is allowed to author blocks unless unlocked for everyone.
        RootFarmer(PublicKey),
    }

    #[derive(Debug, Copy, Clone, Encode, Decode, TypeInfo)]
    pub(super) struct PotEntropyValue {
        /// Target slot at which entropy should be injected (when known)
        pub(super) target_slot: Option<Slot>,
        pub(super) entropy: Blake3Hash,
    }

    #[derive(Debug, Copy, Clone, Encode, Decode, TypeInfo, PartialEq)]
    pub(super) struct PotSlotIterationsValue {
        pub(super) slot_iterations: NonZeroU32,
        /// Scheduled proof of time slot iterations update
        pub(super) update: Option<PotSlotIterationsUpdate>,
    }

    #[derive(Debug, Copy, Clone, Encode, Decode, TypeInfo, PartialEq)]
    pub(super) struct PotSlotIterationsUpdate {
        /// Target slot at which entropy should be injected (when known)
        pub(super) target_slot: Option<Slot>,
        pub(super) slot_iterations: NonZeroU32,
    }

    /// When to enable block/vote rewards
    #[derive(
        Debug, Copy, Clone, Eq, PartialEq, Encode, Decode, TypeInfo, DecodeWithMemTracking,
    )]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub enum EnableRewardsAt<BlockNumber> {
        /// At specified height or next block if `None`
        Height(BlockNumber),
        /// When solution range is below specified threshold
        SolutionRange(u64),
        /// Manually with an explicit extrinsic
        Manually,
    }

    #[pallet::genesis_config]
    pub struct GenesisConfig<T>
    where
        T: Config,
    {
        /// When rewards should be enabled.
        pub enable_rewards_at: EnableRewardsAt<BlockNumberFor<T>>,
        /// Who can author blocks at genesis.
        pub allow_authoring_by: AllowAuthoringBy,
        /// Number of iterations for proof of time per slot
        pub pot_slot_iterations: NonZeroU32,
        #[serde(skip)]
        pub phantom: PhantomData<T>,
    }

    impl<T> Default for GenesisConfig<T>
    where
        T: Config,
    {
        #[inline]
        fn default() -> Self {
            Self {
                enable_rewards_at: EnableRewardsAt::Height(BlockNumberFor::<T>::one()),
                allow_authoring_by: AllowAuthoringBy::Anyone,
                pot_slot_iterations: NonZeroU32::MIN,
                phantom: PhantomData,
            }
        }
    }

    #[pallet::genesis_build]
    impl<T> BuildGenesisConfig for GenesisConfig<T>
    where
        T: Config,
    {
        fn build(&self) {
            match self.enable_rewards_at {
                EnableRewardsAt::Height(block_number) => {
                    EnableRewards::<T>::put(block_number);
                }
                EnableRewardsAt::SolutionRange(solution_range) => {
                    EnableRewardsBelowSolutionRange::<T>::put(solution_range);
                }
                EnableRewardsAt::Manually => {
                    // Nothing to do in this case
                }
            }
            match &self.allow_authoring_by {
                AllowAuthoringBy::Anyone => {
                    AllowAuthoringByAnyone::<T>::put(true);
                }
                AllowAuthoringBy::FirstFarmer => {
                    AllowAuthoringByAnyone::<T>::put(false);
                }
                AllowAuthoringBy::RootFarmer(root_farmer) => {
                    AllowAuthoringByAnyone::<T>::put(false);
                    RootPlotPublicKey::<T>::put(root_farmer);
                }
            }
            PotSlotIterations::<T>::put(PotSlotIterationsValue {
                slot_iterations: self.pot_slot_iterations,
                update: None,
            });
        }
    }

    /// Events type.
    #[pallet::event]
    #[pallet::generate_deposit(pub (super) fn deposit_event)]
    pub enum Event<T: Config> {
        /// Segment header was stored in blockchain history.
        SegmentHeaderStored { segment_header: SegmentHeader },
        /// AIP-8: hash roots enabled for segments from `from` on.
        SegmentRootsEnabled { from: SegmentIndex },
        /// AIP-8: the first segment header with a hash root was stored.
        SegmentRootsCutover { segment_index: SegmentIndex },
        /// AIP-8: roots of the `count` segments before the cutover were recorded.
        LegacySegmentRootsRecorded { count: u64, digest: Blake3Hash },
        /// Farmer vote.
        FarmerVote {
            public_key: PublicKey,
            reward_address: T::AccountId,
            height: BlockNumberFor<T>,
            parent_hash: T::Hash,
        },
        /// PoC-2: number of history slots `H` was set (AIP-3 Section 5)
        HistorySlotsSet { history_slots: u16 },
        /// PoC-2: a data segment was registered as `Pending`
        DataSegmentRegistered {
            index: DataSegmentIndex,
            commitment: subspace_core_primitives::segments::SegmentCommitment,
        },
        /// PoC-2: a data segment changed status
        DataSegmentStatusChanged {
            index: DataSegmentIndex,
            status: DataSegmentStatus,
        },
        /// PoC-2: a live-set version was created
        LiveSetVersionCreated {
            version: u32,
            root: Blake3Hash,
            len: u64,
        },
        /// PoC-2: a blob was opened (AIP-6 Section 2)
        BlobOpened {
            blob_id: BlobId,
            owner: T::AccountId,
            segments: u32,
        },
        /// PoC-2: the record commitments of a blob's segment were added
        BlobRecordsAdded {
            blob_id: BlobId,
            segment: u32,
            commitment: subspace_core_primitives::segments::SegmentCommitment,
        },
        /// PoC-2: a blob was closed; its data segments are `Pending`
        BlobClosed {
            blob_id: BlobId,
            data_segments: Vec<DataSegmentIndex>,
        },
        /// PoC-2: an open blob was dropped after `T_open`
        BlobDropped { blob_id: BlobId },
        /// PoC-2: a blob's retention predicate fired (soft expiry, AIP-3 Section 4)
        BlobReleased { blob_id: BlobId },
        /// PoC-2: a blob became `Plotted` (AIP-6 Section 5.4); `hits` is the number of tickets
        /// counted, consensus solutions on its segments included
        BlobPlotted { blob_id: BlobId, hits: u32 },
        /// PoC-2: a blob became `Recoverable` (AIP-6 Section 5.4.3)
        BlobRecoverable { blob_id: BlobId },
        /// PoC-2: a storage ticket (or a consensus solution on a candidate segment) was counted
        TicketCounted {
            blob_id: BlobId,
            data_segment: DataSegmentIndex,
        },
    }

    #[pallet::origin]
    pub type Origin = RawOrigin;

    #[pallet::error]
    pub enum Error<T> {
        /// Solution range adjustment already enabled.
        SolutionRangeAdjustmentAlreadyEnabled,
        /// AIP-8: hash roots are already being produced; the activation cannot change.
        SegmentRootsAlreadyActive,
        /// AIP-8: legacy roots before the cutover, which has not happened yet.
        NoSegmentRootsCutover,
        /// AIP-8: legacy roots already recorded.
        LegacySegmentRootsAlreadyRecorded,
        /// AIP-8: the number of legacy roots is not the cutover index.
        WrongLegacySegmentRootsCount,
        /// AIP-8: the legacy roots do not hash to the given digest.
        WrongLegacySegmentRootsDigest,
        /// Iterations are not multiple of number of checkpoints times two
        NotMultipleOfCheckpoints,
        /// Proof of time slot iterations must increase as hardware improves
        PotSlotIterationsMustIncrease,
        /// Proof of time slot iterations update already scheduled
        PotSlotIterationsUpdateAlreadyScheduled,
        /// PoC-2: `H` can be set only once, since plots depend on it
        HistorySlotsAlreadySet,
        /// PoC-2: `H` must not exceed `max_pieces_in_sector`
        InvalidHistorySlots,
        /// PoC-2: unknown data segment
        UnknownDataSegment,
        /// PoC-2: data segment statuses only move forward (AIP-3 Section 4, AIP-6 Section 5.1)
        InvalidDataSegmentStatusTransition,
        /// PoC-2: no more live-set versions
        LiveSetVersionOverflow,
        /// PoC-2: a blob with this id exists
        BlobAlreadyExists,
        /// PoC-2: unknown blob
        UnknownBlob,
        /// PoC-2: only the blob's owner can do this
        NotBlobOwner,
        /// PoC-2: the blob is not open
        BlobNotOpen,
        /// PoC-2: the blob is not closed
        BlobNotClosed,
        /// PoC-2: the blob was not closed within `T_open`
        BlobExpired,
        /// PoC-2: the blob is still within `T_open`
        BlobNotExpired,
        /// PoC-2: segments outside `1..=B_max`, or a length that does not fill them
        InvalidBlobSize,
        /// PoC-2: availability stage must be 1 or 2
        InvalidAvailabilityStage,
        /// PoC-2: segment index outside the blob
        InvalidBlobSegment,
        /// PoC-2: the segment's record commitments were already added
        SegmentRecordsAlreadyAdded,
        /// PoC-2: not 128 valid record commitments
        InvalidRecordCommitments,
        /// PoC-2: some segment has no record commitments
        BlobIncomplete,
        /// PoC-2: the queue of live-set changes is full; retry once `on_initialize` drained it
        LiveSetChangesFull,
        /// PoC-2: the blob's predicate is not `OnRelease` by its owner
        NotOwnerReleasable,
        /// PoC-2: the blob's predicate already fired
        BlobAlreadyReleased,
        /// PoC-2: a ticket that no longer counts at dispatch
        InvalidTicket,
    }

    /// Bounded mapping from block number to slot
    #[pallet::storage]
    #[pallet::getter(fn block_slots)]
    pub(super) type BlockSlots<T: Config> =
        StorageValue<_, BoundedBTreeMap<BlockNumberFor<T>, Slot, T::BlockSlotCount>, ValueQuery>;

    /// Solution ranges used for challenges.
    #[pallet::storage]
    #[pallet::getter(fn solution_ranges)]
    pub(super) type SolutionRanges<T: Config> = StorageValue<
        _,
        sp_consensus_subspace::SolutionRanges,
        ValueQuery,
        InitialSolutionRanges<T>,
    >;

    /// Storage to check if the solution range is to be adjusted for next era
    #[pallet::storage]
    #[pallet::getter(fn should_adjust_solution_range)]
    pub(super) type ShouldAdjustSolutionRange<T: Config> =
        StorageValue<_, bool, ValueQuery, T::ShouldAdjustSolutionRange>;

    /// Override solution range during next update
    #[pallet::storage]
    pub(super) type NextSolutionRangeOverride<T> = StorageValue<_, SolutionRangeOverride>;

    /// Slot at which current era started.
    #[pallet::storage]
    pub(super) type EraStartSlot<T> = StorageValue<_, Slot>;

    /// Hash of the latest archived segment header, for Bitcoin timestamps (AIP-2 Section 6).
    #[pallet::storage]
    pub(super) type LatestSegmentHeaderHash<T> = StorageValue<_, Blake3Hash>;

    /// AIP-8: segments from this index on get V1 headers with a hash root (set by governance; the
    /// node's archiver reads it at each archived block).
    #[pallet::storage]
    pub type SegmentRootsFrom<T> = StorageValue<_, SegmentIndex>;

    /// AIP-8: the first segment whose header carried a hash root (`S_c`).
    #[pallet::storage]
    pub type SegmentRootsCutover<T> = StorageValue<_, SegmentIndex>;

    /// AIP-8: hash root of each segment: from V1 headers from `S_c` on, and for earlier segments
    /// from the recomputation recorded by [`Pallet::set_legacy_segment_roots`].
    #[pallet::storage]
    pub type SegmentRoot<T> = StorageMap<_, Twox64Concat, SegmentIndex, Blake3Hash>;

    /// AIP-8: digest of the recorded legacy roots, once recorded.
    #[pallet::storage]
    pub type LegacySegmentRootsDigest<T> = StorageValue<_, Blake3Hash>;

    /// Mapping from segment index to corresponding segment commitment of contained records.
    #[pallet::storage]
    #[pallet::getter(fn segment_commitment)]
    pub(super) type SegmentCommitment<T> = CountedStorageMap<
        _,
        Twox64Concat,
        SegmentIndex,
        subspace_core_primitives::segments::SegmentCommitment,
    >;

    /// Whether the segment headers inherent has been processed in this block (temporary value).
    ///
    /// This value is updated to `true` when processing `store_segment_headers` by a node.
    /// It is then cleared at the end of each block execution in the `on_finalize` hook.
    #[pallet::storage]
    pub(super) type DidProcessSegmentHeaders<T: Config> = StorageValue<_, bool, ValueQuery>;

    /// Storage of previous vote verification data, updated on each block during finalization.
    #[pallet::storage]
    pub(super) type ParentVoteVerificationData<T> = StorageValue<_, VoteVerificationData>;

    /// Parent block author information.
    #[pallet::storage]
    pub(super) type ParentBlockAuthorInfo<T> =
        StorageValue<_, (PublicKey, SectorIndex, PieceOffset, ScalarBytes, Slot)>;

    /// Enable rewards since specified block number.
    #[pallet::storage]
    pub(super) type EnableRewards<T: Config> = StorageValue<_, BlockNumberFor<T>>;

    /// Enable rewards when solution range is below this threshold.
    #[pallet::storage]
    pub(super) type EnableRewardsBelowSolutionRange<T: Config> = StorageValue<_, u64>;

    /// Block author information
    #[pallet::storage]
    pub(super) type CurrentBlockAuthorInfo<T: Config> = StorageValue<
        _,
        (
            PublicKey,
            SectorIndex,
            PieceOffset,
            ScalarBytes,
            Slot,
            Option<T::AccountId>,
        ),
    >;

    /// Voters in the parent block (set at the end of the block with current values).
    #[pallet::storage]
    pub(super) type ParentBlockVoters<T: Config> = StorageValue<
        _,
        BTreeMap<
            (PublicKey, SectorIndex, PieceOffset, ScalarBytes, Slot),
            (Option<T::AccountId>, RewardSignature),
        >,
        ValueQuery,
    >;

    /// Voters in the current block thus far
    #[pallet::storage]
    pub(super) type CurrentBlockVoters<T: Config> = StorageValue<
        _,
        BTreeMap<
            (PublicKey, SectorIndex, PieceOffset, ScalarBytes, Slot),
            (Option<T::AccountId>, RewardSignature),
        >,
    >;

    /// Number of iterations for proof of time per slot with optional scheduled update
    #[pallet::storage]
    pub(super) type PotSlotIterations<T> = StorageValue<_, PotSlotIterationsValue>;

    /// Entropy that needs to be injected into proof of time chain at specific slot associated with
    /// block number it came from.
    #[pallet::storage]
    pub(super) type PotEntropy<T: Config> =
        StorageValue<_, BTreeMap<BlockNumberFor<T>, PotEntropyValue>, ValueQuery>;

    /// The current block randomness, updated at block initialization. When the proof of time feature
    /// is enabled it derived from PoT otherwise PoR.
    #[pallet::storage]
    pub type BlockRandomness<T> = StorageValue<_, Randomness>;

    /// Allow block authoring by anyone or just root.
    #[pallet::storage]
    pub(super) type AllowAuthoringByAnyone<T> = StorageValue<_, bool, ValueQuery>;

    /// Root plot public key.
    ///
    /// Set just once to make sure no one else can author blocks until allowed for anyone.
    #[pallet::storage]
    #[pallet::getter(fn root_plot_public_key)]
    pub(super) type RootPlotPublicKey<T> = StorageValue<_, PublicKey>;

    /// PoC-2: number of history slots `H = ⌊φ · M⌋` (AIP-3 Section 5), set once. `None` means
    /// `H = M`: sectors have no data slots.
    #[pallet::storage]
    pub(super) type HistorySlots<T> = StorageValue<_, u16>;

    /// PoC-2: data segment registry (AIP-3 Section 4, AIP-6 Section 5.1).
    #[pallet::storage]
    pub(super) type DataSegments<T: Config> =
        StorageMap<_, Twox64Concat, DataSegmentIndex, DataSegmentInfo<BlockNumberFor<T>>>;

    /// PoC-2: index of the next data segment.
    #[pallet::storage]
    pub(super) type NextDataSegmentIndex<T> = StorageValue<_, DataSegmentIndex, ValueQuery>;

    /// PoC-2: every live-set version's root, length and creation block (AIP-3 Section 4).
    #[pallet::storage]
    pub(super) type LiveSetVersions<T: Config> =
        StorageMap<_, Twox64Concat, u32, LiveSetVersionInfo<BlockNumberFor<T>>>;

    /// PoC-2: live-set tree items of band 0 (16 leaf words), keyed by birth and position (AIP-3
    /// Section 4a, see `live_sum_tree`). Items of versions no longer kept are deleted.
    #[pallet::storage]
    pub(super) type LiveTreeLeafItems<T> = StorageMap<
        _,
        Twox64Concat,
        crate::live_sum_tree::LiveTreeItemKey,
        [subspace_core_primitives::data_slots::LiveSetWord;
            subspace_core_primitives::data_slots::LIVE_SET_GROUP],
    >;

    /// PoC-2: live-set tree items of bands 1 and up (16 nodes and their births), keyed by birth
    /// and position.
    #[pallet::storage]
    pub(super) type LiveTreeNodeItems<T> = StorageMap<
        _,
        Twox64Concat,
        crate::live_sum_tree::LiveTreeItemKey,
        crate::live_sum_tree::LiveTreeNodeItem,
    >;

    /// PoC-2: the tree of the next live-set version, as changes are applied.
    #[pallet::storage]
    pub(super) type LiveWorkingTree<T> =
        StorageValue<_, crate::live_sum_tree::LiveTreeRoot, ValueQuery>;

    /// PoC-2: items replaced in the working tree, by the last version that holds them; deleted
    /// once that version is no longer kept.
    #[pallet::storage]
    pub(super) type LiveTreeRetired<T> = StorageDoubleMap<
        _,
        Twox64Concat,
        u32,
        Twox64Concat,
        crate::live_sum_tree::LiveTreeItemKey,
        (),
    >;

    /// PoC-2: oldest live-set version whose tree items are kept; older versions keep only their
    /// root and length.
    #[pallet::storage]
    pub(super) type LiveTreeKeptFrom<T> = StorageValue<_, u32, ValueQuery>;

    /// PoC-2: versions before this one have had their retired items deleted.
    #[pallet::storage]
    pub(super) type LiveTreePruneCursor<T> = StorageValue<_, u32, ValueQuery>;

    /// PoC-2: queued changes to the live set, `(segment, counts)`, applied in order under a
    /// per-block budget of leaf updates (AIP-3 Section 4a). At most
    /// [`crate::live_sum_tree::MAX_QUEUED_LIVE_SET_CHANGES`]; same encoding as a `Vec`.
    #[pallet::storage]
    pub(super) type LiveSetChanges<T> = StorageValue<
        _,
        BoundedVec<
            (DataSegmentIndex, bool),
            ConstU32<{ crate::live_sum_tree::MAX_QUEUED_LIVE_SET_CHANGES }>,
        >,
        ValueQuery,
    >;

    /// PoC-2: latest live-set version (not necessarily active yet).
    #[pallet::storage]
    pub(super) type CurrentLiveSetVersion<T> = StorageValue<_, u32>;

    /// PoC-2: blobs (AIP-6 Section 2).
    #[pallet::storage]
    pub(super) type Blobs<T: Config> =
        StorageMap<_, Blake2_128Concat, BlobId, BlobInfo<T::AccountId, BlockNumberFor<T>>>;

    /// PoC-2: blobs whose `AtHeight` predicate fires at a height (AIP-3 Section 2), by height and
    /// position of registration: one entry each, so that no height's list is read or written
    /// whole. Fired from `SoftExpiryCursor` under a per-block budget.
    #[pallet::storage]
    pub(super) type SoftExpiryAt<T> =
        StorageDoubleMap<_, Twox64Concat, u64, Twox64Concat, u64, BlobId>;

    /// PoC-2: number of blobs registered in `SoftExpiryAt` at a height.
    #[pallet::storage]
    pub(super) type SoftExpiryCount<T> = StorageMap<_, Twox64Concat, u64, u64, ValueQuery>;

    /// PoC-2: next `(height, position)` of `SoftExpiryAt` to fire; never after the next block.
    #[pallet::storage]
    pub(super) type SoftExpiryCursor<T> = StorageValue<_, (u64, u64), ValueQuery>;

    /// PoC-2: the blob whose `AtHeight` release `on_initialize` is part way through, as
    /// `(blob, next, end)`: its data segments `next..end` are still to soft-expire. A release
    /// spans blocks under the per-block budget; the blob is `released` from its first block and
    /// `BlobReleased` is deposited with its last segment.
    #[pallet::storage]
    pub(super) type SoftReleaseInProgress<T> =
        StorageValue<_, (BlobId, DataSegmentIndex, DataSegmentIndex), OptionQuery>;

    /// PoC-2: soft-expired data segments with the block from which they may hard-expire, first
    /// in, first out (AIP-3 Section 4), by position in the queue; see `HardExpiryQueueBounds`.
    #[pallet::storage]
    pub(super) type HardExpiryQueue<T: Config> =
        StorageMap<_, Twox64Concat, u64, (DataSegmentIndex, BlockNumberFor<T>)>;

    /// PoC-2: `(head, tail)` of `HardExpiryQueue`: its entries are at positions `head..tail`.
    #[pallet::storage]
    pub(super) type HardExpiryQueueBounds<T> = StorageValue<_, (u64, u64), ValueQuery>;

    /// PoC-2: `(allowance, cutoff)`: hard expiries the current era may still do, of segments
    /// eligible by `cutoff`, its boundary. Its rate-limit budget, set at the boundary and spent
    /// over the era's blocks under a per-block cap (AIP-3 Section 4).
    #[pallet::storage]
    pub(super) type HardExpiryAllowance<T: Config> =
        StorageValue<_, (u64, BlockNumberFor<T>), ValueQuery>;

    /// PoC-2: number of data segments that count for solutions (`Live`, `Plotted`,
    /// `SoftExpired`), for the hard-expiry rate limit.
    #[pallet::storage]
    pub(super) type CountingDataSegments<T> = StorageValue<_, u64, ValueQuery>;

    /// PoC-2: verified data-slot solutions (blocks and votes) per live-set version, for the
    /// expected hits of AIP-6 Section 5.4.
    #[pallet::storage]
    pub(super) type DataSlotSolutionsPerVersion<T> =
        StorageMap<_, Twox64Concat, u32, u64, ValueQuery>;

    /// PoC-2: the data-slot witness of this block's own solution and its piece's position in the
    /// segment, counted for `Plotted` in `on_finalize` only if the block author's reward was not
    /// revoked for equivocation.
    #[pallet::storage]
    pub(super) type PendingBlockDataSlotHit<T> =
        StorageValue<_, (DataSlotWitness, u16), OptionQuery>;

    /// PoC-2: data-slot witnesses of this block's votes and their pieces' positions in their
    /// segments, one per solution, counted for `Plotted`
    /// in `on_finalize` only if the voter's reward was not revoked for equivocation. Votes that
    /// re-sign the same solution, or repeat the block's own solution, therefore add no hits: the
    /// same rule as rewards (AIP-6 Section 5.4).
    #[pallet::storage]
    pub(super) type PendingDataSlotHits<T> = StorageValue<
        _,
        BTreeMap<(PublicKey, SectorIndex, PieceOffset, ScalarBytes, Slot), (DataSlotWitness, u16)>,
        ValueQuery,
    >;

    // PoC-2 storage tickets (AIP-6 §5.4): storage begin
    /// PoC-2: ticket slots, the slots of this chain's blocks, with the PoT output the block's
    /// pre-digest carried and the block number; kept `W_t` eras of blocks (one entry a block).
    #[pallet::storage]
    pub(super) type TicketSlots<T: Config> =
        StorageMap<_, Twox64Concat, Slot, crate::tickets::TicketSlotInfo<BlockNumberFor<T>>>;

    /// PoC-2: the slot of each block in `TicketSlots`, to prune it.
    #[pallet::storage]
    pub(super) type TicketSlotOfBlock<T: Config> =
        StorageMap<_, Twox64Concat, BlockNumberFor<T>, Slot>;

    /// PoC-2: ticket parameters per era, kept `W_t + 2` eras.
    #[pallet::storage]
    pub(super) type TicketEras<T: Config> =
        StorageMap<_, Twox64Concat, u32, crate::tickets::TicketEraInfo<BlockNumberFor<T>>>;

    /// PoC-2: identifiers of counted tickets and consensus solutions, by the era of their slot's
    /// block; deleted once tickets of that era can no longer be included.
    #[pallet::storage]
    pub(super) type TicketIds<T> =
        StorageDoubleMap<_, Twox64Concat, u32, Blake2_128Concat, crate::tickets::TicketId, ()>;

    /// PoC-2: eras below this one have had their ticket identifiers deleted.
    #[pallet::storage]
    pub(super) type TicketIdsPrunedTo<T> = StorageValue<_, u32, ValueQuery>;

    /// PoC-2: tickets included in this block (at most `T_blk`).
    #[pallet::storage]
    pub(super) type TicketsInBlock<T> = StorageValue<_, u32, ValueQuery>;

    /// PoC-2: Fenwick tree over live-set versions of `Σ w / |live_v|` (Q64.64) over consensus
    /// data-slot solutions, for `μ_tickets` (AIP-6 Section 5.4.2).
    #[pallet::storage]
    pub(super) type TicketWeightTree<T> = StorageMap<_, Twox64Concat, u32, u128, ValueQuery>;

    /// PoC-2: sum of every entry of `TicketWeightTree`.
    #[pallet::storage]
    pub(super) type TicketWeightTotal<T> = StorageValue<_, u128, ValueQuery>;

    /// PoC-2: `Σ q_t` over every block (Q64.64), for `R̄_b` (AIP-6 Section 5.4.2).
    #[pallet::storage]
    pub(super) type CumulativeTicketRate<T> = StorageValue<_, u128, ValueQuery>;

    /// PoC-2: ticket counting per blob, from the time it becomes `Live`.
    #[pallet::storage]
    pub(super) type BlobTickets<T: Config> =
        StorageMap<_, Blake2_128Concat, BlobId, crate::tickets::BlobTicketState<BlockNumberFor<T>>>;

    /// PoC-2: tickets per data segment, until its blob is `Recoverable`.
    #[pallet::storage]
    pub(super) type SegmentTickets<T> =
        StorageMap<_, Twox64Concat, DataSegmentIndex, u32, ValueQuery>;

    /// PoC-2: piece positions of a data segment that its tickets cover, one bit per position
    /// (bit `p % 8` of byte `p / 8`), until its blob is `Recoverable`. `Recoverable` needs
    /// [`crate::tickets::MIN_SEGMENT_POSITIONS`] of them for every segment.
    #[pallet::storage]
    pub(super) type SegmentTicketPositions<T> =
        StorageMap<_, Twox64Concat, DataSegmentIndex, [u8; 32], ValueQuery>;

    /// PoC-2: blobs queued for a test (AIP-6 Section 5.7), by position.
    #[pallet::storage]
    pub(super) type TicketTestQueue<T> = StorageMap<_, Twox64Concat, u64, BlobId>;

    /// PoC-2: `(head, released, tail)` of `TicketTestQueue`: entries before `released` were queued
    /// before the last era boundary and may be tested.
    #[pallet::storage]
    pub(super) type TicketTestQueueBounds<T> = StorageValue<_, (u64, u64, u64), ValueQuery>;

    /// PoC-2: blobs that passed a rule, `(blob, target status, whether it was Live)`, by position;
    /// their segments move a few hundred per block.
    #[pallet::storage]
    pub(super) type TicketPromotions<T> =
        StorageMap<_, Twox64Concat, u64, (BlobId, DataSegmentStatus, bool)>;

    /// PoC-2: `(head, tail, next segment of the head entry)` of `TicketPromotions`.
    #[pallet::storage]
    pub(super) type TicketPromotionBounds<T> = StorageValue<_, (u64, u64, u32), ValueQuery>;

    /// PoC-2: `CumulativeTicketRate` before the first block at which each live-set version was
    /// active for verification: the start of `Σ q_t` for `R̄_b` of blobs it first lists (AIP-6
    /// Section 5.4.2). One entry per version that became active.
    #[pallet::storage]
    pub(super) type TicketRateAtActivation<T> = StorageMap<_, Twox64Concat, u32, u128>;
    // PoC-2 storage tickets (AIP-6 §5.4): storage end

    // PoC-2 plotting-rate estimator (AIP-6 §6): storage begin
    /// PoC-2: the complete eras of the plotting-rate window (at most `K_R`), written at era ends.
    #[pallet::storage]
    pub(super) type PlottingRateWindow<T> =
        StorageValue<_, crate::plotting_rate::PlottingRateWindow, ValueQuery>;

    /// PoC-2: the era being accumulated for the plotting-rate window, and when the current
    /// history size was reached. `None` until the first block finalized with the estimator.
    #[pallet::storage]
    pub(super) type PlottingRateEra<T> =
        StorageValue<_, crate::plotting_rate::EraAccumulator, OptionQuery>;

    /// PoC-2: this block's votes with their `history_size`, counted for the plotting rate in
    /// `on_finalize` only if the voter's reward was not revoked for equivocation.
    #[pallet::storage]
    pub(super) type PlottingRatePendingVotes<T> = StorageValue<
        _,
        BTreeMap<(PublicKey, SectorIndex, PieceOffset, ScalarBytes, Slot), u64>,
        ValueQuery,
    >;
    // PoC-2 plotting-rate estimator (AIP-6 §6): storage end

    #[pallet::hooks]
    impl<T: Config> Hooks<BlockNumberFor<T>> for Pallet<T> {
        fn on_initialize(block_number: BlockNumberFor<T>) -> Weight {
            // PoC-2: the weight of PoC-2's work, counted from what it did; the rest of the
            // pallet's per-block work is charged nothing, as before PoC-2. PoC-2's mandatory work
            // shares one per-block budget, spent in priority order: ticket work and expiry (in
            // `do_initialize`), then live-set changes and pruning; each part resumes from its
            // queue or cursor in the next block (see `OnInitializeBudget`)
            let mut budget = crate::data_segments::OnInitializeBudget::for_block::<T>();
            let mut weight = Self::do_initialize(block_number, &mut budget);
            // PoC-2: apply queued live-set changes, up to B_live leaves within what remains of
            // the budget (AIP-3 Section 4a)
            weight.saturating_accrue(Self::process_live_set_changes_within(
                crate::live_sum_tree::LIVE_SET_LEAF_UPDATES_PER_BLOCK,
                crate::live_sum_tree::LIVE_SET_CHANGES_PER_BLOCK,
                &mut budget,
            ));
            // PoC-2: delete tree items of versions no longer kept
            weight.saturating_accrue(Self::prune_live_set_trees_within(
                crate::live_sum_tree::LIVE_SET_ITEM_DELETIONS_PER_BLOCK,
                &mut budget,
            ));
            // PoC-2: this block's own data-slot hit, counted in `on_finalize`
            if let Some((witness, _position)) = PendingBlockDataSlotHit::<T>::get() {
                weight.saturating_accrue(Self::data_slot_hit_weight(&witness));
            }
            // PoC-2 plotting-rate estimator (AIP-6 §6): counting in `on_finalize`
            weight.saturating_accrue(Self::plotting_rate_weight());
            weight
        }

        fn on_finalize(block_number: BlockNumberFor<T>) {
            Self::do_finalize(block_number)
        }
    }

    #[pallet::call]
    impl<T: Config> Pallet<T> {
        /// Submit new segment header to the blockchain. This is an inherent extrinsic and part of
        /// the Subspace consensus logic.
        #[pallet::call_index(0)]
        #[pallet::weight((< T as Config >::WeightInfo::store_segment_headers(segment_headers.len() as u32), DispatchClass::Mandatory))]
        pub fn store_segment_headers(
            origin: OriginFor<T>,
            segment_headers: Vec<SegmentHeader>,
        ) -> DispatchResult {
            ensure_none(origin)?;
            Self::do_store_segment_headers(segment_headers)
        }

        /// Enable solution range adjustment after every era.
        /// Note: No effect on the solution range for the current era
        #[pallet::call_index(1)]
        #[pallet::weight(< T as Config >::WeightInfo::enable_solution_range_adjustment())]
        pub fn enable_solution_range_adjustment(
            origin: OriginFor<T>,
            solution_range_override: Option<u64>,
            voting_solution_range_override: Option<u64>,
        ) -> DispatchResult {
            ensure_root(origin)?;

            Self::do_enable_solution_range_adjustment(
                solution_range_override,
                voting_solution_range_override,
            )?;

            frame_system::Pallet::<T>::deposit_log(
                DigestItem::enable_solution_range_adjustment_and_override(solution_range_override),
            );

            Ok(())
        }

        /// Farmer vote, currently only used for extra rewards to farmers.
        #[pallet::call_index(2)]
        // PoC-2: with its share of the plotting-rate estimator's counting in `on_finalize`
        #[pallet::weight((< T as Config >::WeightInfo::vote().saturating_add(Pallet::<T>::plotting_rate_vote_weight()), DispatchClass::Operational))]
        // Suppression because the custom syntax will also generate an enum and we need enum to have
        // boxed value.
        #[allow(clippy::boxed_local)]
        pub fn vote(
            origin: OriginFor<T>,
            signed_vote: Box<SignedVote<BlockNumberFor<T>, T::Hash, T::AccountId>>,
        ) -> DispatchResult {
            T::SubspaceOrigin::ensure_origin(origin)?;

            Self::do_vote(*signed_vote)
        }

        /// Enable rewards for blocks and votes at specified block height.
        #[pallet::call_index(3)]
        #[pallet::weight(< T as Config >::WeightInfo::enable_rewards_at())]
        pub fn enable_rewards_at(
            origin: OriginFor<T>,
            enable_rewards_at: EnableRewardsAt<BlockNumberFor<T>>,
        ) -> DispatchResult {
            ensure_root(origin)?;

            Self::do_enable_rewards_at(enable_rewards_at)
        }

        /// Enable storage access for all users.
        #[pallet::call_index(4)]
        #[pallet::weight(< T as Config >::WeightInfo::enable_authoring_by_anyone())]
        pub fn enable_authoring_by_anyone(origin: OriginFor<T>) -> DispatchResult {
            ensure_root(origin)?;

            AllowAuthoringByAnyone::<T>::put(true);
            RootPlotPublicKey::<T>::take();
            // Deposit root plot public key update such that light client can validate blocks later.
            frame_system::Pallet::<T>::deposit_log(DigestItem::root_plot_public_key_update(None));

            Ok(())
        }

        /// Update proof of time slot iterations
        #[pallet::call_index(5)]
        #[pallet::weight(< T as Config >::WeightInfo::set_pot_slot_iterations())]
        pub fn set_pot_slot_iterations(
            origin: OriginFor<T>,
            slot_iterations: NonZeroU32,
        ) -> DispatchResult {
            ensure_root(origin)?;

            if !slot_iterations
                .get()
                .is_multiple_of(u32::from(PotCheckpoints::NUM_CHECKPOINTS.get() * 2))
            {
                return Err(Error::<T>::NotMultipleOfCheckpoints.into());
            }

            let mut pot_slot_iterations =
                PotSlotIterations::<T>::get().expect("Always initialized during genesis; qed");

            if pot_slot_iterations.slot_iterations >= slot_iterations {
                return Err(Error::<T>::PotSlotIterationsMustIncrease.into());
            }

            // Can't update if already scheduled since it will cause verification issues
            if let Some(pot_slot_iterations_update_value) = pot_slot_iterations.update
                && pot_slot_iterations_update_value.target_slot.is_some()
            {
                return Err(Error::<T>::PotSlotIterationsUpdateAlreadyScheduled.into());
            }

            pot_slot_iterations.update.replace(PotSlotIterationsUpdate {
                // Slot will be known later when next entropy injection takes place
                target_slot: None,
                slot_iterations,
            });

            PotSlotIterations::<T>::put(pot_slot_iterations);

            Ok(())
        }

        /// PoC-2: set the number of history slots `H = ⌊φ · M⌋` (AIP-3 Section 5), once.
        #[pallet::call_index(6)]
        #[pallet::weight(T::DbWeight::get().reads_writes(1, 1))]
        pub fn set_history_slots(origin: OriginFor<T>, history_slots: u16) -> DispatchResult {
            ensure_root(origin)?;
            Self::do_set_history_slots(history_slots)
        }

        /// PoC-2: register a `Pending` data segment (blob extrinsics create them too).
        #[pallet::call_index(7)]
        #[pallet::weight(T::DbWeight::get().reads_writes(1, 2))]
        pub fn register_data_segment(
            origin: OriginFor<T>,
            commitment: subspace_core_primitives::segments::SegmentCommitment,
        ) -> DispatchResult {
            ensure_root(origin)?;
            Self::do_register_data_segment(commitment, None);
            Ok(())
        }

        /// PoC-2: confirm a data segment's availability, `Pending → Live`, in place of the
        /// attestation of AIP-6 Section 5.2.
        #[pallet::call_index(8)]
        #[pallet::weight(T::DbWeight::get().reads_writes(2, 2))]
        pub fn set_data_segment_live(
            origin: OriginFor<T>,
            index: DataSegmentIndex,
        ) -> DispatchResult {
            ensure_root(origin)?;
            Self::do_set_data_segment_status(index, DataSegmentStatus::Live)
        }

        /// PoC-2: create the next live-set version from the data segments that count. Declares
        /// its worst case and refunds down to the work it did.
        #[pallet::call_index(9)]
        #[pallet::weight(crate::data_segments::advance_live_set_version_weight_bound::<T>())]
        pub fn advance_live_set_version(origin: OriginFor<T>) -> DispatchResultWithPostInfo {
            ensure_root(origin)?;
            let (_version, weight) = Self::do_advance_live_set_version()?;
            Ok(Some(weight).into())
        }

        /// PoC-2: move a data segment's status forward by hand (`Dropped`, `Plotted`, `Demoted`,
        /// soft and hard expiry), for tests and measurements.
        #[pallet::call_index(10)]
        #[pallet::weight(T::DbWeight::get().reads_writes(2, 2))]
        pub fn force_data_segment_status(
            origin: OriginFor<T>,
            index: DataSegmentIndex,
            status: DataSegmentStatus,
        ) -> DispatchResult {
            ensure_root(origin)?;
            Self::do_set_data_segment_status(index, status)
        }

        /// PoC-2: open a blob (AIP-6 Section 2). Fees and quota (AIP-6 Sections 6 and 7) are not
        /// part of the PoC.
        #[pallet::call_index(11)]
        #[pallet::weight(T::DbWeight::get().reads_writes(1, 1))]
        #[allow(clippy::too_many_arguments)]
        pub fn open_blob(
            origin: OriginFor<T>,
            blob_id: BlobId,
            retention: RetentionPredicate,
            object: [u8; 32],
            owner_refund: T::AccountId,
            segments: u32,
            length: u64,
            availability_stage: u8,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            Self::do_open_blob(
                who,
                blob_id,
                retention,
                object,
                owner_refund,
                segments,
                length,
                availability_stage,
            )
        }

        /// PoC-2: the 128 source record commitments of one segment of an open blob. The chain
        /// derives the segment's commitment from them (AIP-6 Section 3).
        #[pallet::call_index(12)]
        #[pallet::weight(< T as Config >::WeightInfo::add_records())]
        pub fn add_records(
            origin: OriginFor<T>,
            blob_id: BlobId,
            segment: u32,
            record_commitments: Vec<subspace_core_primitives::pieces::RecordCommitment>,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            Self::do_add_records(who, blob_id, segment, record_commitments)
        }

        /// PoC-2: close a blob whose segments all have their commitments; its data segments are
        /// registered as `Pending`.
        #[pallet::call_index(13)]
        // Declares the largest blob, refunds down to the blob's segments
        #[pallet::weight(< T as Config >::WeightInfo::close_blob(T::MaxBlobSegments::get()))]
        pub fn close_blob(origin: OriginFor<T>, blob_id: BlobId) -> DispatchResultWithPostInfo {
            let who = ensure_signed(origin)?;
            let segments = Self::blob_segments(&blob_id);
            Self::do_close_blob(who, blob_id)?;
            Ok(Some(T::WeightInfo::close_blob(segments)).into())
        }

        /// PoC-2: confirm a closed blob's availability, setting all its data segments `Live`, in
        /// place of the attestation of AIP-6 Section 5.2.
        #[pallet::call_index(14)]
        // Declares the largest blob, refunds down to the blob's segments
        #[pallet::weight(< T as Config >::WeightInfo::set_blob_live(T::MaxBlobSegments::get()))]
        pub fn set_blob_live(origin: OriginFor<T>, blob_id: BlobId) -> DispatchResultWithPostInfo {
            ensure_root(origin)?;
            let segments = Self::blob_segments(&blob_id);
            Self::do_set_blob_live(blob_id)?;
            Ok(Some(T::WeightInfo::set_blob_live(segments)).into())
        }

        /// PoC-2: remove a blob that was not closed within `T_open`. Anyone may call it.
        #[pallet::call_index(15)]
        #[pallet::weight(T::DbWeight::get().reads_writes(1, 1))]
        pub fn drop_expired_blob(origin: OriginFor<T>, blob_id: BlobId) -> DispatchResult {
            ensure_signed(origin)?;
            Self::do_drop_expired_blob(blob_id)
        }

        /// PoC-2: release a blob whose predicate is `OnRelease` by its owner (source 0): soft
        /// expiry now, hard expiry after the grace period and through the rate limiter.
        #[pallet::call_index(16)]
        // Declares the largest blob, refunds down to the blob's segments
        #[pallet::weight(< T as Config >::WeightInfo::release_blob(T::MaxBlobSegments::get()))]
        pub fn release_blob(origin: OriginFor<T>, blob_id: BlobId) -> DispatchResultWithPostInfo {
            let who = ensure_signed(origin)?;
            let segments = Self::blob_segments(&blob_id);
            Self::do_release_blob(who, blob_id)?;
            Ok(Some(T::WeightInfo::release_blob(segments)).into())
        }

        /// PoC-2: a storage ticket (AIP-6 Section 5.4.4, stage E1), verified by
        /// `SubspaceExtension` like a vote; counted here.
        #[pallet::call_index(17)]
        #[pallet::weight((crate::tickets::submit_ticket_weight::<T>(), DispatchClass::Operational))]
        #[allow(clippy::boxed_local)]
        pub fn ticket(
            origin: OriginFor<T>,
            signed_ticket: Box<sp_consensus_subspace::SignedTicket<T::AccountId>>,
        ) -> DispatchResult {
            T::SubspaceOrigin::ensure_origin(origin)?;
            Self::do_submit_ticket(*signed_ticket)
        }

        /// AIP-8, Section 2 (a runtime upgrade on a live chain; a root call here): segments from
        /// `from` on get V1 headers with a hash root. Can be changed until the cutover happens.
        #[pallet::call_index(18)]
        #[pallet::weight(T::DbWeight::get().reads_writes(1, 1))]
        pub fn set_segment_roots_from(origin: OriginFor<T>, from: SegmentIndex) -> DispatchResult {
            ensure_root(origin)?;
            ensure!(
                !SegmentRootsCutover::<T>::exists(),
                Error::<T>::SegmentRootsAlreadyActive
            );
            SegmentRootsFrom::<T>::put(from);
            Self::deposit_event(Event::SegmentRootsEnabled { from });
            Ok(())
        }

        /// AIP-8, Section 3, step 3 (a runtime upgrade with a migration on a live chain; a root
        /// call here): record the recomputed roots of segments `0 … S_c − 1`. `digest` is what
        /// the recomputing parties agreed on; the roots must hash to it.
        #[pallet::call_index(19)]
        #[pallet::weight(T::DbWeight::get().reads_writes(3, (roots.len() as u64).saturating_add(1)))]
        pub fn set_legacy_segment_roots(
            origin: OriginFor<T>,
            roots: Vec<Blake3Hash>,
            digest: Blake3Hash,
        ) -> DispatchResult {
            ensure_root(origin)?;
            let cutover =
                SegmentRootsCutover::<T>::get().ok_or(Error::<T>::NoSegmentRootsCutover)?;
            ensure!(
                !LegacySegmentRootsDigest::<T>::exists(),
                Error::<T>::LegacySegmentRootsAlreadyRecorded
            );
            ensure!(
                roots.len() as u64 == u64::from(cutover),
                Error::<T>::WrongLegacySegmentRootsCount
            );
            ensure!(
                subspace_core_primitives::segments::legacy_segment_roots_digest(&roots) == digest,
                Error::<T>::WrongLegacySegmentRootsDigest
            );
            for (index, root) in roots.iter().enumerate() {
                SegmentRoot::<T>::insert(SegmentIndex::from(index as u64), root);
            }
            LegacySegmentRootsDigest::<T>::put(digest);
            Self::deposit_event(Event::LegacySegmentRootsRecorded {
                count: roots.len() as u64,
                digest,
            });
            Ok(())
        }
    }

    #[pallet::inherent]
    impl<T: Config> ProvideInherent for Pallet<T> {
        type Call = Call<T>;
        type Error = InherentError;
        const INHERENT_IDENTIFIER: InherentIdentifier = INHERENT_IDENTIFIER;

        fn create_inherent(data: &InherentData) -> Option<Self::Call> {
            let inherent_data = data
                .get_data::<InherentType>(&INHERENT_IDENTIFIER)
                .expect("Subspace inherent data not correctly encoded")
                .expect("Subspace inherent data must be provided");

            let segment_headers = inherent_data.segment_headers;
            if segment_headers.is_empty() {
                None
            } else {
                Some(Call::store_segment_headers { segment_headers })
            }
        }

        fn is_inherent_required(data: &InherentData) -> Result<Option<Self::Error>, Self::Error> {
            let inherent_data = data
                .get_data::<InherentType>(&INHERENT_IDENTIFIER)
                .expect("Subspace inherent data not correctly encoded")
                .expect("Subspace inherent data must be provided");

            Ok(if inherent_data.segment_headers.is_empty() {
                None
            } else {
                Some(InherentError::MissingSegmentHeadersList)
            })
        }

        fn check_inherent(call: &Self::Call, data: &InherentData) -> Result<(), Self::Error> {
            if let Call::store_segment_headers { segment_headers } = call {
                let inherent_data = data
                    .get_data::<InherentType>(&INHERENT_IDENTIFIER)
                    .expect("Subspace inherent data not correctly encoded")
                    .expect("Subspace inherent data must be provided");

                if segment_headers != &inherent_data.segment_headers {
                    return Err(InherentError::IncorrectSegmentHeadersList {
                        expected: inherent_data.segment_headers,
                        actual: segment_headers.clone(),
                    });
                }
            }

            Ok(())
        }

        fn is_inherent(call: &Self::Call) -> bool {
            matches!(call, Call::store_segment_headers { .. })
        }
    }

    // Must stay exactly this form: frame-support-procedural keys on it to suppress its deprecation shim.
    #[allow(deprecated)]
    #[pallet::validate_unsigned]
    impl<T: Config> ValidateUnsigned for Pallet<T> {
        type Call = Call<T>;
        fn validate_unsigned(source: TransactionSource, call: &Self::Call) -> TransactionValidity {
            match call {
                Call::store_segment_headers { segment_headers } => {
                    Self::validate_segment_header(source, segment_headers)
                }
                _ => InvalidTransaction::Call.into(),
            }
        }

        fn pre_dispatch(call: &Self::Call) -> Result<(), TransactionValidityError> {
            match call {
                Call::store_segment_headers { segment_headers } => {
                    Self::pre_dispatch_segment_header(segment_headers)
                }
                _ => Err(InvalidTransaction::Call.into()),
            }
        }
    }
}

impl<T: Config> Pallet<T> {
    /// Hash of the latest archived segment header, if any.
    pub fn latest_segment_header_hash() -> Option<subspace_core_primitives::hashes::Blake3Hash> {
        LatestSegmentHeaderHash::<T>::get()
    }

    /// Total number of pieces in the blockchain
    pub fn history_size() -> HistorySize {
        // Chain starts with one segment plotted, even if it is not recorded in the runtime yet
        let number_of_segments = u64::from(SegmentCommitment::<T>::count()).max(1);
        HistorySize::from(NonZeroU64::new(number_of_segments).expect("Not zero; qed"))
    }

    /// Determine whether an era change should take place at this block.
    /// Assumes that initialization has already taken place.
    fn should_era_change(block_number: BlockNumberFor<T>) -> bool {
        block_number % T::EraDuration::get() == Zero::zero()
    }

    /// DANGEROUS: Enact era change. Should be done on every block where `should_era_change` has
    /// returned `true`, and the caller is the only caller of this function.
    ///
    /// This will update solution range used in consensus.
    fn enact_era_change() {
        let slot_probability = T::SlotProbability::get();

        let current_slot = Self::current_slot();

        SolutionRanges::<T>::mutate(|solution_ranges| {
            let next_solution_range;
            let next_voting_solution_range;
            // Check if the solution range should be adjusted for next era.
            if !ShouldAdjustSolutionRange::<T>::get() {
                next_solution_range = solution_ranges.current;
                next_voting_solution_range = solution_ranges.current;
            } else if let Some(solution_range_override) = NextSolutionRangeOverride::<T>::take() {
                next_solution_range = solution_range_override.solution_range;
                next_voting_solution_range = solution_range_override.voting_solution_range;
            } else {
                next_solution_range = derive_next_solution_range(
                    // If Era start slot is not found it means we have just finished the first era
                    u64::from(EraStartSlot::<T>::get().unwrap_or_default()),
                    u64::from(current_slot),
                    slot_probability,
                    solution_ranges.current,
                    T::EraDuration::get()
                        .try_into()
                        .unwrap_or_else(|_| panic!("Era duration is always within u64; qed")),
                );

                next_voting_solution_range = next_solution_range
                    .saturating_mul(u64::from(T::ExpectedVotesPerBlock::get()) + 1);
            };
            solution_ranges.next.replace(next_solution_range);
            solution_ranges
                .voting_next
                .replace(next_voting_solution_range);

            if let Some(solution_range_for_rewards) = EnableRewardsBelowSolutionRange::<T>::get()
                && next_solution_range <= solution_range_for_rewards
            {
                EnableRewardsBelowSolutionRange::<T>::take();

                let next_block_number =
                    frame_system::Pallet::<T>::current_block_number() + One::one();
                EnableRewards::<T>::put(next_block_number);
            }
        });

        EraStartSlot::<T>::put(current_slot);
    }

    /// Returns the weight of PoC-2's work in it (ticket work, then expiry, within `budget`); the
    /// rest is charged nothing, as before.
    fn do_initialize(
        block_number: BlockNumberFor<T>,
        budget: &mut crate::data_segments::OnInitializeBudget,
    ) -> Weight {
        let pre_digest = frame_system::Pallet::<T>::digest()
            .logs
            .iter()
            .find_map(|s| s.as_subspace_pre_digest::<T::AccountId>())
            .expect("Block must always have pre-digest");
        let current_slot = pre_digest.slot();

        BlockSlots::<T>::mutate(|block_slots| {
            if let Some(to_remove) = block_number.checked_sub(&T::BlockSlotCount::get().into()) {
                block_slots.remove(&to_remove);
            }
            block_slots
                .try_insert(block_number, current_slot)
                .expect("one entry just removed before inserting; qed");
        });

        {
            // Remove old value
            CurrentBlockAuthorInfo::<T>::take();
            let farmer_public_key = pre_digest.solution().public_key;

            // Optional restriction for block authoring to the root user
            if !AllowAuthoringByAnyone::<T>::get() {
                RootPlotPublicKey::<T>::mutate(|maybe_root_plot_public_key| {
                    if let Some(root_plot_public_key) = maybe_root_plot_public_key {
                        if root_plot_public_key != &farmer_public_key {
                            panic!("Client bug, authoring must be only done by the root user");
                        }
                    } else {
                        maybe_root_plot_public_key.replace(farmer_public_key);
                        // Deposit root plot public key update such that light client can validate
                        // blocks later.
                        frame_system::Pallet::<T>::deposit_log(
                            DigestItem::root_plot_public_key_update(Some(farmer_public_key)),
                        );
                    }
                });
            }

            let key = (
                farmer_public_key,
                pre_digest.solution().sector_index,
                pre_digest.solution().piece_offset,
                pre_digest.solution().chunk,
                current_slot,
            );
            if !ParentBlockVoters::<T>::get().contains_key(&key) {
                let (public_key, sector_index, piece_offset, chunk, slot) = key;

                CurrentBlockAuthorInfo::<T>::put((
                    public_key,
                    sector_index,
                    piece_offset,
                    chunk,
                    slot,
                    Some(pre_digest.solution().reward_address.clone()),
                ));
            }
        }
        CurrentBlockVoters::<T>::put(BTreeMap::<
            (PublicKey, SectorIndex, PieceOffset, ScalarBytes, Slot),
            (Option<T::AccountId>, RewardSignature),
        >::default());

        // PoC-2: the block's data-slot solution (verified in block import) is counted for
        // `Plotted` in `on_finalize`, once votes of this block had their chance to reveal an
        // equivocation (AIP-6 Section 5.4)
        PendingDataSlotHits::<T>::kill();
        match &pre_digest.solution().data_slot {
            Some(witness) => PendingBlockDataSlotHit::<T>::put((
                witness.clone(),
                crate::tickets::data_slot_position(pre_digest.solution()),
            )),
            None => PendingBlockDataSlotHit::<T>::kill(),
        }
        // `PendingDataSlotHits` and `PendingBlockDataSlotHit` here, and both taken in
        // `on_finalize`
        let poc2_weight = T::DbWeight::get().reads_writes(2, 4);
        // PoC-2: whether this block starts an era, for hard expiry below (a function of the
        // block number only)
        let era_change = Self::should_era_change(block_number);

        // If solution range was updated in previous block, set it as current.
        if let sp_consensus_subspace::SolutionRanges {
            next: Some(next),
            voting_next: Some(voting_next),
            ..
        } = SolutionRanges::<T>::get()
        {
            SolutionRanges::<T>::put(sp_consensus_subspace::SolutionRanges {
                current: next,
                next: None,
                voting_current: voting_next,
                voting_next: None,
            });
        }

        let block_randomness = pre_digest
            .pot_info()
            .proof_of_time()
            .derive_global_randomness();

        // Update the block randomness.
        BlockRandomness::<T>::put(block_randomness);

        // Deposit solution range data such that light client can validate blocks later.
        frame_system::Pallet::<T>::deposit_log(DigestItem::solution_range(
            SolutionRanges::<T>::get().current,
        ));

        // Enact era change, if necessary.
        T::EraChangeTrigger::trigger::<T>(block_number);

        {
            let mut pot_slot_iterations =
                PotSlotIterations::<T>::get().expect("Always initialized during genesis; qed");
            // This is what we had after previous block
            frame_system::Pallet::<T>::deposit_log(DigestItem::pot_slot_iterations(
                pot_slot_iterations.slot_iterations,
            ));

            // Check PoT slot iterations update and apply it if it is time to do so, while also
            // removing corresponding storage item
            if let Some(update) = pot_slot_iterations.update
                && let Some(target_slot) = update.target_slot
                && target_slot <= current_slot
            {
                debug!(
                    "Applying PoT slots update, changing to {} at block #{:?}",
                    update.slot_iterations, block_number
                );
                pot_slot_iterations = PotSlotIterationsValue {
                    slot_iterations: update.slot_iterations,
                    update: None,
                };
                PotSlotIterations::<T>::put(pot_slot_iterations);
            }
            let pot_entropy_injection_interval = T::PotEntropyInjectionInterval::get();
            let pot_entropy_injection_delay = T::PotEntropyInjectionDelay::get();

            let mut entropy = PotEntropy::<T>::get();
            let lookback_in_blocks = pot_entropy_injection_interval
                * BlockNumberFor::<T>::from(T::PotEntropyInjectionLookbackDepth::get());
            let last_entropy_injection_block =
                block_number / pot_entropy_injection_interval * pot_entropy_injection_interval;
            let maybe_entropy_source_block_number =
                last_entropy_injection_block.checked_sub(&lookback_in_blocks);

            if (block_number % pot_entropy_injection_interval).is_zero() {
                let current_block_entropy = derive_pot_entropy(
                    &pre_digest.solution().chunk,
                    pre_digest.pot_info().proof_of_time(),
                );
                // Collect entropy every `T::PotEntropyInjectionInterval` blocks
                entropy.insert(
                    block_number,
                    PotEntropyValue {
                        target_slot: None,
                        entropy: current_block_entropy,
                    },
                );

                // Update target slot for entropy injection once we know it
                if let Some(entropy_source_block_number) = maybe_entropy_source_block_number
                    && let Some(entropy_value) = entropy.get_mut(&entropy_source_block_number)
                {
                    let target_slot = pre_digest
                        .slot()
                        .saturating_add(pot_entropy_injection_delay);
                    debug!("Pot entropy injection will happen at slot {target_slot:?}",);
                    entropy_value.target_slot.replace(target_slot);

                    // Schedule PoT slot iterations update at the same slot as entropy
                    if let Some(update) = &mut pot_slot_iterations.update
                        && update.target_slot.is_none()
                    {
                        debug!("Scheduling PoT slots update to happen at slot {target_slot:?}");
                        update.target_slot.replace(target_slot);
                        PotSlotIterations::<T>::put(pot_slot_iterations);
                    }
                }

                PotEntropy::<T>::put(entropy.clone());
            }

            // Deposit consensus log item with parameters change in case corresponding entropy is
            // available
            if let Some(entropy_source_block_number) = maybe_entropy_source_block_number {
                let maybe_entropy_value = entropy.get(&entropy_source_block_number).copied();
                if let Some(PotEntropyValue {
                    target_slot,
                    entropy,
                }) = maybe_entropy_value
                {
                    let target_slot = target_slot
                        .expect("Target slot is guaranteed to be present due to logic above; qed");
                    // Check if there was a PoT slot iterations update at the same exact slot
                    let slot_iterations = if let Some(update) = pot_slot_iterations.update
                        && let Some(update_target_slot) = update.target_slot
                        && update_target_slot == target_slot
                    {
                        debug!("Applying PoT slots update to the next PoT parameters change");
                        update.slot_iterations
                    } else {
                        pot_slot_iterations.slot_iterations
                    };

                    frame_system::Pallet::<T>::deposit_log(DigestItem::pot_parameters_change(
                        PotParametersChange {
                            slot: target_slot,
                            slot_iterations,
                            entropy,
                        },
                    ));
                }
            }

            // Clean up old values we'll no longer need
            if let Some(entry) = entropy.first_entry()
                && let Some(target_slot) = entry.get().target_slot
                && target_slot < current_slot
            {
                entry.remove();
                PotEntropy::<T>::put(entropy);
            }
        }

        // PoC-2 storage tickets (AIP-6 §5.4): record this block's slot as a ticket slot, start
        // the ticket era at its first block (after the solution ranges moved and the estimator
        // closed the previous era), run queued blob tests. First call on the block's budget.
        poc2_weight
            .saturating_add(Self::tickets_on_initialize(
                block_number,
                current_slot,
                pre_digest.pot_info().proof_of_time(),
                budget,
            ))
            // PoC-2: predicate expiry and, at era boundaries, hard expiry (AIP-3 Section 4),
            // within what the ticket work left of the budget
            .saturating_add(Self::process_data_segment_expiry(
                block_number,
                era_change,
                budget,
            ))
    }

    fn do_finalize(_block_number: BlockNumberFor<T>) {
        // PoC-2 plotting-rate estimator (AIP-6 §6): count this block's solutions, equivocation-safe
        Self::plotting_rate_on_finalize(_block_number);

        // PoC-2: count this block's data-slot solutions for `Plotted`, each solution once, and only
        // those whose reward survived equivocation checks (AIP-6 Section 5.4)
        if let Some((witness, position)) = PendingBlockDataSlotHit::<T>::take()
            && let Some((public_key, sector_index, piece_offset, _chunk, slot, Some(_))) =
                CurrentBlockAuthorInfo::<T>::get()
        {
            Self::note_data_slot_solution(
                public_key,
                sector_index,
                piece_offset,
                slot,
                &witness,
                position,
            );
        }
        let voters = CurrentBlockVoters::<T>::get().unwrap_or_default();
        for (key, (witness, position)) in PendingDataSlotHits::<T>::take() {
            if voters
                .get(&key)
                .is_some_and(|(reward_address, _signature)| reward_address.is_some())
            {
                let (public_key, sector_index, piece_offset, _chunk, slot) = key;
                Self::note_data_slot_solution(
                    public_key,
                    sector_index,
                    piece_offset,
                    slot,
                    &witness,
                    position,
                );
            }
        }

        // Deposit the next solution range in the block finalization to account for solution range override extrinsic and
        // era change happens in the same block.
        if let Some(next_solution_range) = SolutionRanges::<T>::get().next {
            // Deposit next solution range data such that light client can validate blocks later.
            frame_system::Pallet::<T>::deposit_log(DigestItem::next_solution_range(
                next_solution_range,
            ));
        }

        if let Some((public_key, sector_index, piece_offset, scalar, slot, _reward_address)) =
            CurrentBlockAuthorInfo::<T>::get()
        {
            ParentBlockAuthorInfo::<T>::put((public_key, sector_index, piece_offset, scalar, slot));
        } else {
            ParentBlockAuthorInfo::<T>::take();
        }

        ParentVoteVerificationData::<T>::put(current_vote_verification_data::<T>(true));

        ParentBlockVoters::<T>::put(CurrentBlockVoters::<T>::get().unwrap_or_default());

        DidProcessSegmentHeaders::<T>::take();
    }

    fn do_store_segment_headers(segment_headers: Vec<SegmentHeader>) -> DispatchResult {
        assert!(
            !DidProcessSegmentHeaders::<T>::exists(),
            "Segment headers must be updated only once in the block"
        );

        if let Some(latest) = segment_headers.last() {
            LatestSegmentHeaderHash::<T>::put(latest.hash());
        }
        for segment_header in segment_headers {
            SegmentCommitment::<T>::insert(
                segment_header.segment_index(),
                segment_header.segment_commitment(),
            );
            // AIP-8: the node's archiver derived the root; blocks whose headers differ from it
            // are rejected like those with a wrong segment commitment
            if let Some(segment_root) = segment_header.segment_root() {
                SegmentRoot::<T>::insert(segment_header.segment_index(), segment_root);
                if !SegmentRootsCutover::<T>::exists() {
                    SegmentRootsCutover::<T>::put(segment_header.segment_index());
                    Self::deposit_event(Event::SegmentRootsCutover {
                        segment_index: segment_header.segment_index(),
                    });
                }
            }
            // Deposit global randomness data such that light client can validate blocks later.
            frame_system::Pallet::<T>::deposit_log(DigestItem::segment_commitment(
                segment_header.segment_index(),
                segment_header.segment_commitment(),
            ));
            Self::deposit_event(Event::SegmentHeaderStored { segment_header });
        }

        DidProcessSegmentHeaders::<T>::put(true);
        Ok(())
    }

    fn do_enable_solution_range_adjustment(
        solution_range_override: Option<u64>,
        voting_solution_range_override: Option<u64>,
    ) -> DispatchResult {
        if ShouldAdjustSolutionRange::<T>::get() {
            return Err(Error::<T>::SolutionRangeAdjustmentAlreadyEnabled.into());
        }

        ShouldAdjustSolutionRange::<T>::put(true);

        if let Some(solution_range) = solution_range_override {
            let voting_solution_range = voting_solution_range_override.unwrap_or_else(|| {
                solution_range.saturating_mul(u64::from(T::ExpectedVotesPerBlock::get()) + 1)
            });
            SolutionRanges::<T>::mutate(|solution_ranges| {
                // If solution range update is already scheduled, just update values
                if solution_ranges.next.is_some() {
                    solution_ranges.next.replace(solution_range);
                    solution_ranges.voting_next.replace(voting_solution_range);
                } else {
                    solution_ranges.current = solution_range;
                    solution_ranges.voting_current = voting_solution_range;

                    // Solution range can re-adjust very soon, make sure next re-adjustment is
                    // also overridden
                    NextSolutionRangeOverride::<T>::put(SolutionRangeOverride {
                        solution_range,
                        voting_solution_range,
                    });
                    frame_system::Pallet::<T>::deposit_log(DigestItem::next_solution_range(
                        solution_range,
                    ));
                }
            });
        }

        Ok(())
    }

    fn do_vote(
        signed_vote: SignedVote<BlockNumberFor<T>, T::Hash, T::AccountId>,
    ) -> DispatchResult {
        let Vote::V0 {
            height,
            parent_hash,
            slot,
            solution,
            ..
        } = signed_vote.vote;

        // PoC-2: the vote's data-slot solution, verified by `check_vote`, is counted for `Plotted`
        // in `on_finalize`, once per solution and only if not revoked for equivocation. An
        // equivocating vote still dispatches (its pre-dispatch revokes rewards), so it must not
        // be counted here.
        if let Some(witness) = &solution.data_slot {
            let key = (
                solution.public_key,
                solution.sector_index,
                solution.piece_offset,
                solution.chunk,
                slot,
            );
            let position = crate::tickets::data_slot_position(&solution);
            PendingDataSlotHits::<T>::mutate(|hits| {
                hits.insert(key, (witness.clone(), position));
            });
            // Counting it in `on_finalize` is charged now, to the block
            frame_system::Pallet::<T>::register_extra_weight_unchecked(
                Self::data_slot_hit_weight(witness),
                frame_support::dispatch::DispatchClass::Mandatory,
            );
        }

        // PoC-2 plotting-rate estimator (AIP-6 §6): counted in `on_finalize`
        Self::note_plotting_rate_vote(&solution, slot);

        Self::deposit_event(Event::FarmerVote {
            public_key: solution.public_key,
            reward_address: solution.reward_address,
            height,
            parent_hash,
        });

        Ok(())
    }

    fn do_enable_rewards_at(
        enable_rewards_at: EnableRewardsAt<BlockNumberFor<T>>,
    ) -> DispatchResult {
        match enable_rewards_at {
            EnableRewardsAt::Height(block_number) => {
                // Enable rewards at a particular block height (default to the next block after
                // this)
                let next_block_number =
                    frame_system::Pallet::<T>::current_block_number() + One::one();
                EnableRewards::<T>::put(block_number.max(next_block_number));
            }
            EnableRewardsAt::SolutionRange(solution_range) => {
                EnableRewardsBelowSolutionRange::<T>::put(solution_range);
            }
            EnableRewardsAt::Manually => {
                // Nothing to do in this case
            }
        }

        Ok(())
    }

    /// Proof of time parameters
    pub fn pot_parameters() -> PotParameters {
        let block_number = frame_system::Pallet::<T>::block_number();
        let pot_slot_iterations =
            PotSlotIterations::<T>::get().expect("Always initialized during genesis; qed");
        let pot_entropy_injection_interval = T::PotEntropyInjectionInterval::get();

        let entropy = PotEntropy::<T>::get();
        let lookback_in_blocks = pot_entropy_injection_interval
            * BlockNumberFor::<T>::from(T::PotEntropyInjectionLookbackDepth::get());
        let last_entropy_injection_block =
            block_number / pot_entropy_injection_interval * pot_entropy_injection_interval;
        let maybe_entropy_source_block_number =
            last_entropy_injection_block.checked_sub(&lookback_in_blocks);

        let mut next_change = None;

        if let Some(entropy_source_block_number) = maybe_entropy_source_block_number {
            let maybe_entropy_value = entropy.get(&entropy_source_block_number).copied();
            if let Some(PotEntropyValue {
                target_slot,
                entropy,
            }) = maybe_entropy_value
            {
                let target_slot = target_slot.expect(
                    "Always present due to identical check present in block initialization; qed",
                );
                // Check if there was a PoT slot iterations update at the same exact slot
                let slot_iterations = if let Some(update) = pot_slot_iterations.update
                    && let Some(update_target_slot) = update.target_slot
                    && update_target_slot == target_slot
                {
                    update.slot_iterations
                } else {
                    pot_slot_iterations.slot_iterations
                };

                next_change.replace(PotParametersChange {
                    slot: target_slot,
                    slot_iterations,
                    entropy,
                });
            }
        }

        PotParameters::V0 {
            slot_iterations: pot_slot_iterations.slot_iterations,
            next_change,
        }
    }

    /// Current slot number
    pub fn current_slot() -> Slot {
        BlockSlots::<T>::get()
            .last_key_value()
            .map(|(_block, slot)| *slot)
            .unwrap_or_default()
    }

    /// Size of the archived history of the blockchain in bytes
    pub fn archived_history_size() -> u64 {
        let archived_segments = SegmentCommitment::<T>::count();

        u64::from(archived_segments) * ArchivedHistorySegment::SIZE as u64
    }
}

impl<T> Pallet<T>
where
    T: Config + CreateUnsigned<Call<T>>,
{
    /// Submit farmer vote that is essentially a header with bigger solution range than
    /// acceptable for block authoring.
    pub fn submit_vote(signed_vote: SignedVote<BlockNumberFor<T>, T::Hash, T::AccountId>) {
        let call = Call::vote {
            signed_vote: Box::new(signed_vote),
        };

        let ext = T::create_unsigned(call.into());
        match SubmitTransaction::<T, Call<T>>::submit_transaction(ext) {
            Ok(()) => {
                debug!("Submitted Subspace vote");
            }
            Err(()) => {
                error!("Error submitting Subspace vote");
            }
        }
    }
}

/// Methods for the `ValidateUnsigned` implementation:
/// It restricts calls to `store_segment_header` to local calls (i.e. extrinsics generated on this
/// node) or that already in a block. This guarantees that only block authors can include root
/// blocks.
impl<T: Config> Pallet<T> {
    fn validate_segment_header(
        source: TransactionSource,
        segment_headers: &[SegmentHeader],
    ) -> TransactionValidity {
        // Discard segment header not coming from the local node
        if !matches!(
            source,
            TransactionSource::Local | TransactionSource::InBlock,
        ) {
            warn!("Rejecting segment header extrinsic because it is not local/in-block.",);

            return InvalidTransaction::Call.into();
        }

        check_segment_headers::<T>(segment_headers)?;

        ValidTransaction::with_tag_prefix("SubspaceSegmentHeader")
            // We assign the maximum priority for any segment header.
            .priority(TransactionPriority::MAX)
            // Should be included immediately into the current block (this is an inherent
            // extrinsic) with no exceptions.
            .longevity(0)
            // We don't propagate this. This can never be included on a remote node.
            .propagate(false)
            .build()
    }

    fn pre_dispatch_segment_header(
        segment_headers: &[SegmentHeader],
    ) -> Result<(), TransactionValidityError> {
        check_segment_headers::<T>(segment_headers)
    }

    fn validate_vote(
        signed_vote: &SignedVote<BlockNumberFor<T>, T::Hash, T::AccountId>,
    ) -> Result<(ValidTransaction, Weight), TransactionValidityError> {
        check_vote::<T>(signed_vote, false)?;

        ValidTransaction::with_tag_prefix("SubspaceVote")
            // We assign the maximum priority for any vote.
            .priority(TransactionPriority::MAX)
            // Should be included in the next block or block after that, but not later
            .longevity(2)
            .and_provides(signed_vote.signature)
            .build()
            .map(|validity| (validity, T::ExtensionWeightInfo::vote()))
    }

    fn pre_dispatch_vote(
        signed_vote: &SignedVote<BlockNumberFor<T>, T::Hash, T::AccountId>,
    ) -> Result<Weight, TransactionValidityError> {
        match check_vote::<T>(signed_vote, true) {
            Ok(()) => Ok(T::ExtensionWeightInfo::vote()),
            Err(CheckVoteError::Equivocated { .. }) => {
                // Return Ok such that changes from this pre-dispatch are persisted
                Ok(T::ExtensionWeightInfo::vote_with_equivocation())
            }
            Err(error) => Err(error.into()),
        }
    }
}

/// Verification data retrieval depends on whether it is called from pre_dispatch (meaning block
/// initialization has already happened) or from `validate_unsigned` by transaction pool (meaning
/// block initialization didn't happen yet).
fn current_vote_verification_data<T: Config>(is_block_initialized: bool) -> VoteVerificationData {
    let solution_ranges = SolutionRanges::<T>::get();

    VoteVerificationData {
        solution_range: if is_block_initialized {
            solution_ranges.current
        } else {
            solution_ranges.next.unwrap_or(solution_ranges.current)
        },
        vote_solution_range: if is_block_initialized {
            solution_ranges.voting_current
        } else {
            solution_ranges
                .voting_next
                .unwrap_or(solution_ranges.voting_current)
        },
        current_slot: Pallet::<T>::current_slot(),
        parent_slot: ParentVoteVerificationData::<T>::get()
            .map(|parent_vote_verification_data| {
                if is_block_initialized {
                    parent_vote_verification_data.current_slot
                } else {
                    parent_vote_verification_data.parent_slot
                }
            })
            .unwrap_or_else(Pallet::<T>::current_slot),
    }
}

#[derive(Debug, Eq, PartialEq)]
enum CheckVoteError {
    UnexpectedBeforeHeightTwo,
    HeightInTheFuture,
    HeightInThePast,
    IncorrectParentHash,
    SlotInTheFuture,
    SlotInThePast,
    BadRewardSignature(SignatureError),
    UnknownSegmentCommitment,
    InvalidHistorySize,
    InvalidSolution(String),
    QualityTooHigh,
    InvalidProofOfTime,
    InvalidFutureProofOfTime,
    DuplicateVote,
    Equivocated { slot: Slot, offender: PublicKey },
}

impl From<CheckVoteError> for TransactionValidityError {
    #[inline]
    fn from(error: CheckVoteError) -> Self {
        TransactionValidityError::Invalid(match error {
            CheckVoteError::UnexpectedBeforeHeightTwo => InvalidTransaction::Call,
            CheckVoteError::HeightInTheFuture => InvalidTransaction::Future,
            CheckVoteError::HeightInThePast => InvalidTransaction::Stale,
            CheckVoteError::IncorrectParentHash => InvalidTransaction::Call,
            CheckVoteError::SlotInTheFuture => InvalidTransaction::Future,
            CheckVoteError::SlotInThePast => InvalidTransaction::Stale,
            CheckVoteError::BadRewardSignature(_) => InvalidTransaction::BadProof,
            CheckVoteError::UnknownSegmentCommitment => InvalidTransaction::Call,
            CheckVoteError::InvalidHistorySize => InvalidTransaction::Call,
            CheckVoteError::InvalidSolution(_) => InvalidTransaction::Call,
            CheckVoteError::QualityTooHigh => InvalidTransaction::Call,
            CheckVoteError::InvalidProofOfTime => InvalidTransaction::Future,
            CheckVoteError::InvalidFutureProofOfTime => InvalidTransaction::Call,
            CheckVoteError::DuplicateVote => InvalidTransaction::Call,
            CheckVoteError::Equivocated { .. } => InvalidTransaction::BadSigner,
        })
    }
}

fn check_vote<T: Config>(
    signed_vote: &SignedVote<BlockNumberFor<T>, T::Hash, T::AccountId>,
    pre_dispatch: bool,
) -> Result<(), CheckVoteError> {
    let Vote::V0 {
        height,
        parent_hash,
        slot,
        solution,
        proof_of_time,
        future_proof_of_time,
    } = &signed_vote.vote;
    let height = *height;
    let slot = *slot;

    let current_block_number = frame_system::Pallet::<T>::current_block_number();

    if current_block_number <= One::one() || height <= One::one() {
        debug!("Votes are not expected at height below 2");

        return Err(CheckVoteError::UnexpectedBeforeHeightTwo);
    }

    // Height must be either the same as in current block or smaller by one.
    //
    // Subtraction will not panic due to check above.
    if !(height == current_block_number || height == current_block_number - One::one()) {
        debug!(
            "Vote verification error: bad height {height:?}, current block number is \
            {current_block_number:?}"
        );
        return Err(if height > current_block_number {
            CheckVoteError::HeightInTheFuture
        } else {
            CheckVoteError::HeightInThePast
        });
    }

    // Should have parent hash from -1 (parent hash of current block) or -2 (block before that)
    //
    // Subtraction will not panic due to check above.
    if *parent_hash != frame_system::Pallet::<T>::block_hash(height - One::one()) {
        debug!("Vote verification error: parent hash {parent_hash:?}",);
        return Err(CheckVoteError::IncorrectParentHash);
    }

    let current_vote_verification_data = current_vote_verification_data::<T>(pre_dispatch);
    let parent_vote_verification_data = ParentVoteVerificationData::<T>::get()
        .expect("Above check for block number ensures that this value is always present; qed");

    if pre_dispatch {
        // New time slot is already set, whatever time slot is in the vote it must be smaller or the
        // same (for votes produced locally)
        let current_slot = current_vote_verification_data.current_slot;
        if slot > current_slot || (slot == current_slot && height != current_block_number) {
            debug!("Vote slot {slot:?} must be before current slot {current_slot:?}",);
            return Err(CheckVoteError::SlotInTheFuture);
        }
    }

    let parent_slot = if pre_dispatch {
        // For pre-dispatch parent slot is `current_slot` in the parent vote verification data (it
        // was updated in current block because initialization hook was already called) if vote is
        // at the same height as the current block, otherwise it is one level older and
        // `parent_slot` from parent vote verification data needs to be taken instead
        if height == current_block_number {
            parent_vote_verification_data.current_slot
        } else {
            parent_vote_verification_data.parent_slot
        }
    } else {
        // Otherwise parent slot is `current_slot` in the current vote verification data (that
        // wasn't updated from parent block because initialization hook wasn't called yet) if vote
        // is at the same height as the current block, otherwise it is one level older and
        // `parent_slot` from current vote verification data needs to be taken instead
        if height == current_block_number {
            current_vote_verification_data.current_slot
        } else {
            current_vote_verification_data.parent_slot
        }
    };

    if slot <= parent_slot {
        debug!("Vote slot {slot:?} must be after parent slot {parent_slot:?}",);
        return Err(CheckVoteError::SlotInThePast);
    }

    if let Err(error) = check_reward_signature(
        signed_vote.vote.hash().as_bytes(),
        &signed_vote.signature,
        &solution.public_key,
        &schnorrkel::signing_context(REWARD_SIGNING_CONTEXT),
    ) {
        debug!("Vote verification error: {error:?}");
        return Err(CheckVoteError::BadRewardSignature(error));
    }

    let vote_verification_data = if height == current_block_number {
        current_vote_verification_data
    } else {
        parent_vote_verification_data
    };

    let sector_id = SectorId::new(
        solution.public_key.hash(),
        solution.sector_index,
        solution.history_size,
    );

    let recent_segments = T::RecentSegments::get();
    let recent_history_fraction = (
        T::RecentHistoryFraction::get().0,
        T::RecentHistoryFraction::get().1,
    );
    // PoC-2: `H` has one source, the runtime; offsets from `H` up are data slots, whose piece is
    // checked against its data segment, so no history segment commitment is needed for them
    let history_slots = Pallet::<T>::history_slots();
    // (one derivation over `H`, shared with the verifier)
    let segment_commitment = if let Some(piece_index) = subspace_verification::history_piece_index(
        &sector_id,
        solution.piece_offset,
        solution.history_size,
        history_slots,
        recent_segments,
        recent_history_fraction,
    ) {
        let segment_index = piece_index.segment_index();

        if let Some(segment_commitment) = Pallet::<T>::segment_commitment(segment_index) {
            segment_commitment
        } else {
            debug!(
                "Vote verification error: no segment commitment for segment index {segment_index}"
            );
            return Err(CheckVoteError::UnknownSegmentCommitment);
        }
    } else {
        // Data slot: its piece is checked against its data segment, never this value
        subspace_core_primitives::segments::SegmentCommitment::default()
    };

    let sector_expiration_check_segment_commitment = Pallet::<T>::segment_commitment(
        solution
            .history_size
            .sector_expiration_check(T::MinSectorLifetime::get())
            .ok_or(CheckVoteError::InvalidHistorySize)?
            .segment_index(),
    );

    match verify_solution(
        solution.into(),
        slot.into(),
        (&VerifySolutionParams {
            proof_of_time: *proof_of_time,
            solution_range: vote_verification_data.vote_solution_range,
            piece_check_params: Some(PieceCheckParams {
                max_pieces_in_sector: T::MaxPiecesInSector::get(),
                history_slots,
                segment_commitment,
                recent_segments,
                recent_history_fraction,
                min_sector_lifetime: T::MinSectorLifetime::get(),
                current_history_size: Pallet::<T>::history_size(),
                sector_expiration_check_segment_commitment,
                // PoC-2: chain state the data-slot witness names (AIP-3 Section 7)
                data_slot: solution
                    .data_slot
                    .as_ref()
                    .map(Pallet::<T>::data_slot_piece_check_params),
            }),
        })
            .into(),
    ) {
        Ok(solution_distance) => {
            if solution_distance <= vote_verification_data.solution_range / 2 {
                debug!("Vote quality is too high");
                return Err(CheckVoteError::QualityTooHigh);
            }
        }
        Err(error) => {
            debug!("Vote verification error: {error:?}");
            return Err(CheckVoteError::InvalidSolution(error));
        }
    }

    // Cheap proof of time verification is possible here because proof of time must have already
    // been seen by this node due to votes requiring the same authoring delay as blocks
    if !is_proof_of_time_valid(
        BlockHash::try_from(parent_hash.as_ref())
            .expect("Must be able to convert to block hash type"),
        SlotNumber::from(slot),
        WrappedPotOutput::from(*proof_of_time),
        // Quick verification when entering transaction pool, but not when constructing the block
        !pre_dispatch,
    ) {
        debug!("Invalid proof of time");

        return Err(CheckVoteError::InvalidProofOfTime);
    }

    // During pre-dispatch we have already verified proofs of time up to future proof of time of
    // current block, which vote can't exceed, this must be possible to verify cheaply
    if pre_dispatch
        && !is_proof_of_time_valid(
            BlockHash::try_from(parent_hash.as_ref())
                .expect("Must be able to convert to block hash type"),
            SlotNumber::from(slot + T::BlockAuthoringDelay::get()),
            WrappedPotOutput::from(*future_proof_of_time),
            false,
        )
    {
        debug!("Invalid future proof of time");

        return Err(CheckVoteError::InvalidFutureProofOfTime);
    }

    let key = (
        solution.public_key,
        solution.sector_index,
        solution.piece_offset,
        solution.chunk,
        slot,
    );
    // Check that farmer didn't use solution from this vote yet in:
    // * parent block
    // * current block
    // * parent block vote
    // * current block vote
    let mut is_equivocating = ParentBlockAuthorInfo::<T>::get().as_ref() == Some(&key)
        || CurrentBlockAuthorInfo::<T>::get()
            .map(
                |(public_key, sector_index, piece_offset, chunk, slot, _reward_address)| {
                    (public_key, sector_index, piece_offset, chunk, slot)
                },
            )
            .as_ref()
            == Some(&key);

    if !is_equivocating
        && let Some((_reward_address, signature)) = ParentBlockVoters::<T>::get().get(&key)
    {
        if signature != &signed_vote.signature {
            is_equivocating = true;
        } else {
            // The same vote should never be included more than once
            return Err(CheckVoteError::DuplicateVote);
        }
    }

    if !is_equivocating
        && let Some((_reward_address, signature)) =
            CurrentBlockVoters::<T>::get().unwrap_or_default().get(&key)
    {
        if signature != &signed_vote.signature {
            is_equivocating = true;
        } else {
            // The same vote should never be included more than once
            return Err(CheckVoteError::DuplicateVote);
        }
    }

    if pre_dispatch {
        // During `pre_dispatch` call put farmer into the list of reward receivers.
        CurrentBlockVoters::<T>::mutate(|current_reward_receivers| {
            current_reward_receivers
                .as_mut()
                .expect("Always set during block initialization")
                .insert(
                    key,
                    (
                        if is_equivocating {
                            None
                        } else {
                            Some(solution.reward_address.clone())
                        },
                        signed_vote.signature,
                    ),
                );
        });
    }

    if is_equivocating {
        let offender = solution.public_key;

        CurrentBlockAuthorInfo::<T>::mutate(|maybe_info| {
            if let Some((public_key, _sector_index, _piece_offset, _chunk, _slot, reward_address)) =
                maybe_info
                && public_key == &offender
            {
                // Revoke reward for block author
                reward_address.take();
            }
        });

        CurrentBlockVoters::<T>::mutate(|current_reward_receivers| {
            if let Some(current_reward_receivers) = current_reward_receivers {
                for (
                    (public_key, _sector_index, _piece_offset, _chunk, _slot),
                    (reward_address, _signature),
                ) in current_reward_receivers.iter_mut()
                {
                    if public_key == &offender {
                        // Revoke reward if assigned in current block.
                        reward_address.take();
                    }
                }
            }
        });

        return Err(CheckVoteError::Equivocated { slot, offender });
    }

    Ok(())
}

fn check_segment_headers<T: Config>(
    segment_headers: &[SegmentHeader],
) -> Result<(), TransactionValidityError> {
    let mut segment_headers_iter = segment_headers.iter();

    // There should be some segment headers
    let first_segment_header = match segment_headers_iter.next() {
        Some(first_segment_header) => first_segment_header,
        None => {
            return Err(InvalidTransaction::BadMandatory.into());
        }
    };

    // Segment in segment headers should monotonically increase
    if first_segment_header.segment_index() > SegmentIndex::ZERO
        && !SegmentCommitment::<T>::contains_key(
            first_segment_header.segment_index() - SegmentIndex::ONE,
        )
    {
        return Err(InvalidTransaction::BadMandatory.into());
    }

    // Segment headers should never repeat
    if SegmentCommitment::<T>::contains_key(first_segment_header.segment_index()) {
        return Err(InvalidTransaction::BadMandatory.into());
    }

    let mut last_segment_index = first_segment_header.segment_index();

    for segment_header in segment_headers_iter {
        let segment_index = segment_header.segment_index();

        // Segment in segment headers should monotonically increase
        if segment_index != last_segment_index + SegmentIndex::ONE {
            return Err(InvalidTransaction::BadMandatory.into());
        }

        // Segment headers should never repeat
        if SegmentCommitment::<T>::contains_key(segment_index) {
            return Err(InvalidTransaction::BadMandatory.into());
        }

        last_segment_index = segment_index;
    }

    Ok(())
}

impl<T: Config> subspace_runtime_primitives::RewardsEnabled for Pallet<T> {
    fn rewards_enabled() -> bool {
        if let Some(height) = EnableRewards::<T>::get() {
            frame_system::Pallet::<T>::current_block_number() >= height
        } else {
            false
        }
    }
}

impl<T: Config> subspace_runtime_primitives::FindBlockRewardAddress<T::AccountId> for Pallet<T> {
    fn find_block_reward_address() -> Option<T::AccountId> {
        CurrentBlockAuthorInfo::<T>::get().and_then(
            |(_public_key, _sector_index, _piece_offset, _chunk, _slot, reward_address)| {
                // Rewards might be disabled, in which case no block reward
                if let Some(height) = EnableRewards::<T>::get()
                    && frame_system::Pallet::<T>::current_block_number() >= height
                {
                    return reward_address;
                }

                None
            },
        )
    }
}

impl<T: Config> subspace_runtime_primitives::FindVotingRewardAddresses<T::AccountId> for Pallet<T> {
    fn find_voting_reward_addresses() -> Vec<T::AccountId> {
        // Rewards might be disabled, in which case no voting reward
        if let Some(height) = EnableRewards::<T>::get()
            && frame_system::Pallet::<T>::current_block_number() >= height
        {
            // It is possible that this is called during initialization when current block
            // voters are already moved into parent block voters, handle it accordingly
            return CurrentBlockVoters::<T>::get()
                .unwrap_or_else(ParentBlockVoters::<T>::get)
                .into_values()
                .filter_map(|(reward_address, _signature)| reward_address)
                .collect();
        }

        Vec::new()
    }
}

impl<T: Config> frame_support::traits::Randomness<T::Hash, BlockNumberFor<T>> for Pallet<T> {
    fn random(subject: &[u8]) -> (T::Hash, BlockNumberFor<T>) {
        let mut subject = subject.to_vec();
        subject.extend_from_slice(
            BlockRandomness::<T>::get()
                .expect("Block randomness is always set in block initialization; qed")
                .as_ref(),
        );

        (
            T::Hashing::hash(&subject),
            frame_system::Pallet::<T>::current_block_number(),
        )
    }

    fn random_seed() -> (T::Hash, BlockNumberFor<T>) {
        (
            T::Hashing::hash(
                BlockRandomness::<T>::get()
                    .expect("Block randomness is always set in block initialization; qed")
                    .as_ref(),
            ),
            frame_system::Pallet::<T>::current_block_number(),
        )
    }
}
