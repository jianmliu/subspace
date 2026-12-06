//! Benchmarking for `pallet-subspace`.
//!
//! PoC-2 benchmarks set up the worst case of each piece of work and are run in wasm through the
//! node (`subspace-node benchmark pallet`, see `crates/pallet-subspace/src/weights.rs` for the
//! command). Where the code weighs its work by what it actually did (storage operations counted
//! at runtime), a benchmark measures the compute that counting leaves out
//! (`live_tree_item_hashing`, `poisson_tail`); where it declares a bound, a benchmark of the worst
//! case gives it (`advance_live_set_version`, `test_blob`, ...).

#[cfg(not(feature = "std"))]
extern crate alloc;

use frame_benchmarking::v2::*;

#[benchmarks(where <RuntimeCallFor<T> as sp_runtime::traits::Dispatchable>::RuntimeOrigin: From<crate::RawOrigin>)]
mod benchmarks {
    use crate::data_segments::{
        BlobId, BlobInfo, BlobStatus, DataSegmentInfo, LiveSetVersionInfo, RetentionPredicate,
    };
    use crate::pallet::{
        BlobTickets, Blobs, CumulativeTicketRate, CurrentBlockAuthorInfo, CurrentBlockVoters,
        DataSegments, LiveSetChanges, LiveSetVersions, LiveTreeLeafItems, LiveTreePruneCursor,
        LiveTreeRetired, PlottingRateEra, PlottingRatePendingVotes, SegmentTicketPositions,
        SegmentTickets, TicketEras,
        TicketIds, TicketIdsPrunedTo, TicketPromotionBounds, TicketPromotions,
        TicketRateAtActivation, TicketSlots, TicketTestQueue, TicketTestQueueBounds,
        TicketWeightTotal,
    };
    use crate::poisson::{self, ONE, fraction_q64};
    use crate::tickets::{BlobTicketState, FENWICK_SIZE, TicketEraInfo, TicketSlotInfo};
    use crate::{
        AllowAuthoringByAnyone, Call, Config, EnableRewards, EnableRewardsAt,
        NextSolutionRangeOverride, Pallet, PotSlotIterations, PotSlotIterationsUpdate,
        PotSlotIterationsValue, RawOrigin as SubspaceOrigin, SegmentCommitment,
        ShouldAdjustSolutionRange, SolutionRanges,
    };
    #[cfg(not(feature = "std"))]
    use alloc::{vec, vec::Vec};
    use frame_benchmarking::v2::*;
    use frame_support::BoundedVec;
    use frame_support::traits::Get;
    use frame_system::pallet_prelude::*;
    use frame_system::{Pallet as System, RawOrigin};
    use parity_scale_codec::{Decode, Encode};
    use sp_consensus_slots::Slot;
    use sp_consensus_subspace::digests::{CompatibleDigestItem, PreDigest, PreDigestPotInfo};
    use sp_consensus_subspace::{SignedTicket, SignedVote, Ticket, Vote};
    use sp_runtime::DigestItem;
    use sp_runtime::traits::Zero;
    use sp_std::boxed::Box;
    use sp_std::collections::btree_map::BTreeMap;
    use sp_std::num::NonZeroU32;
    use subspace_core_primitives::data_slots::{
        DataSegmentStatus, LIVE_SET_GROUP, LIVE_SET_LEAF_BITS, LiveSetNode, LiveSetWord,
        live_set_reduce, live_set_word_node,
    };
    use subspace_core_primitives::hashes::Blake3Hash;
    use subspace_core_primitives::pieces::{PieceOffset, RecordCommitment};
    use subspace_core_primitives::pot::{PotCheckpoints, PotOutput};
    use subspace_core_primitives::segments::{
        ArchivedBlockProgress, DataSegmentIndex, LastArchivedBlock, SegmentHeader, SegmentIndex,
    };
    use subspace_core_primitives::solutions::{
        DataSlotWitness, LiveSetProof, RewardSignature, Solution, SolutionRange,
    };
    use subspace_core_primitives::{PublicKey, ScalarBytes};

    const SEED: u32 = 0;

    /// Leaves of the live-set tree below which data segment indices fit `u64`: `2^56`. The
    /// deepest reachable tree has 14 bands (`16^14 = 2^56` leaves).
    const MAX_LEAVES: u64 = 1 << 56;

    /// `λ = 10^8` (Q64.64) and a count at which the upper tail test at `ε = 10^-3` neither passes
    /// nor fails before [`poisson::MAX_TAIL_TERMS`] terms (found by scanning `k`).
    const LAMBDA_1E8: u128 = 100_000_000 << 64;
    const K_MAX_TERMS_AT_1E8: u32 = 100_030_762;
    /// The same at `λ = 1.2 · 10^8`, the `Recoverable` bound's mean for `μ = 2 · 10^8` and
    /// `ρ_seg = 3/5`
    const K_MAX_TERMS_AT_1_2E8: u32 = 120_033_642;

    /// Block number the PoC-2 benchmarks run at: past every activation delay, era and window.
    fn bench_block<T: Config>() -> BlockNumberFor<T> {
        100_000u32.into()
    }

    fn blob_id(i: u32) -> BlobId {
        let mut id = [0xbb; 32];
        id[..4].copy_from_slice(&i.to_le_bytes());
        id
    }

