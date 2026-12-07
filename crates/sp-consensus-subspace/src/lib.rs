//! Primitives for Subspace consensus.

#![forbid(unsafe_code, missing_docs)]
#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

pub mod digests;
pub mod inherents;

use alloc::borrow::Cow;
#[cfg(not(feature = "std"))]
use alloc::string::String;
#[cfg(not(feature = "std"))]
use alloc::vec::Vec;
use parity_scale_codec::{Decode, DecodeWithMemTracking, Encode, MaxEncodedLen};
use scale_info::TypeInfo;
use sp_consensus_slots::{Slot, SlotDuration};
use sp_core::H256;
use sp_io::hashing;
use sp_runtime::traits::NumberFor;
use sp_runtime::{ConsensusEngineId, Justification};
use sp_runtime_interface::pass_by::{
    AllocateAndReturnByCodec, PassFatPointerAndDecode, PassPointerAndReadCopy,
};
use sp_runtime_interface::runtime_interface;
use sp_std::num::NonZeroU32;
use sp_weights::Weight;
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::pot::{PotCheckpoints, PotOutput, PotSeed};
use subspace_core_primitives::segments::{
    HistorySize, SegmentCommitment, SegmentHeader, SegmentIndex,
};
use subspace_core_primitives::solutions::{RewardSignature, Solution, SolutionRange};
use subspace_core_primitives::{BlockHash, BlockNumber, PublicKey, SlotNumber};
#[cfg(feature = "std")]
use subspace_kzg::Kzg;
#[cfg(feature = "std")]
use subspace_proof_of_space::PosTableType;
#[cfg(feature = "std")]
use subspace_proof_of_space::Table;
#[cfg(feature = "std")]
use subspace_proof_of_space::shim::ShimTable;
use subspace_verification::VerifySolutionParams;
// PoC-2
use subspace_core_primitives::data_slots::DataSegmentStatus;
use subspace_core_primitives::pieces::RecordCommitment;
use subspace_core_primitives::segments::DataSegmentIndex;
use subspace_core_primitives::solutions::DataSlotWitness;
/// PoC-2: re-exported for runtime API implementations
pub use subspace_verification::DataSlotPieceCheckParams;

/// The `ConsensusEngineId` of Subspace.
const SUBSPACE_ENGINE_ID: ConsensusEngineId = *b"SUB_";

/// Subspace justification
#[derive(Debug, Clone, Encode, Decode, TypeInfo)]
pub enum SubspaceJustification {
    /// Proof of time checkpoints that were not seen before
    #[codec(index = 0)]
    PotCheckpoints {
        /// Proof of time seed, the input for computing checkpoints
        seed: PotSeed,
        /// Proof of time checkpoints from after future proof of parent block to current block's
        /// future proof (inclusive)
        checkpoints: Vec<PotCheckpoints>,
    },
}

impl From<SubspaceJustification> for Justification {
    #[inline]
    fn from(justification: SubspaceJustification) -> Self {
        (SUBSPACE_ENGINE_ID, justification.encode())
    }
}

impl SubspaceJustification {
    /// Try to decode Subspace justification from generic justification.
    ///
    /// `None` means this is not a Subspace justification.
    pub fn try_from_justification(
        (consensus_engine_id, encoded_justification): &Justification,
    ) -> Option<Result<Self, parity_scale_codec::Error>> {
        (*consensus_engine_id == SUBSPACE_ENGINE_ID)
            .then(|| Self::decode(&mut encoded_justification.as_slice()))
    }

    /// Returns `true` if justification must be archived, implies that it is canonical
    pub fn must_be_archived(&self) -> bool {
        match self {
            SubspaceJustification::PotCheckpoints { .. } => true,
        }
    }
}

/// Next slot input for proof of time evaluation
#[derive(Debug, Copy, Clone, PartialEq, Eq, Decode, Encode, TypeInfo, MaxEncodedLen)]
pub struct PotNextSlotInput {
    /// Slot
    pub slot: Slot,
    /// Slot iterations for this slot
    pub slot_iterations: NonZeroU32,
    /// Seed for this slot
    pub seed: PotSeed,
}

