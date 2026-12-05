//! PoC-2 verification benchmarks, no node (implementation plan Section 5 measurements).
//!
//! Times, with the node's proof-of-space table (`ChiaTable`) and real KZG:
//! - `verify_solution` for a history-slot and a data-slot solution, with the full piece check
//!   (`PieceCheckParams`, the data-slot one with `data_slot` params), and without any piece check
//!   (what the import queue's verifier runs before block import);
//! - the data-slot witness check alone (`DataSlotPieceCheckParams::check_witness`: active version,
//!   live-set Merkle membership, status) and the membership proof check alone;
//! - `LiveSetTree` build, root and proof for a live list of `--live-set-len` segments (541,000 by
//!   default, about 66 TiB of data segments).
//!
//! Build and run in release only, without the runtime:
//! `cargo run --release -p subspace-poc2-tools --no-default-features --features bench --bin poc2-bench`

use clap::Parser;
use std::hint::black_box;
use std::num::NonZeroU64;
use std::time::{Duration, Instant};
use subspace_core_primitives::data_slots::{
    DataSegmentStatus, LiveSetTree, derive_data_slot, live_set_root, verify_live_set_membership,
};
use subspace_core_primitives::pieces::{PieceArray, PieceOffset, Record};
use subspace_core_primitives::pos::PosSeed;
use subspace_core_primitives::pot::PotOutput;
use subspace_core_primitives::sectors::SectorId;
use subspace_core_primitives::segments::{DataSegmentIndex, HistorySize, SegmentCommitment};
use subspace_core_primitives::solutions::{ChunkWitness, DataSlotWitness, Solution};
use subspace_core_primitives::{PublicKey, ScalarBytes};
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::{Kzg, Scalar};
use subspace_poc2_tools::blob::{
    DATA_SEGMENT_SOURCE_BYTES, build_segment, erasure_coding, random_bytes,
};
use subspace_proof_of_space::chia::ChiaTable;
use subspace_proof_of_space::{Table, TableGenerator};
use subspace_verification::{
    DataSlotPieceCheckParams, PieceCheckParams, VerifySolutionParams, history_piece_index,
    verify_solution,
};

#[derive(Debug, Parser)]
struct Args {
    /// Iterations per measurement
    #[arg(long, default_value_t = 1000)]
    iterations: usize,
    /// Pieces per sector `M` (runtime: 1000)
    #[arg(long, default_value_t = 1000)]
    max_pieces_in_sector: u16,
    /// History slots `H` (default: M / 2)
    #[arg(long)]
    history_slots: Option<u16>,
    /// Live list length for the data-slot witness and the tree measurements
    #[arg(long, default_value_t = 541_000)]
    live_set_len: u64,
    /// Iterations of the live-set tree build
    #[arg(long, default_value_t = 10)]
    tree_iterations: usize,
}

const VERSION: u32 = 3;

fn hs(n: u64) -> HistorySize {
    HistorySize::from(NonZeroU64::new(n).expect("Not zero; qed"))
}

/// A solution for `piece` at `piece_offset` with `pos_seed`: the first slot whose audited s-bucket
/// has a proof of space, its chunk (erasure-extended record) and chunk witness.
#[allow(clippy::too_many_arguments)]
fn solution_for(
    kzg: &Kzg,
    ec: &ErasureCoding,
    sector_id: &SectorId,
    public_key: PublicKey,
    piece_offset: PieceOffset,
    pos_seed: &PosSeed,
    piece: &PieceArray,
    data_slot: Option<DataSlotWitness>,
) -> (Solution<()>, u64, PotOutput) {
    let source = piece
        .record()
        .iter()
        .map(|c| Scalar::try_from(c).expect("Valid record chunk; qed"))
        .collect::<Vec<_>>();
    let parity = ec.extend(&source).expect("Valid extension; qed");
    let extended = source
        .iter()
        .zip(&parity)
        .flat_map(|(s, p)| [*s, *p])
        .collect::<Vec<_>>();
    let polynomial = ec
        .recover_poly(
            &source
                .iter()
                .flat_map(|s| [Some(*s), None])
                .collect::<Vec<_>>(),
        )
        .expect("Recoverable from the source half; qed");

    let started = Instant::now();
    let table = ChiaTable::generator().generate_parallel(pos_seed);
    eprintln!(
        "  proof-of-space table generated in {:.2}s",
        started.elapsed().as_secs_f64()
    );
    let (slot, proof_of_time, s_bucket, proof_of_space) = (0..100_000u64)
        .find_map(|slot| {
            let mut pot_bytes = [0u8; PotOutput::SIZE];
            pot_bytes[..8].copy_from_slice(&slot.to_le_bytes());
            let proof_of_time = PotOutput::from(pot_bytes);
            let global_challenge = proof_of_time
                .derive_global_randomness()
                .derive_global_challenge(slot);
            let s_bucket: u32 = sector_id
                .derive_sector_slot_challenge(&global_challenge)
                .s_bucket_audit_index()
                .into();
            table
                .find_proof(s_bucket)
                .map(|proof| (slot, proof_of_time, s_bucket, proof))
        })
        .expect("Some slot has a proof; qed");
    let chunk_witness = kzg
        .create_witness(&polynomial, Record::NUM_S_BUCKETS, s_bucket)
        .expect("Valid polynomial; qed");
    let solution = Solution {
        public_key,
        reward_address: (),
        sector_index: 0,
        history_size: hs(1),
        piece_offset,
        record_commitment: *piece.commitment(),
        record_witness: *piece.witness(),
        chunk: ScalarBytes::from(extended[s_bucket as usize].to_bytes()),
        chunk_witness: ChunkWitness::from(chunk_witness),
        proof_of_space,
        data_slot,
    };
    (solution, slot, proof_of_time)
}