    /// Ticket counting of a blob of `segments` segments that became `Live` at genesis, listed at
    /// version `live_version`.
    fn ticket_state<T: Config>(
        segments: u32,
        live_version: Option<u32>,
    ) -> BlobTicketState<BlockNumberFor<T>> {
        let cap = T::TicketParams::get().histogram_cap() as usize;
        let mut histogram = vec![0u32; cap + 1];
        histogram[0] = segments;
        BlobTicketState {
            live_at: Zero::zero(),
            live_slot: Slot::from(0),
            rate_at_live: 0,
            live_version,
            tickets: 0,
            slot_tickets: 0,
            histogram,
            min_segment_tickets: 0,
            queued_era: None,
            recoverable: false,
            promotion: None,
            rate_at_active: None,
            covered_segments: 0,
        }
    }

    /// A closed blob of `segments` data segments from index `first`, each in `status`, listed at
    /// version 1. Returns its data segments.
    fn insert_blob<T: Config>(
        id: BlobId,
        first: u64,
        segments: u32,
        status: DataSegmentStatus,
    ) -> Vec<DataSegmentIndex> {
        let owner: T::AccountId = account("owner", 0, SEED);
        let data_segments = (first..first + u64::from(segments))
            .map(DataSegmentIndex)
            .collect::<Vec<_>>();
        for index in &data_segments {
            DataSegments::<T>::insert(
                index,
                DataSegmentInfo {
                    commitment: Default::default(),
                    status,
                    status_changed_at: Zero::zero(),
                    first_live_version: Some(1),
                    blob: Some(id),
                },
            );
        }
        Blobs::<T>::insert(
            id,
            BlobInfo {
                owner: owner.clone(),
                retention: RetentionPredicate::Never,
                object: [0; 32],
                owner_refund: owner,
                segments,
                length: 1,
                availability_stage: 1,
                opened_at: Zero::zero(),
                status: BlobStatus::Closed,
                segment_commitments: vec![Some(Default::default()); segments as usize],
                data_segments: data_segments.clone(),
                released: false,
            },
        );
        data_segments
    }

    /// A segment's position bitmap one short of [`crate::tickets::MIN_SEGMENT_POSITIONS`], without
    /// `position`: a ticket at `position` completes it (the worst path, the blob's covered segments
    /// counted) and a deletion removes a stored value.
    fn positions_but<T: Config>(segment: DataSegmentIndex, position: u16) {
        let mut bits = [0u8; 32];
        (0..crate::tickets::MIN_SEGMENT_POSITIONS as u16 + 1)
            .filter(|p| *p != position)
            .take(crate::tickets::MIN_SEGMENT_POSITIONS as usize - 1)
            .for_each(|p| bits[usize::from(p / 8)] |= 1 << (p % 8));
        SegmentTicketPositions::<T>::insert(segment, bits);
    }

    /// Live-set version `version` created at genesis (so active at [`bench_block`]).
    fn insert_live_set_version<T: Config>(version: u32, root: Blake3Hash, len: u64) {
        LiveSetVersions::<T>::insert(
            version,
            LiveSetVersionInfo {
                root,
                len,
                tree: Default::default(),
                created_at: Zero::zero(),
            },
        );
    }

    /// The deepest reachable working tree (14 bands): leaves `k · spacing` for `k < leaves`, and
    /// the last leaf, each with bits 254 and 255 live, sealed as a version so that every item is
    /// of an older generation (a change copies it, and records the old one as retired). Returns
    /// the spacing, chosen so that the leaves share as few items as possible.
    fn deep_tree<T: Config>(leaves: u32) -> u64 {
        let spacing = MAX_LEAVES / u64::from(leaves.next_power_of_two());
        let mut changes = Vec::new();
        for leaf in (0..u64::from(leaves))
            .map(|k| k * spacing)
            .chain([MAX_LEAVES - 1])
        {
            for bit in [254, 255] {
                changes.push((DataSegmentIndex(leaf * LIVE_SET_LEAF_BITS + bit), true));
            }
        }
        crate::live_sum_tree::apply_segment_changes::<T>(&changes);
        Pallet::<T>::do_advance_live_set_version().expect("first versions; qed");
        assert_eq!(
            crate::pallet::LiveWorkingTree::<T>::get().bands,
            14,
            "the deepest tree"
        );
        spacing
    }

    /// Queue `entries` additions (at least one change per leaf) over the first `leaves` leaves of
    /// [`deep_tree`]: each a `Live` data segment of its own one-segment blob, whose ticket record
    /// notes the version (the most work per applied entry). Leaves that get no addition get a
    /// removal of bit 254.
    fn queue_changes<T: Config>(leaves: u32, entries: u32, spacing: u64) {
        let mut queue = Vec::new();
        for j in 0..entries {
            let leaf = u64::from(j % leaves) * spacing;
            let segment = DataSegmentIndex(leaf * LIVE_SET_LEAF_BITS + u64::from(j / leaves));
            let id = blob_id(j);
            DataSegments::<T>::insert(
                segment,
                DataSegmentInfo {
                    commitment: Default::default(),
                    status: DataSegmentStatus::Live,
                    status_changed_at: Zero::zero(),
                    first_live_version: None,
                    blob: Some(id),
                },
            );
            BlobTickets::<T>::insert(id, ticket_state::<T>(1, None));
            queue.push((segment, true));
        }
        for k in entries..leaves {
            let leaf = u64::from(k) * spacing;
            queue.push((DataSegmentIndex(leaf * LIVE_SET_LEAF_BITS + 254), false));
        }
        LiveSetChanges::<T>::put(BoundedVec::truncate_from(queue));
    }

