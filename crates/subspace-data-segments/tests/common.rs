//! Shared helpers for PoC-1 and PoC-2 tests and examples.
#![allow(dead_code)]

use futures::executor::block_on;
use std::collections::{HashMap, HashSet};
use std::num::{NonZeroU64, NonZeroUsize};
use std::slice;
use subspace_archiving::archiver::{Archiver, NewArchivedSegment};
use subspace_core_primitives::PublicKey;
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::pieces::{Piece, PieceOffset, Record};
use subspace_core_primitives::sectors::SectorId;
use subspace_core_primitives::segments::{HistorySize, RecordedHistorySegment};
use subspace_core_primitives::solutions::DataSlotWitness;
use subspace_data_segments::builder::{DataSegment, SEGMENT_SOURCE_BYTES, build_from_bytes};
use subspace_data_segments::header::{DataSegmentIndex, DataSegmentMeta, RetentionPredicate};
use subspace_data_segments::live_set::LiveSet;
use subspace_data_segments::slots::derive_data_slot;
use subspace_erasure_coding::ErasureCoding;
use subspace_farmer_components::FarmerProtocolInfo;
use subspace_farmer_components::data_slots::{DataPieceSource, DataSlotsOptions};
use subspace_farmer_components::plotting::{
    CpuRecordsEncoder, PlotSectorOptions, PlottedSector, plot_sector, plot_sector_with_data_slots,
};
use subspace_kzg::Kzg;
use subspace_proof_of_space::Table;
use subspace_proof_of_space::chia_v2::ChiaV2Table;

pub type PosTable = ChiaV2Table;

pub fn erasure_coding() -> ErasureCoding {
    ErasureCoding::new(
        NonZeroUsize::new(Record::NUM_S_BUCKETS.next_power_of_two().ilog2() as usize).unwrap(),
    )
    .unwrap()
}

/// Deterministic pseudo-random bytes (xorshift64*).
pub fn random_bytes(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        out.extend_from_slice(&x.wrapping_mul(0x2545_f491_4f6c_dd1d).to_le_bytes());
    }
    out.truncate(len);
    out
}

pub fn history_segment(kzg: &Kzg, ec: &ErasureCoding) -> NewArchivedSegment {
    let mut input = RecordedHistorySegment::new_boxed();
    AsMut::<[u8]>::as_mut(input.as_mut())
        .copy_from_slice(&random_bytes(RecordedHistorySegment::SIZE, 42));
    let mut archiver = Archiver::new(kzg.clone(), ec.clone());
    archiver
        .add_block(AsRef::<[u8]>::as_ref(input.as_ref()).to_vec(), Default::default(), true)
        .archived_segments
        .into_iter()
        .next()
        .unwrap()
}

pub fn protocol_info(pieces_in_sector: u16) -> FarmerProtocolInfo {
    let hs = |n| HistorySize::from(NonZeroU64::new(n).unwrap());
    FarmerProtocolInfo {
        history_size: hs(1),
        max_pieces_in_sector: pieces_in_sector,
        recent_segments: hs(5),
        recent_history_fraction: (hs(1), hs(10)),
        min_sector_lifetime: hs(4),
    }
}

/// Plot a sector of history pieces with `generators` table generators, over all `M` offsets
/// (no data slots, as today).
pub fn plot(
    kzg: &Kzg,
    ec: &ErasureCoding,
    history: &NewArchivedSegment,
    public_key: &PublicKey,
    pieces_in_sector: u16,
    generators: usize,
) -> (PlottedSector, Vec<u8>) {
    let mut table_generators = (0..generators).map(|_| PosTable::generator()).collect::<Vec<_>>();
    let mut sector = Vec::new();
    let plotted = block_on(plot_sector(PlotSectorOptions {
        public_key,
        sector_index: 0,
        piece_getter: history,
        farmer_protocol_info: protocol_info(pieces_in_sector),
        kzg,
        erasure_coding: ec,
        pieces_in_sector,
        sector_output: &mut sector,
        downloading_semaphore: None,
        encoding_semaphore: None,
        records_encoder: &mut CpuRecordsEncoder::<PosTable>::new(
            table_generators.as_mut_slice(),
            ec,
            &Default::default(),
        ),
        abort_early: &Default::default(),
    }))
    .unwrap();
    let _ = slice::from_ref(&plotted);
    (plotted, sector)
}

