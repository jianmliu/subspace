//! PoC-2: data segments, live-set versions, the φ split, and data-slot votes.

use crate::data_segments::{BlobId, DATA_SEGMENT_SOURCE_BYTES, RetentionPredicate};
use crate::mock::{
    RuntimeEvent, RuntimeOrigin, Subspace, System, Test, allow_all_pot_extension,
    create_archived_segment, create_data_slot_signed_vote, go_to_block, new_test_ext,
    progress_to_block,
};
use crate::{
    Blobs, CheckVoteError, CurrentLiveSetVersion, DataSegments, Error, Event, LiveSetVersions,
    pallet,
};
use frame_support::{assert_noop, assert_ok};
use schnorrkel::Keypair;
use sp_runtime::DispatchError;
use subspace_core_primitives::data_slots::{DataSegmentStatus, live_set_root};
use subspace_core_primitives::pieces::RecordCommitment;
use subspace_core_primitives::segments::{DataSegmentIndex, SegmentCommitment};
use subspace_core_primitives::solutions::{DataSlotWitness, LiveSetProof};

fn commitment(byte: u8) -> SegmentCommitment {
    SegmentCommitment::from([byte; SegmentCommitment::SIZE])
}

fn status(index: u64) -> DataSegmentStatus {
    DataSegments::<Test>::get(DataSegmentIndex(index))
        .unwrap()
        .status
}

#[test]
fn history_slots_set_once_and_bounded() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        // Default: no data slots
        assert_eq!(Subspace::history_slots(), 1);
        assert_noop!(
            Subspace::set_history_slots(RuntimeOrigin::signed(1), 0),
            DispatchError::BadOrigin
        );
        assert_noop!(
            Subspace::set_history_slots(RuntimeOrigin::root(), 2),
            Error::<Test>::InvalidHistorySlots
        );
        assert_ok!(Subspace::set_history_slots(RuntimeOrigin::root(), 0));
        assert_eq!(Subspace::history_slots(), 0);
        assert_noop!(
            Subspace::set_history_slots(RuntimeOrigin::root(), 1),
            Error::<Test>::HistorySlotsAlreadySet
        );
    });
}

#[test]
fn data_segment_status_moves_forward_only() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        System::set_block_number(1);
        assert_noop!(
            Subspace::register_data_segment(RuntimeOrigin::signed(1), commitment(1)),
            DispatchError::BadOrigin
        );
        assert_ok!(Subspace::register_data_segment(
            RuntimeOrigin::root(),
            commitment(1)
        ));
        assert_ok!(Subspace::register_data_segment(
            RuntimeOrigin::root(),
            commitment(2)
        ));
        assert_eq!(status(0), DataSegmentStatus::Pending);
        System::assert_has_event(RuntimeEvent::Subspace(Event::DataSegmentRegistered {
            index: DataSegmentIndex(1),
            commitment: commitment(2),
        }));

        // Pending segments cannot expire or be plotted
        for to in [
            DataSegmentStatus::Plotted,
            DataSegmentStatus::SoftExpired,
            DataSegmentStatus::HardExpired,
            DataSegmentStatus::Demoted,
        ] {
            assert_noop!(
                Subspace::force_data_segment_status(RuntimeOrigin::root(), DataSegmentIndex(0), to),
                Error::<Test>::InvalidDataSegmentStatusTransition
            );
        }
        assert_noop!(
            Subspace::set_data_segment_live(RuntimeOrigin::signed(1), DataSegmentIndex(0)),
            DispatchError::BadOrigin
        );
        assert_noop!(
            Subspace::set_data_segment_live(RuntimeOrigin::root(), DataSegmentIndex(5)),
            Error::<Test>::UnknownDataSegment
        );
        assert_ok!(Subspace::set_data_segment_live(
            RuntimeOrigin::root(),
            DataSegmentIndex(0)
        ));
        assert_eq!(status(0), DataSegmentStatus::Live);
        // Twice is not a forward move
        assert_noop!(
            Subspace::set_data_segment_live(RuntimeOrigin::root(), DataSegmentIndex(0)),
            Error::<Test>::InvalidDataSegmentStatusTransition
        );
        // Live → Plotted → SoftExpired → HardExpired, never back
        for to in [
            DataSegmentStatus::Plotted,
            DataSegmentStatus::SoftExpired,
            DataSegmentStatus::HardExpired,
        ] {
            assert_ok!(Subspace::force_data_segment_status(
                RuntimeOrigin::root(),
                DataSegmentIndex(0),
                to
            ));
            assert_eq!(status(0), to);
        }
        assert_noop!(
            Subspace::force_data_segment_status(
                RuntimeOrigin::root(),
                DataSegmentIndex(0),
                DataSegmentStatus::Live
            ),
            Error::<Test>::InvalidDataSegmentStatusTransition
        );
        // Pending → Dropped
        assert_ok!(Subspace::force_data_segment_status(
            RuntimeOrigin::root(),
            DataSegmentIndex(1),
            DataSegmentStatus::Dropped
        ));
        assert_noop!(
            Subspace::set_data_segment_live(RuntimeOrigin::root(), DataSegmentIndex(1)),
            Error::<Test>::InvalidDataSegmentStatusTransition
        );
    });
}