    /// The plotting-rate window full (`K_R` complete eras), and an era being accumulated.
    fn fill_plotting_rate_window<T: Config>() {
        let mut window = crate::plotting_rate::PlottingRateWindow::default();
        let mut accumulator = crate::plotting_rate::EraAccumulator::new(1, (1, 1), &window);
        for era in 0..u64::from(crate::plotting_rate::K_R) {
            for block in 0..4 {
                accumulator.note_solution(era * 100 + block, era + 1, 1 << 60);
            }
            accumulator.note_history(era + 2, era * 100 + 50);
            accumulator = accumulator.close(&mut window, (era + 1) * 100);
        }
        crate::pallet::PlottingRateWindow::<T>::put(window);
        PlottingRateEra::<T>::put(accumulator);
    }

    /// A data-slot solution (not valid: dispatch does not verify it).
    fn data_slot_solution<T: Config>(data_segment: DataSegmentIndex) -> Solution<T::AccountId> {
        let mut solution =
            Solution::genesis_solution(PublicKey::from([1u8; 32]), account("user1", 1, SEED));
        solution.data_slot = Some(DataSlotWitness {
            version: 1,
            live_set_len: 1,
            live_set_proof: LiveSetProof::default(),
            data_segment,
        });
        solution
    }

    #[benchmark]
    fn store_segment_headers(x: Linear<1, 20>) {
        let segment_headers: Vec<SegmentHeader> = (0..x as u64)
            .map(|i| create_segment_header(i.into()))
            .collect();

        #[extrinsic_call]
        _(RawOrigin::None, segment_headers);

        assert_eq!(SegmentCommitment::<T>::count(), x);
    }

    /// Benchmark `enable_solution_range_adjustment` extrinsic with the worst possible conditions,
    /// where both `SolutionRanges` and `NextSolutionRangeOverride` are overridden.
    #[benchmark]
    fn enable_solution_range_adjustment() {
        let solution_range_override: SolutionRange = 10;
        let voting_solution_range_override =
            solution_range_override.saturating_mul(u64::from(T::ExpectedVotesPerBlock::get()) + 1);

        // Set `voting_solution_range_override` parameter to None to compute the `voting_solution_range`
        // in the call
        #[extrinsic_call]
        _(RawOrigin::Root, Some(solution_range_override), None);

        assert!(ShouldAdjustSolutionRange::<T>::get());

        let solution_range = SolutionRanges::<T>::get();
        assert_eq!(solution_range.current, solution_range_override);
        assert_eq!(
            solution_range.voting_current,
            voting_solution_range_override
        );

        let next_solution_range_override = NextSolutionRangeOverride::<T>::get()
            .expect("NextSolutionRangeOverride should be filled");
        assert_eq!(
            next_solution_range_override.solution_range,
            solution_range_override
        );
        assert_eq!(
            next_solution_range_override.voting_solution_range,
            voting_solution_range_override
        );
    }

    /// PoC-2: the worst case is a data-slot vote, which is also queued for hit counting and noted
    /// for the plotting rate.
    #[benchmark]
    fn vote() {
        // Construct a dummy vote which is invalid but it is okay because the vote is not validated
        // during the call
        let unsigned_vote: Vote<BlockNumberFor<T>, T::Hash, T::AccountId> = Vote::V0 {
            height: System::<T>::block_number(),
            parent_hash: System::<T>::parent_hash(),
            slot: Pallet::<T>::current_slot(),
            solution: data_slot_solution::<T>(DataSegmentIndex(0)),
            proof_of_time: PotOutput::default(),
            future_proof_of_time: PotOutput::default(),
        };
        let signature = RewardSignature::from([2u8; 64]);
        let signed_vote = SignedVote {
            vote: unsigned_vote,
            signature,
        };

        #[extrinsic_call]
        _(SubspaceOrigin::ValidatedUnsigned, Box::new(signed_vote));

        assert_eq!(crate::pallet::PendingDataSlotHits::<T>::get().len(), 1);
    }

    #[benchmark]
    fn enable_rewards_at() {
        EnableRewards::<T>::take();

        #[extrinsic_call]
        _(RawOrigin::Root, EnableRewardsAt::Height(100u32.into()));

        assert_eq!(EnableRewards::<T>::get(), Some(100u32.into()));
    }

    #[benchmark]
    fn enable_authoring_by_anyone() {
        #[extrinsic_call]
        _(RawOrigin::Root);

        assert!(AllowAuthoringByAnyone::<T>::get());
        assert!(Pallet::<T>::root_plot_public_key().is_none());
    }

    #[benchmark]
    fn set_pot_slot_iterations() {
        let slot_iterations = NonZeroU32::new(PotCheckpoints::NUM_CHECKPOINTS.get() as u32 * 2)
            .expect("NUM_CHECKPOINTS is non-zero");
        let next_slot_iterations = slot_iterations
            .checked_mul(NonZeroU32::new(2).expect("2 is non-zero"))
            .expect("Not overflow");

        PotSlotIterations::<T>::put(PotSlotIterationsValue {
            slot_iterations,
            update: None,
        });

        #[extrinsic_call]
        _(RawOrigin::Root, next_slot_iterations);

        assert_eq!(
            PotSlotIterations::<T>::get(),
            Some(PotSlotIterationsValue {
                slot_iterations,
                update: Some(PotSlotIterationsUpdate {
                    target_slot: None,
                    slot_iterations: next_slot_iterations,
                }),
            })
        );
    }