impl PotNextSlotInput {
    /// Derive next slot input while taking parameters change into account.
    ///
    /// NOTE: `base_slot_iterations` doesn't have to be parent block, just something that is after
    /// prior parameters change (if any) took effect, in most cases this value corresponds to parent
    /// block's slot.
    pub fn derive(
        base_slot_iterations: NonZeroU32,
        parent_slot: Slot,
        parent_output: PotOutput,
        pot_parameters_change: &Option<PotParametersChange>,
    ) -> Self {
        let next_slot = parent_slot + Slot::from(1);
        let slot_iterations;
        let seed;

        // The change to number of iterations might have happened before `next_slot`
        if let Some(parameters_change) = pot_parameters_change
            && parameters_change.slot <= next_slot
        {
            slot_iterations = parameters_change.slot_iterations;
            // Only if entropy injection happens exactly on next slot we need to mix it in
            if parameters_change.slot == next_slot {
                seed = parent_output.seed_with_entropy(&parameters_change.entropy);
            } else {
                seed = parent_output.seed();
            }
        } else {
            slot_iterations = base_slot_iterations;
            seed = parent_output.seed();
        }

        PotNextSlotInput {
            slot: next_slot,
            slot_iterations,
            seed,
        }
    }
}

/// Change of parameters to apply to PoT chain
#[derive(Debug, Copy, Clone, PartialEq, Eq, Decode, Encode, TypeInfo, MaxEncodedLen)]
pub struct PotParametersChange {
    /// At which slot change of parameters takes effect
    pub slot: Slot,
    /// New number of slot iterations
    pub slot_iterations: NonZeroU32,
    /// Entropy that should be injected at this time
    pub entropy: Blake3Hash,
}

/// An consensus log item for Subspace.
#[derive(Debug, Decode, Encode, Clone, PartialEq, Eq)]
enum ConsensusLog {
    /// Number of iterations for proof of time per slot, corresponds to slot that directly follows
    /// parent block's slot and can change before slot for which block is produced.
    #[codec(index = 0)]
    PotSlotIterations(NonZeroU32),
    /// Solution range for this block/era.
    #[codec(index = 1)]
    SolutionRange(SolutionRange),
    /// Change of parameters to apply to PoT chain.
    #[codec(index = 2)]
    PotParametersChange(PotParametersChange),
    /// Solution range for next block/era.
    #[codec(index = 3)]
    NextSolutionRange(SolutionRange),
    /// Segment commitments.
    #[codec(index = 4)]
    SegmentCommitment((SegmentIndex, SegmentCommitment)),
    /// Enable Solution range adjustment and Override Solution Range.
    #[codec(index = 5)]
    EnableSolutionRangeAdjustmentAndOverride(Option<SolutionRange>),
    /// Root plot public key was updated.
    #[codec(index = 6)]
    RootPlotPublicKeyUpdate(Option<PublicKey>),
}

/// Farmer vote.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode, TypeInfo, DecodeWithMemTracking)]
pub enum Vote<Number, Hash, RewardAddress> {
    /// V0 of the farmer vote.
    V0 {
        /// Height at which vote was created.
        ///
        /// Equivalent to block number, but this is not a block.
        height: Number,
        /// Hash of the block on top of which vote was created.
        parent_hash: Hash,
        /// Slot at which vote was created.
        slot: Slot,
        /// Solution (includes PoR).
        solution: Solution<RewardAddress>,
        /// Proof of time for this slot
        proof_of_time: PotOutput,
        /// Future proof of time
        future_proof_of_time: PotOutput,
    },
}

impl<Number, Hash, RewardAddress> Vote<Number, Hash, RewardAddress>
where
    Number: Encode,
    Hash: Encode,
    RewardAddress: Encode,
{
    /// Solution contained within.
    pub fn solution(&self) -> &Solution<RewardAddress> {
        let Self::V0 { solution, .. } = self;
        solution
    }

    /// Slot at which vote was created.
    pub fn slot(&self) -> &Slot {
        let Self::V0 { slot, .. } = self;
        slot
    }

    /// Hash of the vote, used for signing and verifying signature.
    pub fn hash(&self) -> H256 {
        hashing::blake2_256(&self.encode()).into()
    }
}