#[test]
fn live_set_versions_and_activation() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        System::set_block_number(10);
        assert_eq!(Subspace::active_live_set_version(), None);
        assert_noop!(
            Subspace::advance_live_set_version(RuntimeOrigin::signed(1)),
            DispatchError::BadOrigin
        );

        // Version 1: empty
        assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
        assert_eq!(CurrentLiveSetVersion::<Test>::get(), Some(1));
        assert_eq!(Subspace::live_set(1), Some(vec![]));
        assert_eq!(
            LiveSetVersions::<Test>::get(1).unwrap().root,
            live_set_root(&[])
        );

        // Segments 0..3; 0 and 2 live, 1 still pending
        for byte in 0..3 {
            assert_ok!(Subspace::register_data_segment(
                RuntimeOrigin::root(),
                commitment(byte)
            ));
        }
        assert_ok!(Subspace::set_data_segment_live(
            RuntimeOrigin::root(),
            DataSegmentIndex(2)
        ));
        assert_ok!(Subspace::set_data_segment_live(
            RuntimeOrigin::root(),
            DataSegmentIndex(0)
        ));
        System::set_block_number(11);
        assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
        let list_2 = vec![DataSegmentIndex(0), DataSegmentIndex(2)];
        assert_eq!(Subspace::live_set(2), Some(list_2.clone()));
        let info = LiveSetVersions::<Test>::get(2).unwrap();
        assert_eq!(
            (info.root, info.len, info.created_at),
            (live_set_root(&list_2), 2, 11)
        );
        // The runtime API serves root and length without the list (farmer RPC)
        assert_eq!(
            Subspace::live_set_version_info(2),
            Some((live_set_root(&list_2), 2))
        );
        assert_eq!(Subspace::live_set_version_info(3), None);
        System::assert_has_event(RuntimeEvent::Subspace(Event::LiveSetVersionCreated {
            version: 2,
            root: live_set_root(&list_2),
            len: 2,
        }));
        assert_eq!(
            DataSegments::<Test>::get(DataSegmentIndex(0))
                .unwrap()
                .first_live_version,
            Some(2)
        );

        // D_v = 3: version 1 (created at 10) is active from 13, version 2 from 14
        assert_eq!(Subspace::active_live_set_version_at(12), None);
        assert_eq!(Subspace::active_live_set_version_at(13), Some(1));
        assert_eq!(Subspace::active_live_set_version_at(14), Some(2));
        assert_eq!(Subspace::active_live_set_version(), None);

        // Segment 0 hard-expires, 1 becomes live: 0 leaves at the next version, 1 is appended
        for to in [
            DataSegmentStatus::SoftExpired,
            DataSegmentStatus::HardExpired,
        ] {
            assert_ok!(Subspace::force_data_segment_status(
                RuntimeOrigin::root(),
                DataSegmentIndex(0),
                to
            ));
        }
        assert_ok!(Subspace::set_data_segment_live(
            RuntimeOrigin::root(),
            DataSegmentIndex(1)
        ));
        assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
        // Live segments are listed in increasing order (AIP-3 Section 4a)
        assert_eq!(
            Subspace::live_set(3),
            Some(vec![DataSegmentIndex(1), DataSegmentIndex(2)])
        );
        // Every version's root is kept
        assert_eq!(
            LiveSetVersions::<Test>::get(2).unwrap().root,
            live_set_root(&list_2)
        );
        assert_eq!(Subspace::active_live_set_version_at(13), Some(1));
        assert_eq!(Subspace::active_live_set_version_at(14), Some(3));

        // A segment made live and then demoted before the next version is not listed
        assert_ok!(Subspace::register_data_segment(
            RuntimeOrigin::root(),
            commitment(9)
        ));
        assert_ok!(Subspace::set_data_segment_live(
            RuntimeOrigin::root(),
            DataSegmentIndex(3)
        ));
        assert_ok!(Subspace::force_data_segment_status(
            RuntimeOrigin::root(),
            DataSegmentIndex(3),
            DataSegmentStatus::Demoted
        ));
        assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
        assert_eq!(
            Subspace::live_set(4),
            Some(vec![DataSegmentIndex(1), DataSegmentIndex(2)])
        );
        assert_eq!(
            DataSegments::<Test>::get(DataSegmentIndex(3))
                .unwrap()
                .first_live_version,
            None
        );

        // Resolved check params follow the witness
        System::set_block_number(14);
        let witness = DataSlotWitness {
            version: 2,
            live_set_len: 2,
            live_set_proof: LiveSetProof::default(),
            data_segment: DataSegmentIndex(2),
        };
        let params = Subspace::data_slot_piece_check_params(&witness);
        assert_eq!(params.version, 2);
        // Version 4 was also created at block 11
        assert_eq!(params.active_version, Some(4));
        assert_eq!(params.live_set_root, Some(live_set_root(&list_2)));
        assert_eq!(params.data_segment, DataSegmentIndex(2));
        assert_eq!(
            params.data_segment_state,
            Some((commitment(2), DataSegmentStatus::Live))
        );
        let params = Subspace::data_slot_piece_check_params(&DataSlotWitness {
            version: 9,
            data_segment: DataSegmentIndex(77),
            ..witness
        });
        assert_eq!(params.live_set_root, None);
        assert_eq!(params.data_segment_state, None);
    });
}