    /// PoC-2: `add_records` with the segment commitment derived on chain (host function) from 128
    /// valid record commitments (from the fixture; see `extensions/benchmarking.rs`).
    #[benchmark]
    fn add_records() {
        let who: T::AccountId = account("writer", 0, SEED);
        let id = blob_id(0);
        Pallet::<T>::do_open_blob(
            who.clone(),
            id,
            RetentionPredicate::Never,
            [0; 32],
            who.clone(),
            1,
            1,
            1,
        )
        .expect("a new blob; qed");
        let records: Vec<RecordCommitment> =
            crate::extensions::benchmarking::fixture().record_commitments;

        #[extrinsic_call]
        _(RawOrigin::Signed(who), id, 0, records);

        assert!(Blobs::<T>::get(id).unwrap().segment_commitments[0].is_some());
    }

    /// PoC-2: counting a ticket the extension verified: its identifier, the segment's count, the
    /// blob's histogram, and the blob queued for a test.
    #[benchmark]
    fn ticket() {
        frame_system::Pallet::<T>::set_block_number(bench_block::<T>());
        let segment = insert_blob::<T>(blob_id(0), 0, 1, DataSegmentStatus::Live)[0];
        BlobTickets::<T>::insert(blob_id(0), ticket_state::<T>(1, Some(1)));
        let slot = Slot::from(100);
        TicketSlots::<T>::insert(
            slot,
            TicketSlotInfo {
                proof_of_time: PotOutput::default(),
                block: bench_block::<T>(),
                history_size: Pallet::<T>::history_size(),
                active_version: Some(1),
            },
        );
        let solution = data_slot_solution::<T>(segment);
        positions_but::<T>(segment, crate::tickets::data_slot_position(&solution));
        let signed_ticket = SignedTicket {
            ticket: Ticket::V0 {
                slot,
                solution,
                proof_of_time: PotOutput::default(),
            },
            signature: RewardSignature::from([2u8; 64]),
        };

        #[extrinsic_call]
        _(SubspaceOrigin::ValidatedUnsigned, Box::new(signed_ticket));

        assert_eq!(SegmentTickets::<T>::get(segment), 1);
        assert_eq!(
            BlobTickets::<T>::get(blob_id(0)).unwrap().covered_segments,
            1,
            "the ticket completes the segment's positions"
        );
        assert_eq!(TicketTestQueueBounds::<T>::get().2, 1);
    }

    /// PoC-2: `advance_live_set_version` applying `l` leaves and `e` queued additions on the
    /// deepest tree right after a seal (every touched item copied and retired), then sealing.
    /// Its worst case, `l = LIVE_SET_LEAF_UPDATES_PER_SEAL`, `e = LIVE_SET_CHANGES_PER_BLOCK`, is
    /// the call's declared weight.
    #[benchmark]
    fn advance_live_set_version(
        l: Linear<16, { crate::live_sum_tree::LIVE_SET_LEAF_UPDATES_PER_SEAL }>,
        e: Linear<0, { crate::live_sum_tree::LIVE_SET_CHANGES_PER_BLOCK }>,
    ) {
        let spacing = deep_tree::<T>(crate::live_sum_tree::LIVE_SET_LEAF_UPDATES_PER_SEAL);
        queue_changes::<T>(l, e, spacing);

        #[extrinsic_call]
        _(RawOrigin::Root);

        assert!(LiveSetChanges::<T>::get().is_empty());
        assert_eq!(crate::pallet::CurrentLiveSetVersion::<T>::get(), Some(2));
    }

    /// PoC-2: `on_initialize`'s live-set work, `B_live` leaves at most, as in
    /// [`advance_live_set_version`] (without the seal). For the record and the runtime's bound
    /// test: the code weighs this work by the storage operations it counts, plus
    /// [`live_tree_item_hashing`] per item written.
    #[benchmark]
    fn process_live_set_changes(
        l: Linear<16, { crate::live_sum_tree::LIVE_SET_LEAF_UPDATES_PER_BLOCK }>,
        e: Linear<0, { crate::live_sum_tree::LIVE_SET_CHANGES_PER_BLOCK }>,
    ) {
        let spacing = deep_tree::<T>(crate::live_sum_tree::LIVE_SET_LEAF_UPDATES_PER_BLOCK);
        queue_changes::<T>(l, e, spacing);

        #[block]
        {
            Pallet::<T>::process_live_set_changes(
                crate::live_sum_tree::LIVE_SET_LEAF_UPDATES_PER_BLOCK,
                crate::live_sum_tree::LIVE_SET_CHANGES_PER_BLOCK,
            );
        }

        assert!(LiveSetChanges::<T>::get().is_empty());
    }

    /// PoC-2: the compute of `n` live-set tree items, without storage: an item of 16 leaf words
    /// decoded, changed, hashed (16 word nodes and 15 parents, the most of any item) and encoded.
    /// Charged per item written in place of the earlier 40 µs estimate.
    #[benchmark]
    fn live_tree_item_hashing(n: Linear<0, 1_024>) {
        let words: [LiveSetWord; LIVE_SET_GROUP] = core::array::from_fn(|i| [i as u8 + 1; 32]);
        let encoded = words.encode();

        #[block]
        {
            for i in 0..n {
                let mut words = <[LiveSetWord; LIVE_SET_GROUP]>::decode(&mut encoded.as_slice())
                    .expect("encoded above; qed");
                words[i as usize % LIVE_SET_GROUP][0] ^= 1;
                let entries: [LiveSetNode; LIVE_SET_GROUP] =
                    core::array::from_fn(|j| live_set_word_node(&words[j]));
                core::hint::black_box((live_set_reduce(&entries), words.encode()));
            }
        }
    }

