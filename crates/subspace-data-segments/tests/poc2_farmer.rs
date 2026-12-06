//! PoC-2 stage B: the farmer side of data slots (AIP-3 Sections 5-7, AIP-6 Section 5.6).
//!
//! Plot with the `φ` split (`H < M`), read back every slot, audit and prove, and verify history and
//! data-slot solutions without any explicit proof-of-space seed: the verifier derives it from the
//! solution's witness. Empty slots never produce solutions; dead slots are refilled at the current
//! version and verify at it, not at their old one.

mod common;

use common::*;
use futures::executor::block_on;
use std::collections::{BTreeMap, HashSet};
use std::num::NonZeroU64;
use std::slice;
use std::sync::OnceLock;
use subspace_archiving::archiver::NewArchivedSegment;
use subspace_core_primitives::PublicKey;
use subspace_core_primitives::data_slots::DataSegmentStatus;
use subspace_core_primitives::pieces::{Piece, PieceOffset};
use subspace_core_primitives::pos::PosSeed;
use subspace_core_primitives::pot::PotOutput;
use subspace_core_primitives::sectors::{EMPTY_DATA_SLOT_VERSION, SectorId};
use subspace_core_primitives::segments::{HistorySize, SegmentCommitment};
use subspace_core_primitives::solutions::{DataSlotWitness, Solution};
use subspace_data_segments::builder::DataSegment;
use subspace_data_segments::header::DataSegmentIndex;
use subspace_data_segments::live_set::LiveSet;
use subspace_data_segments::slots::{derive_history_piece, history_slots};
use subspace_data_segments::verify::{
    DataSlotCheckParams, DataSlotError, SegmentStatus, verify_data_slot_piece,
};
use subspace_erasure_coding::ErasureCoding;
use subspace_farmer_components::auditing::audit_plot_sync;
use subspace_farmer_components::data_slots::{
    DataPiece, DataSlotWitnessProvider, NoDataSlotWitnesses, is_data_piece_valid,
    read_record_versions, refill_dead_slots,
};
use subspace_farmer_components::plotting::{PlottedSector, history_piece_indices};
use subspace_farmer_components::reading::{
    ReadSectorRecordChunksMode, ReadingError, read_piece, read_piece_with_history_slots,
};
use subspace_farmer_components::replacement::{DataSlotFill, replace_records};
use subspace_farmer_components::sector::SectorContentsMap;
use subspace_farmer_components::{FarmerProtocolInfo, ReadAt};
use subspace_kzg::Kzg;
use subspace_proof_of_space::{Table, TableGenerator};
use subspace_verification::{
    DataSlotPieceCheckParams, Error as VerificationError, PieceCheckParams, VerifySolutionParams,
    verify_solution,
};

/// `M`
const P: u16 = 20;

struct Fixture {
    kzg: Kzg,
    ec: ErasureCoding,
    history: NewArchivedSegment,
    segments: Vec<(DataSegment, Vec<Piece>)>,
}

fn fixture() -> &'static Fixture {
    static FIXTURE: OnceLock<Fixture> = OnceLock::new();
    FIXTURE.get_or_init(|| {
        let kzg = Kzg::new();
        let ec = erasure_coding();
        let history = history_segment(&kzg, &ec);
        let segments = (0..2).map(|i| data_segment(&kzg, &ec, i)).collect();
        Fixture {
            kzg,
            ec,
            history,
            segments,
        }
    })
}

/// `H = ⌊0.5 · M⌋`
fn h() -> u16 {
    history_slots(P, 500)
}

/// Data segments 0 and 1 live at version 1.
fn network_v1() -> TestDataNetwork {
    let f = fixture();
    let mut network = TestDataNetwork::default();
    network.live_sets.insert(
        1,
        LiveSet::new(1, vec![DataSegmentIndex(0), DataSegmentIndex(1)]),
    );
    for (segment, pieces) in &f.segments {
        network
            .pieces
            .insert(segment.header.segment_index(), pieces.clone());
        network.segment_commitments.insert(
            segment.header.segment_index(),
            segment.header.segment_commitment(),
        );
    }
    network
}

fn hs(n: u64) -> HistorySize {
    HistorySize::from(NonZeroU64::new(n).unwrap())
}

fn pot(slot: u64) -> PotOutput {
    let mut pot_bytes = [0u8; PotOutput::SIZE];
    pot_bytes[..8].copy_from_slice(&slot.to_le_bytes());
    PotOutput::from(pot_bytes)
}

fn segment_commitment(index: DataSegmentIndex) -> SegmentCommitment {
    fixture().segments[index.0 as usize]
        .0
        .header
        .segment_commitment()
}

/// Chain state for a data-slot witness: `current_version` active, roots of every version known,
/// segments `Live` unless the network marks them dead.
fn data_slot_check(
    network: &TestDataNetwork,
    current_version: u32,
    witness: &DataSlotWitness,
) -> DataSlotPieceCheckParams {
    let status = if network.dead.contains(&witness.data_segment) {
        DataSegmentStatus::HardExpired
    } else {
        DataSegmentStatus::Live
    };
    DataSlotPieceCheckParams {
        version: witness.version,
        active_version: Some(current_version),
        live_set_root: network.live_sets.get(&witness.version).map(LiveSet::root),
        data_segment: witness.data_segment,
        data_segment_state: Some((segment_commitment(witness.data_segment), status)),
    }
}

