//! Verification primitives for Subspace.
#![forbid(unsafe_code)]
#![warn(rust_2018_idioms, missing_debug_implementations, missing_docs)]
#![cfg_attr(feature = "kzg", feature(portable_simd))]
#![cfg_attr(not(feature = "std"), no_std)]

#[cfg(not(feature = "std"))]
extern crate alloc;

#[cfg(not(feature = "std"))]
use alloc::string::String;
#[cfg(all(feature = "kzg", not(feature = "std")))]
use alloc::vec::Vec;
use core::mem;
#[cfg(feature = "kzg")]
use core::num::NonZeroU64;
#[cfg(feature = "kzg")]
use core::simd::Simd;
use parity_scale_codec::{Decode, Encode, MaxEncodedLen};
use scale_info::TypeInfo;
use schnorrkel::SignatureError;
use schnorrkel::context::SigningContext;
use subspace_core_primitives::data_slots::{
    DataSegmentStatus, DataSlotTarget, derive_data_slot, verify_live_set_membership,
};
#[cfg(feature = "kzg")]
use subspace_core_primitives::hashes::blake3_254_hash_to_scalar;
use subspace_core_primitives::hashes::{Blake3Hash, blake3_hash_list, blake3_hash_with_key};
#[cfg(feature = "kzg")]
use subspace_core_primitives::pieces::{PieceArray, Record, RecordWitness};
use subspace_core_primitives::pieces::{PieceIndex, PieceOffset};
use subspace_core_primitives::pot::PotOutput;
use subspace_core_primitives::sectors::{EMPTY_DATA_SLOT_VERSION, SectorId, SectorSlotChallenge};
#[cfg(feature = "kzg")]
use subspace_core_primitives::segments::ArchivedHistorySegment;
use subspace_core_primitives::segments::{DataSegmentIndex, HistorySize, SegmentCommitment};
#[cfg(feature = "kzg")]
use subspace_core_primitives::solutions::Solution;
use subspace_core_primitives::solutions::{DataSlotWitness, RewardSignature, SolutionRange};
use subspace_core_primitives::{BlockForkWeight, BlockNumber, PublicKey, ScalarBytes, SlotNumber};
#[cfg(feature = "kzg")]
use subspace_kzg::{Commitment, Kzg, Scalar, Witness};
#[cfg(feature = "kzg")]
use subspace_proof_of_space::Table;

/// Errors encountered by the Subspace consensus primitives.
#[derive(Debug, Eq, PartialEq, thiserror::Error)]
pub enum Error {
    /// Invalid piece offset
    #[error("Piece verification failed")]
    InvalidPieceOffset {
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
    /// Sector expired
    #[error("Sector expired")]
    SectorExpired {
        /// Expiration history size
        expiration_history_size: HistorySize,
        /// Current history size
        current_history_size: HistorySize,
    },
    /// Piece verification failed
    #[error("Piece verification failed")]
    InvalidPiece,
    /// PoC-2: a data-slot solution reached the history-slot piece check. Its piece is checked
    /// against the live set and the data-segment chain instead (AIP-3 Section 7), which callers
    /// must do; until they do, such solutions are rejected rather than checked as history pieces.
    #[error("Data-slot piece check is not available here")]
    DataSlotPieceCheckUnavailable,
    /// PoC-2: a solution without a data-slot witness at a data-slot offset, i.e. a history piece
    /// stored in a data slot
    #[error("History piece at data-slot offset {piece_offset} (history slots: {history_slots})")]
    HistoryPieceAtDataOffset {
        /// Offset of the piece
        piece_offset: u16,
        /// `H`, the number of history slots
        history_slots: u16,
    },
    /// PoC-2: a solution with a data-slot witness at a history-slot offset
    #[error(
        "Data-slot witness at history-slot offset {piece_offset} (history slots: {history_slots})"
    )]
    DataSlotWitnessAtHistoryOffset {
        /// Offset of the piece
        piece_offset: u16,
        /// `H`, the number of history slots
        history_slots: u16,
    },
    /// PoC-2: `history_slots` exceeds `max_pieces_in_sector` in the piece-check parameters
    #[error("History slots {history_slots} exceed max pieces in sector {max_pieces_in_sector}")]
    InvalidHistorySlots {
        /// `H`
        history_slots: u16,
        /// `M`
        max_pieces_in_sector: u16,
    },
    /// PoC-2: the data-slot parameters were resolved for another version or data segment than
    /// the solution's witness names
    #[error("Data-slot check parameters do not match the solution's witness")]
    DataSlotParamsMismatch,
    /// PoC-2: the witness names the empty-slot version (AIP-6 Section 5.6)
    #[error("Solution from an empty data slot")]
    EmptyDataSlot,
    /// PoC-2: the witness's live-set version is not active for verification yet (newer than the
    /// latest version that is at least `D_v` blocks old, or no version is active)
    #[error("Live-set version {version} is not active (active: {active_version:?})")]
    DataSlotVersionNotActive {
        /// Version in the witness
        version: u32,
        /// Latest active version, if any
        active_version: Option<u32>,
    },
    /// PoC-2: the root of the witness's live-set version is not known
    #[error("Unknown live-set version {0}")]
    UnknownLiveSetVersion(u32),
    /// PoC-2: the witness claims an empty live list
    #[error("Empty live set")]
    EmptyLiveSet,
    /// PoC-2: the live-set proof does not place the data segment at the slot's derived index
    #[error("Data segment is not at the data slot's index of the live set")]
    NotInLiveSet,
    /// PoC-2: the data segment is not known to the chain
    #[error("Unknown data segment {0:?}")]
    UnknownDataSegment(DataSegmentIndex),
    /// PoC-2: the data segment's status does not count for solutions
    #[error("Data segment status {0:?} does not count for solutions")]
    DataSegmentNotCounting(DataSegmentStatus),
    /// Solution is outside of challenge range
    #[error(
        "Solution distance {solution_distance} is outside of solution range \
        {half_solution_range} (half of actual solution range)"
    )]
    OutsideSolutionRange {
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
    /// Invalid history size
    #[error("Invalid history size")]
    InvalidHistorySize,
}

