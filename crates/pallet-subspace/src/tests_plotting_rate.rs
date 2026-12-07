//! PoC-2: the plotting-rate estimator `R̂` (AIP-6 Section 6) driven through blocks and votes.

use crate::mock::{
    INITIAL_SOLUTION_RANGE, SLOT_PROBABILITY, Subspace, System, Test, allow_all_pot_extension,
    make_pre_digest, new_test_ext,
};
use crate::plotting_rate::{BLOCKS_PER_DAY, K_R, pieces_from_solution_range};
use crate::{Config, pallet};
use frame_support::traits::{Get, Hooks};
use schnorrkel::Keypair;
use sp_consensus_slots::Slot;
use sp_consensus_subspace::{SignedVote, Vote};
use std::num::NonZeroU64;
use subspace_core_primitives::PublicKey;
use subspace_core_primitives::pieces::PieceOffset;
use subspace_core_primitives::segments::{HistorySize, SegmentCommitment, SegmentIndex};
use subspace_core_primitives::solutions::{RewardSignature, Solution};

fn solution(keypair: &Keypair, sector_index: u16, history_size: u64) -> Solution<u64> {
    Solution {
        public_key: PublicKey::from(keypair.public.to_bytes()),
        reward_address: 1,
        sector_index,
        history_size: HistorySize::new(NonZeroU64::new(history_size).unwrap()),
        piece_offset: PieceOffset::default(),
        record_commitment: Default::default(),
        record_witness: Default::default(),
        chunk: Default::default(),
        chunk_witness: Default::default(),
        proof_of_space: Default::default(),
        data_slot: None,
    }
}

/// Finalizes the current block and starts block `n` (slot `n`), authored with a solution from a
/// sector plotted at `history_size`.
fn start_block(keypair: &Keypair, n: u64, history_size: u64) {
    // Block 0 (genesis) is never finalized on a real chain
    if System::block_number() > 0 {
        <Subspace as Hooks<u64>>::on_finalize(System::block_number());
    }
    let parent_hash = if System::block_number() > 1 {
        System::finalize().hash()
    } else {
        System::parent_hash()
    };
    let pre_digest = make_pre_digest(Slot::from(n), solution(keypair, 0, history_size));
    System::reset_events();
    System::set_block_number(n - 1);
    System::initialize(&n, &parent_hash, &pre_digest);
    <Subspace as Hooks<u64>>::on_initialize(n);
}

/// Includes a vote from sector `sector_index` plotted at `history_size`, in the current block.
/// `revoked` stands for a vote whose reward an equivocation revoked.
fn vote(keypair: &Keypair, sector_index: u16, history_size: u64, revoked: bool) {
    let block = System::block_number();
    let solution = solution(keypair, sector_index, history_size);
    let slot = Slot::from(block);
    let key = (
        solution.public_key,
        solution.sector_index,
        solution.piece_offset,
        solution.chunk,
        slot,
    );
    let signature = RewardSignature::from([0; RewardSignature::SIZE]);
    pallet::CurrentBlockVoters::<Test>::mutate(|voters| {
        voters
            .get_or_insert_default()
            .insert(key, ((!revoked).then_some(1), signature));
    });
    Subspace::do_vote(SignedVote {
        vote: Vote::V0 {
            height: block,
            parent_hash: System::parent_hash(),
            slot,
            solution,
            proof_of_time: Default::default(),
            future_proof_of_time: Default::default(),
        },
        signature,
    })
    .unwrap();
}

/// Sets the chain's archived history to `segments` segments.
fn archive_to(segments: u64) {
    for index in pallet::SegmentCommitment::<Test>::count() as u64..segments {
        pallet::SegmentCommitment::<Test>::insert(
            SegmentIndex::from(index),
            SegmentCommitment::default(),
        );
    }
    assert_eq!(Subspace::history_size().get(), segments.max(1));
}

/// Sectors implied by the mock's (fixed) solution range.
fn sectors() -> f64 {
    pieces_from_solution_range(INITIAL_SOLUTION_RANGE, SLOT_PROBABILITY) as f64
        / f64::from(<<Test as Config>::MaxPiecesInSector as Get<u16>>::get())
}

