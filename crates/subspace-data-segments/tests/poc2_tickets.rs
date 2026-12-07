//! PoC-2 storage tickets (AIP-6 Section 5.4.1): the farmer's second filter over an audit.
//!
//! A sector plotted with data slots is audited with a wide ticket range; chunks within the voting
//! range are left out (they are consensus solutions), history slots are dropped and data slots
//! of segments that take no tickets are dropped, all before proving. Every ticket proven verifies
//! at the ticket range and not at the voting range.

mod common;

use common::*;
use std::collections::HashSet;
use std::num::NonZeroU64;
use std::slice;
use std::sync::Mutex;
use subspace_core_primitives::PublicKey;
use subspace_core_primitives::pieces::PieceOffset;
use subspace_core_primitives::pos::PosSeed;
use subspace_core_primitives::pot::PotOutput;
use subspace_core_primitives::sectors::SectorId;
use subspace_core_primitives::segments::HistorySize;
use subspace_core_primitives::solutions::{DataSlotWitness, SolutionRange};
use subspace_data_segments::header::DataSegmentIndex;
use subspace_data_segments::live_set::LiveSet;
use subspace_data_segments::slots::history_slots;
use subspace_farmer_components::auditing::audit_plot_sync;
use subspace_farmer_components::proving::ProvableSolutions;
use subspace_farmer_components::reading::ReadSectorRecordChunksMode;
use subspace_kzg::Kzg;
use subspace_proof_of_space::{Table, TableGenerator};
use subspace_verification::{Error as VerificationError, VerifySolutionParams, verify_solution};

/// `M`
const P: u16 = 20;

fn pot(slot: u64) -> PotOutput {
    let mut pot_bytes = [0u8; PotOutput::SIZE];
    pot_bytes[..8].copy_from_slice(&slot.to_le_bytes());
    PotOutput::from(pot_bytes)
}

fn params(slot: u64, solution_range: SolutionRange) -> VerifySolutionParams {
    VerifySolutionParams {
        proof_of_time: pot(slot),
        solution_range,
        piece_check_params: None,
    }
}

#[test]
fn ticket_filter_keeps_data_slots_of_candidate_segments_beyond_voting_range() {
    let kzg = Kzg::new();
    let ec = erasure_coding();
    let history = history_segment(&kzg, &ec);
    let h = history_slots(P, 500);
    let public_key = PublicKey::default();

    // Segments 0 and 1 live at version 1; only segment 0 takes tickets (say 1 is `Recoverable`)
    let mut network = TestDataNetwork::default();
    network.live_sets.insert(
        1,
        LiveSet::new(1, vec![DataSegmentIndex(0), DataSegmentIndex(1)]),
    );
    for index in 0..2 {
        let (segment, pieces) = data_segment(&kzg, &ec, index);
        network.segment_commitments.insert(
            segment.header.segment_index(),
            segment.header.segment_commitment(),
        );
        network
            .pieces
            .insert(segment.header.segment_index(), pieces);
    }
    let (plotted, sector) =
        plot_with_data_slots(&kzg, &ec, &history, &public_key, P, h, 1, &network);
    let metadata = &plotted.sector_metadata;
    assert_eq!(
        metadata.history_size,
        HistorySize::from(NonZeroU64::new(1).unwrap())
    );

    // Every segment the filter was asked about, and the offsets it was asked for
    let asked = Mutex::new(Vec::<(u16, DataSegmentIndex)>::new());
    let ticket_witnesses = |sector_id: &SectorId, offset: PieceOffset, version: u32| {
        let witness: DataSlotWitness = network.witness(sector_id, offset, version)?;
        asked
            .lock()
            .unwrap()
            .push((u16::from(offset), witness.data_segment));
        (witness.data_segment == DataSegmentIndex(0)).then_some(witness)
    };

    // The ticket range admits every chunk; the voting range a quarter of the distances
    let ticket_range = SolutionRange::MAX;
    let voting_range = SolutionRange::MAX / 4;
    let generator = PosTable::generator();
    let mut tickets = 0;
    let mut excluded_as_votes = 0;
    for slot in 0..3_u64 {
        let global_challenge = pot(slot)
            .derive_global_randomness()
            .derive_global_challenge(slot);
        let results = audit_plot_sync(
            &public_key,
            &global_challenge,
            ticket_range,
            &sector,
            slice::from_ref(metadata),
            &HashSet::default(),
        )
        .unwrap();
        for result in results {
            let all = result.solution_candidates;
            let candidates = all.clone().excluding_solution_range(voting_range);
            excluded_as_votes += all.len() - candidates.len();
            let asked_before = asked.lock().unwrap().len();
            let solutions = candidates
                .into_data_slot_solutions::<_, PosTable, _, _>(
                    &public_key,
                    &kzg,
                    &ec,
                    ReadSectorRecordChunksMode::ConcurrentChunks,
                    |seed: &PosSeed| generator.generate_parallel(seed),
                    h,
                    &ticket_witnesses,
                )
                .unwrap();
            // Filtering happened before proving: the iterator holds exactly the data slots of
            // segment 0 the witness provider was asked about
            let asked_now = asked.lock().unwrap()[asked_before..].to_vec();
            assert!(asked_now.iter().all(|(offset, _)| *offset >= h));
            let expected = asked_now
                .iter()
                .filter(|(_, segment)| *segment == DataSegmentIndex(0))
                .count();
            assert_eq!(solutions.len(), expected);
            if let Some(best) = solutions.best_solution_distance() {
                assert!(best > voting_range / 2);
            }

            // Prove a couple per slot (the farmer caps tickets per slot the same way)
            for solution in solutions.take(2) {
                let solution = solution.unwrap();
                assert!(u16::from(solution.piece_offset) >= h);
                let witness = solution.data_slot.clone().expect("ticket is a data slot");
                assert_eq!(witness.data_segment, DataSegmentIndex(0));
                verify_solution::<PosTable, _>(&solution, slot, &params(slot, ticket_range), &kzg)
                    .unwrap();
                assert!(matches!(
                    verify_solution::<PosTable, _>(
                        &solution,
                        slot,
                        &params(slot, voting_range),
                        &kzg
                    ),
                    Err(VerificationError::OutsideSolutionRange { .. })
                ));
                tickets += 1;
            }
        }
    }

    let asked = asked.into_inner().unwrap();
    assert!(tickets > 0, "no ticket proven");
    assert!(
        excluded_as_votes > 0,
        "no candidate within the voting range"
    );
    assert!(
        asked
            .iter()
            .any(|(_, segment)| *segment == DataSegmentIndex(1)),
        "segment 1 was never a candidate"
    );
    println!(
        "{tickets} tickets proven, {excluded_as_votes} candidates left to consensus, {} data-slot \
        candidates filtered by segment",
        asked.len()
    );
}