/// Check the reward signature validity.
pub fn check_reward_signature(
    hash: &[u8],
    signature: &RewardSignature,
    public_key: &PublicKey,
    reward_signing_context: &SigningContext,
) -> Result<(), SignatureError> {
    // The Ristretto identity (all-zero encoding) is a valid sr25519 public key under which a
    // forged signature verifies for arbitrary data, so reject it. Generated sr25519 keys are
    // not the identity.
    if public_key.as_ref().iter().all(|byte| *byte == 0) {
        return Err(SignatureError::InvalidKey);
    }

    let public_key = schnorrkel::PublicKey::from_bytes(public_key.as_ref())?;
    let signature = schnorrkel::Signature::from_bytes(signature.as_ref())?;
    public_key.verify(reward_signing_context.bytes(hash), &signature)
}

/// Calculates solution distance for given parameters, is used as a primitive to check whether
/// solution distance is within solution range (see [`is_within_solution_range()`]).
fn calculate_solution_distance(
    global_challenge: &Blake3Hash,
    chunk: &[u8; 32],
    sector_slot_challenge: &SectorSlotChallenge,
) -> SolutionRange {
    let audit_chunk = blake3_hash_with_key(sector_slot_challenge, chunk);
    let audit_chunk_as_solution_range: SolutionRange = SolutionRange::from_le_bytes(
        *audit_chunk
            .as_chunks::<{ mem::size_of::<SolutionRange>() }>()
            .0
            .iter()
            .next()
            .expect("Solution range is smaller in size than global challenge; qed"),
    );
    let global_challenge_as_solution_range: SolutionRange = SolutionRange::from_le_bytes(
        *global_challenge
            .as_chunks::<{ mem::size_of::<SolutionRange>() }>()
            .0
            .iter()
            .next()
            .expect("Solution range is smaller in size than global challenge; qed"),
    );
    subspace_core_primitives::solutions::bidirectional_distance(
        &global_challenge_as_solution_range,
        &audit_chunk_as_solution_range,
    )
}

/// Returns `Some(solution_distance)` if solution distance is within the solution range for provided
/// parameters.
pub fn is_within_solution_range(
    global_challenge: &Blake3Hash,
    chunk: &[u8; 32],
    sector_slot_challenge: &SectorSlotChallenge,
    solution_range: SolutionRange,
) -> Option<SolutionRange> {
    let solution_distance =
        calculate_solution_distance(global_challenge, chunk, sector_slot_challenge);
    (solution_distance <= solution_range / 2).then_some(solution_distance)
}