/// PoC-2: a storage ticket (AIP-6 Section 5.4.1): an audit result from a data slot whose chunk
/// lies within the era's ticket range, for a segment whose blob is `Live` and not yet
/// `Recoverable`. It has the fields of a solution and is verified like one, but adds no fork weight
/// and earns no block or vote reward. Unlike a vote it is not bound to a fork: it may be included
/// within `W_t` eras of its slot. Identified by `(public_key, sector_index, piece_offset, slot)`.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode, TypeInfo, DecodeWithMemTracking)]
pub enum Ticket<RewardAddress> {
    /// V0 of the storage ticket.
    V0 {
        /// Slot whose audit produced the ticket
        slot: Slot,
        /// The data-slot solution (`Solution::data_slot` must be present)
        solution: Solution<RewardAddress>,
        /// Proof of time of `slot`, from which the audit challenge is derived
        proof_of_time: PotOutput,
    },
}

impl<RewardAddress> Ticket<RewardAddress>
where
    RewardAddress: Encode,
{
    /// Solution contained within.
    pub fn solution(&self) -> &Solution<RewardAddress> {
        let Self::V0 { solution, .. } = self;
        solution
    }

    /// Slot whose audit produced the ticket.
    pub fn slot(&self) -> &Slot {
        let Self::V0 { slot, .. } = self;
        slot
    }

    /// Hash of the ticket, signed with the farmer's reward key.
    pub fn hash(&self) -> H256 {
        hashing::blake2_256(&self.encode()).into()
    }
}

/// PoC-2: a storage ticket signed with the farmer's reward key.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode, TypeInfo, DecodeWithMemTracking)]
pub struct SignedTicket<RewardAddress> {
    /// The ticket
    pub ticket: Ticket<RewardAddress>,
    /// Reward signature over `ticket.hash()`
    pub signature: RewardSignature,
}

/// PoC-2: why a storage ticket is invalid (AIP-6 Section 5.4.1).
#[derive(Debug, Clone, Copy, Eq, PartialEq, Encode, Decode, TypeInfo)]
pub enum TicketError {
    /// Not from a data slot (`Solution::data_slot` is `None`)
    NotDataSlot,
    /// `T_blk` tickets are already in the block
    BlockFull,
    /// The slot has no block on this chain, or the PoT output does not match its block
    UnknownTicketSlot,
    /// More than `W_t` eras after its slot
    OutsideWindow,
    /// Counted before
    Duplicate,
    /// The segment's blob is not `Live` or `Plotted`, or the segment belongs to no blob
    NotCandidate,
    /// The slot is not after the blob became `Live`
    SlotBeforeLive,
    /// Bad ticket signature
    BadSignature,
    /// The solution does not verify at the ticket range (version, witness, proofs, range)
    InvalidSolution,
    /// The sector's history size or the witness's live-set version is newer than the ticket
    /// slot's block: the data was plotted after the slot
    PlottedAfterSlot,
}

impl From<TicketError> for sp_runtime::transaction_validity::TransactionValidityError {
    fn from(error: TicketError) -> Self {
        use sp_runtime::transaction_validity::InvalidTransaction;
        Self::Invalid(match error {
            TicketError::NotDataSlot => InvalidTransaction::Call,
            TicketError::BlockFull => InvalidTransaction::ExhaustsResources,
            TicketError::UnknownTicketSlot => InvalidTransaction::Future,
            TicketError::OutsideWindow => InvalidTransaction::Stale,
            TicketError::Duplicate => InvalidTransaction::Stale,
            TicketError::NotCandidate => InvalidTransaction::Stale,
            TicketError::SlotBeforeLive => InvalidTransaction::Call,
            TicketError::BadSignature => InvalidTransaction::BadProof,
            TicketError::InvalidSolution => InvalidTransaction::BadProof,
            TicketError::PlottedAfterSlot => InvalidTransaction::BadProof,
        })
    }
}

