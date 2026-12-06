//! PoC-1 M3 (Q5): replace the data slots of a plotted sector with data-segment pieces, then read,
//! audit, prove, and verify every solution, history and data slots alike.

mod common;

use common::*;
use futures::executor::block_on;
use std::collections::{HashMap, HashSet};
use std::slice;
use subspace_core_primitives::PublicKey;
use subspace_core_primitives::hashes::{Blake3Hash, blake3_254_hash_to_scalar};
use subspace_core_primitives::pieces::{Piece, PieceOffset};
use subspace_core_primitives::pos::PosSeed;
use subspace_core_primitives::pot::PotOutput;
use subspace_data_segments::builder::{SEGMENT_SOURCE_BYTES, build_from_bytes};
use subspace_data_segments::header::{DataSegmentIndex, DataSegmentMeta, RetentionPredicate};
use subspace_data_segments::live_set::LiveSet;
use subspace_data_segments::slots::{derive_data_slot, history_slots, pos_seed_data};
use subspace_data_segments::verify::{
    DataSlotCheckParams, DataSlotError, DataSlotWitness, SegmentStatus, verify_data_slot_piece,
};
use subspace_farmer_components::ReadAt;
use subspace_farmer_components::auditing::audit_plot_sync;
use subspace_farmer_components::reading::{ReadSectorRecordChunksMode, read_piece_with_pos_seed};
use subspace_farmer_components::replacement::replace_records;
use subspace_kzg::{Kzg, Scalar};
use subspace_proof_of_space::{Table, TableGenerator};
use subspace_verification::{
    Error as VerificationError, VerifySolutionParams, is_record_commitment_hash_valid,
    verify_solution_with_pos_seed,
};