/// PoC-2: the history piece a history slot holds, drawn over the `history_slots` (`H = ⌊φ · M⌋`)
/// as AIP-3 Section 5 specifies, or `None` for a data slot (`piece_offset >= history_slots`).
///
/// The one derivation shared by `verify_solution` (the piece's position) and its callers (block
/// import, the slot worker and `pallet-subspace` votes look up the segment commitment of
/// `segment_index()`), so a regression to `M` cannot reach only some of them. `H` and `M` pick the
/// same position within a segment and differ only in the segment, beyond the minimum history
/// size and for recent-history offsets.
pub fn history_piece_index(
    sector_id: &SectorId,
    piece_offset: PieceOffset,
    history_size: HistorySize,
    history_slots: u16,
    recent_segments: HistorySize,
    recent_history_fraction: (HistorySize, HistorySize),
) -> Option<PieceIndex> {
    (u16::from(piece_offset) < history_slots).then(|| {
        sector_id.derive_piece_index(
            piece_offset,
            history_size,
            history_slots,
            recent_segments,
            recent_history_fraction,
        )
    })
}

/// Parameters for checking piece validity
#[derive(Debug, Clone, Encode, Decode, MaxEncodedLen)]
pub struct PieceCheckParams {
    /// How many pieces one sector is supposed to contain (max)
    pub max_pieces_in_sector: u16,
    /// PoC-2: number of history slots `H = ⌊φ · M⌋` (AIP-3 Section 5). Offsets below `H` are
    /// history slots and offsets from `H` up are data slots. Equal to `max_pieces_in_sector` while
    /// sectors have no data slots.
    pub history_slots: u16,
    /// Segment commitment of segment to which piece belongs
    pub segment_commitment: SegmentCommitment,
    /// Number of latest archived segments that are considered "recent history"
    pub recent_segments: HistorySize,
    /// Fraction of pieces from the "recent history" (`recent_segments`) in each sector
    pub recent_history_fraction: (HistorySize, HistorySize),
    /// Minimum lifetime of a plotted sector, measured in archived segment
    pub min_sector_lifetime: HistorySize,
    /// Current size of the history
    pub current_history_size: HistorySize,
    /// Segment commitment at `min_sector_lifetime` from sector creation (if exists)
    pub sector_expiration_check_segment_commitment: Option<SegmentCommitment>,
    /// PoC-2: chain state for the solution's data-slot witness, if it has one. A data-slot
    /// solution without it is rejected with [`Error::DataSlotPieceCheckUnavailable`].
    pub data_slot: Option<DataSlotPieceCheckParams>,
}

/// PoC-2: chain state for the piece check of a data-slot solution (AIP-3 Section 7), resolved by
/// the caller for the solution's [`DataSlotWitness`]. Everything here is looked up from the
/// witness's `version` and `data_segment`, which are repeated so that a mismatch fails closed.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode, MaxEncodedLen, TypeInfo)]
pub struct DataSlotPieceCheckParams {
    /// Live-set version the rest was resolved for (the witness's `version`)
    pub version: u32,
    /// Latest live-set version active for verification at this block: created at least `D_v`
    /// blocks before it (AIP-3 Section 4). `None` if no version is active yet.
    pub active_version: Option<u32>,
    /// Root of live-set version `version`, if known. Every version's root is kept.
    pub live_set_root: Option<Blake3Hash>,
    /// Data segment the rest was resolved for (the witness's `data_segment`)
    pub data_segment: DataSegmentIndex,
    /// Commitment and status of `data_segment` at the block's height, if known
    pub data_segment_state: Option<(SegmentCommitment, DataSegmentStatus)>,
}