#[test]
fn estimate_from_blocks_and_votes() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let era = u64::from(<Test as Config>::EraDuration::get());
        // History starts at 2 segments and grows one every 2 blocks; blocks come from sectors
        // plotted at the previous segment (new space), each block carries 2 honest votes from old
        // space (history size 1, below the window's h0) and one revoked vote that must not count
        // Direct computation: (block, history_size) of every counted solution
        let mut counted = Vec::new();
        let mut history_at = Vec::new(); // (block, chain history size at finalization)
        let eras = u64::from(K_R);
        for n in 1..=era * eras {
            start_block(&keypair, n, 2 + (n.saturating_sub(2)) / 2);
            archive_to(2 + n / 2);
            history_at.push((n, Subspace::history_size().get()));
            counted.push((n, 2 + (n.saturating_sub(2)) / 2));
            vote(&keypair, 1, 1, false);
            vote(&keypair, 2, 1, false);
            counted.push((n, 1));
            counted.push((n, 1));
            vote(&keypair, 3, 2 + n / 2, true);
            // No estimate until the window holds K_R complete eras: the block that closes the
            // last one is not finalized yet
            assert_eq!(Subspace::plotting_rate_estimate(), None);
        }
        // Finalize the last block: K_R complete eras
        <Subspace as Hooks<u64>>::on_finalize(era * eras);
        let window = pallet::PlottingRateWindow::<Test>::get();
        assert_eq!(window.eras.len(), K_R as usize);
        assert!(pallet::PlottingRatePendingVotes::<Test>::get().is_empty());

        // The window starts at block 1 with the history size at block 1, reached at block 1
        let oldest = &window.eras[0];
        assert_eq!(oldest.start, 1);
        let (h0, a0) = (history_at[0].1, 1u64);
        assert_eq!(h0, 2);
        assert_eq!((oldest.h0, oldest.a0), (h0, a0));
        // The second era's anchor: history at its start, dated to when it was reached
        let second = &window.eras[1];
        assert_eq!(second.start, era + 1);
        assert_eq!(second.h0, 2 + era / 2);
        assert_eq!(second.a0, era - era % 2);

        let n = counted.iter().filter(|(_, h)| *h >= h0).count();
        // Only the blocks' solutions are new
        assert_eq!(n as u64, era * eras);
        let n = n as f64;
        let d: f64 = counted
            .iter()
            .map(|(t, _)| (t - a0) as f64 / sectors())
            .sum();
        let expected = n / d * BLOCKS_PER_DAY as f64;
        let estimate = Subspace::plotting_rate_estimate().unwrap() as f64;
        // Rounded down to whole sectors a day
        assert!(
            (0.0..1.0).contains(&(expected - estimate)),
            "{estimate} {expected}"
        );
        assert!(estimate > 0.0);
    });
}

#[test]
fn none_until_window_is_full_and_window_rolls() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let era = u64::from(<Test as Config>::EraDuration::get());
        let full = era * u64::from(K_R);
        // All solutions from sectors plotted at the current history (every sector is new):
        // R̂ = N / Σ τ_i / S_i is then of order S per window length, and positive. Until the
        // window holds K_R complete eras there is no estimate, though eras are complete.
        for n in 1..=full {
            start_block(&keypair, n, 1);
            assert_eq!(Subspace::plotting_rate_estimate(), None, "block {n}");
        }
        assert_eq!(
            pallet::PlottingRateWindow::<Test>::get().eras.len(),
            K_R as usize - 1
        );
        start_block(&keypair, full + 1, 1);
        let first = Subspace::plotting_rate_estimate().expect("K_R complete eras");
        // M = full solutions at τ = 0, 1, ..., M − 1 blocks, all new: R̂ = 2 S / (M − 1) per block
        let expected = 2.0 * sectors() / (full - 1) as f64 * BLOCKS_PER_DAY as f64;
        assert!(
            (first as f64 / expected - 1.0).abs() < 1e-6,
            "{first} {expected}"
        );

        // Stays fixed within an era
        start_block(&keypair, full + 2, 1);
        assert_eq!(Subspace::plotting_rate_estimate(), Some(first));

        // Rolls after K_R eras
        let total = era * (u64::from(K_R) + 3);
        for n in full + 3..=total + 1 {
            start_block(&keypair, n, 1);
        }
        let window = pallet::PlottingRateWindow::<Test>::get();
        assert_eq!(window.eras.len(), K_R as usize);
        assert_eq!(window.eras[0].start, era * 3 + 1);
        assert!(Subspace::plotting_rate_estimate().unwrap() > 0);
    });
}

/// Review: the space estimate `S_i` is the one at each solution, so a solution range that varies
/// across eras weighs each era's solutions by its own `S`: `R̂ = N / Σ τ_i / S_i`, not `N S / Σ τ_i`
/// at any single `S`.
#[test]
fn estimate_with_solution_range_varying_across_eras() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let era = u64::from(<Test as Config>::EraDuration::get());
        let full = era * u64::from(K_R);
        let pieces_in_sector = f64::from(<<Test as Config>::MaxPiecesInSector as Get<u16>>::get());
        // Era e's solution range: the mock's, times 1, 2 or 3 (S falls as the range widens)
        let range_of = |block: u64| INITIAL_SOLUTION_RANGE * (1 + (block - 1) / era % 3);
        let sectors_of = |block: u64| {
            pieces_from_solution_range(range_of(block), SLOT_PROBABILITY) as f64 / pieces_in_sector
        };
        // Every solution new (history size 1 = h0, reached at block 1): τ_i = t_i − 1
        for n in 1..=full + 1 {
            start_block(&keypair, n, 1);
            // Counted in this block's `on_finalize`, at the range set after `on_initialize`
            pallet::SolutionRanges::<Test>::mutate(|ranges| ranges.current = range_of(n));
        }
        let estimate = Subspace::plotting_rate_estimate().expect("K_R complete eras") as f64;
        let d: f64 = (1..=full).map(|t| (t - 1) as f64 / sectors_of(t)).sum();
        let expected = full as f64 / d * BLOCKS_PER_DAY as f64;
        // Rounded down to whole sectors a day
        assert!(
            (0.0..1.0).contains(&(expected - estimate)),
            "{estimate} {expected}"
        );
        // Differs from any single era's S
        for era_index in 0..3 {
            let s = sectors_of(1 + era_index * era);
            let single = full as f64 * s / (1..=full).map(|t| (t - 1) as f64).sum::<f64>()
                * BLOCKS_PER_DAY as f64;
            assert!(
                (estimate / single - 1.0).abs() > 0.01,
                "{estimate} {single}"
            );
        }
    });
}