/// Any solution works for votes and none is a block solution, also across an era change.
fn open_solution_ranges() {
    pallet::SolutionRanges::<Test>::mutate(|solution_ranges| {
        solution_ranges.current = u64::MIN;
        solution_ranges.next = None;
        solution_ranges.voting_current = u64::MAX;
        solution_ranges.voting_next = None;
    });
}

/// Sets up `H = 0` (slot 0 of the mock's one-piece sectors is a data slot) and a live set at
/// version 1 holding data segment 0, whose pieces are those of the mock's archived segment. Goes
/// to block `vote_height`, returns the witness of that segment.
fn setup_data_slot_chain(keypair: &Keypair, vote_height: u64) -> DataSlotWitness {
    let archived_segment = create_archived_segment();
    progress_to_block(keypair, 2, 1);
    assert_ok!(Subspace::set_history_slots(RuntimeOrigin::root(), 0));
    assert_ok!(Subspace::register_data_segment(
        RuntimeOrigin::root(),
        archived_segment.segment_header.segment_commitment()
    ));
    assert_ok!(Subspace::set_data_segment_live(
        RuntimeOrigin::root(),
        DataSegmentIndex(0)
    ));
    assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
    progress_to_block(keypair, vote_height, 1);
    open_solution_ranges();
    // The only live segment is index 0 of version 1, and its proof comes from the runtime's tree
    let (data_segment, live_set_proof) = Subspace::live_set_membership(1, 0).unwrap();
    assert_eq!(data_segment, DataSegmentIndex(0));
    DataSlotWitness {
        version: 1,
        live_set_len: 1,
        live_set_proof,
        data_segment,
    }
}

fn data_slot_vote(
    keypair: &Keypair,
    height: u64,
    witness: DataSlotWitness,
) -> sp_consensus_subspace::SignedVote<u64, <Test as frame_system::Config>::Hash, u64> {
    create_data_slot_signed_vote(
        keypair,
        height,
        frame_system::Pallet::<Test>::block_hash(height - 1),
        Subspace::current_slot() + 1,
        create_archived_segment(),
        witness,
        1,
    )
}

/// A data-slot vote at the current slot, as pre-dispatch (block already initialized) requires.
fn data_slot_vote_for_dispatch(
    keypair: &Keypair,
    height: u64,
    witness: DataSlotWitness,
) -> sp_consensus_subspace::SignedVote<u64, <Test as frame_system::Config>::Hash, u64> {
    create_data_slot_signed_vote(
        keypair,
        height,
        frame_system::Pallet::<Test>::block_hash(height - 1),
        Subspace::current_slot(),
        create_archived_segment(),
        witness,
        1,
    )
}

fn assert_invalid_solution(result: Result<(), CheckVoteError>, expected: &str) {
    match result {
        Err(CheckVoteError::InvalidSolution(error)) => {
            assert!(
                error.contains(expected),
                "{error} does not contain {expected}"
            )
        }
        other => panic!("expected an invalid solution ({expected}), got {other:?}"),
    }
}

#[test]
fn data_slot_vote_verifies() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        // Version 1 created at block 2, active from 5
        let witness = setup_data_slot_chain(&keypair, 5);
        let signed_vote = data_slot_vote(&keypair, 5, witness.clone());
        assert_ok!(super::check_vote::<Test>(&signed_vote, false));
        // A verified vote counts for `Plotted` counting (AIP-6 Section 5.4), at block
        // finalization (see `equivocating_data_slot_votes_add_no_hits`)
        let dispatched = data_slot_vote_for_dispatch(&keypair, 5, witness.clone());
        Subspace::pre_dispatch_vote(&dispatched).unwrap();
        assert_ok!(Subspace::do_vote(dispatched));
        assert_eq!(pallet::DataSlotSolutionsPerVersion::<Test>::get(1), 0);
        <Subspace as frame_support::traits::Hooks<u64>>::on_finalize(5);
        assert_eq!(pallet::DataSlotSolutionsPerVersion::<Test>::get(1), 1);

        // Still counts after soft expiry
        assert_ok!(Subspace::force_data_segment_status(
            RuntimeOrigin::root(),
            DataSegmentIndex(0),
            DataSegmentStatus::SoftExpired
        ));
        assert_ok!(super::check_vote::<Test>(&signed_vote, false));
        // Not after hard expiry, even though the slot's version still lists it
        assert_ok!(Subspace::force_data_segment_status(
            RuntimeOrigin::root(),
            DataSegmentIndex(0),
            DataSegmentStatus::HardExpired
        ));
        assert_invalid_solution(
            super::check_vote::<Test>(&signed_vote, false),
            "does not count for solutions",
        );
    });
}

