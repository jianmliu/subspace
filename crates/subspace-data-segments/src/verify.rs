//! Verifying the piece of a data-slot solution (AIP-3 Section 7).
//!
//! The rest of a solution (solution range, chunk against the record commitment, proof of space)
//! is checked by the unchanged `subspace_verification::verify_solution` with
//! `piece_check_params = None`; this module replaces only the piece check for data slots.

use crate::header::DataSegmentIndex;
use crate::live_set::verify_membership;
use crate::slots::{EMPTY_SLOT, SlotKind, derive_data_slot, slot_kind};
use subspace_core_primitives::hashes::{Blake3Hash, blake3_254_hash_to_scalar};
use subspace_core_primitives::pieces::{PieceOffset, RecordCommitment, RecordWitness};
use subspace_core_primitives::sectors::SectorId;
use subspace_core_primitives::segments::SegmentCommitment;
use subspace_kzg::{Kzg, Scalar};
use subspace_verification::is_record_commitment_hash_valid;

/// Status of a data segment (AIP-3 Section 4, AIP-6 Section 5.1).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum SegmentStatus {
    /// Archived, not confirmed available
    Pending,
    /// Confirmed available
    Live,
    /// Recoverability shown by solutions
    Plotted,
    /// Predicate fired; still counts for solutions
    SoftExpired,
    /// Left the live set
    HardExpired,
    /// Shown under-replicated; left the live set
    Demoted,
    /// Never confirmed
    Dropped,
}

impl SegmentStatus {
    /// Whether pieces of a segment in this status count for solutions
    pub fn counts_for_solutions(self) -> bool {
        matches!(self, Self::Live | Self::Plotted | Self::SoftExpired)
    }
}

/// What a data-slot solution carries in addition to `Solution`.
#[derive(Debug, Clone)]
pub struct DataSlotWitness {
    /// Live-set version the slot was filled at
    pub version: u32,
    /// Length of the live list of that version
    pub live_set_len: u64,
    /// Merkle path of the data segment in that live list
    pub live_set_proof: Vec<Blake3Hash>,
    /// The data segment the piece belongs to
    pub data_segment: DataSegmentIndex,
}

/// Chain state the verifier needs.
pub struct DataSlotCheckParams<'a> {
    /// `H`, the number of history slots
    pub history_slots: u16,
    /// `M`
    pub max_pieces_in_sector: u16,
    /// Current live-set version
    pub current_version: u32,
    /// `L`, the refresh lag in versions
    pub refresh_lag: u32,
    /// Root of a live-set version, if known
    pub live_root: &'a dyn Fn(u32) -> Option<Blake3Hash>,
    /// Commitment and status of a data segment at the block's height, if known
    pub data_segment: &'a dyn Fn(DataSegmentIndex) -> Option<(SegmentCommitment, SegmentStatus)>,
}

/// Reasons a data-slot piece is rejected.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum DataSlotError {
    /// Offset at or beyond `M`
    OffsetOutOfRange,
    /// Offset is a history slot
    NotADataSlot,
    /// Slot is empty
    EmptySlot,
    /// Version newer than the current one
    VersionFromFuture,
    /// Version older than the refresh lag allows
    VersionTooOld,
    /// Version root unknown
    UnknownVersion,
    /// Live list is empty
    EmptyLiveSet,
    /// Merkle proof does not place the segment at the derived index
    NotInLiveSet,
    /// Data segment unknown
    UnknownSegment,
    /// Data segment status does not count for solutions
    SegmentNotLive(SegmentStatus),
    /// Record commitment is not at the derived position of the segment
    InvalidPiece,
}

/// Verify the piece of a solution from data slot `offset`.
#[allow(clippy::too_many_arguments)]
pub fn verify_data_slot_piece(
    kzg: &Kzg,
    sector_id: &SectorId,
    offset: PieceOffset,
    record_commitment: &RecordCommitment,
    record_witness: &RecordWitness,
    witness: &DataSlotWitness,
    params: &DataSlotCheckParams<'_>,
) -> Result<(), DataSlotError> {
    if u16::from(offset) >= params.max_pieces_in_sector {
        return Err(DataSlotError::OffsetOutOfRange);
    }
    if slot_kind(offset, params.history_slots) != SlotKind::Data {
        return Err(DataSlotError::NotADataSlot);
    }
    if witness.version == EMPTY_SLOT {
        return Err(DataSlotError::EmptySlot);
    }
    if witness.version > params.current_version {
        return Err(DataSlotError::VersionFromFuture);
    }
    if params.current_version - witness.version > params.refresh_lag {
        return Err(DataSlotError::VersionTooOld);
    }
    let root = (params.live_root)(witness.version).ok_or(DataSlotError::UnknownVersion)?;
    let target = derive_data_slot(sector_id, offset, witness.version, witness.live_set_len)
        .ok_or(DataSlotError::EmptyLiveSet)?;
    if !verify_membership(
        &root,
        witness.live_set_len,
        target.live_index,
        witness.data_segment,
        &witness.live_set_proof,
    ) {
        return Err(DataSlotError::NotInLiveSet);
    }
    let (segment_commitment, status) =
        (params.data_segment)(witness.data_segment).ok_or(DataSlotError::UnknownSegment)?;
    if !status.counts_for_solutions() {
        return Err(DataSlotError::SegmentNotLive(status));
    }
    let hash = Scalar::try_from(blake3_254_hash_to_scalar(record_commitment.as_ref()))
        .expect("Created by dedicated hash function; qed");
    if !is_record_commitment_hash_valid(
        kzg,
        &hash,
        &segment_commitment,
        record_witness,
        u32::from(target.position),
    ) {
        return Err(DataSlotError::InvalidPiece);
    }
    Ok(())
}
