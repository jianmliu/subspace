//! PoC-2: the plotting-rate estimator `R̂` of AIP-6 Section 6 ("Measuring the plotting rate").
//!
//! Over a window of the last [`K_R`] complete eras:
//!
//! ```text
//! h0   = the history size at the window's start; a0 = the block at which history size h0 was reached
//! N    = solutions (blocks and votes) in the window whose history_size ≥ h0
//! τ_i  = blocks from a0 to solution i;  S_i = sectors implied by the solution range at solution i
//! R̂    = N / Σ_i (τ_i / S_i), summed over all solutions in the window   (sectors per block)
//! ```
//!
//! reported in sectors per day of [`BLOCKS_PER_DAY`] blocks.
//!
//! # Running sums
//!
//! `τ_i = (t_i − start_e) + (start_e − a0)` for a solution in era `e` that starts at block
//! `start_e`, so each era keeps two sums, `Σ (t_i − start_e) · u_i` and `Σ u_i`, with
//! `u_i = 2^64 / S_i` in fixed point. The window's denominator is
//! `Σ_e [Σ (t_i − start_e) · u_i + (start_e − a0) · Σ u_i]`, whatever era the window starts at.
//!
//! `N` depends on the window's `h0`, which differs per starting era. Each complete era keeps
//! `count_new`: the solutions from its start through the newest complete era whose
//! `history_size` is at least its own `h0`. While an era runs, the solutions are counted against
//! every complete era's `h0` (at most [`K_R`] comparisons per solution), and the counts are added
//! when the era closes.
//!
//! # Fixed point and overflow bound
//!
//! `u_i = 2^64 · pieces_in_sector / pieces_i`, with the space clamped to at least one sector, so
//! `u_i ≤ 2^64`. Worst case, with saturating arithmetic as a backstop:
//! - solutions per window `M ≤ 2^27` (48 eras × 2,016 blocks × 1,024 votes a block, far above
//!   what fits in a block), `τ ≤ 2^32` blocks, so the denominator is at most
//!   `2^64 · 2^27 · 2^32 = 2^123 < 2^128`;
//! - the numerator `N · 2^64 · 14,400 ≤ 2^27 · 2^64 · 2^14 = 2^105`.
//!
//! At mainnet scale (`S ≈ 10^9` sectors, so `u ≈ 1.8 · 10^10`; `M ≈ 10^6`; `τ ≤ 10^6` blocks) the
//! denominator is about `1.8 · 10^22`, sixteen orders of magnitude from overflow, and `u` keeps
//! a relative precision of about `10^-10`.
//!
//! # When an estimate exists
//!
//! The window covers only complete eras, so `R̂` stays fixed within an era (the quota of AIP-6
//! Section 6 is set per era). [`PlottingRateWindow::estimate`] returns `Some` only once the window
//! holds the full [`K_R`] complete eras, and `None` before that or when the denominator is zero;
//! users fall back to their floors meanwhile (the ticket range `r_t` to its floor).
//!
//! A shorter window is biased on a young chain: the space plotted at genesis (or before the
//! estimator started) has `history_size ≥ h0` and reads as freshly plotted, so over `a` blocks
//! `R̂ ≈ S / a` falls as 1/age. On the development chain it read about 1,500 sectors a day after
//! one era and 75 after 20, and `r_t` followed it. Waiting for the full window spreads the genesis
//! space over `K_R` eras (the first full window still reads it, at `S_0 / (K_R` eras`)`), and from
//! the next era on the window starts after genesis, whose sectors then fall below `h0`.
//!
//! The first era after the estimator starts (genesis, or the runtime upgrade that adds it) may be
//! partial; it starts at the first block finalized with the estimator.
//!
//! # Equivocation
//!
//! Solutions are counted in `on_finalize`, in the same place and under the same rule as the data-
//! slot hits for `Plotted`: the block's own solution only if the author's reward was not revoked,
//! and each vote once per solution only if the voter's reward was not revoked.