/// Full verification parameters with `history_slots` history slots.
fn full_params(
    slot: u64,
    history_slots: u16,
    data_slot: Option<DataSlotPieceCheckParams>,
) -> VerifySolutionParams {
    VerifySolutionParams {
        proof_of_time: pot(slot),
        solution_range: u64::MAX,
        piece_check_params: Some(PieceCheckParams {
            max_pieces_in_sector: P,
            history_slots,
            segment_commitment: fixture().history.segment_header.segment_commitment(),
            recent_segments: hs(5),
            recent_history_fraction: (hs(1), hs(10)),
            min_sector_lifetime: hs(4),
            current_history_size: hs(1),
            sector_expiration_check_segment_commitment: None,
            data_slot,
        }),
    }
}

fn no_piece_check(slot: u64) -> VerifySolutionParams {
    VerifySolutionParams {
        proof_of_time: pot(slot),
        solution_range: u64::MAX,
        piece_check_params: None,
    }
}

/// The data-segments crate's own data-slot piece check, over the network's state.
fn check_data_slot_piece(
    network: &TestDataNetwork,
    current_version: u32,
    sector_id: &SectorId,
    solution: &Solution<PublicKey>,
    witness: &DataSlotWitness,
) -> Result<(), DataSlotError> {
    let live_root = |v: u32| network.live_sets.get(&v).map(LiveSet::root);
    let segment = |i: DataSegmentIndex| {
        let status = if network.dead.contains(&i) {
            SegmentStatus::HardExpired
        } else {
            SegmentStatus::Live
        };
        ((i.0 as usize) < fixture().segments.len()).then(|| (segment_commitment(i), status))
    };
    verify_data_slot_piece(
        &fixture().kzg,
        sector_id,
        solution.piece_offset,
        &solution.record_commitment,
        &solution.record_witness,
        witness,
        &DataSlotCheckParams {
            history_slots: h(),
            max_pieces_in_sector: P,
            current_version,
            live_root: &live_root,
            data_segment: &segment,
        },
    )
}

/// Audit and prove `sector` over successive slots, keeping one solution per offset, until `done`
/// holds for the offsets seen or `max_slots` slots have passed. Returns `offset → (slot,
/// solution)`, and every offset any solution came from.
fn prove<WP: DataSlotWitnessProvider>(
    sector: &[u8],
    plotted: &PlottedSector,
    sector_metadata: &subspace_farmer_components::sector::SectorMetadataChecksummed,
    history_slots: u16,
    witness_provider: &WP,
    done: impl Fn(&BTreeMap<u16, (u64, Solution<PublicKey>)>) -> bool,
    max_slots: u64,
) -> BTreeMap<u16, (u64, Solution<PublicKey>)> {
    let f = fixture();
    let public_key = PublicKey::default();
    let generator = PosTable::generator();
    let mut found = BTreeMap::new();
    for slot in 0..max_slots {
        if done(&found) {
            break;
        }
        let global_challenge = pot(slot)
            .derive_global_randomness()
            .derive_global_challenge(slot);
        let results = audit_plot_sync(
            &public_key,
            &global_challenge,
            u64::MAX,
            &sector,
            slice::from_ref(sector_metadata),
            &HashSet::default(),
        )
        .unwrap();
        for result in results {
            let solutions = result
                .solution_candidates
                .into_solutions_with_data_slots::<_, PosTable, _, _>(
                    &public_key,
                    &f.kzg,
                    &f.ec,
                    ReadSectorRecordChunksMode::ConcurrentChunks,
                    |seed: &PosSeed| generator.generate_parallel(seed),
                    history_slots,
                    witness_provider,
                )
                .unwrap();
            for solution in solutions {
                let solution = solution.unwrap();
                assert_eq!(solution.sector_index, plotted.sector_index);
                found
                    .entry(u16::from(solution.piece_offset))
                    .or_insert((slot, solution));
            }
        }
    }
    found
}

fn read(
    sector: &[u8],
    plotted: &PlottedSector,
    sector_metadata: &subspace_farmer_components::sector::SectorMetadataChecksummed,
    offset: u16,
    history_slots: u16,
) -> Result<Piece, ReadingError> {
    block_on(read_piece_with_history_slots::<PosTable, _, _>(
        PieceOffset::from(offset),
        &plotted.sector_id,
        sector_metadata,
        &ReadAt::from_sync(sector),
        &fixture().ec,
        ReadSectorRecordChunksMode::ConcurrentChunks,
        &mut PosTable::generator(),
        history_slots,
    ))
}