impl DataSlotPieceCheckParams {
    /// Check a data-slot witness against these parameters, without the record check: the version
    /// is active and known, `data_segment` is at the slot's derived index of that version's live
    /// list, and its status counts. Returns the segment's commitment and the slot's target.
    pub fn check_witness(
        &self,
        sector_id: &SectorId,
        piece_offset: PieceOffset,
        witness: &DataSlotWitness,
    ) -> Result<(SegmentCommitment, DataSlotTarget), Error> {
        if witness.version != self.version || witness.data_segment != self.data_segment {
            return Err(Error::DataSlotParamsMismatch);
        }
        if witness.version == EMPTY_DATA_SLOT_VERSION {
            return Err(Error::EmptyDataSlot);
        }
        if self
            .active_version
            .is_none_or(|active_version| witness.version > active_version)
        {
            return Err(Error::DataSlotVersionNotActive {
                version: witness.version,
                active_version: self.active_version,
            });
        }
        let root = self
            .live_set_root
            .ok_or(Error::UnknownLiveSetVersion(witness.version))?;
        let target = derive_data_slot(
            sector_id,
            piece_offset,
            witness.version,
            witness.live_set_len,
        )
        .ok_or(Error::EmptyLiveSet)?;
        if !verify_live_set_membership(
            &root,
            witness.live_set_len,
            target.live_index,
            witness.data_segment,
            &witness.live_set_proof,
        ) {
            return Err(Error::NotInLiveSet);
        }
        let (segment_commitment, status) = self
            .data_segment_state
            .ok_or(Error::UnknownDataSegment(witness.data_segment))?;
        if !status.counts_for_solutions() {
            return Err(Error::DataSegmentNotCounting(status));
        }
        Ok((segment_commitment, target))
    }
}

/// Parameters for solution verification
#[derive(Debug, Clone, Encode, Decode, MaxEncodedLen)]
pub struct VerifySolutionParams {
    /// Proof of time for which solution is built
    pub proof_of_time: PotOutput,
    /// Solution range
    pub solution_range: SolutionRange,
    /// Parameters for checking piece validity.
    ///
    /// If `None`, piece validity check will be skipped.
    pub piece_check_params: Option<PieceCheckParams>,
}

/// Calculate the block's contribution to the fork weight, which is derived from the provided
/// solution range.
pub fn calculate_block_fork_weight(solution_range: SolutionRange) -> BlockForkWeight {
    // Work around the test runtime accepting all solutions, which causes blocks to have zero
    // fork weight. This makes each node keep its own blocks, and never reorg to a common chain.
    #[cfg(feature = "testing")]
    let solution_range = if solution_range == SolutionRange::MAX {
        SolutionRange::MAX - 1
    } else {
        solution_range
    };

    BlockForkWeight::from(SolutionRange::MAX - solution_range)
}

