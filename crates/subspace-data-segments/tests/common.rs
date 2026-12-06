//! Shared helpers for PoC-1 tests and examples.
#![allow(dead_code)]

use futures::executor::block_on;
use std::num::{NonZeroU64, NonZeroUsize};
use std::slice;
use subspace_archiving::archiver::{Archiver, NewArchivedSegment};
use subspace_core_primitives::PublicKey;
use subspace_core_primitives::pieces::Record;
use subspace_core_primitives::segments::{HistorySize, RecordedHistorySegment};
use subspace_erasure_coding::ErasureCoding;
use subspace_farmer_components::FarmerProtocolInfo;
use subspace_farmer_components::plotting::{
    CpuRecordsEncoder, PlotSectorOptions, PlottedSector, plot_sector,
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
        .add_block(
            AsRef::<[u8]>::as_ref(input.as_ref()).to_vec(),
            Default::default(),
            true,
        )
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

/// Plot a sector of history pieces with `generators` table generators.
pub fn plot(
    kzg: &Kzg,
    ec: &ErasureCoding,
    history: &NewArchivedSegment,
    public_key: &PublicKey,
    pieces_in_sector: u16,
    generators: usize,
) -> (PlottedSector, Vec<u8>) {
    let mut table_generators = (0..generators)
        .map(|_| PosTable::generator())
        .collect::<Vec<_>>();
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
