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
use futures::StreamExt;
use parity_scale_codec::Decode;
use rayon::prelude::*;
use std::future::Future;
use subspace_core_primitives::hashes::blake3_254_hash_to_scalar;
use subspace_core_primitives::pieces::{Piece, PieceOffset, RecordCommitment};
use subspace_core_primitives::pos::PosSeed;
pub use subspace_core_primitives::sectors::EMPTY_DATA_SLOT_VERSION;
use subspace_core_primitives::sectors::SectorId;
use subspace_core_primitives::segments::{ArchivedHistorySegment, SegmentCommitment};
use subspace_core_primitives::solutions::DataSlotWitness;
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::{Commitment, Kzg, Scalar, Witness};
use subspace_proof_of_space::Table;
use tracing::warn;

/// PoC-2: version stored in the record metadata of history slots. Data slots are filled at
/// live-set versions from 1 up, so neither this nor [`EMPTY_DATA_SLOT_VERSION`] can be a fill
/// version.
pub const HISTORY_SLOT_VERSION: u32 = 0;

/// PoC-2: whether data slots can be filled at `version`: not the history marker, not empty.
#[inline]
pub fn is_fill_version(version: u32) -> bool {
    version != HISTORY_SLOT_VERSION && version != EMPTY_DATA_SLOT_VERSION
}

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

/// PoC-2: a data-slot piece together with what the farmer checks it against before plotting it.
///
/// `segment_commitment` and `position` come from chain state (the data segment header and
/// `derive_data_slot`), not from the peer that served `piece`, so a wrong or corrupted piece is
/// caught by [`is_data_piece_valid`] instead of being plotted (or panicking the plotter).
#[derive(Debug, Clone)]
pub struct DataPiece {
    /// The piece as fetched
    pub piece: Piece,
    /// Commitment of the data segment the slot targets
    pub segment_commitment: SegmentCommitment,
    /// Position of the piece in that segment (`DataSlotTarget::position`)
    pub position: u16,
}

/// PoC-2: check a data-slot piece the way the verifier will check its solutions, before it is
/// encoded.
///
/// The same checks as `subspace_verification::is_piece_valid` (that crate's `kzg` feature is off
/// here): every record chunk is a canonical scalar, the record matches the piece's own commitment,
/// and that commitment's hash opens the data segment commitment at `position` with the piece's
/// witness (as `is_record_commitment_hash_valid` does in `verify_solution`).
pub fn is_data_piece_valid(kzg: &Kzg, data_piece: &DataPiece) -> bool {
    let (record, commitment, witness) = data_piece.piece.split();
    let Ok(witness) = Witness::try_from_bytes(witness) else {
        return false;
    };

    let mut scalars = Vec::with_capacity(record.len().next_power_of_two());
    for record_chunk in record.iter() {
        let Ok(scalar) = Scalar::try_from(record_chunk) else {
            return false;
        };
        scalars.push(scalar);
    }
    // Number of scalars for KZG must be a power of two elements
    scalars.resize(scalars.capacity(), Scalar::default());

    let Ok(polynomial) = kzg.poly(&scalars) else {
        return false;
    };
    if kzg
        .commit(&polynomial)
        .map(|commitment| commitment.to_bytes())
        .as_ref()
        != Ok(commitment)
    {
        return false;
    }

    let Ok(segment_commitment) = Commitment::try_from(&data_piece.segment_commitment) else {
        return false;
    };
    let commitment_hash = Scalar::try_from(blake3_254_hash_to_scalar(commitment.as_ref()))
        .expect("Create correctly by dedicated hash function; qed");

    kzg.verify(
        &segment_commitment,
        ArchivedHistorySegment::NUM_PIECES,
        u32::from(data_piece.position),
        &commitment_hash,
        &witness,
    )
}

/// PoC-2: how many data-slot pieces are fetched from a [`DataPieceSource`] at once while a sector
/// is downloaded or refilled
pub const DATA_PIECE_FETCH_CONCURRENCY: usize = 32;

/// PoC-2: fetch the pieces of data slots `piece_offsets` of `sector_id` at `version` from
/// `source`, at most [`DATA_PIECE_FETCH_CONCURRENCY`] at a time, and check each with
/// [`is_data_piece_valid`]. Results are in the order of `piece_offsets`: `None` for a slot with no
/// piece or an invalid one (logged and reported to `source`).
///
/// The KZG checks (a commitment and an opening per piece) run on the rayon thread pool, never on
/// the calling (async) thread; the caller only waits for them.
pub(crate) async fn fetch_checked_data_pieces<DS, I>(
    kzg: &Kzg,
    source: &DS,
    sector_id: &SectorId,
    version: u32,
    piece_offsets: I,
) -> Result<Vec<(PieceOffset, Option<DataPiece>)>, PlottingError>
where
    DS: DataPieceSource,
    I: IntoIterator<Item = PieceOffset>,
{
    let fetched = futures::stream::iter(piece_offsets)
        .map(|piece_offset| async move {
            let data_piece = source.data_piece(sector_id, piece_offset, version).await;
            (piece_offset, data_piece)
        })
        .buffered(DATA_PIECE_FETCH_CONCURRENCY)
        .collect::<Vec<_>>()
        .await;
    if fetched.iter().all(|(_, data_piece)| data_piece.is_none()) {
        return Ok(fetched);
    }

    let (sender, receiver) = futures::channel::oneshot::channel();
    let kzg = kzg.clone();
    rayon::spawn(move || {
        let checked = fetched
            .into_par_iter()
            .map(|(piece_offset, data_piece)| {
                let valid = data_piece
                    .as_ref()
                    .map(|data_piece| is_data_piece_valid(&kzg, data_piece));
                (piece_offset, data_piece, valid)
            })
            .collect::<Vec<_>>();
        // The receiver is only gone if the caller was dropped
        let _ = sender.send(checked);
    });
    let checked = receiver
        .await
        .map_err(|_canceled| err("data piece check task failed".to_string()))?;

    Ok(checked
        .into_iter()
        .map(|(piece_offset, data_piece, valid)| {
            if let (Some(data_piece), Some(false)) = (&data_piece, valid) {
                warn!(
                    ?sector_id,
                    %piece_offset,
                    %version,
                    position = %data_piece.position,
                    "Invalid data-slot piece, leaving the slot as it is"
                );
                source.invalid_data_piece(sector_id, piece_offset, version);
                return (piece_offset, None);
            }
            (piece_offset, data_piece)
        })
        .collect())
}