/// B1 + B2: plot with the `φ` split, data slots at version 1, two of them left empty because
/// their pieces are withheld; read, prove and verify every slot.
#[test]
fn plot_with_phi_split_read_prove_verify() {
    let f = fixture();
    let h = h();
    let public_key = PublicKey::default();
    let mut network = network_v1();
    let empty = [h + 1, h + 3];
    network.withheld.extend(empty);
    let (plotted, sector) =
        plot_with_data_slots(&f.kzg, &f.ec, &f.history, &public_key, P, h, 1, &network);
    let sector_id = plotted.sector_id;
    let metadata = &plotted.sector_metadata;

    // Layout is unchanged: same size as a sector without data slots
    assert_eq!(
        sector.len(),
        subspace_farmer_components::sector::sector_size(P)
    );
    // History pieces are drawn over `H`, and only history slots have a piece index
    assert_eq!(plotted.piece_indexes.len(), usize::from(h));
    let info = protocol_info(P);
    for (o, index) in (0..h).zip(&plotted.piece_indexes) {
        assert_eq!(
            *index,
            derive_history_piece(
                &sector_id,
                PieceOffset::from(o),
                info.history_size,
                h,
                info.recent_segments,
                info.recent_history_fraction,
            )
        );
    }
    // (With one segment of history, below `min_history_size`, `M` and `H` draw the same pieces:
    // `max_pieces_in_sector` only sizes the recent-history prefix. PoC-2:
    // `history_pieces_are_drawn_over_h_not_m` plots above it, where they differ.)

    // Versions: 0 for history slots, 1 for filled data slots, EMPTY for withheld ones
    let versions = read_record_versions(&sector, P).unwrap();
    for o in 0..P {
        let expected = if o < h {
            0
        } else if empty.contains(&o) {
            EMPTY_DATA_SLOT_VERSION
        } else {
            1
        };
        assert_eq!(versions[usize::from(o)], expected, "version of slot {o}");
    }
    // Empty slots have no encoded chunk (zero placeholder, stored unencoded)
    let map =
        SectorContentsMap::from_bytes(&sector[..SectorContentsMap::encoded_size(P)], P).unwrap();
    for o in empty {
        assert_eq!(
            u16::from(map.num_encoded_record_chunks()[usize::from(o)]),
            0
        );
    }

    // Reading: every slot returns its piece, with the seed following from its metadata
    for o in 0..P {
        let result = read(&sector, &plotted, metadata, o, h);
        if o < h {
            let index = plotted.piece_indexes[usize::from(o)];
            let expected = Piece::from(&f.history.pieces[index.position() as usize]);
            assert_eq!(result.unwrap(), expected, "history slot {o}");
        } else if empty.contains(&o) {
            assert!(
                matches!(result, Err(ReadingError::EmptyDataSlot { piece_offset }) if u16::from(piece_offset) == o),
                "empty slot {o}"
            );
        } else {
            let expected = network.piece(&sector_id, PieceOffset::from(o), 1).unwrap();
            assert_eq!(result.unwrap(), expected, "data slot {o}");
        }
    }
    // Negative: reading a data slot as a history slot (today's seed) fails its checksum
    assert!(
        block_on(read_piece::<PosTable, _, _>(
            PieceOffset::from(h),
            &sector_id,
            metadata,
            &ReadAt::from_sync(sector.as_slice()),
            &f.ec,
            ReadSectorRecordChunksMode::ConcurrentChunks,
            &mut PosTable::generator(),
        ))
        .is_err()
    );

    // Proving: until every non-empty slot has produced a solution
    let provider = |sector_id: &SectorId, offset: PieceOffset, version: u32| {
        network.witness(sector_id, offset, version)
    };
    let expected_offsets = (0..P)
        .filter(|o| !empty.contains(o))
        .collect::<HashSet<_>>();
    let found = prove(
        &sector,
        &plotted,
        metadata,
        h,
        &provider,
        |found| expected_offsets.iter().all(|o| found.contains_key(o)),
        64,
    );
    let offsets = found.keys().copied().collect::<HashSet<_>>();
    // Empty slots never produce solutions
    assert_eq!(offsets, expected_offsets);

    for (&o, (slot, solution)) in &found {
        let slot = *slot;
        if o < h {
            assert_eq!(solution.data_slot, None, "history slot {o}");
            // Full check with `H`; the piece index is derived over `H`
            verify_solution::<PosTable, _>(solution, slot, &full_params(slot, h, None), &f.kzg)
                .unwrap_or_else(|e| panic!("history slot {o}: {e}"));
            // Negative: a witness on a history solution makes the verifier use the data-slot
            // seed, so its proof of space no longer verifies
            let mut with_witness = solution.clone();
            with_witness.data_slot = network.witness(&sector_id, PieceOffset::from(h), 1);
            assert_eq!(
                verify_solution::<PosTable, _>(&with_witness, slot, &no_piece_check(slot), &f.kzg),
                Err(VerificationError::InvalidProofOfSpace)
            );
        } else {
            let witness = solution
                .data_slot
                .clone()
                .expect("data slot carries a witness");
            assert_eq!(
                Some(&witness),
                network
                    .witness(&sector_id, solution.piece_offset, 1)
                    .as_ref()
            );
            // Proof of space from the witness's version, no explicit seed
            verify_solution::<PosTable, _>(solution, slot, &no_piece_check(slot), &f.kzg)
                .unwrap_or_else(|e| panic!("data slot {o}: {e}"));
            assert_eq!(
                check_data_slot_piece(&network, 1, &sector_id, solution, &witness),
                Ok(())
            );
            // Full check, data-slot piece check included
            let check = data_slot_check(&network, 1, &witness);
            verify_solution::<PosTable, _>(
                solution,
                slot,
                &full_params(slot, h, Some(check.clone())),
                &f.kzg,
            )
            .unwrap_or_else(|e| panic!("data slot {o}, full check: {e}"));

            // Negatives
            // Without the witness the per-offset seed is used: invalid proof of space
            let mut without = solution.clone();
            without.data_slot = None;
            assert_eq!(
                verify_solution::<PosTable, _>(&without, slot, &no_piece_check(slot), &f.kzg),
                Err(VerificationError::InvalidProofOfSpace)
            );
            // Another version in the witness gives another seed
            let mut other_version = solution.clone();
            other_version.data_slot.as_mut().unwrap().version = 2;
            assert_eq!(
                verify_solution::<PosTable, _>(&other_version, slot, &no_piece_check(slot), &f.kzg),
                Err(VerificationError::InvalidProofOfSpace)
            );
            // Another data segment is not at the slot's index of the live list
            let mut other_segment = witness.clone();
            other_segment.data_segment = DataSegmentIndex(1 - witness.data_segment.0);
            assert_eq!(
                check_data_slot_piece(&network, 1, &sector_id, solution, &other_segment),
                Err(DataSlotError::NotInLiveSet)
            );
            let mut tampered = solution.clone();
            tampered.data_slot = Some(other_segment.clone());
            assert_eq!(
                verify_solution::<PosTable, _>(
                    &tampered,
                    slot,
                    &full_params(slot, h, Some(data_slot_check(&network, 1, &other_segment))),
                    &f.kzg
                ),
                Err(VerificationError::NotInLiveSet)
            );
            // A version that is not active yet is rejected
            let mut not_active = check.clone();
            not_active.active_version = Some(0);
            assert!(matches!(
                verify_solution::<PosTable, _>(
                    solution,
                    slot,
                    &full_params(slot, h, Some(not_active)),
                    &f.kzg
                ),
                Err(VerificationError::DataSlotVersionNotActive { .. })
            ));
            // A segment that no longer counts is rejected
            let mut dead = check.clone();
            dead.data_segment_state = Some((
                segment_commitment(witness.data_segment),
                DataSegmentStatus::HardExpired,
            ));
            assert!(matches!(
                verify_solution::<PosTable, _>(
                    solution,
                    slot,
                    &full_params(slot, h, Some(dead)),
                    &f.kzg
                ),
                Err(VerificationError::DataSegmentNotCounting(
                    DataSegmentStatus::HardExpired
                ))
            ));
        }
    }

    // The `H` boundary: offset `H - 1` is a history slot and passes the full check without a
    // witness; offset `H` is a data slot and passes it with one
    assert!(found[&(h - 1)].1.data_slot.is_none());
    assert!(found[&h].1.data_slot.is_some());
    println!(
        "verified {} history-slot and {} data-slot solutions",
        found.keys().filter(|o| **o < h).count(),
        found.keys().filter(|o| **o >= h).count()
    );
}