/// PoC-2: why a node did not put a storage ticket into its transaction pool
/// (`SubspaceApi::submit_ticket_extrinsic`).
#[derive(Debug, Clone, Copy, Eq, PartialEq, Encode, Decode, TypeInfo)]
pub enum TicketSubmissionError {
    /// Invalid at the node's best block
    Invalid(TicketError),
    /// Valid at the node's best block, but the transaction pool refused it: already in the pool,
    /// the farmer's pool quota slot taken by another of its tickets, the pool full, or invalid
    /// in the pool's own validation (for the block after the best block). The node logs why.
    RefusedByPool,
}

/// Signed farmer vote.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode, TypeInfo, DecodeWithMemTracking)]
pub struct SignedVote<Number, Hash, RewardAddress> {
    /// Farmer vote.
    pub vote: Vote<Number, Hash, RewardAddress>,
    /// Signature.
    pub signature: RewardSignature,
}

/// Subspace solution ranges used for challenges.
#[derive(Decode, Encode, MaxEncodedLen, PartialEq, Eq, Clone, Copy, Debug, TypeInfo)]
pub struct SolutionRanges {
    /// Solution range in current block/era.
    pub current: u64,
    /// Solution range that will be used in the next block/era.
    pub next: Option<u64>,
    /// Voting solution range in current block/era.
    pub voting_current: u64,
    /// Voting solution range that will be used in the next block/era.
    pub voting_next: Option<u64>,
}

impl Default for SolutionRanges {
    #[inline]
    fn default() -> Self {
        Self {
            current: u64::MAX,
            next: None,
            voting_current: u64::MAX,
            voting_next: None,
        }
    }
}

/// Subspace blockchain constants.
#[derive(Debug, Encode, Decode, PartialEq, Eq, Clone, Copy, TypeInfo)]
pub enum ChainConstants {
    /// V0 of the chain constants.
    #[codec(index = 0)]
    V0 {
        /// Depth `K` after which a block enters the recorded history.
        confirmation_depth_k: BlockNumber,
        /// Number of slots between slot arrival and when corresponding block can be produced.
        block_authoring_delay: Slot,
        /// Era duration in blocks.
        era_duration: BlockNumber,
        /// Slot probability.
        slot_probability: (u64, u64),
        /// The slot duration in milliseconds.
        slot_duration: SlotDuration,
        /// Number of latest archived segments that are considered "recent history".
        recent_segments: HistorySize,
        /// Fraction of pieces from the "recent history" (`recent_segments`) in each sector.
        recent_history_fraction: (HistorySize, HistorySize),
        /// Minimum lifetime of a plotted sector, measured in archived segment.
        min_sector_lifetime: HistorySize,
    },
}

impl ChainConstants {
    /// Depth `K` after which a block enters the recorded history.
    pub fn confirmation_depth_k(&self) -> BlockNumber {
        let Self::V0 {
            confirmation_depth_k,
            ..
        } = self;
        *confirmation_depth_k
    }

    /// Era duration in blocks.
    pub fn era_duration(&self) -> BlockNumber {
        let Self::V0 { era_duration, .. } = self;
        *era_duration
    }

    /// Number of slots between slot arrival and when corresponding block can be produced.
    pub fn block_authoring_delay(&self) -> Slot {
        let Self::V0 {
            block_authoring_delay,
            ..
        } = self;
        *block_authoring_delay
    }

    /// Slot probability.
    pub fn slot_probability(&self) -> (u64, u64) {
        let Self::V0 {
            slot_probability, ..
        } = self;
        *slot_probability
    }

    /// The slot duration in milliseconds.
    pub fn slot_duration(&self) -> SlotDuration {
        let Self::V0 { slot_duration, .. } = self;
        *slot_duration
    }

    /// Number of latest archived segments that are considered "recent history".
    pub fn recent_segments(&self) -> HistorySize {
        let Self::V0 {
            recent_segments, ..
        } = self;
        *recent_segments
    }

    /// Fraction of pieces from the "recent history" (`recent_segments`) in each sector.
    pub fn recent_history_fraction(&self) -> (HistorySize, HistorySize) {
        let Self::V0 {
            recent_history_fraction,
            ..
        } = self;
        *recent_history_fraction
    }