#[test]
fn data_slot_vote_rejections() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        // Version 1 created at block 2 is not active at block 4
        let witness = setup_data_slot_chain(&keypair, 4);
        assert_invalid_solution(
            super::check_vote::<Test>(&data_slot_vote(&keypair, 4, witness.clone()), false),
            "is not active",
        );

        progress_to_block(&keypair, 5, 1);
        open_solution_ranges();
        // Version unknown to the chain
        assert_invalid_solution(
            super::check_vote::<Test>(
                &data_slot_vote(
                    &keypair,
                    5,
                    DataSlotWitness {
                        version: 0,
                        ..witness.clone()
                    },
                ),
                false,
            ),
            "Unknown live-set version 0",
        );
        // Segment not at the slot's index of the live list
        assert_invalid_solution(
            super::check_vote::<Test>(
                &data_slot_vote(
                    &keypair,
                    5,
                    DataSlotWitness {
                        data_segment: DataSegmentIndex(1),
                        ..witness.clone()
                    },
                ),
                false,
            ),
            "is not at the data slot's index",
        );
        // Empty live list claimed
        assert_invalid_solution(
            super::check_vote::<Test>(
                &data_slot_vote(
                    &keypair,
                    5,
                    DataSlotWitness {
                        live_set_len: 0,
                        ..witness.clone()
                    },
                ),
                false,
            ),
            "Empty live set",
        );
    });
}

#[test]
fn data_slot_vote_without_split_is_rejected() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let archived_segment = create_archived_segment();
        progress_to_block(&keypair, 2, 1);
        // `H = M`: offset 0 is a history slot, so a data-slot witness there is rejected
        assert_ok!(Subspace::register_data_segment(
            RuntimeOrigin::root(),
            archived_segment.segment_header.segment_commitment()
        ));
        assert_ok!(Subspace::set_data_segment_live(
            RuntimeOrigin::root(),
            DataSegmentIndex(0)
        ));
        assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
        progress_to_block(&keypair, 5, 1);
        crate::SegmentCommitment::<Test>::insert(
            archived_segment.segment_header.segment_index(),
            archived_segment.segment_header.segment_commitment(),
        );
        open_solution_ranges();
        let witness = DataSlotWitness {
            version: 1,
            live_set_len: 1,
            live_set_proof: LiveSetProof::default(),
            data_segment: DataSegmentIndex(0),
        };
        assert_invalid_solution(
            super::check_vote::<Test>(&data_slot_vote(&keypair, 5, witness), false),
            "Data-slot witness at history-slot offset",
        );
    });
}

fn source_commitments(rotate: usize) -> Vec<RecordCommitment> {
    let archived_segment = create_archived_segment();
    let mut commitments = archived_segment
        .pieces
        .source()
        .map(|piece| *piece.commitment())
        .collect::<Vec<_>>();
    commitments.rotate_left(rotate);
    commitments
}

fn open(who: u64, blob_id: BlobId, segments: u32, length: u64) -> sp_runtime::DispatchResult {
    Subspace::open_blob(
        RuntimeOrigin::signed(who),
        blob_id,
        RetentionPredicate::Never,
        [7; 32],
        who,
        segments,
        length,
        1,
    )
}

#[test]
fn open_blob_checks_size_and_stage() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        System::set_block_number(1);
        let s = DATA_SEGMENT_SOURCE_BYTES;
        assert_noop!(
            Subspace::open_blob(
                RuntimeOrigin::root(),
                [0; 32],
                RetentionPredicate::Never,
                [0; 32],
                1,
                1,
                1,
                1
            ),
            DispatchError::BadOrigin
        );
        for (segments, length) in [(0, 0), (0, 1), (1, 0), (1, s + 1), (2, s), (5, 4 * s + 1)] {
            assert_noop!(
                open(1, [0; 32], segments, length),
                Error::<Test>::InvalidBlobSize
            );
        }
        assert_noop!(
            Subspace::open_blob(
                RuntimeOrigin::signed(1),
                [0; 32],
                RetentionPredicate::AtHeight { height: 100 },
                [0; 32],
                1,
                1,
                1,
                3
            ),
            Error::<Test>::InvalidAvailabilityStage
        );
        assert_ok!(open(1, [0; 32], 1, 1));
        assert_ok!(open(1, [1; 32], 4, 3 * s + 1));
        assert_ok!(open(1, [2; 32], 2, 2 * s));
        assert_noop!(open(2, [0; 32], 1, 1), Error::<Test>::BlobAlreadyExists);
        System::assert_has_event(RuntimeEvent::Subspace(Event::BlobOpened {
            blob_id: [1; 32],
            owner: 1,
            segments: 4,
        }));
    });
}

