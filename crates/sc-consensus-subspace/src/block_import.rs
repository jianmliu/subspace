//! Block import for Subspace, which includes stateful verification and corresponding notifications.
//!
//! In most cases block import happens after stateless block verification using [`verifier`](crate::verifier),
//! the only exception to that is locally authored blocks.
//!
//! Since [`verifier`](crate::verifier) is stateless, the remaining checks in block import are those
//! that require presence of the parent block or its state in the database. Specifically for Proof
//! of Time individual checkpoints are assumed to be checked already and only PoT inputs need to be
//! checked to correspond to the state of the parent block.
//!
//! After all checks and right before importing the block notification ([`SubspaceLink::block_importing_notification_stream`])
//! will be sent that [`archiver`](crate::archiver) among other things is subscribed to.

use crate::archiver::SegmentHeadersStore;
use crate::das_fork_choice::MarkedSegments;
use crate::verifier::VerificationError;
use crate::{SubspaceLink, aux_schema, slot_worker};
use futures::StreamExt;
use futures::channel::mpsc;
use sc_client_api::BlockBackend;
use sc_client_api::backend::AuxStore;
use sc_consensus::StateAction;
use sc_consensus::block_import::{
    BlockCheckParams, BlockImport, BlockImportParams, ForkChoiceStrategy, ImportResult,
};
use sc_proof_of_time::source::pot_next_slot_input;
use sc_proof_of_time::verifier::PotVerifier;
use sp_api::{ApiError, ApiExt, ProvideRuntimeApi};
use sp_block_builder::BlockBuilder as BlockBuilderApi;
use sp_blockchain::HeaderBackend;
use sp_consensus_slots::Slot;
use sp_consensus_subspace::digests::{
    SubspaceDigestItems, extract_pre_digest, extract_subspace_digest_items,
};
use sp_consensus_subspace::inherents::{InherentType, SubspaceInherentData};
use sp_consensus_subspace::{PotNextSlotInput, SubspaceApi, SubspaceJustification};
use sp_inherents::{CreateInherentDataProviders, InherentDataProvider};
use sp_runtime::Justifications;
use sp_runtime::traits::{Block as BlockT, Header as HeaderT, NumberFor, One, Zero};
use sp_weights::constants::WEIGHT_REF_TIME_PER_MILLIS;
use std::marker::PhantomData;
use std::sync::Arc;
use std::time::Instant;
use subspace_core_primitives::sectors::SectorId;
use subspace_core_primitives::segments::{HistorySize, SegmentHeader, SegmentIndex};
use subspace_core_primitives::solutions::SolutionRange;
use subspace_core_primitives::{BlockNumber, PublicKey};
use subspace_proof_of_space::Table;
use subspace_verification::{PieceCheckParams, VerifySolutionParams, calculate_block_fork_weight};
use tracing::warn;

/// Maximum number of canonical heights to tombstone per block import.
const BLOCK_WEIGHT_SWEEP_BATCH: u32 = 10_000;

/// Notification with number of the block that is about to be imported and acknowledgement sender
/// that can be used to pause block production if desired.
#[derive(Debug, Clone)]
pub struct BlockImportingNotification<Block>
where
    Block: BlockT,
{
    /// Block number
    pub block_number: NumberFor<Block>,
    /// Sender for pausing the block import when operator is not fast enough to process
    /// the consensus block.
    pub acknowledgement_sender: mpsc::Sender<()>,
}
use subspace_verification::Error as VerificationPrimitiveError;