/// PoC-2: plot a sector with the `φ` split: history pieces over the first `history_slots` offsets
/// (drawn over `H`), data slots from `source` at `version` (or empty).
#[allow(clippy::too_many_arguments)]
pub fn plot_with_data_slots<DS: DataPieceSource>(
    kzg: &Kzg,
    ec: &ErasureCoding,
    history: &NewArchivedSegment,
    public_key: &PublicKey,
    pieces_in_sector: u16,
    history_slots: u16,
    version: u32,
    source: &DS,
) -> (PlottedSector, Vec<u8>) {
    let mut table_generators = [PosTable::generator()];
    let mut sector = Vec::new();
    let plotted = block_on(plot_sector_with_data_slots(
        PlotSectorOptions {
            public_key,
            sector_index: 0,
            piece_getter: history,
            farmer_protocol_info: protocol_info(pieces_in_sector),
            kzg,
            erasure_coding: ec,
            pieces_in_sector,
            sector_output: &mut sector,
            downloading_semaphore: None,
            encoding_semaphore: None,
            records_encoder: &mut CpuRecordsEncoder::<PosTable>::new(
                table_generators.as_mut_slice(),
                ec,
                &Default::default(),
            ),
            abort_early: &Default::default(),
        },
        DataSlotsOptions {
            history_slots,
            version,
            data_piece_source: source,
        },
    ))
    .unwrap();
    (plotted, sector)
}

/// A data segment with all its pieces.
pub fn data_segment(kzg: &Kzg, ec: &ErasureCoding, index: u64) -> (DataSegment, Vec<Piece>) {
    let meta = DataSegmentMeta {
        segment_index: DataSegmentIndex(index),
        prev_segment_header_hash: Blake3Hash::default(),
        retention: RetentionPredicate::Never,
        object: [0; 32],
        owner_refund: [0; 32],
    };
    let (segment, pieces) =
        build_from_bytes(kzg, ec, &random_bytes(SEGMENT_SOURCE_BYTES, 9 + index), meta).unwrap();
    let pieces = pieces.iter().map(Piece::from).collect();
    (segment, pieces)
}

/// PoC-2: what the farmer gets from the node and the DSN for data slots: every live-set version's
/// list, the pieces of data segments, and which segments still count.
#[derive(Default)]
pub struct TestDataNetwork {
    /// Live list of every version
    pub live_sets: HashMap<u32, LiveSet>,
    /// Pieces of every data segment
    pub pieces: HashMap<DataSegmentIndex, Vec<Piece>>,
    /// Segments that no longer count (hard-expired or demoted)
    pub dead: HashSet<DataSegmentIndex>,
    /// Offsets whose fetch fails (AIP-6 Section 5.6)
    pub withheld: HashSet<u16>,
}

impl TestDataNetwork {
    /// Segment and its live-list index that data slot `offset` targets at `version`.
    pub fn target(
        &self,
        sector_id: &SectorId,
        offset: PieceOffset,
        version: u32,
    ) -> Option<(DataSegmentIndex, u64, u16)> {
        let live = self.live_sets.get(&version)?;
        let t = derive_data_slot(sector_id, offset, version, live.len())?;
        Some((live.segments[t.live_index as usize], t.live_index, t.position))
    }

    /// Piece data slot `offset` holds at `version`.
    pub fn piece(&self, sector_id: &SectorId, offset: PieceOffset, version: u32) -> Option<Piece> {
        let (segment, _, position) = self.target(sector_id, offset, version)?;
        self.pieces.get(&segment)?.get(usize::from(position)).cloned()
    }

    /// Witness of data slot `offset` filled at `version`, if its segment still counts.
    pub fn witness(
        &self,
        sector_id: &SectorId,
        offset: PieceOffset,
        version: u32,
    ) -> Option<DataSlotWitness> {
        let (segment, live_index, _) = self.target(sector_id, offset, version)?;
        if self.dead.contains(&segment) {
            return None;
        }
        let live = &self.live_sets[&version];
        Some(DataSlotWitness {
            version,
            live_set_len: live.len(),
            live_set_proof: live.proof(live_index).try_into().unwrap(),
            data_segment: segment,
        })
    }

    /// Whether data slot `offset`, filled at `version`, no longer counts.
    pub fn is_dead(&self, sector_id: &SectorId, offset: PieceOffset, version: u32) -> bool {
        self.target(sector_id, offset, version)
            .is_none_or(|(segment, _, _)| self.dead.contains(&segment))
    }
}

impl DataPieceSource for TestDataNetwork {
    async fn data_piece(
        &self,
        sector_id: &SectorId,
        piece_offset: PieceOffset,
        version: u32,
    ) -> Option<Piece> {
        if self.withheld.contains(&u16::from(piece_offset)) {
            return None;
        }
        self.piece(sector_id, piece_offset, version)
    }
}
