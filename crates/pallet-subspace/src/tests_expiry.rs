//! PoC-2: bounds of the per-block expiry work and of the active live-set version lookup.

use crate::data_segments::{
    ACTIVE_VERSION_LOOKUP_MAX_READS, BlobId, BlobInfo, BlobStatus, DATA_SEGMENT_SOURCE_BYTES,
    HARD_EXPIRY_MIN_PER_BLOCK, OnInitializeBudget, RetentionPredicate, SOFT_EXPIRY_BLOBS_PER_BLOCK,
    on_initialize_budget, on_initialize_weight_bound, soft_expiry_segment_weight,
    soft_release_start_weight,
};
use crate::live_sum_tree::LIVE_SET_MIN_CHANGES_PER_BLOCK;
use crate::mock::{
    RuntimeEvent, RuntimeOrigin, Subspace, System, Test, allow_all_pot_extension,
    create_archived_segment, go_to_block, new_test_ext, progress_to_block,
};
use crate::{Blobs, CountingDataSegments, DataSegments, Event, LiveSetVersions, pallet};
use frame_support::weights::Weight;
use frame_support::{BoundedVec, assert_ok};
use schnorrkel::Keypair;
use subspace_core_primitives::data_slots::{DataSegmentStatus, LIVE_SET_LEAF_BITS};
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

/// A budget that admits, after the fixed reads of a block's soft expiry visiting one height,
/// `starts` blob releases of the mock's `B_max` and `segments` segments.
fn soft_expiry_budget(starts: u32, segments: u32) -> OnInitializeBudget {
    let db = <Test as frame_system::Config>::DbWeight::get();
    OnInitializeBudget::with_limit(
        db.reads(3)
            .saturating_add(soft_release_start_weight::<Test>(4).saturating_mul(starts.into()))
            .saturating_add(soft_expiry_segment_weight::<Test>().saturating_mul(segments.into())),
    )
}

fn statuses(n: u32) -> Vec<DataSegmentStatus> {
    Blobs::<Test>::get(blob_id(n))
        .unwrap()
        .data_segments
        .iter()
        .map(|index| DataSegments::<Test>::get(index).unwrap().status)
        .collect()
}

fn blob_released_events() -> Vec<BlobId> {
    System::events()
        .into_iter()
        .filter_map(|record| match record.event {
            RuntimeEvent::Subspace(Event::BlobReleased { blob_id }) => Some(blob_id),
            _ => None,
        })
        .collect()
}