#[test]
fn blob_lifecycle_creates_pending_data_segments() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        System::set_block_number(1);
        let blob_id = [9; 32];
        // One data segment registered by root first, so the blob's indices start at 1
        assert_ok!(Subspace::register_data_segment(
            RuntimeOrigin::root(),
            commitment(1)
        ));
        assert_ok!(open(1, blob_id, 2, DATA_SEGMENT_SOURCE_BYTES + 5));

        // Owner only, segment in range, exactly 128 valid commitments, once
        assert_noop!(
            Subspace::add_records(RuntimeOrigin::signed(2), blob_id, 0, source_commitments(0)),
            Error::<Test>::NotBlobOwner
        );
        assert_noop!(
            Subspace::add_records(RuntimeOrigin::signed(1), [8; 32], 0, source_commitments(0)),
            Error::<Test>::UnknownBlob
        );
        assert_noop!(
            Subspace::add_records(RuntimeOrigin::signed(1), blob_id, 2, source_commitments(0)),
            Error::<Test>::InvalidBlobSegment
        );
        let mut short = source_commitments(0);
        short.pop();
        assert_noop!(
            Subspace::add_records(RuntimeOrigin::signed(1), blob_id, 0, short),
            Error::<Test>::InvalidRecordCommitments
        );
        let mut invalid = source_commitments(0);
        invalid[3] = RecordCommitment::from([0xff; RecordCommitment::SIZE]);
        assert_noop!(
            Subspace::add_records(RuntimeOrigin::signed(1), blob_id, 0, invalid),
            Error::<Test>::InvalidRecordCommitments
        );
        assert_noop!(
            Subspace::close_blob(RuntimeOrigin::signed(1), blob_id),
            Error::<Test>::BlobIncomplete
        );

        assert_ok!(Subspace::add_records(
            RuntimeOrigin::signed(1),
            blob_id,
            0,
            source_commitments(0)
        ));
        // The chain's segment commitment equals the archiver's for the same records
        let expected = create_archived_segment()
            .segment_header
            .segment_commitment();
        System::assert_has_event(RuntimeEvent::Subspace(Event::BlobRecordsAdded {
            blob_id,
            segment: 0,
            commitment: expected,
        }));
        assert_noop!(
            Subspace::add_records(RuntimeOrigin::signed(1), blob_id, 0, source_commitments(0)),
            Error::<Test>::SegmentRecordsAlreadyAdded
        );
        assert_noop!(
            Subspace::close_blob(RuntimeOrigin::signed(1), blob_id),
            Error::<Test>::BlobIncomplete
        );
        assert_ok!(Subspace::add_records(
            RuntimeOrigin::signed(1),
            blob_id,
            1,
            source_commitments(1)
        ));
        let other = Blobs::<Test>::get(blob_id).unwrap().segment_commitments[1].unwrap();
        assert_ne!(other, expected);

        assert_noop!(
            Subspace::close_blob(RuntimeOrigin::signed(2), blob_id),
            Error::<Test>::NotBlobOwner
        );
        assert_noop!(
            Subspace::set_blob_live(RuntimeOrigin::root(), blob_id),
            Error::<Test>::BlobNotClosed
        );
        assert_ok!(Subspace::close_blob(RuntimeOrigin::signed(1), blob_id));
        let data_segments = vec![DataSegmentIndex(1), DataSegmentIndex(2)];
        System::assert_has_event(RuntimeEvent::Subspace(Event::BlobClosed {
            blob_id,
            data_segments: data_segments.clone(),
        }));
        for (index, commitment) in data_segments.iter().zip([expected, other]) {
            let info = DataSegments::<Test>::get(index).unwrap();
            assert_eq!(info.commitment, commitment);
            assert_eq!(info.status, DataSegmentStatus::Pending);
            assert_eq!(info.blob, Some(blob_id));
        }
        assert_eq!(
            Blobs::<Test>::get(blob_id).unwrap().data_segments,
            data_segments
        );
        // Content is fixed after closing
        assert_noop!(
            Subspace::add_records(RuntimeOrigin::signed(1), blob_id, 1, source_commitments(2)),
            Error::<Test>::BlobNotOpen
        );
        assert_noop!(
            Subspace::close_blob(RuntimeOrigin::signed(1), blob_id),
            Error::<Test>::BlobNotOpen
        );

        // Live for the whole blob, by root
        assert_noop!(
            Subspace::set_blob_live(RuntimeOrigin::signed(1), blob_id),
            DispatchError::BadOrigin
        );
        assert_ok!(Subspace::set_blob_live(RuntimeOrigin::root(), blob_id));
        assert_eq!(status(1), DataSegmentStatus::Live);
        assert_eq!(status(2), DataSegmentStatus::Live);
        assert_eq!(status(0), DataSegmentStatus::Pending);
        assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
        assert_eq!(Subspace::live_set(1), Some(data_segments));
    });
}

#[test]
fn open_blob_expires() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        System::set_block_number(1);
        let blob_id = [3; 32];
        assert_ok!(open(1, blob_id, 1, 1));
        // T_open = 10
        System::set_block_number(11);
        assert_noop!(
            Subspace::drop_expired_blob(RuntimeOrigin::signed(2), blob_id),
            Error::<Test>::BlobNotExpired
        );
        assert_ok!(Subspace::add_records(
            RuntimeOrigin::signed(1),
            blob_id,
            0,
            source_commitments(0)
        ));
        System::set_block_number(12);
        assert_noop!(
            Subspace::close_blob(RuntimeOrigin::signed(1), blob_id),
            Error::<Test>::BlobExpired
        );
        assert_ok!(Subspace::drop_expired_blob(
            RuntimeOrigin::signed(2),
            blob_id
        ));
        assert!(Blobs::<Test>::get(blob_id).is_none());
        System::assert_has_event(RuntimeEvent::Subspace(Event::BlobDropped { blob_id }));
        assert_noop!(
            Subspace::drop_expired_blob(RuntimeOrigin::signed(2), blob_id),
            Error::<Test>::UnknownBlob
        );
    });
}

/// Reference for [`crate::data_segments::is_plotted`] in floating point (tests only).
fn is_plotted_reference(hits: u32, mu: f64) -> Option<bool> {
    let lambda = mu / 2.0;
    let k = f64::from(hits);
    if lambda <= 0.0 || k <= lambda {
        return Some(false);
    }
    let lhs = k * (k / lambda).ln() - k + lambda;
    let rhs = 1000f64.ln();
    // Too close to call in floating point
    ((lhs - rhs).abs() > 1e-6).then_some(lhs >= rhs)
}