/// The slot kind follows from the offset, shown with sectors a dishonest farmer could plot: a
/// history piece at a data offset (a sector plotted without the split), and a data-slot encoding
/// with a witness at a history offset. Both have valid proofs of space; no explicit seed is used.
#[test]
fn slot_kind_is_bound_to_offset() {
    let f = fixture();
    let h = h();
    let public_key = PublicKey::default();
    let network = network_v1();

    // A sector plotted as today (`H = M`): its piece at offset `H` is a history piece
    let (legacy, legacy_sector) = plot(&f.kzg, &f.ec, &f.history, &public_key, P, 1);
    let found = prove(
        &legacy_sector,
        &legacy,
        &legacy.sector_metadata,
        P,
        &|_: &SectorId, _: PieceOffset, _: u32| None,
        |found| found.contains_key(&h),
        64,
    );
    let (slot, solution) = &found[&h];
    assert_eq!(solution.data_slot, None);
    // Valid with `H = M`, as today
    verify_solution::<PosTable, _>(solution, *slot, &full_params(*slot, P, None), &f.kzg).unwrap();
    // At offset `H` with the split on, a solution without a witness is a history piece at a data
    // offset
    assert_eq!(
        verify_solution::<PosTable, _>(solution, *slot, &full_params(*slot, h, None), &f.kzg),
        Err(VerificationError::HistoryPieceAtDataOffset {
            piece_offset: h,
            history_slots: h,
        })
    );

    // Offset `H - 1` encoded as a data slot at version 1 (`replace_records` with `H - 1` history
    // slots), so its proof of space is valid under the witness's seed
    let target = PieceOffset::from(h - 1);
    let fill = DataSlotFill {
        piece_offset: target,
        version: 1,
        piece: network.piece(&legacy.sector_id, target, 1).unwrap(),
    };
    let mut attack_sector = Vec::new();
    let (attack_metadata, _) = replace_records::<PosTable>(
        &legacy_sector,
        &legacy.sector_metadata,
        &legacy.sector_id,
        h - 1,
        slice::from_ref(&fill),
        &mut PosTable::generator(),
        &f.ec,
        &mut attack_sector,
    )
    .unwrap();
    let provider = |sector_id: &SectorId, offset: PieceOffset, version: u32| {
        network.witness(sector_id, offset, version)
    };
    let found = prove(
        &attack_sector,
        &legacy,
        &attack_metadata,
        h - 1,
        &provider,
        |found| found.contains_key(&(h - 1)),
        64,
    );
    let (slot, solution) = &found[&(h - 1)];
    let witness = solution.data_slot.clone().unwrap();
    // The proof of space is valid under the witness's seed
    verify_solution::<PosTable, _>(solution, *slot, &no_piece_check(*slot), &f.kzg).unwrap();
    // But a witness at a history offset is rejected
    assert_eq!(
        verify_solution::<PosTable, _>(
            solution,
            *slot,
            &full_params(*slot, h, Some(data_slot_check(&network, 1, &witness))),
            &f.kzg
        ),
        Err(VerificationError::DataSlotWitnessAtHistoryOffset {
            piece_offset: h - 1,
            history_slots: h,
        })
    );
    // And by the data-segments check as well
    assert_eq!(
        check_data_slot_piece(&network, 1, &legacy.sector_id, solution, &witness),
        Err(DataSlotError::NotADataSlot)
    );
}