use crate::pallet::{
    CurrentBlockAuthorInfo, CurrentBlockVoters, PlottingRateEra, PlottingRatePendingVotes,
    PlottingRateWindow as PlottingRateWindowStorage, SolutionRanges,
};
use crate::weights::WeightInfo as _;
use crate::{Config, Pallet};
#[cfg(not(feature = "std"))]
use alloc::vec::Vec;
use frame_support::traits::Get;
use frame_system::pallet_prelude::BlockNumberFor;
use parity_scale_codec::{Decode, Encode, MaxEncodedLen};
use scale_info::TypeInfo;
use sp_consensus_slots::Slot;
use sp_consensus_subspace::digests::CompatibleDigestItem;
use sp_runtime::traits::{ConstU32, UniqueSaturatedInto};
use sp_runtime::{BoundedVec, Weight};
use subspace_core_primitives::solutions::{Solution, SolutionRange, solution_range_to_pieces};

/// `K_R`: complete eras in the window.
pub const K_R: u32 = 48;

/// Blocks in a day, the unit of [`PlottingRateWindow::estimate`].
pub const BLOCKS_PER_DAY: u64 = 14_400;

/// Fractional bits of the per-solution weight `u_i = 2^FRAC_BITS / S_i`.
pub const FRAC_BITS: u32 = 64;

/// Pieces implied by a solution range (the inverse of `pieces_to_solution_range`), at least one.
pub fn pieces_from_solution_range(
    solution_range: SolutionRange,
    slot_probability: (u64, u64),
) -> u64 {
    solution_range_to_pieces(solution_range.max(1), slot_probability).max(1)
}

/// `u = 2^64 / S` with `S = pieces / pieces_in_sector` clamped to at least one sector.
pub fn sector_weight(pieces: u64, pieces_in_sector: u16) -> u128 {
    let pieces_in_sector = u64::from(pieces_in_sector.max(1));
    (u128::from(pieces_in_sector) << FRAC_BITS) / u128::from(pieces.max(pieces_in_sector))
}

/// Running sums of one era.
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode, TypeInfo, MaxEncodedLen)]
pub struct EraSums {
    /// First block of the era.
    pub start: u64,
    /// History size (segments) at the era's start.
    pub h0: u64,
    /// Block at which history size `h0` was reached.
    pub a0: u64,
    /// `Σ (t_i − start) · u_i` over the era's solutions.
    pub weighted_offset: u128,
    /// `Σ u_i` over the era's solutions.
    pub weight: u128,
    /// While the era runs: its solutions with `history_size ≥ h0`. Once complete: the solutions
    /// from its start through the newest complete era with `history_size ≥ h0`.
    pub count_new: u64,
}

/// The complete eras of the window, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode, TypeInfo, MaxEncodedLen)]
pub struct PlottingRateWindow {
    pub eras: BoundedVec<EraSums, ConstU32<K_R>>,
}

/// The era being accumulated.
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode, TypeInfo, MaxEncodedLen)]
pub struct EraAccumulator {
    /// This era's sums.
    pub era: EraSums,
    /// For each complete era of the window (same order): its `h0`, and this era's solutions
    /// with `history_size` at least that.
    pub counts: BoundedVec<(u64, u64), ConstU32<K_R>>,
    /// The latest history size seen, and the block at which it was first seen.
    pub history: (u64, u64),
}

impl EraAccumulator {
    /// A new era starting at `start`, with the history size `history.0` first seen at
    /// `history.1`, after the complete eras of `window`.
    pub fn new(start: u64, history: (u64, u64), window: &PlottingRateWindow) -> Self {
        let counts = window
            .eras
            .iter()
            .map(|era| (era.h0, 0))
            .collect::<Vec<_>>()
            .try_into()
            .expect("Same length as the window's eras; qed");
        Self {
            era: EraSums {
                start,
                h0: history.0,
                a0: history.1,
                ..EraSums::default()
            },
            counts,
            history,
        }
    }

    /// Notes the chain's history size at `block`; a new value is dated to that block.
    pub fn note_history(&mut self, history_size: u64, block: u64) {
        if history_size != self.history.0 {
            self.history = (history_size, block);
        }
    }

    /// Counts one solution included at `block` from a sector plotted at `history_size`, with
    /// weight `u = 2^64 / S` (see [`sector_weight`]).
    pub fn note_solution(&mut self, block: u64, history_size: u64, weight: u128) {
        let era = &mut self.era;
        let offset = u128::from(block.saturating_sub(era.start));
        era.weighted_offset = era
            .weighted_offset
            .saturating_add(offset.saturating_mul(weight));
        era.weight = era.weight.saturating_add(weight);
        if history_size >= era.h0 {
            era.count_new = era.count_new.saturating_add(1);
        }
        for (h0, count) in self.counts.iter_mut() {
            if history_size >= *h0 {
                *count = count.saturating_add(1);
            }
        }
    }