/// Errors encountered by the Subspace authorship task.
#[derive(Debug, thiserror::Error)]
pub enum Error<Header: HeaderT> {
    /// Inner block import error
    #[error("Inner block import error: {0}")]
    InnerBlockImportError(#[from] sp_consensus::Error),
    /// Error during digest item extraction
    #[error("Digest item error: {0}")]
    DigestItemError(#[from] sp_consensus_subspace::digests::Error),
    /// Parent unavailable. Cannot import
    #[error("Parent ({0}) of {1} unavailable. Cannot import")]
    ParentUnavailable(Header::Hash, Header::Hash),
    /// Genesis block unavailable. Cannot import
    #[error("Genesis block unavailable. Cannot import")]
    GenesisUnavailable,
    /// Slot number must increase
    #[error("Slot number must increase: parent slot: {0}, this slot: {1}")]
    SlotMustIncrease(Slot, Slot),
    /// Header has a bad seal
    #[error("Header {0:?} has a bad seal")]
    HeaderBadSeal(Header::Hash),
    /// Header is unsealed
    #[error("Header {0:?} is unsealed")]
    HeaderUnsealed(Header::Hash),
    /// Bad reward signature
    #[error("Bad reward signature on {0:?}")]
    BadRewardSignature(Header::Hash),
    /// Missing Subspace justification
    #[error("Missing Subspace justification")]
    MissingSubspaceJustification,
    /// Invalid Subspace justification
    #[error("Invalid Subspace justification: {0}")]
    InvalidSubspaceJustification(parity_scale_codec::Error),
    /// Invalid Subspace justification contents
    #[error("Invalid Subspace justification contents")]
    InvalidSubspaceJustificationContents,
    /// Invalid proof of time
    #[error("Invalid proof of time")]
    InvalidProofOfTime,
    /// Adding block authoring delay to the slot overflows
    #[error("Future slot of slot {0} overflows")]
    FutureSlotOverflow(Slot),
    /// Solution is outside of solution range
    #[error(
        "Solution distance {solution_distance} is outside of solution range \
        {half_solution_range} (half of actual solution range) for slot {slot}"
    )]
    OutsideOfSolutionRange {
        /// Time slot
        slot: Slot,
        /// Half of solution range
        half_solution_range: SolutionRange,
        /// Solution distance
        solution_distance: SolutionRange,
    },
    /// Invalid proof of space
    #[error("Invalid proof of space")]
    InvalidProofOfSpace,
    /// Invalid audit chunk offset
    #[error("Invalid audit chunk offset")]
    InvalidAuditChunkOffset,
    /// Invalid chunk
    #[error("Invalid chunk: {0}")]
    InvalidChunk(String),
    /// Invalid chunk witness
    #[error("Invalid chunk witness")]
    InvalidChunkWitness,
    /// Piece verification failed
    #[error("Piece verification failed")]
    InvalidPieceOffset {
        /// Time slot
        slot: Slot,
        /// Index of the piece that failed verification
        piece_offset: u16,
        /// How many pieces one sector is supposed to contain (max)
        max_pieces_in_sector: u16,
    },
    /// History size is in the future
    #[error("History size {solution} is in the future, current is {current}")]
    FutureHistorySize {
        /// Current history size
        current: HistorySize,
        /// History size solution was created for
        solution: HistorySize,
    },
    /// Piece verification failed
    #[error("Piece verification failed for slot {0}")]
    InvalidPiece(Slot),
    /// PoC-2: invalid data-slot solution (slot kind against the offset, live set, data segment)
    #[error("Invalid data-slot solution at slot {0}: {1}")]
    InvalidDataSlot(Slot, VerificationPrimitiveError),
    /// Block has invalid associated solution range
    #[error("Invalid solution range for block {0}")]
    InvalidSolutionRange(Header::Hash),
    /// Invalid set of segment headers
    #[error("Invalid set of segment headers")]
    InvalidSetOfSegmentHeaders,
    /// Stored segment header extrinsic was not found
    #[error("Stored segment header extrinsic was not found: {0:?}")]
    SegmentHeadersExtrinsicNotFound(Vec<SegmentHeader>),
    /// Segment header not found
    #[error("Segment header for index {0} not found")]
    SegmentHeaderNotFound(SegmentIndex),
    /// Different segment commitment found
    #[error(
        "Different segment commitment for segment index {0} was found in storage, likely fork \
        below archiving point"
    )]
    DifferentSegmentCommitment(SegmentIndex),
    /// Segment commitment not found
    #[error("Segment commitment for segment index {0} not found")]
    SegmentCommitmentNotFound(SegmentIndex),
    /// Sector expired
    #[error("Sector expired")]
    SectorExpired {
        /// Expiration history size
        expiration_history_size: HistorySize,
        /// Current history size
        current_history_size: HistorySize,
    },
    /// Invalid history size
    #[error("Invalid history size")]
    InvalidHistorySize,
    /// Only root plot public key is allowed
    #[error("Only root plot public key is allowed")]
    OnlyRootPlotPublicKeyAllowed,
    /// Check inherents error
    #[error("Checking inherents failed: {0}")]
    CheckInherents(sp_inherents::Error),
    /// Unhandled check inherents error
    #[error("Checking inherents unhandled error: {}", String::from_utf8_lossy(.0))]
    CheckInherentsUnhandled(sp_inherents::InherentIdentifier),
    /// Create inherents error.
    #[error("Creating inherents failed: {0}")]
    CreateInherents(sp_inherents::Error),
    /// Client error
    #[error(transparent)]
    Client(#[from] sp_blockchain::Error),
    /// Runtime Api error.
    #[error(transparent)]
    RuntimeApi(#[from] ApiError),
}

impl<Header> From<VerificationError<Header>> for Error<Header>
where
    Header: HeaderT,
{
    #[inline]
    fn from(error: VerificationError<Header>) -> Self {
        match error {
            VerificationError::HeaderBadSeal(block_hash) => Error::HeaderBadSeal(block_hash),
            VerificationError::HeaderUnsealed(block_hash) => Error::HeaderUnsealed(block_hash),
            VerificationError::BadRewardSignature(block_hash) => {
                Error::BadRewardSignature(block_hash)
            }
            VerificationError::MissingSubspaceJustification => Error::MissingSubspaceJustification,
            VerificationError::InvalidSubspaceJustification(error) => {
                Error::InvalidSubspaceJustification(error)
            }
            VerificationError::InvalidSubspaceJustificationContents => {
                Error::InvalidSubspaceJustificationContents
            }
            VerificationError::InvalidProofOfTime => Error::InvalidProofOfTime,
            VerificationError::FutureSlotOverflow(slot) => Error::FutureSlotOverflow(slot),
            VerificationError::VerificationError(slot, error) => match error {
                VerificationPrimitiveError::InvalidPieceOffset {
                    piece_offset,
                    max_pieces_in_sector,
                } => Error::InvalidPieceOffset {
                    slot,
                    piece_offset,
                    max_pieces_in_sector,
                },
                VerificationPrimitiveError::FutureHistorySize { current, solution } => {
                    Error::FutureHistorySize { current, solution }
                }
                VerificationPrimitiveError::InvalidPiece => Error::InvalidPiece(slot),
                // PoC-2: slot kind does not match the offset, or the data-slot piece check failed
                error @ (VerificationPrimitiveError::DataSlotPieceCheckUnavailable
                | VerificationPrimitiveError::HistoryPieceAtDataOffset { .. }
                | VerificationPrimitiveError::DataSlotWitnessAtHistoryOffset { .. }
                | VerificationPrimitiveError::InvalidHistorySlots { .. }
                | VerificationPrimitiveError::DataSlotParamsMismatch
                | VerificationPrimitiveError::EmptyDataSlot
                | VerificationPrimitiveError::DataSlotVersionNotActive { .. }
                | VerificationPrimitiveError::UnknownLiveSetVersion(_)
                | VerificationPrimitiveError::EmptyLiveSet
                | VerificationPrimitiveError::NotInLiveSet
                | VerificationPrimitiveError::UnknownDataSegment(_)
                | VerificationPrimitiveError::DataSegmentNotCounting(_)) => {
                    Error::InvalidDataSlot(slot, error)
                }
                VerificationPrimitiveError::OutsideSolutionRange {
                    half_solution_range,
                    solution_distance,
                } => Error::OutsideOfSolutionRange {
                    slot,
                    half_solution_range,
                    solution_distance,
                },
                VerificationPrimitiveError::InvalidProofOfSpace => Error::InvalidProofOfSpace,
                VerificationPrimitiveError::InvalidAuditChunkOffset => {
                    Error::InvalidAuditChunkOffset
                }
                VerificationPrimitiveError::InvalidChunk(error) => Error::InvalidChunk(error),
                VerificationPrimitiveError::InvalidChunkWitness => Error::InvalidChunkWitness,
                VerificationPrimitiveError::SectorExpired {
                    expiration_history_size,
                    current_history_size,
                } => Error::SectorExpired {
                    expiration_history_size,
                    current_history_size,
                },
                VerificationPrimitiveError::InvalidHistorySize => Error::InvalidHistorySize,
            },
        }
    }
}

impl<Header> From<Error<Header>> for String
where
    Header: HeaderT,
{
    #[inline]
    fn from(error: Error<Header>) -> String {
        error.to_string()
    }
}

/// A block-import handler for Subspace.
pub struct SubspaceBlockImport<PosTable, Block, Client, I, CIDP, AS>
where
    Block: BlockT,
{
    inner: I,
    client: Arc<Client>,
    subspace_link: SubspaceLink<Block>,
    create_inherent_data_providers: CIDP,
    segment_headers_store: SegmentHeadersStore<AS>,
    pot_verifier: PotVerifier,
    _pos_table: PhantomData<PosTable>,
}

impl<PosTable, Block, I, Client, CIDP, AS> Clone
    for SubspaceBlockImport<PosTable, Block, Client, I, CIDP, AS>
where
    Block: BlockT,
    I: Clone,
    CIDP: Clone,
{
    fn clone(&self) -> Self {
        SubspaceBlockImport {
            inner: self.inner.clone(),
            client: self.client.clone(),
            subspace_link: self.subspace_link.clone(),
            create_inherent_data_providers: self.create_inherent_data_providers.clone(),
            segment_headers_store: self.segment_headers_store.clone(),
            pot_verifier: self.pot_verifier.clone(),
            _pos_table: PhantomData,
        }
    }
}

impl<PosTable, Block, Client, I, CIDP, AS> SubspaceBlockImport<PosTable, Block, Client, I, CIDP, AS>
where
    PosTable: Table,
    Block: BlockT,
    Client: ProvideRuntimeApi<Block> + BlockBackend<Block> + HeaderBackend<Block> + AuxStore,
    Client::Api: BlockBuilderApi<Block> + SubspaceApi<Block, PublicKey> + ApiExt<Block>,
    CIDP: CreateInherentDataProviders<Block, ()> + Send + Sync + 'static,
    AS: AuxStore + Send + Sync + 'static,
    BlockNumber: From<NumberFor<Block>>,
{
    /// Produce a Subspace block-import object to be used later on in the construction of an import-queue.
    pub fn new(
        client: Arc<Client>,
        block_import: I,
        subspace_link: SubspaceLink<Block>,
        create_inherent_data_providers: CIDP,
        segment_headers_store: SegmentHeadersStore<AS>,
        pot_verifier: PotVerifier,
    ) -> Self {
        Self {
            client,
            inner: block_import,
            subspace_link,
            create_inherent_data_providers,
            segment_headers_store,
            pot_verifier,
            _pos_table: PhantomData,
        }
    }

    /// Blobs the block marks `Live` (AIP-7's `mark_live`; in this PoC the sudo call
    /// `set_blob_live`).
    fn blob_live_marks(
        &self,
        parent_hash: Block::Hash,
        extrinsics: &[Block::Extrinsic],
    ) -> Result<Vec<[u8; 32]>, Error<Block::Header>> {
        let runtime_api = self.client.runtime_api();
        let mut marks = Vec::new();
        for extrinsic in extrinsics {
            marks.extend(runtime_api.extract_blob_live_marks(parent_hash, extrinsic)?);
        }
        Ok(marks)
    }

    /// Data segments of `blobs` in the state at `at`, or `None` if one of them has none there
    /// (unknown, or not closed yet).
    fn blob_segments_at(
        &self,
        at: Block::Hash,
        blobs: &[[u8; 32]],
    ) -> Result<Option<Vec<u64>>, Error<Block::Header>> {
        let runtime_api = self.client.runtime_api();
        let mut segments = Vec::new();
        for &blob_id in blobs {
            match runtime_api.blob_data_segments(at, blob_id)? {
                Some(blob_segments) if !blob_segments.is_empty() => {
                    segments.extend(blob_segments.into_iter().map(|segment| segment.0));
                }
                _ => return Ok(None),
            }
        }
        Ok(Some(segments))
    }

    async fn block_import_verification(
        &self,
        block_hash: Block::Hash,
        header: Block::Header,
        extrinsics: Option<Vec<Block::Extrinsic>>,
        root_plot_public_key: &Option<PublicKey>,
        subspace_digest_items: &SubspaceDigestItems<PublicKey>,
        justifications: &Option<Justifications>,
    ) -> Result<(), Error<Block::Header>> {
        let block_number = *header.number();
        let parent_hash = *header.parent_hash();

        let pre_digest = &subspace_digest_items.pre_digest;
        if let Some(root_plot_public_key) = root_plot_public_key
            && &pre_digest.solution().public_key != root_plot_public_key
        {
            // Only root plot public key is allowed.
            return Err(Error::OnlyRootPlotPublicKeyAllowed);
        }

        let parent_header = self
            .client
            .header(parent_hash)?
            .ok_or(Error::ParentUnavailable(parent_hash, block_hash))?;

        let parent_pre_digest = extract_pre_digest(&parent_header)?;
        let parent_slot = parent_pre_digest.slot();

        // Make sure that slot number is strictly increasing
        if pre_digest.slot() <= parent_slot {
            return Err(Error::SlotMustIncrease(parent_slot, pre_digest.slot()));
        }

        let parent_subspace_digest_items = if block_number.is_one() {
            None
        } else {
            Some(extract_subspace_digest_items::<_, PublicKey>(
                &parent_header,
            )?)
        };

        let correct_solution_range = if block_number.is_one() {
            slot_worker::extract_solution_ranges_for_block(self.client.as_ref(), parent_hash)?.0
        } else {
            let parent_subspace_digest_items = parent_subspace_digest_items
                .as_ref()
                .expect("Always Some for non-first block; qed");

            match parent_subspace_digest_items.next_solution_range {
                Some(solution_range) => solution_range,
                None => parent_subspace_digest_items.solution_range,
            }
        };

        if subspace_digest_items.solution_range != correct_solution_range {
            return Err(Error::InvalidSolutionRange(block_hash));
        }

        let chain_constants = self.subspace_link.chain_constants();

        // For PoT justifications we only need to check the seed and number of checkpoints, the rest
        // was already checked during stateless block verification.
        {
            let Some(subspace_justification) = justifications
                .as_ref()
                .and_then(|justifications| {
                    justifications
                        .iter()
                        .find_map(SubspaceJustification::try_from_justification)
                })
                .transpose()
                .map_err(Error::InvalidSubspaceJustification)?
            else {
                return Err(Error::MissingSubspaceJustification);
            };

            let SubspaceJustification::PotCheckpoints { seed, checkpoints } =
                subspace_justification;

            let future_slot = Slot::from(
                pre_digest
                    .slot()
                    .checked_add(*chain_constants.block_authoring_delay())
                    .ok_or(Error::FutureSlotOverflow(pre_digest.slot()))?,
            );

            if block_number.is_one() {
                // In case of first block seed must match genesis seed
                if seed != self.pot_verifier.genesis_seed() {
                    return Err(Error::InvalidSubspaceJustificationContents);
                }

                // Number of checkpoints must match future slot number
                if checkpoints.len() as u64 != *future_slot {
                    return Err(Error::InvalidSubspaceJustificationContents);
                }
            } else {
                let parent_subspace_digest_items = parent_subspace_digest_items
                    .as_ref()
                    .expect("Always Some for non-first block; qed");

                // Can't overflow since parent slot is below this block's slot, whose future slot
                // was checked above
                let parent_future_slot = parent_slot + chain_constants.block_authoring_delay();

                let correct_input_parameters = PotNextSlotInput::derive(
                    subspace_digest_items.pot_slot_iterations,
                    parent_future_slot,
                    parent_subspace_digest_items
                        .pre_digest
                        .pot_info()
                        .future_proof_of_time(),
                    &subspace_digest_items.pot_parameters_change,
                );

                if seed != correct_input_parameters.seed {
                    return Err(Error::InvalidSubspaceJustificationContents);
                }

                // Number of checkpoints must match number of proofs that were not yet seen on chain
                if checkpoints.len() as u64 != (*future_slot - *parent_future_slot) {
                    return Err(Error::InvalidSubspaceJustificationContents);
                }
            }

            // This is checked last, since it walks over all slots between the parent and this
            // block, whose number is bounded by the number of checkpoints checked above
            let runtime_api = self.client.runtime_api();
            let parent_pot_parameters = runtime_api
                .pot_parameters(parent_hash)
                .map_err(|_| Error::ParentUnavailable(parent_hash, block_hash))?;

            let pot_input = pot_next_slot_input::<Block>(
                parent_header.number(),
                parent_slot,
                &parent_pot_parameters,
                self.pot_verifier.genesis_seed(),
                parent_pre_digest.pot_info().proof_of_time(),
            );

            // Ensure proof of time is valid according to parent block
            if !self.pot_verifier.is_output_valid(
                pot_input,
                pre_digest.slot() - parent_slot,
                pre_digest.pot_info().proof_of_time(),
                parent_pot_parameters.next_parameters_change(),
            ) {
                return Err(Error::InvalidProofOfTime);
            }
        }

        let sector_id = SectorId::new(
            pre_digest.solution().public_key.hash(),
            pre_digest.solution().sector_index,
            pre_digest.solution().history_size,
        );

        let max_pieces_in_sector = self
            .client
            .runtime_api()
            .max_pieces_in_sector(parent_hash)?;
        // PoC-2: `H` and the data-slot chain state come from the runtime, the one source that
        // `pallet-subspace` also uses for votes (AIP-3 Sections 5 and 7)
        let history_slots = self.client.runtime_api().history_slots(parent_hash)?;
        let solution = pre_digest.solution();
        let data_slot = match &solution.data_slot {
            Some(witness) => Some(
                self.client
                    .runtime_api()
                    .data_slot_piece_check_params(parent_hash, witness.clone())?,
            ),
            None => None,
        };
        // Offsets from `H` up are data slots: their piece is checked against its data segment
        // (one derivation over `H`, shared with the verifier)
        let segment_commitment = if let Some(piece_index) =
            subspace_verification::history_piece_index(
                &sector_id,
                solution.piece_offset,
                solution.history_size,
                history_slots,
                chain_constants.recent_segments(),
                chain_constants.recent_history_fraction(),
            ) {
            let segment_index = piece_index.segment_index();

            self.segment_headers_store
                .get_segment_header(segment_index)
                .map(|segment_header| segment_header.segment_commitment())
                .ok_or(Error::SegmentCommitmentNotFound(segment_index))?
        } else {
            // Data slot: its piece is checked against its data segment, never this value
            subspace_core_primitives::segments::SegmentCommitment::default()
        };

        let sector_expiration_check_segment_commitment = self
            .segment_headers_store
            .get_segment_header(
                subspace_digest_items
                    .pre_digest
                    .solution()
                    .history_size
                    .sector_expiration_check(chain_constants.min_sector_lifetime())
                    .ok_or(Error::InvalidHistorySize)?
                    .segment_index(),
            )
            .map(|segment_header| segment_header.segment_commitment());

        // Piece is not checked during initial block verification because it requires access to
        // segment header and runtime, check it now.
        subspace_verification::verify_solution::<PosTable, _>(
            pre_digest.solution(),
            // Slot was already checked during initial block verification
            pre_digest.slot().into(),
            &VerifySolutionParams {
                proof_of_time: subspace_digest_items.pre_digest.pot_info().proof_of_time(),
                solution_range: subspace_digest_items.solution_range,
                piece_check_params: Some(PieceCheckParams {
                    max_pieces_in_sector,
                    history_slots,
                    segment_commitment,
                    recent_segments: chain_constants.recent_segments(),
                    recent_history_fraction: chain_constants.recent_history_fraction(),
                    min_sector_lifetime: chain_constants.min_sector_lifetime(),
                    current_history_size: self.client.runtime_api().history_size(parent_hash)?,
                    sector_expiration_check_segment_commitment,
                    // PoC-2: chain state the data-slot witness names (AIP-3 Section 7)
                    data_slot,
                }),
            },
            &self.subspace_link.kzg,
        )
        .map_err(|error| VerificationError::VerificationError(pre_digest.slot(), error))?;

        // If the body is passed through, we need to use the runtime to check that the
        // internally-set timestamp in the inherents actually matches the slot set in the seal
        // and segment headers in the inherents are set correctly.
        if let Some(extrinsics) = extrinsics {
            let create_inherent_data_providers = self
                .create_inherent_data_providers
                .create_inherent_data_providers(parent_hash, ())
                .await
                .map_err(|error| Error::Client(sp_blockchain::Error::from(error)))?;

            let mut inherent_data = create_inherent_data_providers
                .create_inherent_data()
                .await
                .map_err(Error::CreateInherents)?;

            // AIP-7 approach A: while the archiving guard holds this node's archiving, it does not
            // know yet the segment headers this block must carry. It takes the block's own; the
            // digest check below records their commitments, which the archiver checks once it
            // archives those segments, and blocks that carried other ones become invalid.
            if let Some(das) = self.subspace_link.das_fork_choice()
                && das.is_held_for(u64::from(BlockNumber::from(block_number)))
            {
                let runtime_api = self.client.runtime_api();
                let mut segment_headers = Vec::new();
                for extrinsic in &extrinsics {
                    if let Some(headers) =
                        runtime_api.extract_segment_headers(parent_hash, extrinsic)?
                    {
                        segment_headers.extend(headers);
                    }
                }
                das.record_carried(
                    u64::from(BlockNumber::from(block_number)),
                    block_hash,
                    segment_headers.clone(),
                );
                inherent_data.replace_subspace_inherent_data(InherentType { segment_headers });
            }

            let inherent_res = self.client.runtime_api().check_inherents(
                parent_hash,
                Block::new(header, extrinsics).into(),
                inherent_data,
            )?;

            if !inherent_res.ok() {
                for (i, e) in inherent_res.into_errors() {
                    match create_inherent_data_providers
                        .try_handle_error(&i, &e)
                        .await
                    {
                        Some(res) => res.map_err(Error::CheckInherents)?,
                        None => return Err(Error::CheckInherentsUnhandled(i)),
                    }
                }
            }
        }

        Ok(())
    }
}

#[async_trait::async_trait]
impl<PosTable, Block, Client, Inner, CIDP, AS> BlockImport<Block>
    for SubspaceBlockImport<PosTable, Block, Client, Inner, CIDP, AS>
where
    PosTable: Table,
    Block: BlockT,
    Inner: BlockImport<Block, Error = sp_consensus::Error> + Send + Sync,
    Client: ProvideRuntimeApi<Block>
        + BlockBackend<Block>
        + HeaderBackend<Block>
        + AuxStore
        + Send
        + Sync,
    Client::Api: BlockBuilderApi<Block> + SubspaceApi<Block, PublicKey> + ApiExt<Block>,
    CIDP: CreateInherentDataProviders<Block, ()> + Send + Sync + 'static,
    AS: AuxStore + Send + Sync + 'static,
    BlockNumber: From<NumberFor<Block>>,
{
    type Error = Error<Block::Header>;

    async fn import_block(
        &self,
        mut block: BlockImportParams<Block>,
    ) -> Result<ImportResult, Self::Error> {
        let block_hash = block.post_hash();
        let block_number = *block.header.number();

        // Early exit if the block is already in the chain, and never treat it as the best block.
        match self.client.status(block_hash)? {
            sp_blockchain::BlockStatus::InChain => {
                block.fork_choice = Some(ForkChoiceStrategy::Custom(false));
                return self
                    .inner
                    .import_block(block)
                    .await
                    .map_err(Error::InnerBlockImportError);
            }
            sp_blockchain::BlockStatus::Unknown => {}
        }

        let subspace_digest_items = extract_subspace_digest_items(&block.header)?;

        // Only do import verification if we do not have the state already. If state needs to be
        // applied this means verification and execution already happened before and doesn't need to
        // be done again here (often can't because parent block would be missing in special sync
        // modes).
        if !matches!(block.state_action, StateAction::ApplyChanges(_)) {
            let root_plot_public_key = self
                .client
                .runtime_api()
                .root_plot_public_key(*block.header.parent_hash())?;

            self.block_import_verification(
                block_hash,
                block.header.clone(),
                block.body.clone(),
                &root_plot_public_key,
                &subspace_digest_items,
                &block.justifications,
            )
            .await?;
        }

        // Find the solution range weight of the chain with the parent block at its tip.
        let parent_weight = if block_number.is_one() {
            // The genesis block is given a zero fork weight.
            0
        } else {
            // Parent block fork weight might be missing in special sync modes where the block is
            // imported in the middle of the blockchain history directly. For forks off the same
            // parent, this doesn't change the comparison outcome.
            //
            // For forks off different parents, this only changes the outcome if the fork is over an
            // era transition. (Solution ranges are fixed within the same era.) In this case, the
            // rest of the connected nodes will quickly converge, because they have weights starting
            // further back. This convergence will overwhelm the inconsistent fork choices of any
            // nodes that are currently snap syncing.
            aux_schema::load_block_weight(self.client.as_ref(), block.header.parent_hash())?
                .unwrap_or_default()
        };

        // We prioritise narrower (numerically smaller) solution ranges, using an inverse
        // calculation.
        let added_weight = calculate_block_fork_weight(subspace_digest_items.solution_range);
        let total_weight = parent_weight.saturating_add(added_weight);

        aux_schema::write_block_weight(block_hash, total_weight, |values| {
            block
                .auxiliary
                .extend(values.iter().map(|(k, v)| (k.to_vec(), Some(v.to_vec()))))
        });

        {
            let cleaned_to = aux_schema::load_block_weight_cleaned_to::<NumberFor<Block>, _>(
                self.client.as_ref(),
            )?
            .unwrap_or_else(Zero::zero);
            let finalized = self.client.info().finalized_number;
            let batch: NumberFor<Block> = BLOCK_WEIGHT_SWEEP_BATCH.into();
            let entries = aux_schema::build_canonical_sweep_entries(
                cleaned_to,
                finalized,
                batch,
                |height| self.client.hash(height),
            )?;
            block.auxiliary.extend(entries);
        }

        // AIP-7 approach A: segments this node has not archived yet because its archiving is held
        let held_das = self
            .subspace_link
            .das_fork_choice()
            .filter(|das| das.is_held_for(u64::from(BlockNumber::from(block_number))));
        for (&segment_index, segment_commitment) in &subspace_digest_items.segment_commitments {
            let Some(found_segment_header) =
                self.segment_headers_store.get_segment_header(segment_index)
            else {
                if let Some(das) = held_das {
                    das.record_unverified(segment_index, block_hash, *segment_commitment);
                    continue;
                }
                return Err(Error::SegmentHeaderNotFound(segment_index));
            };
            let found_segment_commitment = found_segment_header.segment_commitment();

            if &found_segment_commitment != segment_commitment {
                warn!(
                    "Different segment commitment for segment index {} was found in storage, \
                    likely fork below archiving point. expected {:?}, found {:?}",
                    segment_index, segment_commitment, found_segment_commitment
                );
                return Err(Error::DifferentSegmentCommitment(segment_index));
            }
        }

        // The fork choice rule is the largest fork solution range weight.
        //
        // This almost always prioritises:
        // - the longest chain (the largest number of solutions), and if there is a tie
        // - the strictest solutions (the numerically smallest solution ranges).
        //
        // If these totals are equal:
        // - each node keeps the block it already chose (the one that it processed first).
        //
        // If there is no previous best block, or the old best block is missing a weight, or has a
        // zero weight:
        // - the new block is chosen as the best block, as long as it has a non-zero weight.
        // (The only blocks with zero weights are in the test runtime.)
        //
        // Solution ranges only change at the end of each era, where different block times can make
        // the range in each fork different. This can lead to some edge cases:
        // - one fork accepts a solution as within its range, but another with a narrower range
        //   does not, or
        // - a fork with a narrower range outweighs a fork with a wider range, leading to a reorg
        //   to a fork with fewer blocks.
        //
        // But these will be resolved with very high probability after a few blocks, assuming the
        // network is well-connected.
        // AIP-7: blobs marked `Live` whose data segments are read once the block is imported
        let mut marks_after_execution = Vec::new();
        let fork_choice = {
            let info = self.client.info();

            let last_best_weight = if &info.best_hash == block.header.parent_hash() {
                // The "parent is genesis" case is already covered when loading parent weight, so we don't
                // need to cover it again here.
                parent_weight
            } else {
                // The best block weight might be missing in special sync modes where the block is
                // imported in the middle of the blockchain history, right after importing genesis.
                aux_schema::load_block_weight(&*self.client, info.best_hash)?.unwrap_or_default()
            };

            // AIP-7 (PoC-4 step 5): a block that marks a blob `Live` before its data is available
            // to this node, or a block above one, does not count until the data arrives
            let acceptable = match self.subspace_link.das_fork_choice() {
                Some(das) => {
                    let parent_hash = *block.header.parent_hash();
                    let marks = match &block.body {
                        Some(extrinsics) => self.blob_live_marks(parent_hash, extrinsics)?,
                        None => Vec::new(),
                    };
                    // A blob closed in this block has its data segments only once the block
                    // has executed: those are read after import
                    let contested = if marks.is_empty() {
                        None
                    } else {
                        Some(match self.blob_segments_at(parent_hash, &marks)? {
                            Some(segments) => MarkedSegments::Known(segments),
                            None => {
                                marks_after_execution = marks;
                                MarkedSegments::AfterExecution
                            }
                        })
                    };
                    das.note_block(
                        self.client.as_ref(),
                        block_hash,
                        parent_hash,
                        u64::from(BlockNumber::from(block_number)),
                        contested,
                    )
                }
                None => true,
            };

            ForkChoiceStrategy::Custom(acceptable && total_weight > last_best_weight)
        };
        block.fork_choice = Some(fork_choice);

        let (acknowledgement_sender, mut acknowledgement_receiver) = mpsc::channel(0);

        self.subspace_link
            .block_importing_notification_sender
            .notify(move || BlockImportingNotification {
                block_number,
                acknowledgement_sender,
            });

        while acknowledgement_receiver.next().await.is_some() {
            // Wait for all the acknowledgements to finish.
        }

        let start = Instant::now();

        let parent_hash = *block.header.parent_hash();
        let result = self.inner.import_block(block).await;
        if let Some(das) = self.subspace_link.das_fork_choice() {
            match &result {
                Ok(ImportResult::Imported(_)) => {
                    if !marks_after_execution.is_empty() {
                        // A blob that has no data segments even after the block (its call
                        // failed) was not marked `Live`; on a runtime error the block stays
                        // pending
                        let runtime_api = self.client.runtime_api();
                        let segments = marks_after_execution
                            .iter()
                            .map(|&blob_id| runtime_api.blob_data_segments(block_hash, blob_id))
                            .collect::<Result<Vec<_>, _>>();
                        match segments {
                            Ok(segments) => das.resolve_segments(
                                block_hash,
                                segments
                                    .into_iter()
                                    .flatten()
                                    .flatten()
                                    .map(|segment| segment.0)
                                    .collect(),
                            ),
                            Err(error) => warn!(
                                ?block_hash,
                                %error,
                                "AIP-7: data segments of a block's Live marks not found"
                            ),
                        }
                    }
                    das.note_imported(block_hash, parent_hash)
                }
                Ok(ImportResult::AlreadyInChain) => {}
                Ok(_) | Err(_) => das.forget(block_hash),
            }
        }
        let result = result.map_err(Error::InnerBlockImportError)?;

        let actual_execution_time_ms = start.elapsed().as_millis();

        let runtime_api = self.client.runtime_api();
        let best_hash = self.client.info().best_hash;
        let subspace_api_version = runtime_api
            .api_version::<dyn SubspaceApi<Block, PublicKey>>(best_hash)
            .ok()
            .flatten()
            // It is safe to return a default version of 1, since there will always be version 1.
            .unwrap_or(1);

        if subspace_api_version < 2 {
            return Ok(result);
        }

        // this is the actual reference execution time for the given block weight.
        // but we need add some buffer here to allow for block import processing
        // apart from the actual execution. A 200ms should be good enough.
        let reference_execution_time_ms =
            (runtime_api.block_weight(best_hash)?.ref_time() / WEIGHT_REF_TIME_PER_MILLIS) + 200;

        if actual_execution_time_ms > reference_execution_time_ms as u128 {
            warn!(
                ?best_hash,
                ?reference_execution_time_ms,
                "Slow Consensus block execution, took {actual_execution_time_ms} ms"
            );
        }

        Ok(result)
    }

    async fn check_block(
        &self,
        block: BlockCheckParams<Block>,
    ) -> Result<ImportResult, Self::Error> {
        self.inner.check_block(block).await.map_err(Into::into)
    }
}
