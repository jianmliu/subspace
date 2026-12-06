//! PoC-2: bounds of the per-block expiry work and of the active live-set version lookup.

use crate::data_segments::{
    ACTIVE_VERSION_LOOKUP_MAX_READS, BlobId, DATA_SEGMENT_SOURCE_BYTES, RetentionPredicate,
    SOFT_EXPIRY_BLOBS_PER_BLOCK,
};
use crate::mock::{
    RuntimeOrigin, Subspace, System, Test, allow_all_pot_extension, create_archived_segment,
    new_test_ext, progress_to_block,
};
use crate::{Blobs, CountingDataSegments, DataSegments, LiveSetVersions, pallet};
use frame_support::assert_ok;
use schnorrkel::Keypair;
use subspace_core_primitives::data_slots::DataSegmentStatus;
use subspace_core_primitives::pieces::RecordCommitment;
use subspace_core_primitives::segments::DataSegmentIndex;

fn source_commitments() -> Vec<RecordCommitment> {
    create_archived_segment()
        .pieces
        .source()
        .map(|piece| *piece.commitment())
        .collect()
}

/// A closed blob of `segments` segments released at `height`.
fn closed_blob(blob_id: BlobId, height: u64, segments: u32) {
    assert_ok!(Subspace::open_blob(
        RuntimeOrigin::signed(1),
        blob_id,
        RetentionPredicate::AtHeight { height },
        [0; 32],
        1,
        segments,
        1 + u64::from(segments - 1) * DATA_SEGMENT_SOURCE_BYTES,
        1,
    ));
    let commitments = source_commitments();
    for segment in 0..segments {
        assert_ok!(Subspace::add_records(
            RuntimeOrigin::signed(1),
            blob_id,
            segment,
            commitments.clone()
        ));
    }
    assert_ok!(Subspace::close_blob(RuntimeOrigin::signed(1), blob_id));
}

fn blob_id(n: u32) -> BlobId {
    let mut id = [0; 32];
    id[..4].copy_from_slice(&n.to_le_bytes());
    id
}

fn released(n: u32) -> bool {
    Blobs::<Test>::get(blob_id(n)).unwrap().released
}

/// One height's predicates are registered one entry each and fire at most
/// `SOFT_EXPIRY_BLOBS_PER_BLOCK` per block, in order of registration; the cursor resumes the
/// height in the next block, then moves past it.
#[test]
fn soft_expiry_fires_at_most_the_blob_budget_per_block() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 2, 1);
        let blobs = SOFT_EXPIRY_BLOBS_PER_BLOCK + 6;
        for n in 0..blobs {
            closed_blob(blob_id(n), 5, 1);
        }
        assert_eq!(pallet::SoftExpiryCount::<Test>::get(5), u64::from(blobs));
        assert_eq!(Subspace::soft_expiry_at(5).len(), blobs as usize);

        progress_to_block(&keypair, 5, 1);
        assert!((0..SOFT_EXPIRY_BLOBS_PER_BLOCK).all(released));
        assert!(!(SOFT_EXPIRY_BLOBS_PER_BLOCK..blobs).any(released));
        assert_eq!(
            pallet::SoftExpiryCursor::<Test>::get(),
            (5, u64::from(SOFT_EXPIRY_BLOBS_PER_BLOCK))
        );

        progress_to_block(&keypair, 6, 1);
        assert!((0..blobs).all(released));
        assert_eq!(pallet::SoftExpiryCursor::<Test>::get(), (7, 0));
        assert!(!pallet::SoftExpiryCount::<Test>::contains_key(5));
        assert!(Subspace::soft_expiry_at(5).is_empty());
    });
}

/// Whole blobs fire until their segments would exceed the segment budget; the first blob of a
/// block always fires, however large.
#[test]
fn soft_expiry_segment_budget_releases_whole_blobs() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 2, 1);
        for n in 0..3 {
            closed_blob(blob_id(n), 3, 4);
        }
        closed_blob(blob_id(3), 3, 1);
        // Stop the cursor before height 3, as if the block's budget were spent
        pallet::SoftExpiryCursor::<Test>::put((3, 0));
        System::set_block_number(3);

        // Budget 6: the first blob (4) fires, the second (4 more) waits
        Subspace::fire_soft_expiry(3, 8, 64, 6);
        assert!(released(0) && !released(1));
        assert_eq!(pallet::SoftExpiryCursor::<Test>::get(), (3, 1));
        // Budget 3: the first blob of the block fires whole, even past it
        Subspace::fire_soft_expiry(3, 8, 64, 3);
        assert!(released(1) && !released(2));
        // Budget 5: blobs of 4 and 1
        Subspace::fire_soft_expiry(3, 8, 64, 5);
        assert!(released(2) && released(3));
        assert_eq!(pallet::SoftExpiryCursor::<Test>::get(), (4, 0));
        for n in 0..3 {
            for index in Blobs::<Test>::get(blob_id(n)).unwrap().data_segments {
                // Never `Live`, so not soft-expired: released all the same
                assert_eq!(
                    DataSegments::<Test>::get(index).unwrap().status,
                    DataSegmentStatus::Pending
                );
            }
        }
    });
}

