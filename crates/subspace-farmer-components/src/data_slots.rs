//! PoC-2 (AIP-3 Sections 5-7, AIP-6 Section 5.6): the farmer side of data slots.
//!
//! A sector of `pieces_in_sector` records is split at `H = ⌊φ · M⌋` (`history_slots`): offsets
//! below `H` are history slots, drawn with `derive_piece_index` over `H` and encoded with
//! [`SectorId::derive_evaluation_seed`]; offsets from `H` up are data slots. Each data slot stores
//! the live-set version it was filled at in its [`RecordMetadata`], and is encoded with
//! [`SectorId::derive_data_slot_evaluation_seed`] over that version and its record commitment. A
//! data slot whose piece could not be fetched is left empty (version
//! [`EMPTY_DATA_SLOT_VERSION`]): its record is a zero placeholder, stored unencoded, so the
//! s-bucket layout of `SectorContentsMap` does not change and the slot never produces solutions.
//!
//! This crate does not know live sets (it cannot depend on `subspace-data-segments`): which data
//! segment a slot targets, and whether that segment still counts, is supplied by the caller
//! through [`DataPieceSource`], [`DataSlotWitnessProvider`] and the predicate of
//! [`refill_dead_slots`].

use crate::plotting::PlottingError;
use crate::replacement::{DataSlotFill, ReplacementStats, replace_records};
use crate::sector::{
    RecordMetadata, SectorContentsMap, SectorMetadataChecksummed, sector_record_chunks_size,
    sector_record_metadata_size,
};
use parity_scale_codec::Decode;
use std::future::Future;
use subspace_core_primitives::pieces::{Piece, PieceOffset, RecordCommitment};
use subspace_core_primitives::pos::PosSeed;
pub use subspace_core_primitives::sectors::EMPTY_DATA_SLOT_VERSION;
use subspace_core_primitives::sectors::SectorId;
use subspace_core_primitives::solutions::DataSlotWitness;
use subspace_erasure_coding::ErasureCoding;
use subspace_proof_of_space::Table;

/// Whether `piece_offset` is a data slot given `history_slots` (`H`) history slots.
#[inline]
pub fn is_data_slot(piece_offset: PieceOffset, history_slots: u16) -> bool {
    u16::from(piece_offset) >= history_slots
}

/// Proof-of-space seed a record is encoded with, from its slot kind and stored version.
///
/// History slots use the per-offset seed as today; data slots bind `version` and the record
/// commitment (AIP-3 Section 6). Returns `None` for an empty data slot, which is never encoded.
pub fn record_pos_seed(
    sector_id: &SectorId,
    piece_offset: PieceOffset,
    history_slots: u16,
    version: u32,
    record_commitment: &RecordCommitment,
) -> Option<PosSeed> {
    if !is_data_slot(piece_offset, history_slots) {
        Some(sector_id.derive_evaluation_seed(piece_offset))
    } else if version == EMPTY_DATA_SLOT_VERSION {
        None
    } else {
        Some(sector_id.derive_data_slot_evaluation_seed(piece_offset, version, record_commitment))
    }
}

pub(crate) fn record_metadata_pos_seed(
    sector_id: &SectorId,
    piece_offset: PieceOffset,
    history_slots: u16,
    record_metadata: &RecordMetadata,
) -> Option<PosSeed> {
    record_pos_seed(
        sector_id,
        piece_offset,
        history_slots,
        record_metadata.version,
        &record_metadata.commitment,
    )
}

/// Source of data-slot pieces for plotting and refills.
///
/// The implementation resolves `(sector_id, piece_offset, version)` to a data segment and a piece
/// position with the live list of `version` (`derive_data_slot`, AIP-3 Section 5) and fetches that
/// piece, within `T_fetch` (AIP-6 Section 5.6). `None` leaves the slot empty; it must not
/// substitute another piece, which would let farmers grind which data they replicate.
pub trait DataPieceSource: Sync {
    /// Piece for data slot `piece_offset` of `sector_id` at live-set `version`, if available
    fn data_piece(
        &self,
        sector_id: &SectorId,
        piece_offset: PieceOffset,
        version: u32,
    ) -> impl Future<Output = Option<Piece>> + Send;
}

/// No data pieces: every data slot is left empty.
impl DataPieceSource for () {
    async fn data_piece(&self, _: &SectorId, _: PieceOffset, _: u32) -> Option<Piece> {
        None
    }
}

/// How to fill the data slots of a sector when plotting it.
#[derive(Debug, Copy, Clone)]
pub struct DataSlotsOptions<'a, DS> {
    /// `H = ⌊φ · M⌋`, the number of history slots. History pieces are drawn over `H`.
    pub history_slots: u16,
    /// Live-set version new data slots are filled at: the runtime's active version
    /// (`SubspaceApi::active_live_set_version()`); a newer one fails verification. With no active
    /// version yet, pass `EMPTY_DATA_SLOT_VERSION`: every data slot is left empty and the source is
    /// not called
    pub version: u32,
    /// Where data-slot pieces come from
    pub data_piece_source: &'a DS,
}

/// Provides the witness of a data-slot solution (AIP-3 Section 7): the live-set proof of the
/// segment the slot targets at its version. The farmer gets these from the node.
///
/// Returning `None` (segment no longer counts, or no proof available) drops the candidate, since
/// it could not produce a valid solution.
pub trait DataSlotWitnessProvider {
    /// Witness of data slot `piece_offset` of `sector_id`, filled at `version`
    fn data_slot_witness(
        &self,
        sector_id: &SectorId,
        piece_offset: PieceOffset,
        version: u32,
    ) -> Option<DataSlotWitness>;
}