    /// PoC-2: deleting `d` retired live-set tree items and their records, and finding the version
    /// drained.
    #[benchmark]
    fn prune_live_set_trees(
        d: Linear<1, { crate::live_sum_tree::LIVE_SET_ITEM_DELETIONS_PER_BLOCK }>,
    ) {
        for i in 0..u64::from(d) {
            let key = crate::live_sum_tree::LiveTreeItemKey {
                birth: 1,
                band: 0,
                first_leaf: i * LIVE_SET_GROUP as u64,
            };
            LiveTreeLeafItems::<T>::insert(key, [[1u8; 32]; LIVE_SET_GROUP]);
            LiveTreeRetired::<T>::insert(1, key, ());
        }
        LiveTreePruneCursor::<T>::put(1);

        #[block]
        {
            crate::live_sum_tree::prune::<T>(
                2,
                crate::live_sum_tree::LIVE_SET_ITEM_DELETIONS_PER_BLOCK,
            );
        }

        assert!(LiveTreeRetired::<T>::iter_prefix(1).next().is_none());
    }

    /// PoC-2: one blob test (AIP-6 Section 5.4.3) of a blob of `s` segments on its most expensive
    /// path: the Fenwick query of 24 nodes, the activation rate found at the last of 16 versions,
    /// every segment's counter read (the histogram is at its cap), and a promotion queued. The
    /// Poisson bounds here settle in a term each; their terms are charged by [`poisson_tail`].
    #[benchmark]
    fn test_blob(s: Linear<1, { T::MaxBlobSegments::get() }>) {
        frame_system::Pallet::<T>::set_block_number(bench_block::<T>());
        let id = blob_id(0);
        let segments = insert_blob::<T>(id, 0, s, DataSegmentStatus::Live);
        for segment in &segments {
            // Below the `Recoverable` bound's mean: fails at once
            SegmentTickets::<T>::insert(segment, 1);
        }
        let live_version = FENWICK_SIZE;
        let mut state = ticket_state::<T>(s, Some(live_version));
        // Far above the `Plotted` bounds' means: they pass in one term
        state.tickets = 2_000_000_000;
        state.slot_tickets = 2_000_000_000;
        state.min_segment_tickets = T::TicketParams::get().histogram_cap();
        // Every segment covers enough positions: the `Recoverable` bound is evaluated
        state.covered_segments = s;
        BlobTickets::<T>::insert(id, state);
        insert_live_set_version::<T>(live_version, Default::default(), 1);
        TicketRateAtActivation::<T>::insert(live_version + 15, 0);
        CumulativeTicketRate::<T>::put(ONE);
        TicketWeightTotal::<T>::put(2 * ONE);

        #[block]
        {
            Pallet::<T>::test_blob(id);
        }

        assert_eq!(
            BlobTickets::<T>::get(id).unwrap().promotion,
            Some(DataSegmentStatus::Plotted)
        );
    }

    /// PoC-2: one Poisson tail bound summing `t` terms (at most `MAX_TAIL_TERMS`), on inputs that
    /// settle only after `MAX_TAIL_TERMS` terms.
    #[benchmark]
    fn poisson_tail(t: Linear<1, { poisson::MAX_TAIL_TERMS as u32 }>) {
        let epsilon = fraction_q64(1, 1000);
        let result;

        #[block]
        {
            result = poisson::poisson_tail_at_most_limited(
                K_MAX_TERMS_AT_1E8,
                LAMBDA_1E8,
                epsilon,
                u64::from(t),
            );
        }

        assert_eq!(result, (false, u64::from(t)));
    }

    /// PoC-2: the blob tests of a block at the weight budget, every test with a bound of
    /// `MAX_TAIL_TERMS` terms (`Plotted` blobs whose `Recoverable` bound does not settle). For
    /// the record and the runtime's bound test: the budget plus one test must cover it.
    #[benchmark]
    fn run_blob_tests_at_budget() {
        frame_system::Pallet::<T>::set_block_number(bench_block::<T>());
        let tests = T::TicketParams::get().max_tests_per_block;
        for i in 0..tests {
            let id = blob_id(i);
            let segment = insert_blob::<T>(id, u64::from(i), 1, DataSegmentStatus::Plotted)[0];
            SegmentTickets::<T>::insert(segment, K_MAX_TERMS_AT_1_2E8);
            let mut state = ticket_state::<T>(1, Some(1));
            state.min_segment_tickets = T::TicketParams::get().histogram_cap();
            state.covered_segments = 1;
            BlobTickets::<T>::insert(id, state);
            TicketTestQueue::<T>::insert(u64::from(i), id);
        }
        TicketTestQueueBounds::<T>::put((0, u64::from(tests), u64::from(tests)));
        TicketWeightTotal::<T>::put(200_000_000u128 << 64);
        assert_eq!(
            crate::tickets::is_recoverable(
                &T::TicketParams::get(),
                K_MAX_TERMS_AT_1_2E8,
                200_000_000u128 << 64,
                1
            ),
            (false, poisson::MAX_TAIL_TERMS)
        );

        #[block]
        {
            Pallet::<T>::run_blob_tests(tests);
        }

        let (head, ..) = TicketTestQueueBounds::<T>::get();
        assert!(
            head > 0 && head < u64::from(tests),
            "the budget stops the tests"
        );
    }