#[test]
fn replace_data_slots_then_read_prove_verify() {
    const P: u16 = 20;
    let h = history_slots(P, 500);
    let kzg = Kzg::new();
    let ec = erasure_coding();
    let history = history_segment(&kzg, &ec);
    let public_key = PublicKey::default();
    let (plotted, sector) = plot(&kzg, &ec, &history, &public_key, P, 1);
    let sector_id = plotted.sector_id;

    // One data segment, live at version 1
    let meta = DataSegmentMeta {
        segment_index: DataSegmentIndex(0),
        prev_segment_header_hash: Blake3Hash::default(),
        retention: RetentionPredicate::Never,
        object: [0; 32],
        owner_refund: [0; 32],
    };
    let (data_segment, data_pieces) =
        build_from_bytes(&kzg, &ec, &random_bytes(SEGMENT_SOURCE_BYTES, 9), meta).unwrap();
    let live = LiveSet::new(1, vec![DataSegmentIndex(0)]);
    // Data slots are encoded with the version- and commitment-bound seed (AIP-3 Section 6)
    let replacements: Vec<(PieceOffset, Piece, PosSeed)> = (h..P)
        .map(|o| {
            let offset = PieceOffset::from(o);
            let t = derive_data_slot(&sector_id, offset, 1, live.len()).unwrap();
            let piece = Piece::from(&data_pieces[usize::from(t.position)]);
            let seed = pos_seed_data(&sector_id, offset, 1, piece.commitment());
            (offset, piece, seed)
        })
        .collect();
    let data_seed = |o: u16| (o >= h).then(|| replacements[usize::from(o - h)].2);
    // The prover regenerates tables from today's per-offset seed; map those to data seeds
    let seed_map: HashMap<[u8; 32], PosSeed> = (h..P)
        .map(|o| {
            (
                *sector_id.derive_evaluation_seed(PieceOffset::from(o)),
                data_seed(o).unwrap(),
            )
        })
        .collect();

    let mut generator = PosTable::generator();
    let mut replaced = Vec::new();
    let (new_metadata, stats) = replace_records::<PosTable>(
        &sector,
        &plotted.sector_metadata,
        &sector_id,
        &replacements,
        &mut generator,
        &ec,
        &mut replaced,
    )
    .unwrap();
    println!("{stats:?}");
    assert_eq!(replaced.len(), sector.len());
    assert_eq!(stats.encoded_records, usize::from(P - h));
    assert_ne!(replaced, sector);

    // Reading: history slots return their history pieces, data slots the new pieces
    for o in 0..P {
        let read = block_on(read_piece_with_pos_seed::<PosTable, _, _>(
            PieceOffset::from(o),
            &sector_id,
            &new_metadata,
            &ReadAt::from_sync(replaced.as_slice()),
            &ec,
            ReadSectorRecordChunksMode::ConcurrentChunks,
            &mut generator,
            data_seed(o),
        ))
        .unwrap();
        if o < h {
            let index = plotted.piece_indexes[usize::from(o)];
            let expected = Piece::from(&history.pieces[index.position() as usize]);
            assert_eq!(read.record(), expected.record(), "history slot {o}");
        } else {
            let expected = &replacements[usize::from(o - h)].1;
            assert_eq!(read.record(), expected.record(), "data slot {o}");
            assert_eq!(read.commitment(), expected.commitment());
        }
    }

    // Proving and verification
    let live_root = |v: u32| (v == 1).then(|| live.root());
    let commitment = data_segment.header.segment_commitment();
    let segment_lookup = |i: DataSegmentIndex| {
        (i == DataSegmentIndex(0)).then_some((commitment, SegmentStatus::Live))
    };
    let params = DataSlotCheckParams {
        history_slots: h,
        max_pieces_in_sector: P,
        current_version: 1,
        live_root: &live_root,
        data_segment: &segment_lookup,
    };
    let witness = DataSlotWitness {
        version: 1,
        live_set_len: 1,
        live_set_proof: live.proof(0),
        data_segment: DataSegmentIndex(0),
    };
    let (mut history_ok, mut data_ok) = (0, 0);
    let mut seen = HashSet::new();
    for slot in 0..500u64 {
        if history_ok >= 3 && data_ok >= 3 {
            break;
        }
        let mut pot_bytes = [0u8; PotOutput::SIZE];
        pot_bytes[..8].copy_from_slice(&slot.to_le_bytes());
        let proof_of_time = PotOutput::from(pot_bytes);
        let global_challenge = proof_of_time
            .derive_global_randomness()
            .derive_global_challenge(slot);
        let results = audit_plot_sync(
            &public_key,
            &global_challenge,
            u64::MAX,
            &replaced,
            slice::from_ref(&new_metadata),
            &HashSet::default(),
        )
        .unwrap();
        for result in results {
            let solutions = result
                .solution_candidates
                .into_solutions::<_, PosTable, _>(
                    &public_key,
                    &kzg,
                    &ec,
                    ReadSectorRecordChunksMode::ConcurrentChunks,
                    |seed: &PosSeed| {
                        generator.generate_parallel(seed_map.get(&**seed).unwrap_or(seed))
                    },
                )
                .unwrap();
            for solution in solutions {
                let solution = solution.unwrap();
                let o = u16::from(solution.piece_offset);
                if !seen.insert(o) {
                    continue;
                }
                let verify_params = VerifySolutionParams {
                    proof_of_time,
                    solution_range: u64::MAX,
                    piece_check_params: None,
                };
                verify_solution_with_pos_seed::<PosTable, _>(
                    &solution,
                    slot,
                    &verify_params,
                    &kzg,
                    data_seed(o),
                )
                .unwrap();
                if o >= h {
                    // A data-slot proof of space does not verify under today's per-offset seed,
                    // nor under the seed of another version
                    assert!(matches!(
                        verify_solution_with_pos_seed::<PosTable, _>(
                            &solution,
                            slot,
                            &verify_params,
                            &kzg,
                            None
                        ),
                        Err(VerificationError::InvalidProofOfSpace)
                    ));
                    let other = pos_seed_data(
                        &sector_id,
                        solution.piece_offset,
                        2,
                        &solution.record_commitment,
                    );
                    assert!(matches!(
                        verify_solution_with_pos_seed::<PosTable, _>(
                            &solution,
                            slot,
                            &verify_params,
                            &kzg,
                            Some(other)
                        ),
                        Err(VerificationError::InvalidProofOfSpace)
                    ));
                }
                if o < h {
                    let index = plotted.piece_indexes[usize::from(o)];
                    assert!(is_record_commitment_hash_valid(
                        &kzg,
                        &Scalar::try_from(blake3_254_hash_to_scalar(
                            solution.record_commitment.as_ref()
                        ))
                        .unwrap(),
                        &history.segment_header.segment_commitment(),
                        &solution.record_witness,
                        index.position(),
                    ));
                    // A history-slot piece is not accepted as a data-slot piece
                    assert_eq!(
                        verify_data_slot_piece(
                            &kzg,
                            &sector_id,
                            solution.piece_offset,
                            &solution.record_commitment,
                            &solution.record_witness,
                            &witness,
                            &params
                        ),
                        Err(DataSlotError::NotADataSlot)
                    );
                    history_ok += 1;
                } else {
                    assert_eq!(
                        verify_data_slot_piece(
                            &kzg,
                            &sector_id,
                            solution.piece_offset,
                            &solution.record_commitment,
                            &solution.record_witness,
                            &witness,
                            &params
                        ),
                        Ok(())
                    );
                    // The same solution with a version the chain does not know is rejected
                    let mut stale = witness.clone();
                    stale.version = 0;
                    assert_eq!(
                        verify_data_slot_piece(
                            &kzg,
                            &sector_id,
                            solution.piece_offset,
                            &solution.record_commitment,
                            &solution.record_witness,
                            &stale,
                            &params
                        ),
                        Err(DataSlotError::UnknownVersion)
                    );
                    data_ok += 1;
                }
            }
        }
    }
    println!("verified solutions: {history_ok} from history slots, {data_ok} from data slots");
    assert!(history_ok >= 3 && data_ok >= 3);
}