/// B3: segment 0 hard-expires; version 2 lists segment 1 only. The farmer refills the slots that
/// targeted segment 0, and the empty slots, at version 2 in one rewrite.
#[test]
fn refill_dead_slots_at_current_version() {
    let f = fixture();
    let h = h();
    let public_key = PublicKey::default();
    let mut network = network_v1();
    let empty = [h + 2];
    network.withheld.extend(empty);
    let (plotted, sector) =
        plot_with_data_slots(&f.kzg, &f.ec, &f.history, &public_key, P, h, 1, &network);
    let sector_id = plotted.sector_id;

    // Which slots die with segment 0
    let dead_at_v1 = (h..P)
        .filter(|o| !empty.contains(o))
        .filter(|o| {
            network
                .target(&sector_id, PieceOffset::from(*o), 1)
                .unwrap()
                .0
                == DataSegmentIndex(0)
        })
        .collect::<Vec<_>>();
    assert!(
        !dead_at_v1.is_empty(),
        "fixture needs a slot targeting segment 0"
    );
    network.dead.insert(DataSegmentIndex(0));
    network
        .live_sets
        .insert(2, LiveSet::new(2, vec![DataSegmentIndex(1)]));
    network.withheld.clear();

    // Refill
    let mut refilled_sector = Vec::new();
    let is_dead = |o: PieceOffset, v: u32| network.is_dead(&sector_id, o, v);
    let outcome = block_on(refill_dead_slots::<PosTable, _, _>(
        &sector,
        &plotted.sector_metadata,
        &sector_id,
        h,
        2,
        is_dead,
        &network,
        &f.kzg,
        &mut PosTable::generator(),
        &f.ec,
        &mut refilled_sector,
    ))
    .unwrap();
    println!("refill stats: {:?}", outcome.stats);
    let mut expected_refilled = dead_at_v1.clone();
    expected_refilled.extend(empty);
    expected_refilled.sort();
    assert_eq!(
        outcome
            .refilled
            .iter()
            .map(|o| u16::from(*o))
            .collect::<Vec<_>>(),
        expected_refilled
    );
    assert!(outcome.unavailable.is_empty());
    assert_eq!(outcome.stats.encoded_records, expected_refilled.len());
    let new_metadata = outcome.sector_metadata.unwrap();
    assert_eq!(refilled_sector.len(), sector.len());

    // Versions: refilled slots at 2, the others unchanged
    let versions = read_record_versions(&refilled_sector, P).unwrap();
    for o in 0..P {
        let expected = if o < h {
            0
        } else if expected_refilled.contains(&o) {
            2
        } else {
            1
        };
        assert_eq!(versions[usize::from(o)], expected, "version of slot {o}");
    }

    // Every slot reads back: kept slots unchanged, refilled ones with their version-2 piece
    for o in 0..P {
        let piece = read(&refilled_sector, &plotted, &new_metadata, o, h).unwrap();
        if o < h {
            let index = plotted.piece_indexes[usize::from(o)];
            assert_eq!(
                piece,
                Piece::from(&f.history.pieces[index.position() as usize])
            );
        } else {
            let version = versions[usize::from(o)];
            assert_eq!(
                piece,
                network
                    .piece(&sector_id, PieceOffset::from(o), version)
                    .unwrap(),
                "slot {o} at version {version}"
            );
        }
    }

    // Proving: refilled slots verify at version 2, not at their old version
    let provider = |sector_id: &SectorId, offset: PieceOffset, version: u32| {
        network.witness(sector_id, offset, version)
    };
    let found = prove(
        &refilled_sector,
        &plotted,
        &new_metadata,
        h,
        &provider,
        |found| expected_refilled.iter().all(|o| found.contains_key(o)),
        64,
    );
    for o in &expected_refilled {
        let (slot, solution) = &found[o];
        let slot = *slot;
        let witness = solution.data_slot.clone().unwrap();
        assert_eq!(witness.version, 2);
        assert_eq!(witness.data_segment, DataSegmentIndex(1));
        verify_solution::<PosTable, _>(
            solution,
            slot,
            &full_params(slot, h, Some(data_slot_check(&network, 2, &witness))),
            &f.kzg,
        )
        .unwrap_or_else(|e| panic!("refilled slot {o}: {e}"));
        assert_eq!(
            check_data_slot_piece(&network, 2, &sector_id, solution, &witness),
            Ok(())
        );

        // At the old version (with a valid version-1 witness for the slot) the proof of space
        // does not verify: the seed binds the version
        if let Some((segment, live_index, _)) = network.target(&sector_id, solution.piece_offset, 1)
        {
            let live = &network.live_sets[&1];
            let old = DataSlotWitness {
                version: 1,
                live_set_len: live.len(),
                live_set_proof: live.proof(live_index),
                data_segment: segment,
            };
            let mut at_old = solution.clone();
            at_old.data_slot = Some(old);
            assert_eq!(
                verify_solution::<PosTable, _>(&at_old, slot, &no_piece_check(slot), &f.kzg),
                Err(VerificationError::InvalidProofOfSpace)
            );
        }
    }
    // Dead slots no longer produce solutions before the refill: the provider has no witness for
    // segment 0, so the old sector yields none from those offsets
    let found_old = prove(
        &sector,
        &plotted,
        &plotted.sector_metadata,
        h,
        &provider,
        |_| false,
        4,
    );
    for o in &dead_at_v1 {
        assert!(
            !found_old.contains_key(o),
            "dead slot {o} produced a solution"
        );
    }

    // Nothing left to refill: no rewrite
    let mut untouched = Vec::new();
    let again = block_on(refill_dead_slots::<PosTable, _, _>(
        &refilled_sector,
        &new_metadata,
        &sector_id,
        h,
        2,
        is_dead,
        &network,
        &f.kzg,
        &mut PosTable::generator(),
        &f.ec,
        &mut untouched,
    ))
    .unwrap();
    assert!(again.sector_metadata.is_none() && again.refilled.is_empty());
    assert!(untouched.is_empty());
}

