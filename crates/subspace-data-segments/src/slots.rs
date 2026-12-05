//! The `φ` split of a sector into history slots and data slots (AIP-3 Section 5).
//!
//! Offsets `0 … H − 1` are history slots, with `H = ⌊φ · M⌋` (AIP-3 Section 5), and use today's
//! `derive_piece_index` with `max_pieces_in_sector = H`. Offsets `H … M − 1` are data slots.

use subspace_core_primitives::hashes::{blake3_hash, blake3_hash_with_key};
use subspace_core_primitives::pieces::{PieceIndex, PieceOffset, RecordCommitment};
use subspace_core_primitives::pos::PosSeed;
use subspace_core_primitives::sectors::SectorId;
use subspace_core_primitives::segments::HistorySize;

/// Number of pieces per data segment, source and parity.
pub const PIECES_PER_DATA_SEGMENT: u64 = 256;

/// Version value of an empty data slot (AIP-6 Section 5.6).
pub const EMPTY_SLOT: u32 = u32::MAX;

/// Kind of a slot.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum SlotKind {
    /// Drawn from block history as today
    History,
    /// Drawn from the live set of data segments
    Data,
}

/// Number of history slots `H = ⌊φ · M⌋`, with `φ` in thousandths (AIP-3 Section 5).
pub fn history_slots(max_pieces_in_sector: u16, phi_permille: u16) -> u16 {
    (u32::from(max_pieces_in_sector) * u32::from(phi_permille) / 1000) as u16
}

/// Proof-of-space seed of a data slot (AIP-3 Section 6):
/// `blake3("autonomys-data-slot-v1" ‖ sector_id ‖ piece_offset ‖ v ‖ record_commitment)`.
///
/// Binding the version and record commitment stops a farmer from plotting seed-only masks once
/// and XOR-ing any piece in at audit time. History slots keep `derive_evaluation_seed`.
pub fn pos_seed_data(
    sector_id: &SectorId,
    offset: PieceOffset,
    version: u32,
    record_commitment: &RecordCommitment,
) -> PosSeed {
    let mut input = Vec::with_capacity(22 + 32 + 2 + 4 + RecordCommitment::SIZE);
    input.extend_from_slice(b"autonomys-data-slot-v1");
    input.extend_from_slice(sector_id.as_ref());
    input.extend_from_slice(&u16::from(offset).to_le_bytes());
    input.extend_from_slice(&version.to_le_bytes());
    input.extend_from_slice(record_commitment.as_ref());
    PosSeed::from(*blake3_hash(&input))
}

/// Kind of the slot at `offset` given `H` history slots.
pub fn slot_kind(offset: PieceOffset, history_slots: u16) -> SlotKind {
    if u16::from(offset) < history_slots {
        SlotKind::History
    } else {
        SlotKind::Data
    }
}

/// Piece index of a history slot: today's derivation over the history slots only.
pub fn derive_history_piece(
    sector_id: &SectorId,
    offset: PieceOffset,
    history_size: HistorySize,
    history_slots: u16,
    recent_segments: HistorySize,
    recent_history_fraction: (HistorySize, HistorySize),
) -> PieceIndex {
    sector_id.derive_piece_index(
        offset,
        history_size,
        history_slots,
        recent_segments,
        recent_history_fraction,
    )
}

/// Where a data slot points: an index into the live list of version `v`, and a piece position.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct DataSlotTarget {
    /// Index into `live_v`
    pub live_index: u64,
    /// Piece position within the data segment
    pub position: u16,
}

/// Hash of `(sector, offset, v)` that selects a data slot's piece.
pub fn data_slot_hash(sector_id: &SectorId, offset: PieceOffset, version: u32) -> [u8; 32] {
    let mut key = [0u8; 32];
    key.copy_from_slice(sector_id.as_ref());
    let mut input = Vec::with_capacity(14 + 2 + 4);
    input.extend_from_slice(b"aip3-data-slot");
    input.extend_from_slice(&u16::from(offset).to_le_bytes());
    input.extend_from_slice(&version.to_le_bytes());
    *blake3_hash_with_key(&key, &input)
}

/// Target of data slot `offset` at live-set version `version` with `live_len` live segments.
pub fn derive_data_slot(
    sector_id: &SectorId,
    offset: PieceOffset,
    version: u32,
    live_len: u64,
) -> Option<DataSlotTarget> {
    if live_len == 0 || version == EMPTY_SLOT {
        return None;
    }
    let h = data_slot_hash(sector_id, offset, version);
    let a = u64::from_le_bytes(h[0..8].try_into().expect("8 bytes; qed"));
    let b = u64::from_le_bytes(h[8..16].try_into().expect("8 bytes; qed"));
    Some(DataSlotTarget {
        live_index: a % live_len,
        position: (b % PIECES_PER_DATA_SEGMENT) as u16,
    })
}