/// Verify whether solution is valid, returns solution distance that is `<= solution_range/2` on
/// success.
#[cfg(feature = "kzg")]
pub fn verify_solution<'a, PosTable, RewardAddress>(
    solution: &'a Solution<RewardAddress>,
    slot: SlotNumber,
    params: &'a VerifySolutionParams,
    kzg: &'a Kzg,
) -> Result<SolutionRange, Error>
where
    PosTable: Table,
{
    use subspace_core_primitives::solutions::SolutionPotVerifier;

    let VerifySolutionParams {
        proof_of_time,
        solution_range,
        piece_check_params,
    } = params;

    let sector_id = SectorId::new(
        solution.public_key.hash(),
        solution.sector_index,
        solution.history_size,
    );

    let global_randomness = proof_of_time.derive_global_randomness();
    let global_challenge = global_randomness.derive_global_challenge(slot);
    let sector_slot_challenge = sector_id.derive_sector_slot_challenge(&global_challenge);
    let s_bucket_audit_index = sector_slot_challenge.s_bucket_audit_index();

    // PoC-2: data slots bind the live-set version and record commitment into the seed (AIP-3
    // Section 6), and history slots keep today's seed. The seed always follows from the solution,
    // so a data-slot proof of space cannot be checked under another version's seed.
    let pos_seed = match &solution.data_slot {
        Some(data_slot) => sector_id.derive_data_slot_evaluation_seed(
            solution.piece_offset,
            data_slot.version,
            &solution.record_commitment,
        ),
        None => sector_id.derive_evaluation_seed(solution.piece_offset),
    };

    // Check that proof of space is valid
    if !<PosTable as SolutionPotVerifier>::is_proof_valid(
        &pos_seed,
        s_bucket_audit_index.into(),
        &solution.proof_of_space,
    ) {
        return Err(Error::InvalidProofOfSpace);
    };

    let masked_chunk =
        (Simd::from(*solution.chunk) ^ Simd::from(*solution.proof_of_space.hash())).to_array();

    let solution_distance =
        calculate_solution_distance(&global_challenge, &masked_chunk, &sector_slot_challenge);

    // Check that solution is within solution range
    if solution_distance > solution_range / 2 {
        return Err(Error::OutsideSolutionRange {
            half_solution_range: solution_range / 2,
            solution_distance,
        });
    }

    // Check that chunk belongs to the record
    if !kzg.verify(
        &Commitment::try_from(solution.record_commitment)
            .map_err(|_error| Error::InvalidChunkWitness)?,
        Record::NUM_S_BUCKETS,
        s_bucket_audit_index.into(),
        &Scalar::try_from(solution.chunk).map_err(Error::InvalidChunk)?,
        &Witness::try_from(solution.chunk_witness).map_err(|_error| Error::InvalidChunkWitness)?,
    ) {
        return Err(Error::InvalidChunkWitness);
    }

    if let Some(PieceCheckParams {
        max_pieces_in_sector,
        history_slots,
        segment_commitment,
        recent_segments,
        recent_history_fraction,
        min_sector_lifetime,
        current_history_size,
        sector_expiration_check_segment_commitment,
        data_slot: data_slot_params,
    }) = piece_check_params
    {
        // PoC-2: `H > M` would make offsets beyond the sector history slots
        if history_slots > max_pieces_in_sector {
            return Err(Error::InvalidHistorySlots {
                history_slots: *history_slots,
                max_pieces_in_sector: *max_pieces_in_sector,
            });
        }

        // `+1` here is due to the possibility of plotting a sector that was just archived and whose
        // segment root is just being included in this very block we're checking (parent block,
        // which is where `current_history_size` comes from doesn't know about this block yet)
        if NonZeroU64::from(solution.history_size).get()
            > NonZeroU64::from(*current_history_size).get() + 1
        {
            return Err(Error::FutureHistorySize {
                current: *current_history_size,
                solution: solution.history_size,
            });
        }

        if u16::from(solution.piece_offset) >= *max_pieces_in_sector {
            return Err(Error::InvalidPieceOffset {
                piece_offset: u16::from(solution.piece_offset),
                max_pieces_in_sector: *max_pieces_in_sector,
            });
        }

        // PoC-2: the slot kind follows from the offset, not from what the solution claims
        // (AIP-3 Section 5), so data slots cannot be filled with history pieces
        let piece_offset = u16::from(solution.piece_offset);
        // PoC-2: for a data slot, the commitment of its data segment and the piece position in it
        let data_slot_piece = match (piece_offset >= *history_slots, &solution.data_slot) {
            (false, None) => None,
            (false, Some(_)) => {
                return Err(Error::DataSlotWitnessAtHistoryOffset {
                    piece_offset,
                    history_slots: *history_slots,
                });
            }
            (true, None) => {
                return Err(Error::HistoryPieceAtDataOffset {
                    piece_offset,
                    history_slots: *history_slots,
                });
            }
            // The piece of a data slot is checked against the live set and the data-segment
            // chain (AIP-3 Section 7) with the chain state the caller resolved; without it, reject
            (true, Some(witness)) => {
                let data_slot_params = data_slot_params
                    .as_ref()
                    .ok_or(Error::DataSlotPieceCheckUnavailable)?;
                let (segment_commitment, target) =
                    data_slot_params.check_witness(&sector_id, solution.piece_offset, witness)?;
                Some((segment_commitment, u32::from(target.position)))
            }
        };

        if let Some(sector_expiration_check_segment_commitment) =
            sector_expiration_check_segment_commitment
        {
            let expiration_history_size = match sector_id.derive_expiration_history_size(
                solution.history_size,
                sector_expiration_check_segment_commitment,
                *min_sector_lifetime,
            ) {
                Some(expiration_history_size) => expiration_history_size,
                None => {
                    return Err(Error::InvalidHistorySize);
                }
            };

            if expiration_history_size <= *current_history_size {
                return Err(Error::SectorExpired {
                    expiration_history_size,
                    current_history_size: *current_history_size,
                });
            }
        }

        // PoC-2: a data-slot piece is checked against its data segment's commitment at the slot's
        // derived position; sector expiry above applies to the whole sector, data slots included
        let (segment_commitment, position) = match data_slot_piece {
            Some((data_segment_commitment, position)) => (data_segment_commitment, position),
            None => (
                *segment_commitment,
                // PoC-2: history pieces are drawn over the history slots only; the slot-kind
                // check above guarantees a history offset here
                history_piece_index(
                    &sector_id,
                    solution.piece_offset,
                    solution.history_size,
                    *history_slots,
                    *recent_segments,
                    *recent_history_fraction,
                )
                .ok_or(Error::HistoryPieceAtDataOffset {
                    piece_offset: u16::from(solution.piece_offset),
                    history_slots: *history_slots,
                })?
                .position(),
            ),
        };

        // Check that piece is part of the blockchain history (or, PoC-2, of its data segment)
        if !is_record_commitment_hash_valid(
            kzg,
            &Scalar::try_from(blake3_254_hash_to_scalar(
                solution.record_commitment.as_ref(),
            ))
            .expect("Create correctly by dedicated hash function; qed"),
            &segment_commitment,
            &solution.record_witness,
            position,
        ) {
            return Err(Error::InvalidPiece);
        }
    }

    Ok(solution_distance)
}