    /// Minimum lifetime of a plotted sector, measured in archived segment.
    pub fn min_sector_lifetime(&self) -> HistorySize {
        let Self::V0 {
            min_sector_lifetime,
            ..
        } = self;
        *min_sector_lifetime
    }
}

/// Wrapped solution for the purposes of runtime interface.
#[derive(Debug, Encode, Decode)]
pub struct WrappedSolution(Solution<()>);

impl<RewardAddress> From<&Solution<RewardAddress>> for WrappedSolution {
    #[inline]
    fn from(solution: &Solution<RewardAddress>) -> Self {
        Self(Solution {
            public_key: solution.public_key,
            reward_address: (),
            sector_index: solution.sector_index,
            history_size: solution.history_size,
            piece_offset: solution.piece_offset,
            record_commitment: solution.record_commitment,
            record_witness: solution.record_witness,
            chunk: solution.chunk,
            chunk_witness: solution.chunk_witness,
            proof_of_space: solution.proof_of_space,
            data_slot: solution.data_slot.clone(),
        })
    }
}

/// Wrapped solution verification parameters for the purposes of runtime interface.
#[derive(Debug, Encode, Decode)]
pub struct WrappedVerifySolutionParams<'a>(Cow<'a, VerifySolutionParams>);

impl<'a> From<&'a VerifySolutionParams> for WrappedVerifySolutionParams<'a> {
    #[inline]
    fn from(value: &'a VerifySolutionParams) -> Self {
        Self(Cow::Borrowed(value))
    }
}

/// Wrapped proof of time output for the purposes of runtime interface.
#[derive(Debug, Encode, Decode)]
pub struct WrappedPotOutput(PotOutput);

impl From<PotOutput> for WrappedPotOutput {
    #[inline]
    fn from(value: PotOutput) -> Self {
        Self(value)
    }
}

#[cfg(feature = "std")]
sp_externalities::decl_extension! {
    /// A KZG extension.
    pub struct KzgExtension(Kzg);
}

#[cfg(feature = "std")]
impl KzgExtension {
    /// Create new instance.
    pub fn new(kzg: Kzg) -> Self {
        Self(kzg)
    }
}

#[cfg(feature = "std")]
sp_externalities::decl_extension! {
    /// A Poof of space extension.
    pub struct PosExtension(PosTableType);
}

#[cfg(feature = "std")]
impl PosExtension {
    /// Create new instance.
    pub fn new<PosTable>() -> Self
    where
        PosTable: Table,
    {
        Self(PosTable::TABLE_TYPE)
    }
}

#[cfg(feature = "std")]
sp_externalities::decl_extension! {
    /// A Poof of time extension.
    pub struct PotExtension(Box<dyn (Fn(BlockHash, SlotNumber, PotOutput, bool) -> bool) + Send + Sync>);
}

#[cfg(feature = "std")]
impl PotExtension {
    /// Create new instance.
    pub fn new(
        verifier: Box<dyn (Fn(BlockHash, SlotNumber, PotOutput, bool) -> bool) + Send + Sync>,
    ) -> Self {
        Self(verifier)
    }
}