    /// Closes this era into `window`, dropping eras beyond [`K_R`], and returns the next era,
    /// which starts at `next_start` with the latest history size.
    pub fn close(self, window: &mut PlottingRateWindow, next_start: u64) -> Self {
        for (era, (_h0, count)) in window.eras.iter_mut().zip(self.counts.iter()) {
            era.count_new = era.count_new.saturating_add(*count);
        }
        if window.eras.is_full() {
            window.eras.remove(0);
        }
        window
            .eras
            .try_push(self.era)
            .expect("One slot free after removal; qed");
        Self::new(next_start, self.history, window)
    }
}

impl PlottingRateWindow {
    /// `R̂` in sectors per day of [`BLOCKS_PER_DAY`] blocks, over the window of [`K_R`] complete
    /// eras. `None` until the window holds `K_R` complete eras, or when `Σ τ_i / S_i` is zero.
    pub fn estimate(&self) -> Option<u64> {
        if !self.eras.is_full() {
            return None;
        }
        self.rate()
    }

    /// `N / Σ τ_i / S_i` in sectors per day over however many complete eras the window holds.
    /// `None` without a complete era or when `Σ τ_i / S_i` is zero.
    fn rate(&self) -> Option<u64> {
        let oldest = self.eras.first()?;
        let denominator = self.eras.iter().fold(0u128, |sum, era| {
            let lead = u128::from(era.start.saturating_sub(oldest.a0));
            sum.saturating_add(era.weighted_offset)
                .saturating_add(lead.saturating_mul(era.weight))
        });
        if denominator == 0 {
            return None;
        }
        let numerator =
            (u128::from(oldest.count_new) << FRAC_BITS).saturating_mul(u128::from(BLOCKS_PER_DAY));
        Some(u64::try_from(numerator / denominator).unwrap_or(u64::MAX))
    }
}

impl<T: Config> Pallet<T> {
    /// Weight of the estimator's per-block work in `on_finalize`, charged in `on_initialize`: the
    /// benchmark `plotting_rate_on_finalize` without votes, which counts the block's author and
    /// closes an era into a full window (the most work of any block). Each vote's share is
    /// charged with the vote ([`Self::plotting_rate_vote_weight`]).
    pub(crate) fn plotting_rate_weight() -> Weight {
        T::WeightInfo::plotting_rate_on_finalize(0)
    }

    /// Weight of counting one vote in `on_finalize`, charged with the vote: the per-vote part of
    /// the benchmark `plotting_rate_on_finalize`.
    pub fn plotting_rate_vote_weight() -> Weight {
        T::WeightInfo::plotting_rate_on_finalize(1)
            .saturating_sub(T::WeightInfo::plotting_rate_on_finalize(0))
    }

    /// Notes a vote's solution, counted in `on_finalize` if its reward is not revoked. Re-signed
    /// copies of one solution share a key, so a solution counts once.
    pub(crate) fn note_plotting_rate_vote(solution: &Solution<T::AccountId>, slot: Slot) {
        let key = (
            solution.public_key,
            solution.sector_index,
            solution.piece_offset,
            solution.chunk,
            slot,
        );
        let history_size = solution.history_size.get();
        PlottingRatePendingVotes::<T>::mutate(|votes| {
            votes.insert(key, history_size);
        });
    }

    /// Counts this block's solutions, and closes the era at an era boundary.
    pub(crate) fn plotting_rate_on_finalize(block_number: BlockNumberFor<T>) {
        let block: u64 = block_number.unique_saturated_into();
        let history_size = Self::history_size().get();
        let mut accumulator = PlottingRateEra::<T>::get().unwrap_or_else(|| {
            EraAccumulator::new(
                block,
                (history_size, block),
                &PlottingRateWindowStorage::<T>::get(),
            )
        });
        accumulator.note_history(history_size, block);

        // One space estimate for all of the block's solutions: the block solution range
        // (votes' range is a multiple of it, and the space it implies is the same)
        let pieces = pieces_from_solution_range(
            SolutionRanges::<T>::get().current,
            T::SlotProbability::get(),
        );
        let weight = sector_weight(pieces, T::MaxPiecesInSector::get());

        if CurrentBlockAuthorInfo::<T>::get()
            .is_some_and(|(.., reward_address)| reward_address.is_some())
            && let Some(pre_digest) = frame_system::Pallet::<T>::digest()
                .logs
                .iter()
                .find_map(|s| s.as_subspace_pre_digest::<T::AccountId>())
        {
            accumulator.note_solution(block, pre_digest.solution().history_size.get(), weight);
        }
        let voters = CurrentBlockVoters::<T>::get().unwrap_or_default();
        for (key, vote_history_size) in PlottingRatePendingVotes::<T>::take() {
            if voters
                .get(&key)
                .is_some_and(|(reward_address, _signature)| reward_address.is_some())
            {
                accumulator.note_solution(block, vote_history_size, weight);
            }
        }

        if Self::should_era_change(block_number) {
            PlottingRateWindowStorage::<T>::mutate(|window| {
                accumulator = core::mem::take(&mut accumulator).close(window, block + 1);
            });
        }
        PlottingRateEra::<T>::put(accumulator);
    }