#[test]
fn plotted_test_fixed_point_matches_reference() {
    use crate::data_segments::is_plotted;
    let q = |mu: f64| (mu * (1u128 << 64) as f64) as u128;
    // μ = 1 (λ = 0.5): 4 hits are not enough, 5 are
    assert!(!is_plotted(4, q(1.0)));
    assert!(is_plotted(5, q(1.0)));
    // ρ below ρ_P never passes, nor do zero hits or zero expectation
    assert!(!is_plotted(100, q(400.0)));
    assert!(!is_plotted(0, q(1.0)));
    assert!(!is_plotted(5, 0));
    let mut checked = 0;
    for mu in [
        0.01, 0.3, 1.0, 2.5, 7.0, 20.0, 64.0, 333.3, 5_000.0, 120_000.0,
    ] {
        for hits in (0..200u32).chain([1_000, 10_000, 100_000, 1_000_000]) {
            if let Some(expected) = is_plotted_reference(hits, mu) {
                assert_eq!(is_plotted(hits, q(mu)), expected, "hits {hits}, mu {mu}");
                checked += 1;
            }
        }
    }
    assert!(checked > 1_500);
}

/// Opens, fills, closes and makes `Live` a blob of `segments` segments; returns its data segments.
fn live_blob(
    owner: u64,
    blob_id: BlobId,
    retention: RetentionPredicate,
    segments: u32,
) -> Vec<DataSegmentIndex> {
    assert_ok!(Subspace::open_blob(
        RuntimeOrigin::signed(owner),
        blob_id,
        retention,
        [0; 32],
        owner,
        segments,
        1 + u64::from(segments - 1) * DATA_SEGMENT_SOURCE_BYTES,
        1,
    ));
    for segment in 0..segments {
        assert_ok!(Subspace::add_records(
            RuntimeOrigin::signed(owner),
            blob_id,
            segment,
            source_commitments(segment as usize)
        ));
    }
    assert_ok!(Subspace::close_blob(RuntimeOrigin::signed(owner), blob_id));
    assert_ok!(Subspace::set_blob_live(RuntimeOrigin::root(), blob_id));
    Blobs::<Test>::get(blob_id).unwrap().data_segments
}

#[test]
fn owner_release_then_hard_expiry_through_grace_and_rate_limit() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 2, 1);
        let owner_releasable = RetentionPredicate::OnRelease {
            source: 0,
            object: [1; 32],
        };
        let a = live_blob(1, [1; 32], owner_releasable, 2);
        live_blob(1, [2; 32], RetentionPredicate::Never, 1);
        live_blob(
            1,
            [3; 32],
            RetentionPredicate::OnRelease {
                source: 1,
                object: [1; 32],
            },
            1,
        );
        assert_eq!(pallet::CountingDataSegments::<Test>::get(), 4);

        assert_noop!(
            Subspace::release_blob(RuntimeOrigin::signed(2), [1; 32]),
            Error::<Test>::NotBlobOwner
        );
        assert_noop!(
            Subspace::release_blob(RuntimeOrigin::signed(1), [2; 32]),
            Error::<Test>::NotOwnerReleasable
        );
        assert_noop!(
            Subspace::release_blob(RuntimeOrigin::signed(1), [3; 32]),
            Error::<Test>::NotOwnerReleasable
        );
        assert_ok!(Subspace::release_blob(RuntimeOrigin::signed(1), [1; 32]));
        System::assert_has_event(RuntimeEvent::Subspace(Event::BlobReleased {
            blob_id: [1; 32],
        }));
        assert_noop!(
            Subspace::release_blob(RuntimeOrigin::signed(1), [1; 32]),
            Error::<Test>::BlobAlreadyReleased
        );
        // Soft expiry: still counts for solutions
        for index in &a {
            assert_eq!(status(index.0), DataSegmentStatus::SoftExpired);
        }
        assert_eq!(pallet::CountingDataSegments::<Test>::get(), 4);

        // G = 4: eligible from block 6; hard expiry runs at era boundaries (every 4 blocks), at
        // most max(1, 10% of 4) = 1 segment per era, first in first out
        progress_to_block(&keypair, 7, 1);
        assert_eq!(status(a[0].0), DataSegmentStatus::SoftExpired);
        progress_to_block(&keypair, 8, 1);
        assert_eq!(status(a[0].0), DataSegmentStatus::HardExpired);
        assert_eq!(status(a[1].0), DataSegmentStatus::SoftExpired);
        assert_eq!(pallet::CountingDataSegments::<Test>::get(), 3);
        progress_to_block(&keypair, 11, 1);
        assert_eq!(status(a[1].0), DataSegmentStatus::SoftExpired);
        progress_to_block(&keypair, 12, 1);
        assert_eq!(status(a[1].0), DataSegmentStatus::HardExpired);
        assert!(pallet::HardExpiryQueue::<Test>::get().is_empty());
        // Others untouched; the next version no longer lists the hard-expired segments
        assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
        let listed = Subspace::live_set(1).unwrap();
        assert!(!listed.contains(&a[0]) && !listed.contains(&a[1]));
        assert_eq!(listed.len(), 2);
    });
}

