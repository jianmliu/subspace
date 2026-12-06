//! PoC-1 measurement M4: record replacement of 10/25/50/100% of a sector against plotting it.
//! Usage: m4_replacement_timing [PIECES_IN_SECTOR=200]
#[path = "../tests/common.rs"]
mod common;

use common::*;
use std::time::Instant;
use subspace_core_primitives::PublicKey;
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::pieces::{Piece, PieceOffset};
use subspace_core_primitives::pos::PosSeed;
use subspace_data_segments::builder::{SEGMENT_SOURCE_BYTES, build_from_bytes};
use subspace_data_segments::header::{DataSegmentIndex, DataSegmentMeta, RetentionPredicate};
use subspace_data_segments::slots::pos_seed_data;
use subspace_farmer_components::replacement::replace_records;
use subspace_kzg::Kzg;
use subspace_proof_of_space::Table;

fn main() {
    let p: u16 = std::env::args()
        .nth(1)
        .map(|s| s.parse().unwrap())
        .unwrap_or(200);
    let kzg = Kzg::new();
    let ec = erasure_coding();
    let history = history_segment(&kzg, &ec);
    let pk = PublicKey::default();
    println!(
        "pieces in sector: {p}; threads: {}",
        std::thread::available_parallelism().unwrap()
    );
    let mut sector = Vec::new();
    let mut plotted = None;
    for generators in [1usize, 4] {
        let t = Instant::now();
        let (ps, s) = plot(&kzg, &ec, &history, &pk, p, generators);
        let el = t.elapsed();
        println!(
            "plot_sector, {generators} table generator(s): {el:.2?} ({:.3} s per record)",
            el.as_secs_f64() / f64::from(p)
        );
        sector = s;
        plotted = Some(ps);
    }
    let plotted = plotted.unwrap();
    let meta = DataSegmentMeta {
        segment_index: DataSegmentIndex(0),
        prev_segment_header_hash: Blake3Hash::default(),
        retention: RetentionPredicate::Never,
        object: [0; 32],
        owner_refund: [0; 32],
    };
    let (_segment, pieces) =
        build_from_bytes(&kzg, &ec, &random_bytes(SEGMENT_SOURCE_BYTES, 9), meta).unwrap();
    let mut generator = PosTable::generator();
    for pct in [10u16, 25, 50, 100] {
        let k = p * pct / 100;
        let replacements: Vec<(PieceOffset, Piece, PosSeed)> = (0..k)
            .map(|i| {
                let offset = PieceOffset::from(p - k + i);
                let piece = Piece::from(&pieces[usize::from(i % 256)]);
                let seed = pos_seed_data(&plotted.sector_id, offset, 1, piece.commitment());
                (offset, piece, seed)
            })
            .collect();
        let mut out = Vec::new();
        let t = Instant::now();
        let (_m, stats) = replace_records::<PosTable>(
            &sector,
            &plotted.sector_metadata,
            &plotted.sector_id,
            &replacements,
            &mut generator,
            &ec,
            &mut out,
        )
        .unwrap();
        let el = t.elapsed();
        println!(
            "replace {pct:>3}% ({k} records): total {el:.2?}; extract {:.2?}, encode {:.2?} ({:.3} s per record), rewrite {:.2?}, {} MiB written",
            stats.extract_time,
            stats.encode_time,
            stats.encode_time.as_secs_f64() / f64::from(k.max(1)),
            stats.write_time,
            stats.bytes_written >> 20
        );
    }
}