/// Validate witness embedded within a piece produced by archiver
#[cfg(feature = "kzg")]
pub fn is_piece_valid(
    kzg: &Kzg,
    piece: &PieceArray,
    segment_commitment: &SegmentCommitment,
    position: u32,
) -> bool {
    let (record, commitment, witness) = piece.split();
    let witness = match Witness::try_from_bytes(witness) {
        Ok(witness) => witness,
        _ => {
            return false;
        }
    };

    let mut scalars = Vec::with_capacity(record.len().next_power_of_two());

    for record_chunk in record.iter() {
        match Scalar::try_from(record_chunk) {
            Ok(scalar) => {
                scalars.push(scalar);
            }
            _ => {
                return false;
            }
        }
    }

    // Number of scalars for KZG must be a power of two elements
    scalars.resize(scalars.capacity(), Scalar::default());

    let polynomial = match kzg.poly(&scalars) {
        Ok(polynomial) => polynomial,
        _ => {
            return false;
        }
    };

    if kzg
        .commit(&polynomial)
        .map(|commitment| commitment.to_bytes())
        .as_ref()
        != Ok(commitment)
    {
        return false;
    }

    let Ok(segment_commitment) = Commitment::try_from(segment_commitment) else {
        return false;
    };

    let commitment_hash = Scalar::try_from(blake3_254_hash_to_scalar(commitment.as_ref()))
        .expect("Create correctly by dedicated hash function; qed");

    kzg.verify(
        &segment_commitment,
        ArchivedHistorySegment::NUM_PIECES,
        position,
        &commitment_hash,
        &witness,
    )
}

/// Validate witness for record commitment hash produced by archiver
#[cfg(feature = "kzg")]
pub fn is_record_commitment_hash_valid(
    kzg: &Kzg,
    record_commitment_hash: &Scalar,
    commitment: &SegmentCommitment,
    witness: &RecordWitness,
    position: u32,
) -> bool {
    let Ok(commitment) = Commitment::try_from(commitment) else {
        return false;
    };
    let Ok(witness) = Witness::try_from(witness) else {
        return false;
    };

    kzg.verify(
        &commitment,
        ArchivedHistorySegment::NUM_PIECES,
        position,
        record_commitment_hash,
        &witness,
    )
}

/// Derive proof of time entropy from chunk and proof of time for injection purposes.
#[inline]
pub fn derive_pot_entropy(chunk: &ScalarBytes, proof_of_time: PotOutput) -> Blake3Hash {
    blake3_hash_list(&[chunk.as_ref(), proof_of_time.as_ref()])
}