/// PoC-2: see [`consensus::data_segment_commitment`].
#[cfg(feature = "std")]
pub fn derive_data_segment_commitment(
    kzg: &Kzg,
    source_record_commitments: &[RecordCommitment],
) -> Option<SegmentCommitment> {
    use std::num::NonZeroUsize;
    use std::sync::OnceLock;
    use subspace_core_primitives::hashes::blake3_254_hash_to_scalar;
    use subspace_core_primitives::segments::{ArchivedHistorySegment, RecordedHistorySegment};
    use subspace_erasure_coding::ErasureCoding;
    use subspace_kzg::{Commitment, Scalar};

    static ERASURE_CODING: OnceLock<ErasureCoding> = OnceLock::new();

    if source_record_commitments.len() != RecordedHistorySegment::NUM_RAW_RECORDS {
        return None;
    }
    let erasure_coding = ERASURE_CODING.get_or_init(|| {
        ErasureCoding::new(
            NonZeroUsize::new(ArchivedHistorySegment::NUM_PIECES.ilog2() as usize)
                .expect("Not zero; qed"),
        )
        .expect("Valid scale; qed")
    });
    let source = source_record_commitments
        .iter()
        .map(|commitment| Commitment::try_from(commitment).ok())
        .collect::<Option<Vec<_>>>()?;
    let extended = erasure_coding.extend_commitments(&source).ok()?;
    let polynomial = kzg
        .poly(
            &extended
                .iter()
                .map(|commitment| {
                    Scalar::try_from(blake3_254_hash_to_scalar(&commitment.to_bytes()))
                        .expect("Created by dedicated hash function; qed")
                })
                .collect::<Vec<_>>(),
        )
        .ok()?;
    kzg.commit(&polynomial).ok().map(SegmentCommitment::from)
}

/// Consensus-related runtime interface
#[runtime_interface]
pub trait Consensus {
    /// Verify whether solution is valid, returns solution distance that is `<= solution_range/2` on
    /// success.
    fn verify_solution(
        &mut self,
        solution: PassFatPointerAndDecode<WrappedSolution>,
        slot: SlotNumber,
        params: PassFatPointerAndDecode<WrappedVerifySolutionParams<'_>>,
    ) -> AllocateAndReturnByCodec<Result<SolutionRange, String>> {
        // TODO: we need to conditional compile for benchmarks here since
        //  benchmark externalities does not provide custom extensions.
        //  Remove this once the issue is resolved: https://github.com/paritytech/polkadot-sdk/issues/137
        #[cfg(feature = "runtime-benchmarks")]
        {
            subspace_verification::verify_solution::<ShimTable, _>(
                &solution.0,
                slot,
                &params.0,
                kzg_instance(),
            )
            .map_err(|error| error.to_string())
        }

        #[cfg(not(feature = "runtime-benchmarks"))]
        {
            use sp_externalities::ExternalitiesExt;
            use subspace_proof_of_space::PosTableType;
            #[cfg(feature = "std")]
            use subspace_proof_of_space::chia::ChiaTable;

            let pos_table_type = self
                .extension::<PosExtension>()
                .expect("No `PosExtension` associated for the current context!")
                .0;

            let kzg = &self
                .extension::<KzgExtension>()
                .expect("No `KzgExtension` associated for the current context!")
                .0;

            match pos_table_type {
                PosTableType::Chia => subspace_verification::verify_solution::<ChiaTable, _>(
                    &solution.0,
                    slot,
                    &params.0,
                    kzg,
                )
                .map_err(|error| error.to_string()),
                PosTableType::Shim => subspace_verification::verify_solution::<ShimTable, _>(
                    &solution.0,
                    slot,
                    &params.0,
                    kzg,
                )
                .map_err(|error| error.to_string()),
            }
        }
    }

    /// PoC-2: commitment of a data segment built from its source record commitments (AIP-6
    /// Section 3): extend them to the segment's 256 record commitments by erasure coding, then
    /// commit to their hashes, as the archiver does for history segments. `None` if the number of
    /// commitments is wrong or one is not a valid commitment.
    fn data_segment_commitment(
        &mut self,
        source_record_commitments: PassFatPointerAndDecode<Vec<RecordCommitment>>,
    ) -> AllocateAndReturnByCodec<Option<SegmentCommitment>> {
        #[cfg(feature = "runtime-benchmarks")]
        {
            derive_data_segment_commitment(kzg_instance(), &source_record_commitments)
        }

        #[cfg(not(feature = "runtime-benchmarks"))]
        {
            use sp_externalities::ExternalitiesExt;

            let kzg = &self
                .extension::<KzgExtension>()
                .expect("No `KzgExtension` associated for the current context!")
                .0;

            derive_data_segment_commitment(kzg, &source_record_commitments)
        }
    }