    /// `R̂` in sectors per day (14,400 blocks), see [`PlottingRateWindow::estimate`].
    pub(crate) fn do_plotting_rate_estimate() -> Option<u64> {
        PlottingRateWindowStorage::<T>::get().estimate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic generator (SplitMix64), no dependency.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
        fn below(&mut self, n: u64) -> u64 {
            ((u128::from(self.next()) * u128::from(n)) >> 64) as u64
        }
    }

    const PIECES_IN_SECTOR: u16 = 1000;

    /// Simulates a chain: `s0` sectors at block 0, `rate_per_block` more each block (whole
    /// sectors, fractional rates accumulate), `solutions_per_block` solutions uniform over
    /// sectors, history growing one segment every `segment_every` blocks, eras of `era` blocks.
    /// Returns the window after `blocks` blocks.
    fn simulate(
        s0: u64,
        rate_per_block: f64,
        solutions_per_block: u64,
        segment_every: u64,
        era: u64,
        blocks: u64,
        seed: u64,
    ) -> PlottingRateWindow {
        let mut rng = Rng(seed);
        // history size each sector was plotted at; sectors before block 0 at history 1
        let mut sectors: Vec<u64> = vec![1; s0 as usize];
        let mut window = PlottingRateWindow::default();
        let mut acc = EraAccumulator::new(1, (1, 0), &window);
        let mut plotted = 0.0f64;
        for block in 1..=blocks {
            let history = 1 + block / segment_every;
            acc.note_history(history, block);
            plotted += rate_per_block;
            while plotted >= 1.0 {
                sectors.push(history);
                plotted -= 1.0;
            }
            let weight = sector_weight(
                sectors.len() as u64 * u64::from(PIECES_IN_SECTOR),
                PIECES_IN_SECTOR,
            );
            for _ in 0..solutions_per_block {
                let sector = sectors[rng.below(sectors.len() as u64) as usize];
                acc.note_solution(block, sector, weight);
            }
            if block % era == 0 {
                acc = acc.close(&mut window, block + 1);
            }
        }
        window
    }

    fn assert_close(estimate: u64, truth: f64, tolerance: f64) {
        let ratio = estimate as f64 / truth;
        assert!(
            (1.0 - tolerance..=1.0 + tolerance).contains(&ratio),
            "estimate {estimate}, truth {truth}, ratio {ratio}"
        );
    }

    #[test]
    fn steady_rate_is_recovered() {
        // 2 sectors a block on 20,000 sectors, 10 solutions a block, a segment every 150
        // blocks, eras of 100 blocks: the window holds 48 eras (4,800 blocks, 48,000 solutions)
        let window = simulate(20_000, 2.0, 10, 150, 100, 6_000, 1);
        assert_eq!(window.eras.len(), K_R as usize);
        assert_close(
            window.estimate().unwrap(),
            2.0 * BLOCKS_PER_DAY as f64,
            0.05,
        );

        // A slower rate on a larger space, segments rarer than eras
        let window = simulate(200_000, 0.5, 10, 700, 100, 7_000, 2);
        assert_close(
            window.estimate().unwrap(),
            0.5 * BLOCKS_PER_DAY as f64,
            0.10,
        );
    }