    /// PoC-2: promotion of `s` segments of a blob from `Live` to `Recoverable` (two status
    /// changes and a counter deleted each), and the blob's record deleted.
    #[benchmark]
    fn process_promotions(s: Linear<1, { crate::tickets::PROMOTION_SEGMENTS_PER_BLOCK }>) {
        let id = blob_id(0);
        let segments = insert_blob::<T>(id, 0, s, DataSegmentStatus::Live);
        for segment in &segments {
            SegmentTickets::<T>::insert(segment, 1);
            positions_but::<T>(*segment, 0);
        }
        BlobTickets::<T>::insert(id, ticket_state::<T>(s, Some(1)));
        TicketPromotions::<T>::insert(0, (id, DataSegmentStatus::Recoverable, true));
        TicketPromotionBounds::<T>::put((0, 1, 0));

        #[block]
        {
            Pallet::<T>::process_promotions(crate::tickets::PROMOTION_SEGMENTS_PER_BLOCK);
        }

        assert_eq!(
            DataSegments::<T>::get(segments[0]).unwrap().status,
            DataSegmentStatus::Recoverable
        );
        assert!(BlobTickets::<T>::get(id).is_none());
    }

    /// PoC-2: deleting `d` ticket identifiers of an era past the inclusion window.
    #[benchmark]
    fn prune_ticket_ids(d: Linear<1, { crate::tickets::TICKET_ID_DELETIONS_PER_BLOCK }>) {
        for i in 0..d {
            let id = (
                PublicKey::from([1u8; 32]),
                0,
                PieceOffset::from(0),
                Slot::from(u64::from(i)),
            );
            TicketIds::<T>::insert(0, id, ());
        }
        let window = T::TicketParams::get().window_eras;

        #[block]
        {
            Pallet::<T>::prune_ticket_ids(window + 1, window);
        }

        assert_eq!(TicketIdsPrunedTo::<T>::get(), 1);
    }

    /// PoC-2: a ticket era's parameters at its first block, with the plotting-rate window full.
    #[benchmark]
    fn start_ticket_era() {
        fill_plotting_rate_window::<T>();
        let era = 10;
        TicketEras::<T>::insert(
            era - 1,
            TicketEraInfo {
                range: SolutionRange::MAX,
                rate: ONE,
                ticket_slot_share: ONE,
                start_block: 1u32.into(),
                start_slot: Slot::from(1),
            },
        );
        insert_live_set_version::<T>(1, Default::default(), 1_000_000);
        crate::pallet::CurrentLiveSetVersion::<T>::put(1);

        #[block]
        {
            Pallet::<T>::start_ticket_era(era, bench_block::<T>(), Slot::from(600_000));
        }

        assert!(TicketEras::<T>::contains_key(era));
    }

    /// PoC-2: counting a consensus data-slot solution: the Fenwick tree updated at version 1
    /// (24 nodes) and the solution counted as a ticket.
    #[benchmark]
    fn note_data_slot_solution() {
        frame_system::Pallet::<T>::set_block_number(bench_block::<T>());
        let segment = insert_blob::<T>(blob_id(0), 0, 1, DataSegmentStatus::Live)[0];
        BlobTickets::<T>::insert(blob_id(0), ticket_state::<T>(1, Some(1)));
        insert_live_set_version::<T>(1, Default::default(), 1);
        TicketEras::<T>::insert(
            Pallet::<T>::ticket_era_of(bench_block::<T>()),
            TicketEraInfo {
                range: SolutionRange::MAX,
                rate: ONE,
                ticket_slot_share: ONE,
                start_block: 1u32.into(),
                start_slot: Slot::from(1),
            },
        );
        let witness = DataSlotWitness {
            version: 1,
            live_set_len: 1,
            live_set_proof: LiveSetProof::default(),
            data_segment: segment,
        };
        positions_but::<T>(segment, 0);

        #[block]
        {
            Pallet::<T>::note_data_slot_solution(
                PublicKey::from([1u8; 32]),
                0,
                PieceOffset::from(0),
                Slot::from(100),
                &witness,
                0,
            );
        }

        assert_eq!(SegmentTickets::<T>::get(segment), 1);
        assert_eq!(
            BlobTickets::<T>::get(blob_id(0)).unwrap().covered_segments,
            1,
            "the solution completes the segment's positions"
        );
    }