    /// Verify whether `proof_of_time` is valid at specified `slot` if built on top of `parent_hash`
    /// fork of the chain.
    fn is_proof_of_time_valid(
        &mut self,
        parent_hash: PassPointerAndReadCopy<BlockHash, 32>,
        slot: SlotNumber,
        proof_of_time: PassFatPointerAndDecode<WrappedPotOutput>,
        quick_verification: bool,
    ) -> bool {
        // TODO: we need to conditional compile for benchmarks here since
        //  benchmark externalities does not provide custom extensions.
        //  Remove this once the issue is resolved: https://github.com/paritytech/polkadot-sdk/issues/137
        #[cfg(feature = "runtime-benchmarks")]
        {
            let _ = (slot, parent_hash, proof_of_time, quick_verification);
            true
        }

        #[cfg(not(feature = "runtime-benchmarks"))]
        {
            use sp_externalities::ExternalitiesExt;

            let verifier = &self
                .extension::<PotExtension>()
                .expect("No `PotExtension` associated for the current context!")
                .0;

            verifier(parent_hash, slot, proof_of_time.0, quick_verification)
        }
    }
}

/// Proof of time parameters
#[derive(Debug, Clone, Encode, Decode, TypeInfo, MaxEncodedLen)]
pub enum PotParameters {
    /// Initial version of the parameters
    V0 {
        /// Number of iterations for proof of time per slot, corresponds to slot that directly
        /// follows parent block's slot and can change before slot for which block is produced
        slot_iterations: NonZeroU32,
        /// Optional next scheduled change of parameters
        next_change: Option<PotParametersChange>,
    },
}

impl PotParameters {
    /// Number of iterations for proof of time per slot, corresponds to slot that directly follows
    /// parent block's slot and can change before slot for which block is produced
    pub fn slot_iterations(&self) -> NonZeroU32 {
        let Self::V0 {
            slot_iterations, ..
        } = self;

        *slot_iterations
    }

    /// Get next proof of time parameters change if any
    pub fn next_parameters_change(&self) -> Option<PotParametersChange> {
        let Self::V0 { next_change, .. } = self;

        *next_change
    }
}