struct Stats {
    median: Duration,
    mean: Duration,
    p99: Duration,
    min: Duration,
}

fn measure(iterations: usize, mut f: impl FnMut()) -> Stats {
    // Warm up
    for _ in 0..iterations.min(10) {
        f();
    }
    let mut times = (0..iterations)
        .map(|_| {
            let started = Instant::now();
            f();
            started.elapsed()
        })
        .collect::<Vec<_>>();
    times.sort();
    let at = |q: f64| times[((times.len() - 1) as f64 * q).round() as usize];
    Stats {
        median: at(0.5),
        mean: times.iter().sum::<Duration>() / times.len() as u32,
        p99: at(0.99),
        min: times[0],
    }
}

fn report(label: &str, stats: Stats) {
    let us = |d: Duration| d.as_secs_f64() * 1e6;
    println!(
        "{label:<58} median {:>10.1} µs  mean {:>10.1} µs  p99 {:>10.1} µs  min {:>10.1} µs",
        us(stats.median),
        us(stats.mean),
        us(stats.p99),
        us(stats.min)
    );
}

fn main() {
    let args = Args::parse();
    let m = args.max_pieces_in_sector;
    let h = args.history_slots.unwrap_or(m / 2);
    assert!(h < m, "need at least one data slot (H < M)");
    assert!(args.live_set_len > 0, "live list must not be empty");
    if cfg!(debug_assertions) {
        eprintln!("WARNING: debug build; run with --release for meaningful numbers");
    }

    eprintln!("building one data segment (128 MiB of source bytes) ...");
    let kzg = Kzg::new();
    let ec = erasure_coding();
    let started = Instant::now();
    let segment = build_segment(&kzg, &ec, &random_bytes(DATA_SEGMENT_SOURCE_BYTES, 7))
        .expect("Valid segment; qed");
    eprintln!("  built in {:.1}s", started.elapsed().as_secs_f64());
    let segment_commitment = segment.segment_commitment;

    let public_key = PublicKey::from([1u8; 32]);
    let sector_id = SectorId::new(public_key.hash(), 0, hs(1));
    let recent_segments = hs(5);
    let recent_history_fraction = (hs(1), hs(10));

    // Live list 0..len; the first data slot's target index holds our data segment
    let data_offset = PieceOffset::from(h);
    let target = derive_data_slot(&sector_id, data_offset, VERSION, args.live_set_len)
        .expect("Non-empty live list; qed");
    let list = (0..args.live_set_len)
        .map(DataSegmentIndex)
        .collect::<Vec<_>>();
    let data_segment = list[target.live_index as usize];

    eprintln!("live-set tree of {} segments ...", args.live_set_len);
    let tree = LiveSetTree::new(&list);
    let root = live_set_root(&list);
    let proof = tree.proof(target.live_index).expect("In range; qed");
    let witness = DataSlotWitness {
        version: VERSION,
        live_set_len: args.live_set_len,
        live_set_proof: proof.clone().try_into().expect("Within depth; qed"),
        data_segment,
    };
    let data_params = DataSlotPieceCheckParams {
        version: VERSION,
        active_version: Some(VERSION),
        live_set_root: Some(root),
        data_segment,
        data_segment_state: Some((segment_commitment, DataSegmentStatus::Live)),
    };

    eprintln!(
        "data-slot solution (offset {}, piece position {}) ...",
        h, target.position
    );
    let data_piece = &segment.pieces[usize::from(target.position)];
    let data_seed =
        sector_id.derive_data_slot_evaluation_seed(data_offset, VERSION, data_piece.commitment());
    let (data_solution, data_slot, data_pot) = solution_for(
        &kzg,
        &ec,
        &sector_id,
        public_key,
        data_offset,
        &data_seed,
        data_piece,
        Some(witness.clone()),
    );

    // History slot at offset 0: the piece of history segment 0 (this segment stands in for it,
    // history and data segments are built the same way) at the derived position
    let history_offset = PieceOffset::from(0);
    let piece_index = history_piece_index(
        &sector_id,
        history_offset,
        hs(1),
        h,
        recent_segments,
        recent_history_fraction,
    )
    .expect("History offset; qed");
    eprintln!(
        "history-slot solution (offset 0, piece position {}) ...",
        piece_index.position()
    );
    let history_piece = &segment.pieces[piece_index.position() as usize];
    let history_seed = sector_id.derive_evaluation_seed(history_offset);
    let (history_solution, history_slot, history_pot) = solution_for(
        &kzg,
        &ec,
        &sector_id,
        public_key,
        history_offset,
        &history_seed,
        history_piece,
        None,
    );

    let piece_check = |data_slot: Option<DataSlotPieceCheckParams>| PieceCheckParams {
        max_pieces_in_sector: m,
        history_slots: h,
        // History segment commitment; unused for data slots
        segment_commitment: if data_slot.is_some() {
            SegmentCommitment::default()
        } else {
            segment_commitment
        },
        recent_segments,
        recent_history_fraction,
        min_sector_lifetime: hs(4),
        current_history_size: hs(1),
        sector_expiration_check_segment_commitment: None,
        data_slot,
    };
    let history_full = VerifySolutionParams {
        proof_of_time: history_pot,
        solution_range: u64::MAX,
        piece_check_params: Some(piece_check(None)),
    };
    let data_full = VerifySolutionParams {
        proof_of_time: data_pot,
        solution_range: u64::MAX,
        piece_check_params: Some(piece_check(Some(data_params.clone()))),
    };
    let history_no_piece = VerifySolutionParams {
        proof_of_time: history_pot,
        solution_range: u64::MAX,
        piece_check_params: None,
    };
    let data_no_piece = VerifySolutionParams {
        proof_of_time: data_pot,
        solution_range: u64::MAX,
        piece_check_params: None,
    };

    // Sanity: everything verifies before it is timed
    verify_solution::<ChiaTable, _>(&history_solution, history_slot, &history_full, &kzg)
        .expect("history solution verifies");
    verify_solution::<ChiaTable, _>(&data_solution, data_slot, &data_full, &kzg)
        .expect("data-slot solution verifies");
    data_params
        .check_witness(&sector_id, data_offset, &witness)
        .expect("witness verifies");

    let n = args.iterations;
    println!();
    println!(
        "M = {m}, H = {h}, live list {} segments (proof depth {}), {n} iterations",
        args.live_set_len,
        proof.len()
    );
    report(
        "verify_solution history slot, full piece check",
        measure(n, || {
            black_box(
                verify_solution::<ChiaTable, _>(
                    black_box(&history_solution),
                    history_slot,
                    &history_full,
                    &kzg,
                )
                .unwrap(),
            );
        }),
    );
    report(
        "verify_solution data slot, full piece check",
        measure(n, || {
            black_box(
                verify_solution::<ChiaTable, _>(
                    black_box(&data_solution),
                    data_slot,
                    &data_full,
                    &kzg,
                )
                .unwrap(),
            );
        }),
    );
    report(
        "verify_solution history slot, no piece check",
        measure(n, || {
            black_box(
                verify_solution::<ChiaTable, _>(
                    black_box(&history_solution),
                    history_slot,
                    &history_no_piece,
                    &kzg,
                )
                .unwrap(),
            );
        }),
    );
    report(
        "verify_solution data slot, no piece check",
        measure(n, || {
            black_box(
                verify_solution::<ChiaTable, _>(
                    black_box(&data_solution),
                    data_slot,
                    &data_no_piece,
                    &kzg,
                )
                .unwrap(),
            );
        }),
    );
    report(
        "data-slot witness check alone (check_witness)",
        measure(n, || {
            black_box(
                data_params
                    .check_witness(black_box(&sector_id), data_offset, black_box(&witness))
                    .unwrap(),
            );
        }),
    );
    report(
        "live-set membership proof check alone",
        measure(n, || {
            assert!(verify_live_set_membership(
                black_box(&root),
                args.live_set_len,
                target.live_index,
                data_segment,
                black_box(&proof),
            ));
        }),
    );
    report(
        &format!("LiveSetTree::new ({} segments)", args.live_set_len),
        measure(args.tree_iterations, || {
            black_box(LiveSetTree::new(black_box(&list)));
        }),
    );
    report(
        &format!("live_set_root ({} segments)", args.live_set_len),
        measure(args.tree_iterations, || {
            black_box(live_set_root(black_box(&list)));
        }),
    );
    report(
        "LiveSetTree::proof (built tree)",
        measure(n, || {
            black_box(tree.proof(black_box(target.live_index)));
        }),
    );
}