/// A blob's release spans blocks when the budget runs out in its middle: it is `released` from
/// the first block, its segments soft-expire in order (each with its own grace period), the
/// release resumes first in the next block, and `BlobReleased` comes with its last segment.
#[test]
fn soft_release_resumes_mid_blob_when_the_budget_runs_out() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 2, 1);
        for n in 0..2 {
            closed_blob(blob_id(n), 3, 4);
            Subspace::do_set_blob_live(blob_id(n)).unwrap();
        }
        closed_blob(blob_id(2), 3, 1);
        Subspace::do_set_blob_live(blob_id(2)).unwrap();
        pallet::LiveSetChanges::<Test>::kill();
        // Stop the cursor before height 3, as if the block's budget were spent
        pallet::SoftExpiryCursor::<Test>::put((3, 0));
        System::set_block_number(3);
        System::reset_events();

        // Blob 0 whole, then blob 1 starts and gets two of its four segments
        let mut budget = soft_expiry_budget(2, 6);
        Subspace::fire_soft_expiry(3, 8, 64, &mut budget);
        // Within the budget, but for the cursor and the release written after the last segment
        let db = <Test as frame_system::Config>::DbWeight::get();
        assert!(
            budget.consumed().all_lte(
                soft_expiry_budget(2, 6)
                    .remaining()
                    .saturating_add(db.writes(2))
            )
        );
        assert!(released(0) && released(1) && !released(2));
        assert_eq!(statuses(0), vec![DataSegmentStatus::SoftExpired; 4]);
        use DataSegmentStatus::{Live, SoftExpired};
        assert_eq!(statuses(1), vec![SoftExpired, SoftExpired, Live, Live]);
        let blob1 = Blobs::<Test>::get(blob_id(1)).unwrap().data_segments;
        assert_eq!(
            pallet::SoftReleaseInProgress::<Test>::get(),
            Some((blob_id(1), blob1[2], DataSegmentIndex(blob1[3].0 + 1)))
        );
        assert_eq!(pallet::SoftExpiryCursor::<Test>::get(), (3, 2));
        assert_eq!(blob_released_events(), vec![blob_id(0)]);
        // A released blob takes no more tickets, though part of it still counts
        assert!(pallet::BlobTickets::<Test>::get(blob_id(1)).is_none());

        // Next block, nothing left of the budget: the guaranteed segment only
        System::set_block_number(4);
        System::reset_events();
        let mut spent = OnInitializeBudget::with_limit(Weight::zero());
        Subspace::fire_soft_expiry(4, 8, 64, &mut spent);
        assert_eq!(
            statuses(1),
            vec![SoftExpired, SoftExpired, SoftExpired, Live]
        );
        assert!(blob_released_events().is_empty());
        assert!(!released(2));

        // Then the rest of blob 1, its event, and blob 2
        System::set_block_number(5);
        Subspace::fire_soft_expiry(5, 8, 64, &mut OnInitializeBudget::unlimited());
        assert_eq!(statuses(1), vec![SoftExpired; 4]);
        assert_eq!(blob_released_events(), vec![blob_id(1), blob_id(2)]);
        assert!(pallet::SoftReleaseInProgress::<Test>::get().is_none());
        assert_eq!(pallet::SoftExpiryCursor::<Test>::get(), (6, 0));
        // Each segment's grace period runs from its own soft expiry (G = 4)
        let eligible: Vec<u64> = Subspace::hard_expiry_queue()
            .into_iter()
            .filter(|(index, _)| blob1.contains(index))
            .map(|(_, eligible_at)| eligible_at)
            .collect();
        assert_eq!(eligible, vec![7, 7, 8, 9]);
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

        Subspace::fire_soft_expiry(20, 8, 64, &mut OnInitializeBudget::unlimited());
        assert!(released(0) && !released(1));
        assert_eq!(pallet::SoftExpiryCursor::<Test>::get(), (8, 0));
        Subspace::fire_soft_expiry(20, 8, 64, &mut OnInitializeBudget::unlimited());
        assert!(released(1));
        assert_eq!(pallet::SoftExpiryCursor::<Test>::get(), (16, 0));
        Subspace::fire_soft_expiry(20, 8, 64, &mut OnInitializeBudget::unlimited());
        assert_eq!(pallet::SoftExpiryCursor::<Test>::get(), (21, 0));
        Subspace::fire_soft_expiry(20, 8, 64, &mut OnInitializeBudget::unlimited());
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

        Subspace::hard_expire(10, true, 3, &mut OnInitializeBudget::unlimited());
        assert_eq!(segments.iter().filter(|s| hard(**s)).count(), 3);
        assert_eq!(pallet::HardExpiryAllowance::<Test>::get(), (1, 10));
        assert_eq!(pallet::HardExpiryQueueBounds::<Test>::get(), (3, 6));

        System::set_block_number(11);
        Subspace::hard_expire(11, false, 3, &mut OnInitializeBudget::unlimited());
        assert_eq!(segments.iter().filter(|s| hard(**s)).count(), 4);
        assert_eq!(pallet::HardExpiryAllowance::<Test>::get().0, 0);
        // Allowance spent: the fifth waits for the next era, and the sixth was not eligible
        Subspace::hard_expire(11, false, 3, &mut OnInitializeBudget::unlimited());
        assert!(!hard(segments[4]) && !hard(segments[5]));
        assert_eq!(
            Subspace::hard_expiry_queue(),
            vec![(segments[4], 9), (segments[5], 11)]
        );
        // Only entries already processed are deleted
        assert!(!pallet::HardExpiryQueue::<Test>::contains_key(2));
        assert!(pallet::HardExpiryQueue::<Test>::contains_key(4));

        // Next era: both eligible now, budget 10% of 36 = 3
        Subspace::hard_expire(14, true, 3, &mut OnInitializeBudget::unlimited());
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

/// A closed blob of `segments` `Live` data segments whose `AtHeight` predicate fires at
/// `height`, inserted directly (no records).
fn live_blob_released_at(n: u32, height: u64, segments: u32) {
    let id = blob_id(n);
    let data_segments: Vec<DataSegmentIndex> = (0..segments)
        .map(|_| Subspace::do_register_data_segment(Default::default(), Some(id)))
        .collect();
    for index in &data_segments {
        assert_ok!(Subspace::do_set_data_segment_status(
            *index,
            DataSegmentStatus::Live
        ));
    }
    Blobs::<Test>::insert(
        id,
        BlobInfo {
            owner: 1,
            retention: RetentionPredicate::AtHeight { height },
            object: [0; 32],
            owner_refund: 1,
            segments,
            length: 1,
            availability_stage: 1,
            opened_at: 0,
            status: BlobStatus::Closed,
            segment_commitments: vec![Some(Default::default()); segments as usize],
            data_segments,
            released: false,
        },
    );
    let position = pallet::SoftExpiryCount::<Test>::get(height);
    pallet::SoftExpiryAt::<Test>::insert(height, position, id);
    pallet::SoftExpiryCount::<Test>::insert(height, position + 1);
}