/// Derives next solution range based on the total era slots and slot probability
pub fn derive_next_solution_range(
    start_slot: SlotNumber,
    current_slot: SlotNumber,
    slot_probability: (u64, u64),
    current_solution_range: SolutionRange,
    era_duration: BlockNumber,
) -> u64 {
    // calculate total slots within this era
    let era_slot_count = current_slot - start_slot;

    // Now we need to re-calculate solution range. The idea here is to keep block production at
    // the same pace while space pledged on the network changes. For this we adjust previous
    // solution range according to actual and expected number of blocks per era.

    // Below is code analogous to the following, but without using floats:
    // ```rust
    // let actual_slots_per_block = era_slot_count as f64 / era_duration as f64;
    // let expected_slots_per_block =
    //     slot_probability.1 as f64 / slot_probability.0 as f64;
    // let adjustment_factor =
    //     (actual_slots_per_block / expected_slots_per_block).clamp(0.25, 4.0);
    //
    // next_solution_range =
    //     (solution_ranges.current as f64 * adjustment_factor).round() as u64;
    // ```
    u64::try_from(
        u128::from(current_solution_range)
            .saturating_mul(u128::from(era_slot_count))
            .saturating_mul(u128::from(slot_probability.0))
            / u128::from(era_duration)
            / u128::from(slot_probability.1),
    )
    .unwrap_or(u64::MAX)
    .clamp(
        current_solution_range / 4,
        current_solution_range.saturating_mul(4),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use schnorrkel::{ExpansionMode, Keypair, MiniSecretKey, signing_context};
    use subspace_core_primitives::REWARD_SIGNING_CONTEXT;

    const HASH: [u8; 32] = [7u8; 32];

    /// PoC-2: history pieces are drawn over `H`, not `M`. With history beyond the minimum
    /// history size, an offset that is in the recent-history prefix of `M` slots but not of `H`
    /// slots picks a different segment under `H` than under `M`; data-slot offsets have none.
    #[test]
    fn history_piece_index_is_drawn_over_history_slots() {
        let hs = |n| HistorySize::from(core::num::NonZeroU64::new(n).unwrap());
        let (max_pieces, history_slots) = (20u16, 10u16);
        let (recent_segments, recent_history_fraction) = (hs(5), (hs(1), hs(10)));
        let derive = |sector_id: &SectorId, offset: u16, history_size, slots| {
            history_piece_index(
                sector_id,
                PieceOffset::from(offset),
                history_size,
                slots,
                recent_segments,
                recent_history_fraction,
            )
        };
        let mut differing_sectors = 0;
        for sector_index in 0..64u16 {
            let sector_id = SectorId::new(Blake3Hash::from(HASH), sector_index, hs(51));
            let over_h = derive(&sector_id, 3, hs(51), history_slots).unwrap();
            let over_m = derive(&sector_id, 3, hs(51), max_pieces).unwrap();
            // Same position within a segment either way
            assert_eq!(over_h.position(), over_m.position());
            if over_h.segment_index() != over_m.segment_index() {
                differing_sectors += 1;
            }
            // Data-slot offsets have no history piece
            assert_eq!(
                derive(&sector_id, history_slots, hs(51), history_slots),
                None
            );
            assert_eq!(
                derive(&sector_id, max_pieces - 1, hs(51), history_slots),
                None
            );
            // The last history slot has one
            assert!(derive(&sector_id, history_slots - 1, hs(51), history_slots).is_some());
        }
        assert!(
            differing_sectors > 0,
            "H and M must pick different segments for some sectors"
        );
    }

    fn ordinary_pair() -> Keypair {
        MiniSecretKey::from_bytes(&[7u8; 32])
            .unwrap()
            .expand_to_keypair(ExpansionMode::Ed25519)
    }

    /// R = identity, s = 0 with the schnorrkel marker bit set.
    fn forged_identity_signature() -> RewardSignature {
        let mut signature = [0u8; RewardSignature::SIZE];
        signature[63] = 0x80;
        RewardSignature::from(signature)
    }

    #[test]
    fn rejects_identity_sr25519_reward_signer_that_schnorrkel_accepts() {
        let public_key = PublicKey::from([0u8; 32]);
        let signature = forged_identity_signature();
        let context = signing_context(REWARD_SIGNING_CONTEXT);

        // Control: the underlying verifier accepts this forgery, so only the identity check
        // can reject it.
        let schnorrkel_public_key = schnorrkel::PublicKey::from_bytes(public_key.as_ref()).unwrap();
        let schnorrkel_signature = schnorrkel::Signature::from_bytes(signature.as_ref()).unwrap();
        assert!(
            schnorrkel_public_key
                .verify(context.bytes(&HASH), &schnorrkel_signature)
                .is_ok()
        );

        assert!(matches!(
            check_reward_signature(&HASH, &signature, &public_key, &context),
            Err(SignatureError::InvalidKey)
        ));
    }

    #[test]
    fn accepts_ordinary_sr25519_reward_signature() {
        let pair = ordinary_pair();
        let public_key = PublicKey::from(pair.public.to_bytes());
        let signature = RewardSignature::from(
            pair.sign(signing_context(REWARD_SIGNING_CONTEXT).bytes(&HASH))
                .to_bytes(),
        );
        let context = signing_context(REWARD_SIGNING_CONTEXT);

        assert!(check_reward_signature(&HASH, &signature, &public_key, &context).is_ok());

        let mut tampered = HASH;
        tampered[0] ^= 1;
        assert!(check_reward_signature(&tampered, &signature, &public_key, &context).is_err());
    }
}