/// Source of data-slot pieces for plotting and refills.
///
/// The implementation resolves `(sector_id, piece_offset, version)` to a data segment and a piece
/// position with the live list of `version` (`derive_data_slot`, AIP-3 Section 5) and fetches that
/// piece, within `T_fetch` (AIP-6 Section 5.6). `None` leaves the slot empty; it must not
/// substitute another piece, which would let farmers grind which data they replicate.
///
/// PoC-2: the piece is returned with its data segment commitment and position, and the farmer
/// checks it ([`is_data_piece_valid`]) before encoding it. An invalid piece is treated like a
/// missing one and reported through [`DataPieceSource::invalid_data_piece`].
pub trait DataPieceSource: Sync {
    /// Piece for data slot `piece_offset` of `sector_id` at live-set `version`, if available
    fn data_piece(
        &self,
        sector_id: &SectorId,
        piece_offset: PieceOffset,
        version: u32,
    ) -> impl Future<Output = Option<DataPiece>> + Send;

    /// PoC-2: the piece returned for this slot failed [`is_data_piece_valid`] and was not plotted;
    /// an implementation may e.g. stop trusting the peer that served it. Does nothing by default.
    fn invalid_data_piece(&self, _sector_id: &SectorId, _piece_offset: PieceOffset, _version: u32) {
    }
}

/// No data pieces: every data slot is left empty.
impl DataPieceSource for () {
    async fn data_piece(&self, _: &SectorId, _: PieceOffset, _: u32) -> Option<DataPiece> {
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
    /// not called. PoC-2: [`HISTORY_SLOT_VERSION`] (`0`) is rejected, versions start at 1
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

pub(crate) fn err(msg: impl Into<String>) -> PlottingError {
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
/// producing no valid solutions. PoC-2: so are slots whose piece fails [`is_data_piece_valid`]:
/// they are reported in [`RefillOutcome::unavailable`] and to the source, and never stored, so a
/// wrong piece cannot sit at the current version where a later refill would skip it.
#[allow(clippy::too_many_arguments)]
pub async fn refill_dead_slots<PosTable, DS, D>(
    sector: &[u8],
    sector_metadata: &SectorMetadataChecksummed,
    sector_id: &SectorId,
    history_slots: u16,
    current_version: u32,
    is_dead: D,
    data_piece_source: &DS,
    kzg: &Kzg,
    table_generator: &mut PosTable::Generator,
    erasure_coding: &ErasureCoding,
    sector_output: &mut Vec<u8>,
) -> Result<RefillOutcome, PlottingError>
where
    PosTable: Table,
    DS: DataPieceSource,
    D: Fn(PieceOffset, u32) -> bool,
{
    // PoC-2: neither the empty version nor the history marker is a live-set version
    if !is_fill_version(current_version) {
        return Err(err(format!("cannot refill at version {current_version}")));
    }
    let versions = read_record_versions(sector, sector_metadata.pieces_in_sector)?;
    let to_fill = (PieceOffset::ZERO..)
        .zip(versions)
        .filter(|&(piece_offset, version)| {
            is_data_slot(piece_offset, history_slots)
                && version != current_version
                && (version == EMPTY_DATA_SLOT_VERSION || is_dead(piece_offset, version))
        })
        .map(|(piece_offset, _version)| piece_offset)
        .collect::<Vec<_>>();
    // PoC-2: checked against the data segment commitment before it is encoded
    let data_pieces =
        fetch_checked_data_pieces(kzg, data_piece_source, sector_id, current_version, to_fill)
            .await?;
    let mut fills = Vec::new();
    let mut unavailable = Vec::new();
    for (piece_offset, data_piece) in data_pieces {
        match data_piece {
            Some(data_piece) => fills.push(DataSlotFill {
                piece_offset,
                version: current_version,
                piece: data_piece.piece,
            }),
            None => unavailable.push(piece_offset),
        }
    }
    let refilled = fills
        .iter()
        .map(|fill| fill.piece_offset)
        .collect::<Vec<_>>();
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