    #[test]
    fn young_chain_reads_genesis_space_as_new_until_the_window_is_full() {
        // A dev chain: 1,000 sectors plotted at genesis, then 0.01 a block. Over a short window
        // the genesis space reads as fresh (R̂ ∝ 1/age, many times the truth); the estimate waits
        // for K_R eras.
        let truth = 0.01 * BLOCKS_PER_DAY as f64;
        let window = simulate(1_000, 0.01, 10, 50, 100, 300, 3);
        assert_eq!(window.estimate(), None);
        assert!(window.rate().unwrap() as f64 > 10.0 * truth);
        let early = window.rate().unwrap();
        // The first full window still includes genesis, spread over K_R eras
        let window = simulate(1_000, 0.01, 10, 50, 100, 100 * u64::from(K_R), 3);
        let first = window.estimate().unwrap();
        assert!(first * 10 < early, "{first} {early}");
        // Once the window starts after genesis, the genesis sectors are below h0
        let window = simulate(1_000, 0.01, 10, 50, 100, 100 * (u64::from(K_R) + 2), 3);
        assert_close(window.estimate().unwrap(), truth, 0.5);
    }

    #[test]
    fn matches_direct_formula() {
        // The running sums give exactly R̂ = N / Σ τ_i / S_i computed directly over the window
        let mut window = PlottingRateWindow::default();
        let mut acc = EraAccumulator::new(1, (1, 0), &window);
        let mut solutions = Vec::new(); // (block, history_size, pieces)
        let mut rng = Rng(7);
        for block in 1..=60u64 {
            acc.note_history(1 + block / 7, block);
            for _ in 0..3 {
                let hs = 1 + rng.below(1 + block / 7);
                let pieces = 5_000 + rng.below(5_000);
                acc.note_solution(block, hs, sector_weight(pieces, PIECES_IN_SECTOR));
                solutions.push((block, hs, pieces));
            }
            if block % 10 == 0 {
                acc = acc.close(&mut window, block + 1);
            }
        }
        // 6 complete eras; window starts at block 1 with h0 = 1, a0 = 0
        let oldest = window.eras[0].clone();
        assert_eq!((oldest.start, oldest.h0, oldest.a0), (1, 1, 0));
        let n = solutions.iter().filter(|s| s.1 >= oldest.h0).count() as f64;
        let d: f64 = solutions
            .iter()
            .map(|&(t, _, p)| (t - oldest.a0) as f64 * f64::from(PIECES_IN_SECTOR) / p as f64)
            .sum();
        let truth = n / d * BLOCKS_PER_DAY as f64;
        // The rate is rounded down to whole sectors a day; no estimate before K_R eras
        assert!((truth - window.rate().unwrap() as f64).abs() < 1.0);
        assert_eq!(window.estimate(), None);

        // A later era's anchor: h0 and a0 come from when that history size was reached
        let era3 = &window.eras[3];
        assert_eq!(era3.start, 31);
        assert_eq!(era3.h0, 1 + 30 / 7);
        assert_eq!(era3.a0, 28);
    }

    #[test]
    fn window_rolls_after_k_r_eras() {
        let mut window = PlottingRateWindow::default();
        let mut acc = EraAccumulator::new(1, (1, 0), &window);
        for era in 0..(u64::from(K_R) + 5) {
            for block in era * 10 + 1..=era * 10 + 10 {
                acc.note_history(1 + block / 10, block);
                acc.note_solution(block, 1 + block / 10, 1 << 40);
            }
            acc = acc.close(&mut window, era * 10 + 11);
            assert_eq!(window.eras.len(), (era as usize + 1).min(K_R as usize));
            assert_eq!(acc.counts.len(), window.eras.len());
            // An estimate only once the window is full
            assert_eq!(
                window.estimate().is_some(),
                era + 1 >= u64::from(K_R),
                "era {era}"
            );
        }
        // The oldest kept era is the sixth; its count covers itself and all later complete eras
        let oldest = &window.eras[0];
        assert_eq!(oldest.start, 51);
        // h0 at era start 51 is 1 + 50/10 = 6; all solutions from block 51 on have history ≥ 6
        assert_eq!(oldest.h0, 6);
        assert_eq!(oldest.a0, 50);
        assert_eq!(oldest.count_new, u64::from(K_R) * 10);
        // The newest era counts only itself
        assert_eq!(window.eras.last().unwrap().count_new, 10);
        assert!(window.estimate().is_some());
    }