/// A lagging cursor visits at most `max_heights` heights per block, so it catches up over a few
/// blocks, and never passes the block it runs in.
#[test]
fn soft_expiry_cursor_catches_up_over_blocks() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 2, 1);
        closed_blob(blob_id(0), 4, 1);
        closed_blob(blob_id(1), 13, 1);
        pallet::SoftExpiryCursor::<Test>::put((0, 0));
        System::set_block_number(20);

        Subspace::fire_soft_expiry(20, 8, 64, 1024);
        assert!(released(0) && !released(1));
        assert_eq!(pallet::SoftExpiryCursor::<Test>::get(), (8, 0));
        Subspace::fire_soft_expiry(20, 8, 64, 1024);
        assert!(released(1));
        assert_eq!(pallet::SoftExpiryCursor::<Test>::get(), (16, 0));
        Subspace::fire_soft_expiry(20, 8, 64, 1024);
        assert_eq!(pallet::SoftExpiryCursor::<Test>::get(), (21, 0));
        Subspace::fire_soft_expiry(20, 8, 64, 1024);
        assert_eq!(pallet::SoftExpiryCursor::<Test>::get(), (21, 0));
    });
}

/// The era's rate-limit budget is spent over its blocks, at most `max_per_block` per block, on the
/// segments eligible at its boundary only.
#[test]
fn hard_expiry_spreads_the_era_budget_over_blocks() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        System::set_block_number(10);
        let segments: Vec<DataSegmentIndex> = (0..6)
            .map(|_| Subspace::do_register_data_segment(Default::default(), None))
            .collect();
        for segment in &segments {
            for status in [DataSegmentStatus::Live, DataSegmentStatus::SoftExpired] {
                assert_ok!(Subspace::do_set_data_segment_status(*segment, status));
            }
        }
        // Five eligible by the boundary at 10, one only after it
        for segment in &segments[..5] {
            Subspace::queue_hard_expiry(*segment, 9);
        }
        Subspace::queue_hard_expiry(segments[5], 11);
        // Budget: 10% of 40 = 4
        CountingDataSegments::<Test>::put(40);
        let hard = |index: DataSegmentIndex| {
            DataSegments::<Test>::get(index).unwrap().status == DataSegmentStatus::HardExpired
        };

        Subspace::hard_expire(10, true, 3);
        assert_eq!(segments.iter().filter(|s| hard(**s)).count(), 3);
        assert_eq!(pallet::HardExpiryAllowance::<Test>::get(), (1, 10));
        assert_eq!(pallet::HardExpiryQueueBounds::<Test>::get(), (3, 6));

        System::set_block_number(11);
        Subspace::hard_expire(11, false, 3);
        assert_eq!(segments.iter().filter(|s| hard(**s)).count(), 4);
        assert_eq!(pallet::HardExpiryAllowance::<Test>::get().0, 0);
        // Allowance spent: the fifth waits for the next era, and the sixth was not eligible
        Subspace::hard_expire(11, false, 3);
        assert!(!hard(segments[4]) && !hard(segments[5]));
        assert_eq!(
            Subspace::hard_expiry_queue(),
            vec![(segments[4], 9), (segments[5], 11)]
        );
        // Only entries already processed are deleted
        assert!(!pallet::HardExpiryQueue::<Test>::contains_key(2));
        assert!(pallet::HardExpiryQueue::<Test>::contains_key(4));

        // Next era: both eligible now, budget 10% of 36 = 3
        Subspace::hard_expire(14, true, 3);
        assert!(hard(segments[4]) && hard(segments[5]));
        assert!(Subspace::hard_expiry_queue().is_empty());
        // An empty queue spends the rest of the allowance
        assert_eq!(pallet::HardExpiryAllowance::<Test>::get().0, 0);
    });
}

/// The active-version lookup answers as a walk back over every version would, reading at most
/// `ACTIVE_VERSION_LOOKUP_MAX_READS` versions even with many versions sealed within `D_v`.
#[test]
fn active_version_lookup_is_bounded() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        // 40 versions at blocks 10, 10, 11, 11, ...: D_v = 3
        for n in 0..40u64 {
            System::set_block_number(10 + n / 2);
            assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
        }
        let reference = |block: u64| {
            (1..=40u32).rev().find(|version| {
                LiveSetVersions::<Test>::get(version).unwrap().created_at + 3 <= block
            })
        };
        let mut most_reads = 0;
        for block in 0..40 {
            let (version, reads) = Subspace::find_active_live_set_version(block);
            assert_eq!(version, reference(block), "at {block}");
            most_reads = most_reads.max(reads);
        }
        // Linear (2), then a bisection of at most 38 versions (6)
        assert!(most_reads <= 8, "{most_reads}");
        assert!(most_reads <= ACTIVE_VERSION_LOOKUP_MAX_READS);
        // The steady state: the current version, read alone
        assert_eq!(Subspace::find_active_live_set_version(100), (Some(40), 1));
    });
}