/// Misuse is rejected: replacing history slots, filling at the empty version, the same offset
/// twice, an offset beyond the sector, and refilling at the empty version. PoC-2: also version 0
/// (the history marker) in `replace_records`, `refill_dead_slots` and plotting, and a
/// non-canonical record in `replace_records`.
#[test]
fn misuse_is_rejected() {
    let f = fixture();
    let h = h();
    let public_key = PublicKey::default();
    let network = network_v1();
    let (plotted, sector) =
        plot_with_data_slots(&f.kzg, &f.ec, &f.history, &public_key, P, h, 1, &network);
    let sector_id = plotted.sector_id;
    let piece = network.piece(&sector_id, PieceOffset::from(h), 1).unwrap();
    let fill = |o: u16, version: u32| DataSlotFill {
        piece_offset: PieceOffset::from(o),
        version,
        piece: piece.clone(),
    };
    let replace = |fills: &[DataSlotFill]| {
        replace_records::<PosTable>(
            &sector,
            &plotted.sector_metadata,
            &sector_id,
            h,
            fills,
            &mut PosTable::generator(),
            &f.ec,
            &mut Vec::new(),
        )
    };
    assert!(replace(&[fill(h - 1, 1)]).is_err(), "history slot");
    assert!(
        replace(&[fill(h, EMPTY_DATA_SLOT_VERSION)]).is_err(),
        "empty version"
    );
    // PoC-2: version 0 is the history marker, not a live-set version
    assert!(replace(&[fill(h, 0)]).is_err(), "version 0");
    assert!(
        replace(&[fill(h, 1), fill(h, 1)]).is_err(),
        "same offset twice"
    );
    assert!(replace(&[fill(P, 1)]).is_err(), "offset out of range");
    // PoC-2: a record that is not made of canonical scalars is an error, not a panic
    let non_canonical = DataSlotFill {
        piece: corrupt(&piece, &piece, Corruption::NonCanonicalScalar),
        ..fill(h, 1)
    };
    assert!(replace(&[non_canonical]).is_err(), "non-canonical scalar");

    let refill_at = |version: u32| {
        block_on(refill_dead_slots::<PosTable, _, _>(
            &sector,
            &plotted.sector_metadata,
            &sector_id,
            h,
            version,
            |_, _| true,
            &network,
            &f.kzg,
            &mut PosTable::generator(),
            &f.ec,
            &mut Vec::new(),
        ))
    };
    assert!(
        refill_at(EMPTY_DATA_SLOT_VERSION).is_err(),
        "refill at the empty version"
    );
    // PoC-2: nor can a sector be refilled at version 0
    assert!(refill_at(0).is_err(), "refill at version 0");

    // PoC-2: plotting with `DataSlotsOptions::version` 0 is rejected. The piece getter serves the
    // sector's history pieces, so a regression would plot instead of failing or hanging
    let info = protocol_info(P);
    let history_pieces =
        history_pieces_for(&f.history, history_piece_indices(&sector_id, &info, P, h));
    assert!(
        try_plot_with_data_slots(
            &f.kzg,
            &f.ec,
            &history_pieces,
            &public_key,
            info,
            h,
            0,
            &network
        )
        .is_err(),
        "plot at version 0"
    );
}

/// No live-set version is active yet (before the first `advance_live_set_version`): the farmer
/// plots with `EMPTY_DATA_SLOT_VERSION`, every data slot is left empty, and history slots are
/// plotted as usual. A later refill fills them at the first active version.
#[test]
fn no_active_version_leaves_data_slots_empty() {
    let f = fixture();
    let h = h();
    let public_key = PublicKey::default();
    let network = network_v1();
    let (plotted, sector) = plot_with_data_slots(
        &f.kzg,
        &f.ec,
        &f.history,
        &public_key,
        P,
        h,
        EMPTY_DATA_SLOT_VERSION,
        &network,
    );
    let versions = read_record_versions(&sector, P).unwrap();
    for o in 0..P {
        let expected = if o < h { 0 } else { EMPTY_DATA_SLOT_VERSION };
        assert_eq!(versions[usize::from(o)], expected, "version of slot {o}");
    }
    assert!(matches!(
        read(&sector, &plotted, &plotted.sector_metadata, h, h),
        Err(ReadingError::EmptyDataSlot { .. })
    ));
    let index = plotted.piece_indexes[usize::from(h - 1)];
    assert_eq!(
        read(&sector, &plotted, &plotted.sector_metadata, h - 1, h).unwrap(),
        Piece::from(&f.history.pieces[index.position() as usize])
    );

    // Version 1 becomes active: every (empty) data slot is refilled at it
    let mut refilled = Vec::new();
    let outcome = block_on(refill_dead_slots::<PosTable, _, _>(
        &sector,
        &plotted.sector_metadata,
        &plotted.sector_id,
        h,
        1,
        |_, _| false,
        &network,
        &f.kzg,
        &mut PosTable::generator(),
        &f.ec,
        &mut refilled,
    ))
    .unwrap();
    assert_eq!(outcome.refilled.len(), usize::from(P - h));
    let versions = read_record_versions(&refilled, P).unwrap();
    assert!(versions[usize::from(h)..].iter().all(|v| *v == 1));
}