    #[test]
    fn empty_and_zero_cases() {
        // No complete era
        let window = PlottingRateWindow::default();
        assert_eq!(window.estimate(), None);
        let acc = EraAccumulator::new(1, (1, 0), &window);
        assert_eq!(window.estimate(), None);

        // A complete era without solutions: zero denominator
        let mut window = PlottingRateWindow::default();
        let _ = acc.clone().close(&mut window, 11);
        assert_eq!(window.rate(), None);

        // Solutions all at τ = 0 (a0 = start = block of the solutions): zero denominator
        let mut window = PlottingRateWindow::default();
        let mut acc = EraAccumulator::new(5, (1, 5), &window);
        acc.note_solution(5, 1, 1 << 30);
        let _ = acc.close(&mut window, 6);
        assert_eq!(window.rate(), None);

        // Only old sectors: N = 0, so R̂ = 0, but no estimate from one era
        let mut window = PlottingRateWindow::default();
        let mut acc = EraAccumulator::new(1, (3, 0), &window);
        for block in 1..=10 {
            acc.note_solution(block, 2, 1 << 30);
        }
        let _ = acc.close(&mut window, 11);
        assert_eq!(window.rate(), Some(0));
        assert_eq!(window.estimate(), None);

        // A full window without solutions: still a zero denominator
        let mut window = PlottingRateWindow::default();
        let mut acc = EraAccumulator::new(1, (1, 0), &window);
        for era in 0..u64::from(K_R) {
            acc = acc.close(&mut window, era * 10 + 11);
        }
        assert!(window.eras.is_full());
        assert_eq!(window.estimate(), None);

        // Degenerate solution ranges and sector sizes do not panic
        assert_eq!(sector_weight(0, 0), 1 << 64);
        assert_eq!(sector_weight(1, 1000), 1 << 64);
        assert_eq!(
            pieces_from_solution_range(0, (1, 6)),
            solution_range_to_pieces(1, (1, 6))
        );
        assert_eq!(pieces_from_solution_range(u64::MAX, (1, 6)), 1);
    }

    #[test]
    fn fixed_point_bounds() {
        // Worst case of the module docs: u = 2^64 (one sector), 2^27 solutions in the window at
        // τ up to 2^32 blocks. Modelled as one era per (offset, count) bucket to keep it fast:
        // sums are linear, so adding the weight 2^27 times equals one note with weight 2^91.
        let mut window = PlottingRateWindow::default();
        let mut acc = EraAccumulator::new(0, (1, 0), &window);
        let u: u128 = 1 << 64;
        let m: u128 = 1 << 27;
        let tau: u64 = u32::MAX.into();
        acc.note_solution(tau, 1, u * m);
        acc.era.count_new = m as u64;
        let _ = acc.close(&mut window, tau + 1);
        let era = &window.eras[0];
        assert!(
            era.weighted_offset < u128::MAX,
            "no saturation at the bound"
        );
        assert_eq!(era.weighted_offset, u * m * u128::from(tau));
        // R̂ = M / (M τ / 1 sector) = 1/τ per block, i.e. 14,400 / τ ≈ 0 per day
        assert_eq!(window.rate(), Some(0));

        // Mainnet scale: 10^9 sectors, about 10^6 solutions in the window, half of them from
        // sectors plotted after a0, τ up to 10^5 blocks
        let pieces = 1_000_000_000u64 * u64::from(PIECES_IN_SECTOR);
        let w = sector_weight(pieces, PIECES_IN_SECTOR);
        assert!(w > 1 << 33, "precision kept: {w}");
        let mut window = PlottingRateWindow::default();
        let mut acc = EraAccumulator::new(1, (2, 0), &window);
        for block in (1..=100_000u64).step_by(100) {
            // 1,000 solutions per sampled block: 10^6 in all
            for i in 0..1_000u64 {
                acc.note_solution(block, 1 + i % 2, w);
            }
        }
        let _ = acc.close(&mut window, 100_001);
        // N = 5 × 10^5; Σ τ/S = 1,000 × Σ_block block / 10^9
        let n = 500_000f64;
        let d: f64 = (1..=100_000u64)
            .step_by(100)
            .map(|b| 1_000.0 * b as f64 / 1e9)
            .sum();
        assert_close(window.rate().unwrap(), n / d * BLOCKS_PER_DAY as f64, 1e-6);

        // Saturation instead of panics far beyond the bound
        let mut acc = EraAccumulator::new(0, (1, 0), &PlottingRateWindow::default());
        acc.note_solution(u64::MAX, 1, u128::MAX);
        acc.note_solution(u64::MAX, 1, u128::MAX);
        assert_eq!(acc.era.weight, u128::MAX);
        assert_eq!(acc.era.weighted_offset, u128::MAX);
    }
}