#[test]
fn at_height_predicate_fires_from_live_onward() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 2, 1);
        let at = |height| RetentionPredicate::AtHeight { height };
        let fires_later = live_blob(1, [1; 32], at(5), 1);
        assert_eq!(pallet::SoftExpiryAt::<Test>::get(5), vec![[1; 32]]);
        // A height already passed fires at close; the blob soft-expires when it becomes `Live`
        let fired = live_blob(1, [2; 32], at(2), 1);
        assert_eq!(status(fired[0].0), DataSegmentStatus::SoftExpired);
        assert!(Blobs::<Test>::get([2; 32]).unwrap().released);

        progress_to_block(&keypair, 4, 1);
        assert_eq!(status(fires_later[0].0), DataSegmentStatus::Live);
        progress_to_block(&keypair, 5, 1);
        assert_eq!(status(fires_later[0].0), DataSegmentStatus::SoftExpired);
        assert!(pallet::SoftExpiryAt::<Test>::get(5).is_empty());
        assert_eq!(pallet::HardExpiryQueue::<Test>::get().len(), 2);
    });
}

#[test]
fn plotted_counting_from_data_slot_solutions() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 2, 1);
        // Root-registered segment 0 and a one-segment blob (segment 1), both listed at version 1
        assert_ok!(Subspace::register_data_segment(
            RuntimeOrigin::root(),
            commitment(1)
        ));
        assert_ok!(Subspace::set_data_segment_live(
            RuntimeOrigin::root(),
            DataSegmentIndex(0)
        ));
        let blob = live_blob(1, [5; 32], RetentionPredicate::Never, 1);
        assert_eq!(blob, vec![DataSegmentIndex(1)]);
        // A solution at a version before the blob was listed is no hit
        assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
        assert_eq!(Subspace::live_set(1).unwrap().len(), 2);

        let witness = |version, index| DataSlotWitness {
            version,
            live_set_len: 2,
            live_set_proof: LiveSetProof::default(),
            data_segment: DataSegmentIndex(index),
        };
        // No hits: segment 0 belongs to no blob
        Subspace::note_data_slot_solution(&witness(1, 0));
        assert_eq!(pallet::DataSlotSolutionsPerVersion::<Test>::get(1), 1);
        assert_eq!(pallet::BlobHits::<Test>::get([5; 32]), 0);
        // Version 0 is before the blob's first version
        Subspace::note_data_slot_solution(&witness(0, 1));
        assert_eq!(pallet::BlobHits::<Test>::get([5; 32]), 0);

        // Hits: with h hits out of h + 1 solutions at version 1 (|live_1| = 2), μ = (h + 1) / 2
        // and λ = μ / 2. The Chernoff test passes from h = 12: 12 ln(48 / 13) − 12 + 13/4 ≥ ln 1000
        for h in 1..=11 {
            Subspace::note_data_slot_solution(&witness(1, 1));
            assert_eq!(pallet::BlobHits::<Test>::get([5; 32]), h);
            assert_eq!(status(1), DataSegmentStatus::Live, "after {h} hits");
        }
        Subspace::note_data_slot_solution(&witness(1, 1));
        assert_eq!(status(1), DataSegmentStatus::Plotted);
        System::assert_has_event(RuntimeEvent::Subspace(Event::BlobPlotted {
            blob_id: [5; 32],
            hits: 12,
        }));
        assert_eq!(status(0), DataSegmentStatus::Live);
        // Plotted still counts, and soft-expires on release like Live
        assert_eq!(pallet::CountingDataSegments::<Test>::get(), 2);
    });
}

/// PoC-2 work is weighed from what it did: `on_initialize` charges the queued live-set changes it
/// applies, a data-slot hit is charged by the blob it may move to `Plotted`, and
/// `advance_live_set_version` refunds down to its work.
#[test]
fn poc2_work_is_weighed() {
    use frame_support::dispatch::GetDispatchInfo;
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 2, 1);
        let blob = live_blob(1, [5; 32], RetentionPredicate::Never, 4);
        assert_eq!(pallet::LiveSetChanges::<Test>::get().len(), 4);
        let busy = go_to_block(&keypair, 3, 3, 1);
        assert!(pallet::LiveSetChanges::<Test>::get().is_empty());
        let idle = go_to_block(&keypair, 4, 4, 1);
        assert!(idle.ref_time() > 0 && busy.ref_time() > idle.ref_time(), "{busy:?} {idle:?}");

        // Sealing: declared worst case, refunded to the work done
        let call = crate::Call::<Test>::advance_live_set_version {};
        let declared = call.get_dispatch_info().call_weight;
        let post = Subspace::advance_live_set_version(RuntimeOrigin::root()).unwrap();
        let actual = post.actual_weight.unwrap();
        assert!(actual.ref_time() > 0 && actual.all_lte(declared), "{actual:?} {declared:?}");
        assert_eq!(DataSegments::<Test>::get(blob[0]).unwrap().first_live_version, Some(1));

        // A hit on a listed blob that may still become `Plotted` costs a pass over its segments;
        // a witness that is no hit costs only the lookups
        let witness = |version, data_segment| DataSlotWitness {
            version,
            live_set_len: 4,
            live_set_proof: LiveSetProof::default(),
            data_segment,
        };
        let hit = Subspace::data_slot_hit_weight(&witness(1, blob[0]));
        let miss = Subspace::data_slot_hit_weight(&witness(0, blob[0]));
        assert!(hit.ref_time() > miss.ref_time() && miss.ref_time() > 0);
        for segment in &blob {
            assert_ok!(Subspace::force_data_segment_status(
                RuntimeOrigin::root(),
                *segment,
                DataSegmentStatus::Plotted
            ));
        }
        let plotted = Subspace::data_slot_hit_weight(&witness(1, blob[0]));
        assert!(plotted.ref_time() < hit.ref_time());
    });
}