/// PoC-2 (review finding 6): data pieces are checked against the data segment commitment at the
/// slot's position before they are encoded. A wrong piece, a corrupted record and a non-canonical
/// scalar each leave the slot empty and are reported; nothing panics.
#[test]
fn invalid_data_pieces_leave_slots_empty() {
    let f = fixture();
    let h = h();
    let public_key = PublicKey::default();
    let mut network = network_v1();
    let corrupted = (h..).zip(Corruption::ALL).collect::<BTreeMap<_, _>>();
    network
        .corrupted
        .extend(corrupted.iter().map(|(o, c)| (*o, *c)));

    // The check itself, on the slot at `H`
    let sector_id = SectorId::new(public_key.hash(), 0, protocol_info(P).history_size);
    let offset = PieceOffset::from(h);
    let (segment, _, position) = network.target(&sector_id, offset, 1).unwrap();
    let good = DataPiece {
        piece: network.piece(&sector_id, offset, 1).unwrap(),
        segment_commitment: segment_commitment(segment),
        position,
    };
    assert!(is_data_piece_valid(&f.kzg, &good));
    let other = &network.pieces[&segment][(usize::from(position) + 1) % 256];
    for corruption in Corruption::ALL {
        let bad = DataPiece {
            piece: corrupt(&good.piece, other, corruption),
            ..good.clone()
        };
        assert!(!is_data_piece_valid(&f.kzg, &bad), "{corruption:?}");
    }
    // The right piece at another position, or against another segment's commitment
    assert!(!is_data_piece_valid(
        &f.kzg,
        &DataPiece {
            position: (position + 1) % 256,
            ..good.clone()
        }
    ));
    assert!(!is_data_piece_valid(
        &f.kzg,
        &DataPiece {
            segment_commitment: segment_commitment(DataSegmentIndex(1 - segment.0)),
            ..good.clone()
        }
    ));

    // Plotting: the corrupted slots are left empty and reported, the others are filled
    let (plotted, sector) =
        plot_with_data_slots(&f.kzg, &f.ec, &f.history, &public_key, P, h, 1, &network);
    assert_eq!(plotted.sector_id, sector_id);
    let versions = read_record_versions(&sector, P).unwrap();
    for o in h..P {
        let expected = if corrupted.contains_key(&o) {
            EMPTY_DATA_SLOT_VERSION
        } else {
            1
        };
        assert_eq!(versions[usize::from(o)], expected, "version of slot {o}");
    }
    assert_eq!(
        *network.reported_invalid.lock().unwrap(),
        corrupted.keys().map(|o| (*o, 1)).collect::<Vec<_>>()
    );
    for &o in corrupted.keys() {
        assert!(matches!(
            read(&sector, &plotted, &plotted.sector_metadata, o, h),
            Err(ReadingError::EmptyDataSlot { .. })
        ));
    }
    let o = h + Corruption::ALL.len() as u16;
    assert_eq!(
        read(&sector, &plotted, &plotted.sector_metadata, o, h).unwrap(),
        network.piece(&sector_id, PieceOffset::from(o), 1).unwrap()
    );
}

/// PoC-2 (review finding 6): a refill checks each piece the same way. Invalid pieces are reported
/// as unavailable and their slots left as they were (empty), so a wrong piece is never stored at
/// the current version, where later refills would skip it.
#[test]
fn refill_rejects_invalid_data_pieces() {
    let f = fixture();
    let h = h();
    let public_key = PublicKey::default();
    let mut network = network_v1();
    // Four slots start empty
    let empty = (h..h + 4).collect::<Vec<_>>();
    network.withheld.extend(&empty);
    let (plotted, sector) =
        plot_with_data_slots(&f.kzg, &f.ec, &f.history, &public_key, P, h, 1, &network);
    let sector_id = plotted.sector_id;

    // Now served, three of them corrupted
    network.withheld.clear();
    let corrupted = (h..).zip(Corruption::ALL).collect::<BTreeMap<_, _>>();
    network
        .corrupted
        .extend(corrupted.iter().map(|(o, c)| (*o, *c)));
    let refill = |sector: &[u8], metadata, output: &mut Vec<u8>| {
        block_on(refill_dead_slots::<PosTable, _, _>(
            sector,
            metadata,
            &sector_id,
            h,
            1,
            |_, _| false,
            &network,
            &f.kzg,
            &mut PosTable::generator(),
            &f.ec,
            output,
        ))
        .unwrap()
    };
    let mut refilled = Vec::new();
    let outcome = refill(&sector, &plotted.sector_metadata, &mut refilled);
    let offsets =
        |offsets: &[PieceOffset]| offsets.iter().map(|o| u16::from(*o)).collect::<Vec<_>>();
    assert_eq!(offsets(&outcome.refilled), vec![h + 3]);
    assert_eq!(
        offsets(&outcome.unavailable),
        corrupted.keys().copied().collect::<Vec<_>>()
    );
    assert_eq!(
        *network.reported_invalid.lock().unwrap(),
        corrupted.keys().map(|o| (*o, 1)).collect::<Vec<_>>()
    );
    let new_metadata = outcome.sector_metadata.unwrap();
    let versions = read_record_versions(&refilled, P).unwrap();
    for &o in &empty {
        let expected = if corrupted.contains_key(&o) {
            EMPTY_DATA_SLOT_VERSION
        } else {
            1
        };
        assert_eq!(versions[usize::from(o)], expected, "version of slot {o}");
    }
    assert_eq!(
        read(&refilled, &plotted, &new_metadata, h + 3, h).unwrap(),
        network
            .piece(&sector_id, PieceOffset::from(h + 3), 1)
            .unwrap()
    );

    // Only invalid pieces left: nothing is refilled and the sector is not rewritten
    let mut untouched = Vec::new();
    let again = refill(&refilled, &new_metadata, &mut untouched);
    assert!(again.refilled.is_empty() && again.sector_metadata.is_none());
    assert_eq!(
        offsets(&again.unavailable),
        corrupted.keys().copied().collect::<Vec<_>>()
    );
    assert!(untouched.is_empty());
}