impl<F> DataSlotWitnessProvider for F
where
    F: Fn(&SectorId, PieceOffset, u32) -> Option<DataSlotWitness>,
{
    fn data_slot_witness(
        &self,
        sector_id: &SectorId,
        piece_offset: PieceOffset,
        version: u32,
    ) -> Option<DataSlotWitness> {
        self(sector_id, piece_offset, version)
    }
}

/// No witnesses: data slots never produce solutions.
#[derive(Debug, Copy, Clone, Default)]
pub struct NoDataSlotWitnesses;

impl DataSlotWitnessProvider for NoDataSlotWitnesses {
    fn data_slot_witness(&self, _: &SectorId, _: PieceOffset, _: u32) -> Option<DataSlotWitness> {
        None
    }
}

fn err(msg: impl Into<String>) -> PlottingError {
    PlottingError::RecordsEncoderError {
        error: anyhow::anyhow!(msg.into()),
    }
}

/// Versions stored in the record metadata of a whole sector (as written by `write_sector`), one
/// per offset: `0` for history slots, the live-set version for data slots,
/// [`EMPTY_DATA_SLOT_VERSION`] for empty data slots.
pub fn read_record_versions(
    sector: &[u8],
    pieces_in_sector: u16,
) -> Result<Vec<u32>, PlottingError> {
    let start = SectorContentsMap::encoded_size(pieces_in_sector)
        + sector_record_chunks_size(pieces_in_sector);
    let metadata = sector
        .get(start..start + sector_record_metadata_size(pieces_in_sector))
        .ok_or_else(|| err("sector too short"))?;
    metadata
        .as_chunks::<{ RecordMetadata::encoded_size() }>()
        .0
        .iter()
        .map(|bytes| {
            RecordMetadata::decode(&mut bytes.as_slice())
                .map(|metadata| metadata.version)
                .map_err(|e| err(format!("metadata: {e}")))
        })
        .collect()
}

/// Result of [`refill_dead_slots`].
#[derive(Debug, Clone)]
pub struct RefillOutcome {
    /// New sector metadata if the sector was rewritten into `sector_output`; `None` if no slot was
    /// refilled and `sector_output` was left untouched
    pub sector_metadata: Option<SectorMetadataChecksummed>,
    /// Slots refilled at the current version
    pub refilled: Vec<PieceOffset>,
    /// Dead slots whose piece at the current version could not be fetched; left as they were
    pub unavailable: Vec<PieceOffset>,
    /// Timings of the rewrite
    pub stats: ReplacementStats,
}

/// Refill the dead data slots of a sector at the current live-set version, in one rewrite
/// (AIP-3 Section 6: batch refills per sector).
///
/// `is_dead(piece_offset, version)` tells whether the data slot at `piece_offset`, filled at
/// `version`, no longer counts: the segment it targets at `version` has hard-expired or been
/// demoted. Empty slots are always dead and never passed to it. A slot already at
/// `current_version` is not refilled: the same version gives the same target.
///
/// Dead slots whose piece is unavailable are left as they were (empty or dead); they keep
/// producing no valid solutions.
#[allow(clippy::too_many_arguments)]
pub async fn refill_dead_slots<PosTable, DS, D>(
    sector: &[u8],
    sector_metadata: &SectorMetadataChecksummed,
    sector_id: &SectorId,
    history_slots: u16,
    current_version: u32,
    is_dead: D,
    data_piece_source: &DS,
    table_generator: &mut PosTable::Generator,
    erasure_coding: &ErasureCoding,
    sector_output: &mut Vec<u8>,
) -> Result<RefillOutcome, PlottingError>
where
    PosTable: Table,
    DS: DataPieceSource,
    D: Fn(PieceOffset, u32) -> bool,
{
    if current_version == EMPTY_DATA_SLOT_VERSION {
        return Err(err("cannot refill at the empty version"));
    }
    let versions = read_record_versions(sector, sector_metadata.pieces_in_sector)?;
    let mut fills = Vec::new();
    let mut unavailable = Vec::new();
    for (piece_offset, version) in (PieceOffset::ZERO..).zip(versions) {
        if !is_data_slot(piece_offset, history_slots) || version == current_version {
            continue;
        }
        if version != EMPTY_DATA_SLOT_VERSION && !is_dead(piece_offset, version) {
            continue;
        }
        match data_piece_source
            .data_piece(sector_id, piece_offset, current_version)
            .await
        {
            Some(piece) => fills.push(DataSlotFill {
                piece_offset,
                version: current_version,
                piece,
            }),
            None => unavailable.push(piece_offset),
        }
    }
    let refilled = fills.iter().map(|fill| fill.piece_offset).collect::<Vec<_>>();
    if fills.is_empty() {
        return Ok(RefillOutcome {
            sector_metadata: None,
            refilled,
            unavailable,
            stats: ReplacementStats::default(),
        });
    }
    let (new_metadata, stats) = replace_records::<PosTable>(
        sector,
        sector_metadata,
        sector_id,
        history_slots,
        &fills,
        table_generator,
        erasure_coding,
        sector_output,
    )?;
    Ok(RefillOutcome {
        sector_metadata: Some(new_metadata),
        refilled,
        unavailable,
        stats,
    })
}