/// Review finding 1: an equivocating vote still dispatches (its pre-dispatch revokes rewards), so
/// counting it directly would let a farmer re-sign one solution many times and make a blob
/// `Plotted` from a single piece. Counting happens at finalization, once per solution, and only
/// for solutions whose reward survived the equivocation checks.
#[test]
fn equivocating_data_slot_votes_add_no_hits() {
    use crate::extensions::weights::WeightInfo as _;
    use frame_support::traits::Hooks;

    // An honest vote counts once
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let witness = setup_data_slot_chain(&keypair, 5);
        let vote = data_slot_vote_for_dispatch(&keypair, 5, witness);
        Subspace::pre_dispatch_vote(&vote).unwrap();
        assert_ok!(Subspace::do_vote(vote));
        <Subspace as Hooks<u64>>::on_finalize(5);
        assert_eq!(pallet::DataSlotSolutionsPerVersion::<Test>::get(1), 1);
        assert!(pallet::PendingDataSlotHits::<Test>::get().is_empty());
    });

    // The same solution re-signed: both copies are revoked, neither counts
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let witness = setup_data_slot_chain(&keypair, 5);
        let vote = data_slot_vote_for_dispatch(&keypair, 5, witness.clone());
        let resigned = data_slot_vote_for_dispatch(&keypair, 5, witness);
        assert_eq!(vote.vote, resigned.vote);
        assert_ne!(
            vote.signature, resigned.signature,
            "sr25519 signing is randomized"
        );

        Subspace::pre_dispatch_vote(&vote).unwrap();
        assert_ok!(Subspace::do_vote(vote.clone()));
        // The copy is an equivocation, yet pre-dispatch succeeds (with the equivocation weight)
        // so the call dispatches
        let solution = vote.vote.solution();
        let key = (
            solution.public_key,
            solution.sector_index,
            solution.piece_offset,
            solution.chunk,
            *vote.vote.slot(),
        );
        assert!(
            pallet::CurrentBlockVoters::<Test>::get().unwrap()[&key]
                .0
                .is_some(),
            "the first copy is a valid vote"
        );
        assert_eq!(
            Subspace::pre_dispatch_vote(&resigned).unwrap(),
            <Test as crate::Config>::ExtensionWeightInfo::vote_with_equivocation()
        );
        assert_ok!(Subspace::do_vote(resigned));
        assert!(
            pallet::CurrentBlockVoters::<Test>::get().unwrap()[&key]
                .0
                .is_none(),
            "the equivocation revoked the solution's reward"
        );

        <Subspace as Hooks<u64>>::on_finalize(5);
        assert_eq!(pallet::DataSlotSolutionsPerVersion::<Test>::get(1), 0);
        assert_eq!(pallet::SegmentHits::<Test>::get(DataSegmentIndex(0)), 0);
    });

    // The block's own data-slot solution repeated as a vote: the block author's reward is
    // revoked, so the block's solution does not count either
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let witness = setup_data_slot_chain(&keypair, 5);
        let vote = data_slot_vote_for_dispatch(&keypair, 5, witness.clone());
        let solution = vote.vote.solution();
        pallet::CurrentBlockAuthorInfo::<Test>::put((
            solution.public_key,
            solution.sector_index,
            solution.piece_offset,
            solution.chunk,
            *vote.vote.slot(),
            Some(solution.reward_address),
        ));
        pallet::PendingBlockDataSlotHit::<Test>::put(witness);

        Subspace::pre_dispatch_vote(&vote).unwrap();
        assert_ok!(Subspace::do_vote(vote));
        // The vote's equivocation revoked the block author's reward
        assert!(
            pallet::CurrentBlockAuthorInfo::<Test>::get()
                .unwrap()
                .5
                .is_none()
        );

        <Subspace as Hooks<u64>>::on_finalize(5);
        assert_eq!(pallet::DataSlotSolutionsPerVersion::<Test>::get(1), 0);
    });

    // Without equivocation, the block's own data-slot solution counts at finalization
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let witness = setup_data_slot_chain(&keypair, 5);
        let vote = data_slot_vote_for_dispatch(&keypair, 5, witness.clone());
        let solution = vote.vote.solution();
        pallet::CurrentBlockAuthorInfo::<Test>::put((
            solution.public_key,
            solution.sector_index,
            solution.piece_offset,
            solution.chunk,
            *vote.vote.slot(),
            Some(solution.reward_address),
        ));
        pallet::PendingBlockDataSlotHit::<Test>::put(witness);
        <Subspace as Hooks<u64>>::on_finalize(5);
        assert_eq!(pallet::DataSlotSolutionsPerVersion::<Test>::get(1), 1);
    });
}