sp_api::decl_runtime_apis! {
    /// API necessary for block authorship with Subspace.
    #[api_version(3)]
    pub trait SubspaceApi<RewardAddress: Encode + Decode> {
        /// Proof of time parameters
        fn pot_parameters() -> PotParameters;

        /// Solution ranges.
        fn solution_ranges() -> SolutionRanges;

        /// Submit farmer vote that is essentially a header with bigger solution range than
        /// acceptable for block authoring. Only useful in an offchain context.
        fn submit_vote_extrinsic(
            signed_vote: SignedVote<
                NumberFor<Block>,
                Block::Hash,
                RewardAddress,
            >,
        );

        /// Size of the blockchain history
        fn history_size() -> HistorySize;

        /// How many pieces one sector is supposed to contain (max)
        fn max_pieces_in_sector() -> u16;

        /// Get the segment commitment of records for specified segment index
        fn segment_commitment(segment_index: SegmentIndex) -> Option<SegmentCommitment>;

        /// Returns `Vec<SegmentHeader>` if a given extrinsic has them.
        fn extract_segment_headers(ext: &Block::Extrinsic) -> Option<Vec<SegmentHeader >>;

        /// Checks if the extrinsic is an inherent.
        fn is_inherent(ext: &Block::Extrinsic) -> bool;

        /// Returns root plot public key in case block authoring is restricted.
        fn root_plot_public_key() -> Option<PublicKey>;

        /// Whether solution range adjustment is enabled.
        fn should_adjust_solution_range() -> bool;

        /// Get Subspace blockchain constants
        fn chain_constants() -> ChainConstants;

        /// Returns the consumed weight of the block.
        /// Available from api_version >= 2
        fn block_weight() -> Weight;

        /// PoC-2: number of history slots `H = ⌊φ · M⌋` (AIP-3 Section 5); equals
        /// `max_pieces_in_sector` while sectors have no data slots. The runtime is its one source.
        fn history_slots() -> u16;

        /// PoC-2: chain state a data-slot witness names, for verifying a solution in the block
        /// built on top of the block this is called at (block import, slot worker).
        fn data_slot_piece_check_params(witness: DataSlotWitness) -> DataSlotPieceCheckParams;

        /// PoC-2: latest live-set version active for solutions in the block built on top of the
        /// block this is called at; farmers fill data slots at it.
        fn active_live_set_version() -> Option<u32>;

        /// PoC-2: live list of a live-set version, in increasing order. Reads the version's whole
        /// tree; prefer `live_set_memberships`. `None` as there.
        fn live_set(version: u32) -> Option<Vec<DataSegmentIndex>>;

        /// PoC-2: the data segments at `live_indexes` of a live-set version and their proofs,
        /// each read along one path of the version's tree (AIP-3 Section 4a), in request order
        /// (`None` for an index out of range). `None` if the version is unknown or its tree is no
        /// longer kept: the runtime keeps the items of the active version, the one before it and
        /// newer ones, and only the root and length of older versions.
        fn live_set_memberships(
            version: u32,
            live_indexes: Vec<u64>,
        ) -> Option<Vec<Option<(DataSegmentIndex, subspace_core_primitives::solutions::LiveSetProof)>>>;

        /// PoC-2: number of data segments ever registered; every data segment index, so every
        /// entry of any live list, is below it.
        fn data_segment_count() -> u64;

        /// PoC-2: submit a storage ticket as an unsigned extrinsic (AIP-6 Section 5.4.4, stage
        /// E1). Only useful in an offchain context. The ticket is first checked at this block,
        /// so that a rejection says why; then the transaction pool validates it again.
        ///
        /// Changed in place (it returned `()`) without a version bump: like every PoC-2 method
        /// here it is new in `api_version(3)`, which no deployed chain has.
        fn submit_ticket_extrinsic(
            signed_ticket: SignedTicket<RewardAddress>,
        ) -> Result<(), TicketSubmissionError>;

        /// PoC-2: the ticket range `r_t` of the current era (AIP-6 Section 5.4.1), `None` while
        /// it cannot be computed yet.
        fn ticket_range() -> Option<SolutionRange>;

        /// PoC-2: the measured plotting rate `R̂` in sectors per day (AIP-6 Section 6), `None`
        /// while the estimator's window has too little data.
        fn plotting_rate_estimate() -> Option<u64>;

        /// PoC-2: root and length of a live-set version's list, without decoding the list.
        fn live_set_version_info(
            version: u32,
        ) -> Option<(subspace_core_primitives::hashes::Blake3Hash, u64)>;

        /// PoC-2: commitment and status of a data segment.
        fn data_segment(index: DataSegmentIndex) -> Option<(SegmentCommitment, DataSegmentStatus)>;

        /// AIP-8: segments from this index on get V1 headers with a hash root; the archiver reads
        /// it at each block it archives.
        fn segment_roots_from() -> Option<SegmentIndex>;

        /// PoC-4: ids of the blobs this extrinsic marks Live (AIP-7 `mark_live`). In the PoC a
        /// blob becomes Live through `Sudo::sudo(Subspace::set_blob_live { blob_id })`; an
        /// unwrapped `Subspace::set_blob_live` (should it become an inherent) is matched too.
        ///
        /// Decided from the call alone: a call that fails at dispatch (e.g. unknown or not yet
        /// closed blob) is still in the block body and is still returned.
        /// Callers that need certainty check the blob's data segments' status after the block.
        ///
        /// New in `api_version(3)` without a bump, like the PoC-2 methods above.
        fn extract_blob_live_marks(ext: &Block::Extrinsic) -> Vec<[u8; 32]>;

        /// PoC-4: data segments of a blob, in segment order; empty until the blob is closed.
        /// `None` if the blob is unknown.
        fn blob_data_segments(blob_id: [u8; 32]) -> Option<Vec<DataSegmentIndex>>;
    }
}

#[cfg(all(feature = "std", feature = "runtime-benchmarks"))]
fn kzg_instance() -> &'static Kzg {
    use std::sync::OnceLock;
    static KZG: OnceLock<Kzg> = OnceLock::new();

    KZG.get_or_init(Kzg::new)
}