/// More expiry work than a block's budget holds: `blobs` blobs of `B_max` segments firing at
/// `height`, `hard` eligible hard expiries with an allowance that lasts, and `changes` live-set
/// changes on distinct leaves queued behind them.
fn saturate_expiry(height: u64, blobs: u32, hard: u64, changes: u64) {
    for n in 0..blobs {
        live_blob_released_at(n, height, 4);
    }
    for i in 0..hard {
        Subspace::queue_hard_expiry(DataSegmentIndex(1 << 40 | i), 0);
    }
    CountingDataSegments::<Test>::put(1 << 40);
    pallet::HardExpiryAllowance::<Test>::put((u64::MAX, u64::MAX));
    pallet::LiveSetChanges::<Test>::put(BoundedVec::truncate_from(
        (0..changes)
            .map(|i| (DataSegmentIndex(i * LIVE_SET_LEAF_BITS), true))
            .collect::<Vec<_>>(),
    ));
}

fn hard_expired() -> u64 {
    pallet::HardExpiryQueueBounds::<Test>::get().0
}

fn bound() -> Weight {
    on_initialize_weight_bound::<Test>()
        .iter()
        .fold(Weight::zero(), |total, (_, weight)| {
            total.saturating_add(*weight)
        })
}

/// A block's PoC-2 work stays within the budget plus the guaranteed minimums, however much is
/// queued: soft expiry over 64 blobs, a hard-expiry backlog with an unlimited allowance and a
/// long live-set change queue on distinct leaves, all at once.
#[test]
fn on_initialize_weight_within_the_bound_when_saturated() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 2, 1);
        // An idle block: the ticket and estimator bookkeeping every block does
        let idle = go_to_block(&keypair, 3, 3, 1);
        saturate_expiry(4, 200, 5_000, 8_000);

        let budget = on_initialize_budget::<Test>();
        for block in 4..8 {
            let weight = go_to_block(&keypair, block, block, 1);
            assert!(
                weight.all_lte(bound().saturating_add(idle)),
                "block {block}: {weight:?} over {:?}",
                bound().saturating_add(idle)
            );
            // The budget binds: most of it is used, and the queues are not emptied
            assert!(
                weight.ref_time() > budget.ref_time() * 9 / 10,
                "block {block}: {weight:?}"
            );
        }
        assert!(Subspace::hard_expiry_queue().len() > 1_000);
        assert!(pallet::LiveSetChanges::<Test>::decode_len().unwrap() > 7_000);
    });
}

/// Under saturated expiry (higher priority), live-set changes still apply their guaranteed
/// minimum every block, and the expiry queues keep draining.
#[test]
fn live_set_changes_progress_under_saturated_expiry() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 2, 1);
        saturate_expiry(3, 200, 5_000, 1_000);

        for block in 3..8 {
            let changes = pallet::LiveSetChanges::<Test>::decode_len().unwrap();
            let hard = hard_expired();
            progress_to_block(&keypair, block, 1);
            let applied = changes - pallet::LiveSetChanges::<Test>::decode_len().unwrap();
            assert!(
                applied >= LIVE_SET_MIN_CHANGES_PER_BLOCK as usize,
                "block {block}"
            );
            // Expiry took nearly all of the budget: live-set changes only their minimum
            assert!(
                applied < LIVE_SET_MIN_CHANGES_PER_BLOCK as usize + 10,
                "block {block}: {applied}"
            );
            assert!(hard_expired() > hard, "block {block}");
        }
        // Soft expiry progressed too: the first blobs are fully released
        assert!(released(0) && statuses(0) == vec![DataSegmentStatus::SoftExpired; 4]);
    });
}

/// With nothing left of the budget, each lower-priority part still does its guaranteed minimum,
/// and spends no more than the bound's minimums.
#[test]
fn spent_budget_still_does_the_guaranteed_minimums() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 2, 1);
        saturate_expiry(2, 2, 10, 10);
        pallet::SoftExpiryCursor::<Test>::put((2, 0));
        let mut spent = OnInitializeBudget::with_limit(Weight::zero());

        Subspace::fire_soft_expiry(2, 8, 64, &mut spent);
        Subspace::hard_expire(2, false, 1_024, &mut spent);
        Subspace::process_live_set_changes_within(512, 1_024, &mut spent);
        Subspace::prune_live_set_trees_within(512, &mut spent);

        use DataSegmentStatus::{Live, SoftExpired};
        assert_eq!(statuses(0), vec![SoftExpired, Live, Live, Live]);
        assert!(released(0) && !released(1));
        assert_eq!(hard_expired(), u64::from(HARD_EXPIRY_MIN_PER_BLOCK));
        assert_eq!(
            pallet::LiveSetChanges::<Test>::decode_len(),
            Some(10usize.saturating_sub(LIVE_SET_MIN_CHANGES_PER_BLOCK as usize))
        );
        let minimums = on_initialize_weight_bound::<Test>()[1..]
            .iter()
            .fold(Weight::zero(), |total, (_, weight)| {
                total.saturating_add(*weight)
            });
        assert!(
            spent.consumed().all_lte(minimums),
            "{:?} over {minimums:?}",
            spent.consumed()
        );
    });
}