    /// PoC-2: the plotting-rate estimator in `on_finalize` with the block's author and `v` votes
    /// counted, at an era boundary (the era closed into a full window).
    #[benchmark]
    fn plotting_rate_on_finalize(v: Linear<0, 256>) {
        let block_number: BlockNumberFor<T> = T::EraDuration::get() * 1_000u32.into();
        frame_system::Pallet::<T>::set_block_number(block_number);
        fill_plotting_rate_window::<T>();
        let solution = data_slot_solution::<T>(DataSegmentIndex(0));
        frame_system::Pallet::<T>::deposit_log(DigestItem::subspace_pre_digest(&PreDigest::V0 {
            slot: Slot::from(100),
            solution: solution.clone(),
            pot_info: PreDigestPotInfo::V0 {
                proof_of_time: Default::default(),
                future_proof_of_time: Default::default(),
            },
        }));
        CurrentBlockAuthorInfo::<T>::put((
            solution.public_key,
            0,
            PieceOffset::from(0),
            ScalarBytes::default(),
            Slot::from(100),
            Some(solution.reward_address.clone()),
        ));
        let mut voters = BTreeMap::new();
        let mut pending = BTreeMap::new();
        for i in 0..v {
            let key = (
                PublicKey::from([2u8; 32]),
                i as u16,
                PieceOffset::from(0),
                ScalarBytes::default(),
                Slot::from(100),
            );
            voters.insert(
                key,
                (
                    Some(solution.reward_address.clone()),
                    RewardSignature::from([0u8; 64]),
                ),
            );
            pending.insert(key, 1u64);
        }
        CurrentBlockVoters::<T>::put(voters);
        PlottingRatePendingVotes::<T>::put(pending);

        #[block]
        {
            Pallet::<T>::plotting_rate_on_finalize(block_number);
        }

        assert!(PlottingRatePendingVotes::<T>::get().is_empty());
    }

    /// An open blob of `segments` segments, all their commitments added, owned by `who`.
    fn open_complete_blob<T: Config>(
        id: BlobId,
        who: &T::AccountId,
        segments: u32,
        retention: RetentionPredicate,
    ) {
        Blobs::<T>::insert(
            id,
            BlobInfo {
                owner: who.clone(),
                retention,
                object: [0; 32],
                owner_refund: who.clone(),
                segments,
                length: 1,
                availability_stage: 1,
                opened_at: frame_system::Pallet::<T>::block_number(),
                status: BlobStatus::Open,
                segment_commitments: vec![Some(Default::default()); segments as usize],
                data_segments: Vec::new(),
                released: false,
            },
        );
    }

    /// PoC-2: closing a blob of `s` segments (each registered `Pending`) whose `AtHeight`
    /// predicate has already passed, so it is released at once.
    #[benchmark]
    fn close_blob(s: Linear<1, { T::MaxBlobSegments::get() }>) {
        frame_system::Pallet::<T>::set_block_number(bench_block::<T>());
        let who: T::AccountId = account("writer", 0, SEED);
        let id = blob_id(0);
        open_complete_blob::<T>(id, &who, s, RetentionPredicate::AtHeight { height: 1 });

        #[extrinsic_call]
        _(RawOrigin::Signed(who), id);

        assert!(Blobs::<T>::get(id).unwrap().released);
    }

    /// PoC-2: `Live` for a closed blob of `s` `Pending` segments that was released meanwhile:
    /// each segment becomes `Live` and at once `SoftExpired` (two live-set changes and a
    /// hard-expiry entry).
    #[benchmark]
    fn set_blob_live(s: Linear<1, { T::MaxBlobSegments::get() }>) {
        frame_system::Pallet::<T>::set_block_number(bench_block::<T>());
        let id = blob_id(0);
        insert_blob::<T>(id, 0, s, DataSegmentStatus::Pending);
        Blobs::<T>::mutate(id, |blob| blob.as_mut().unwrap().released = true);

        #[extrinsic_call]
        _(RawOrigin::Root, id);

        assert_eq!(
            DataSegments::<T>::get(DataSegmentIndex(0)).unwrap().status,
            DataSegmentStatus::SoftExpired
        );
    }

    /// PoC-2: releasing a blob of `s` `Live` segments: each soft-expires (a live-set change and a
    /// hard-expiry entry) and its ticket counter is deleted.
    #[benchmark]
    fn release_blob(s: Linear<1, { T::MaxBlobSegments::get() }>) {
        frame_system::Pallet::<T>::set_block_number(bench_block::<T>());
        let id = blob_id(0);
        let segments = insert_blob::<T>(id, 0, s, DataSegmentStatus::Live);
        for segment in &segments {
            SegmentTickets::<T>::insert(segment, 1);
            positions_but::<T>(*segment, 0);
        }
        BlobTickets::<T>::insert(id, ticket_state::<T>(s, Some(1)));
        let owner = Blobs::<T>::mutate(id, |blob| {
            let blob = blob.as_mut().unwrap();
            blob.retention = RetentionPredicate::OnRelease {
                source: 0,
                object: [0; 32],
            };
            blob.owner.clone()
        });

        #[extrinsic_call]
        _(RawOrigin::Signed(owner), id);

        assert!(Blobs::<T>::get(id).unwrap().released);
    }

    /// `AtHeight` predicates due at the first of [`crate::data_segments::SOFT_EXPIRY_HEIGHTS_PER_BLOCK`]
    /// heights, the rest empty: `blobs` blobs of `segments` `Live` segments each.
    fn queue_soft_expiry<T: Config>(blobs: u32, segments: u32) {
        let now: u64 = 100_000;
        let first = now + 1 - u64::from(crate::data_segments::SOFT_EXPIRY_HEIGHTS_PER_BLOCK);
        for b in 0..blobs {
            let id = blob_id(b);
            let data_segments = insert_blob::<T>(
                id,
                u64::from(b) * u64::from(segments),
                segments,
                DataSegmentStatus::Live,
            );
            for segment in &data_segments {
                SegmentTickets::<T>::insert(segment, 1);
                positions_but::<T>(*segment, 0);
            }
            BlobTickets::<T>::insert(id, ticket_state::<T>(segments, Some(1)));
            Blobs::<T>::mutate(id, |blob| {
                blob.as_mut().unwrap().retention = RetentionPredicate::AtHeight { height: first }
            });
            crate::pallet::SoftExpiryAt::<T>::insert(first, u64::from(b), id);
        }
        crate::pallet::SoftExpiryCount::<T>::insert(first, u64::from(blobs));
        crate::pallet::SoftExpiryCursor::<T>::put((first, 0));
    }