/// PoC-2 (review finding 7): history pieces are drawn over `H`, not `M`, by the farmer, and the
/// verifier side checks them against the segment of the `H`-drawn index.
///
/// `derive_piece_index` only depends on its `max_pieces_in_sector` argument through the size of the
/// recent-history prefix (`2·⌊n · 1/10⌋` offsets here), and only once history is larger than
/// `recent_segments / recent_history_fraction` = 50 segments. With one segment of history (as in
/// the other tests) `H` and `M` draw the same pieces, so a regression to `M` went unnoticed. At 51
/// segments, offset 3 is odd and inside the prefix for `M = 20` (4 offsets) but not for `H = 10`
/// (2 offsets): over `M` it draws from the last 5 segments, over `H` from all history.
///
/// Recent history is whole segments, so both draws give the same position within their segment
/// (`hash mod 256`) and differ only in the segment. `verify_solution` uses the index only for that
/// position; which segment commitment it checks against is resolved by its callers
/// (`sc-consensus-subspace` block import and slot worker, `pallet-subspace` vote checks) from the
/// index's segment, drawn with `history_slots`. The test therefore pins:
/// - the farmer: `history_piece_indices`, which `download_sector_with_data_slots` uses, draws over
///   `H`, and the plotted sector holds the `H`-drawn piece at offset 3 (the `M`-drawn index is
///   served from another segment, so a farmer drawing over `M` plots a piece that fails below);
/// - the verifier: the solution from offset 3 passes the full check against the commitment of the
///   `H`-drawn index's segment, and fails (`InvalidPiece`) against that of the `M`-drawn index's
///   segment, i.e. if the commitment were resolved from an index drawn over `M`.
#[test]
fn history_pieces_are_drawn_over_h_not_m() {
    let f = fixture();
    let h = h();
    let public_key = PublicKey::default();
    let info = FarmerProtocolInfo {
        history_size: hs(51),
        ..protocol_info(P)
    };
    let sector_id = SectorId::new(public_key.hash(), 0, info.history_size);
    let draw = |o: u16, over: u16, history_size: HistorySize| {
        sector_id.derive_piece_index(
            PieceOffset::from(o),
            history_size,
            over,
            info.recent_segments,
            info.recent_history_fraction,
        )
    };
    const OFFSET: u16 = 3;
    assert!(OFFSET < h);
    // With one segment of history `H` and `M` agree, at 51 segments they do not
    for o in 0..h {
        assert_eq!(
            draw(o, h, hs(1)),
            draw(o, P, hs(1)),
            "offset {o} at one segment"
        );
    }
    let over_h = draw(OFFSET, h, info.history_size);
    let over_m = draw(OFFSET, P, info.history_size);
    assert_ne!(over_h.segment_index(), over_m.segment_index());
    assert_eq!(over_h.position(), over_m.position());

    // Farmer: the index selection plotting uses draws over `H`
    let indices = history_piece_indices(&sector_id, &info, P, h);
    assert_eq!(indices.len(), usize::from(h));
    for (o, index) in (0..h).zip(&indices) {
        assert_eq!(*index, draw(o, h, info.history_size), "offset {o}");
    }
    assert!(!indices.contains(&over_m));

    // Plot at 51 segments. `H`-drawn indices are served from the fixture's history segment, the
    // `M`-drawn ones from another segment (another commitment), so a farmer drawing over `M`
    // would plot the other segment's piece at offset 3 rather than retry forever
    let other_history = history_segment_with_seed(&f.kzg, &f.ec, 1000);
    let mut pieces = history_pieces_for(&f.history, indices.iter().copied());
    pieces.extend(history_pieces_for(
        &other_history,
        (0..h)
            .map(|o| draw(o, P, info.history_size))
            .filter(|index| !indices.contains(index)),
    ));
    let (plotted, sector) = try_plot_with_data_slots(
        &f.kzg,
        &f.ec,
        &pieces,
        &public_key,
        info,
        h,
        EMPTY_DATA_SLOT_VERSION,
        &(),
    )
    .unwrap();
    assert_eq!(plotted.sector_id, sector_id);
    assert_eq!(plotted.piece_indexes, indices);
    assert_eq!(
        read(&sector, &plotted, &plotted.sector_metadata, OFFSET, h).unwrap(),
        Piece::from(&f.history.pieces[over_h.position() as usize])
    );

    // Verifier: the solution from offset 3, checked against the commitment the caller resolves
    let found = prove(
        &sector,
        &plotted,
        &plotted.sector_metadata,
        h,
        &NoDataSlotWitnesses,
        |found| found.contains_key(&OFFSET),
        64,
    );
    let (slot, solution) = &found[&OFFSET];
    assert_eq!(solution.history_size, info.history_size);
    let params = |segment_commitment: SegmentCommitment| VerifySolutionParams {
        proof_of_time: pot(*slot),
        solution_range: u64::MAX,
        piece_check_params: Some(PieceCheckParams {
            max_pieces_in_sector: P,
            history_slots: h,
            segment_commitment,
            recent_segments: info.recent_segments,
            recent_history_fraction: info.recent_history_fraction,
            min_sector_lifetime: info.min_sector_lifetime,
            current_history_size: info.history_size,
            sector_expiration_check_segment_commitment: None,
            data_slot: None,
        }),
    };
    // Segment of the `H`-drawn index
    let commitment_over_h = f.history.segment_header.segment_commitment();
    verify_solution::<PosTable, _>(solution, *slot, &params(commitment_over_h), &f.kzg)
        .unwrap_or_else(|e| panic!("offset {OFFSET} over H: {e}"));
    // Segment of the `M`-drawn index
    let commitment_over_m = other_history.segment_header.segment_commitment();
    assert_ne!(commitment_over_h, commitment_over_m);
    assert_eq!(
        verify_solution::<PosTable, _>(solution, *slot, &params(commitment_over_m), &f.kzg),
        Err(VerificationError::InvalidPiece)
    );
}
