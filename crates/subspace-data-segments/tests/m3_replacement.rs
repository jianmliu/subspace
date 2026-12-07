//! PoC-1 M3 (Q5): replace the data slots of a plotted sector with data-segment pieces, then read,
//! audit, prove, and verify every solution, history and data slots alike.
//!
//! PoC-2: replacement stores each slot's version and derives its seed; reading and proving derive
//! the same seed from the record metadata, and data-slot solutions carry their witness.

mod common;

use common::*;
use futures::executor::block_on;
use std::collections::HashSet;
use std::num::NonZeroU64;
use std::slice;
use subspace_core_primitives::PublicKey;
use subspace_core_primitives::hashes::{Blake3Hash, blake3_254_hash_to_scalar};
use subspace_core_primitives::pieces::{Piece, PieceOffset};
use subspace_core_primitives::pos::PosSeed;
use subspace_core_primitives::pot::PotOutput;
use subspace_core_primitives::sectors::SectorId;
use subspace_core_primitives::segments::HistorySize;
use subspace_data_segments::builder::{SEGMENT_SOURCE_BYTES, build_from_bytes};
use subspace_data_segments::header::{DataSegmentIndex, DataSegmentMeta, RetentionPredicate};
use subspace_data_segments::live_set::LiveSet;
use subspace_data_segments::slots::{derive_data_slot, history_slots};
use subspace_data_segments::verify::{
    DataSlotCheckParams, DataSlotError, DataSlotWitness, SegmentStatus, verify_data_slot_piece,
};
use subspace_farmer_components::ReadAt;
use subspace_farmer_components::auditing::audit_plot_sync;
use subspace_farmer_components::reading::{
    ReadSectorRecordChunksMode, read_piece_with_history_slots,
};
use subspace_farmer_components::replacement::{DataSlotFill, replace_records};
use subspace_kzg::{Kzg, Scalar};
use subspace_proof_of_space::{Table, TableGenerator};
use subspace_verification::{
    Error as VerificationError, PieceCheckParams, VerifySolutionParams,
    is_record_commitment_hash_valid, verify_solution,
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
    // Data slots are filled at version 1; `replace_records` encodes them with the version- and
    // commitment-bound seed (AIP-3 Section 6) and stores the version
    let replacements: Vec<DataSlotFill> = (h..P)
        .map(|o| {
            let offset = PieceOffset::from(o);
            let t = derive_data_slot(&sector_id, offset, 1, live.len()).unwrap();
            DataSlotFill {
                piece_offset: offset,
                version: 1,
                piece: Piece::from(&data_pieces[usize::from(t.position)]),
            }
        })
        .collect();
    let mut generator = PosTable::generator();
    let mut replaced = Vec::new();
    let (new_metadata, stats) = replace_records::<PosTable>(
        &sector,
        &plotted.sector_metadata,
        &sector_id,
        h,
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

    // Reading: history slots return their history pieces, data slots the new pieces; the seed
    // follows from each record's metadata
    for o in 0..P {
        let read = block_on(read_piece_with_history_slots::<PosTable, _, _>(
            PieceOffset::from(o),
            &sector_id,
            &new_metadata,
            &ReadAt::from_sync(replaced.as_slice()),
            &ec,
            ReadSectorRecordChunksMode::ConcurrentChunks,
            &mut generator,
            h,
        ))
        .unwrap();
        if o < h {
            let index = plotted.piece_indexes[usize::from(o)];
            let expected = Piece::from(&history.pieces[index.position() as usize]);
            assert_eq!(read.record(), expected.record(), "history slot {o}");
        } else {
            let expected = &replacements[usize::from(o - h)].piece;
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
            // PoC-2: the prover derives each data slot's seed from its record metadata and asks
            // for the slot's witness at the stored version
            let witness_provider = |_: &SectorId, _: PieceOffset, version: u32| {
                (version == 1).then(|| witness.clone())
            };
            let solutions = result
                .solution_candidates
                .into_solutions_with_data_slots::<_, PosTable, _, _>(
                    &public_key,
                    &kzg,
                    &ec,
                    ReadSectorRecordChunksMode::ConcurrentChunks,
                    |seed: &PosSeed| generator.generate_parallel(seed),
                    h,
                    &witness_provider,
                )
                .unwrap();
            for solution in solutions {
                let solution = solution.unwrap();
                let o = u16::from(solution.piece_offset);
                if !seen.insert(o) {
                    continue;
                }
                // A solution carries a witness iff it comes from a data slot
                assert_eq!(solution.data_slot.as_ref(), (o >= h).then_some(&witness));
                let verify_params = VerifySolutionParams {
                    proof_of_time,
                    solution_range: u64::MAX,
                    piece_check_params: None,
                };
                // No seed passed: the verifier derives it from the witness's version, if any
                verify_solution::<PosTable, _>(&solution, slot, &verify_params, &kzg).unwrap();

                // PoC-2: with the full piece check, the slot kind follows from the offset against
                // `H`, whatever the solution claims (AIP-3 Section 5)
                let hs = |n| HistorySize::from(NonZeroU64::new(n).unwrap());
                let full_params = |history_slots| VerifySolutionParams {
                    proof_of_time,
                    solution_range: u64::MAX,
                    piece_check_params: Some(PieceCheckParams {
                        max_pieces_in_sector: P,
                        history_slots,
                        segment_commitment: history.segment_header.segment_commitment(),
                        recent_segments: hs(5),
                        recent_history_fraction: (hs(1), hs(10)),
                        min_sector_lifetime: hs(4),
                        current_history_size: hs(1),
                        sector_expiration_check_segment_commitment: None,
                        data_slot: None,
                    }),
                };
                let mut with_witness = solution.clone();
                with_witness.data_slot = Some(witness.clone());
                let mut without_witness = solution.clone();
                without_witness.data_slot = None;
                if o < h {
                    // Without data slots (`H = M`) a history solution passes the full check. The
                    // fixture plots history pieces over all `M` offsets; drawing them over `H`
                    // once the split is on is stage B.
                    verify_solution::<PosTable, _>(&solution, slot, &full_params(P), &kzg).unwrap();
                } else {
                    // With its witness, the seed comes from the witness's version (no seed passed)
                    verify_solution::<PosTable, _>(&solution, slot, &verify_params, &kzg).unwrap();
                    // Without the resolved data-slot chain state, the full check rejects rather
                    // than accepts unchecked (poc2_a_verify passes that state)
                    assert_eq!(
                        verify_solution::<PosTable, _>(&with_witness, slot, &full_params(h), &kzg),
                        Err(VerificationError::DataSlotPieceCheckUnavailable)
                    );
                }
                if o >= h {
                    // A data-slot proof of space does not verify under today's per-offset seed
                    // (no witness), nor under the seed of another version (witness says 2)
                    assert!(matches!(
                        verify_solution::<PosTable, _>(
                            &without_witness,
                            slot,
                            &verify_params,
                            &kzg
                        ),
                        Err(VerificationError::InvalidProofOfSpace)
                    ));
                    let mut other_version = solution.clone();
                    other_version.data_slot.as_mut().unwrap().version = 2;
                    assert!(matches!(
                        verify_solution::<PosTable, _>(&other_version, slot, &verify_params, &kzg),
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