    /// PoC-2: firing `AtHeight` predicates in `on_initialize` on its largest release: one blob of
    /// `s` segments released whole (no budget), over the most heights.
    #[benchmark]
    fn process_soft_expiry(s: Linear<1, { T::MaxBlobSegments::get() }>) {
        frame_system::Pallet::<T>::set_block_number(bench_block::<T>());
        queue_soft_expiry::<T>(1, s);

        #[block]
        {
            Pallet::<T>::process_soft_expiry(bench_block::<T>());
        }

        assert!(Blobs::<T>::get(blob_id(0)).unwrap().released);
        assert_eq!(
            crate::pallet::SoftExpiryCursor::<T>::get().0,
            100_001,
            "every height visited"
        );
    }

    /// PoC-2: firing `AtHeight` predicates on the most blobs: `b` blobs of 16 segments each
    /// (1,024 segments at the most blobs).
    #[benchmark]
    fn process_soft_expiry_blobs(
        b: Linear<1, { crate::data_segments::SOFT_EXPIRY_BLOBS_PER_BLOCK }>,
    ) {
        frame_system::Pallet::<T>::set_block_number(bench_block::<T>());
        queue_soft_expiry::<T>(b, 16);

        #[block]
        {
            Pallet::<T>::process_soft_expiry(bench_block::<T>());
        }

        assert!(Blobs::<T>::get(blob_id(b - 1)).unwrap().released);
    }

    /// PoC-2: `h` hard expiries in `on_initialize` (each a status change and a live-set change).
    #[benchmark]
    fn process_hard_expiry_queue(h: Linear<1, { crate::data_segments::HARD_EXPIRIES_PER_BLOCK }>) {
        frame_system::Pallet::<T>::set_block_number(bench_block::<T>());
        let segments = insert_blob::<T>(blob_id(0), 0, h, DataSegmentStatus::SoftExpired);
        for (i, segment) in segments.iter().enumerate() {
            crate::pallet::HardExpiryQueue::<T>::insert(
                i as u64,
                (*segment, BlockNumberFor::<T>::zero()),
            );
        }
        crate::pallet::HardExpiryQueueBounds::<T>::put((0, u64::from(h)));
        crate::pallet::HardExpiryAllowance::<T>::put((u64::from(h), bench_block::<T>()));
        crate::pallet::CountingDataSegments::<T>::put(u64::from(h));

        #[block]
        {
            Pallet::<T>::process_hard_expiry_queue(bench_block::<T>(), false);
        }

        assert_eq!(
            crate::pallet::HardExpiryQueueBounds::<T>::get(),
            (u64::from(h), u64::from(h))
        );
    }

    /// PoC-2: the active live-set version at a block, with the most versions read
    /// ([`crate::data_segments::ACTIVE_VERSION_LOOKUP_MAX_READS`]): only version 1 is active and
    /// the current version is the last possible one, so the bisection runs its full depth. Only
    /// the versions the lookup reads are stored (found by running its search in the setup).
    #[benchmark]
    fn active_live_set_version_lookup() {
        let now = bench_block::<T>();
        frame_system::Pallet::<T>::set_block_number(now);
        let current = subspace_core_primitives::sectors::EMPTY_DATA_SLOT_VERSION - 1;
        crate::pallet::CurrentLiveSetVersion::<T>::put(current);
        let store = |version: u32| {
            LiveSetVersions::<T>::insert(
                version,
                LiveSetVersionInfo {
                    root: Default::default(),
                    len: 1,
                    tree: Default::default(),
                    // Only version 1 is active
                    created_at: if version == 1 { Zero::zero() } else { now },
                },
            )
        };
        // The newest versions, then the bisection of the rest, as the lookup does it
        let linear = crate::data_segments::ACTIVE_VERSION_LINEAR_LOOKBACK;
        for version in current + 1 - linear..=current {
            store(version);
        }
        let (mut low, mut high) = (1u32, current - linear);
        while low <= high {
            let middle = low + (high - low) / 2;
            store(middle);
            if middle == 1 {
                low = middle + 1;
            } else {
                high = middle - 1;
            }
        }
        let result;

        #[block]
        {
            result = Pallet::<T>::find_active_live_set_version(now);
        }

        assert_eq!(result.0, Some(1));
        assert!(result.1 + 1 >= crate::data_segments::ACTIVE_VERSION_LOOKUP_MAX_READS);
    }

    // Create a dummy segment header
    fn create_segment_header(segment_index: SegmentIndex) -> SegmentHeader {
        SegmentHeader::V0 {
            segment_index,
            segment_commitment: subspace_core_primitives::segments::SegmentCommitment::default(),
            prev_segment_header_hash: Blake3Hash::default(),
            last_archived_block: LastArchivedBlock {
                number: 0,
                archived_progress: ArchivedBlockProgress::Complete,
            },
        }
    }

    impl_benchmark_test_suite!(
        Pallet,
        crate::mock::new_test_ext(crate::mock::allow_all_pot_extension()),
        crate::mock::Test
    );
}
