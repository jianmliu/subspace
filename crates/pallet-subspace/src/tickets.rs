//! PoC-2: storage tickets, stage E1 (AIP-6 Sections 5.4 and 5.7).
//!
//! A ticket is a data-slot audit result within the era's ticket range `r_t` for a piece of a
//! segment whose blob is `Live` or `Plotted` (a candidate, [`DataSegmentStatus::takes_tickets`]).
//! Tickets are unsigned extrinsics, verified like votes but signed under their own context
//! ([`TICKET_SIGNING_CONTEXT`]), at most `T_blk` per block. With consensus
//! data-slot solutions on candidate segments, which also count as tickets, they promote blobs to
//! `Plotted` and `Recoverable` by exact Poisson bounds ([`crate::poisson`]).
//!
//! # Ticket slots: tickets only at slots that have a block
//!
//! A ticket's audit challenge comes from the proof of time (PoT) output of its slot, and the
//! ticket may be included up to `W_t` eras after that slot. The runtime cannot recompute PoT, and
//! checking an old slot through the PoT host function would make block import re-prove PoT
//! (seconds per slot) and read historical state for the PoT parameters. The only PoT outputs the
//! runtime has evidence for are those in block pre-digests, which block import verifies. So each
//! block records `slot → (PoT output, block number)` ([`crate::pallet::TicketSlots`]), kept for
//! `W_t` eras of blocks, and a ticket must name a recorded slot and carry its PoT output.
//!
//! - This deviates from AIP-6 Section 5.4.1 ("at each slot"): only slots with a block qualify,
//!   about 1 in 6 on mainnet timing. The ticket range compensates: `q_t` is set per *ticket
//!   slot* (per block, 14,400 a day), so `r_t` is about 6 times wider than if every slot counted,
//!   and the expected ticket count per stored replica-piece a day is the one AIP-6 sets.
//! - Fork safety: the record lives in runtime state, so each fork sees only its own blocks' slots.
//! - A ticket for slot `s` can be included from the block after the block at `s` on (the pool
//!   validates on the parent's state).
//! - Bias: a block author can choose not to author at a slot whose tickets it dislikes; that only
//!   removes ticket slots, bounded by its share of blocks.
//!
//! # Counting (AIP-6 Section 5.4.2)
//!
//! - `μ_tickets(b) = n_b × Σ_{s: v_s ≥ v_b} w_s / |live_{v_s}|` over consensus data-slot solutions,
//!   kept in a Fenwick tree over live-set versions ([`crate::pallet::TicketWeightTree`]). A
//!   solution's weight `w_s = β · r_t / r_v + [s is not at a ticket slot]`: tickets come at a
//!   fraction `β` of slots (measured per era) with range `r_t`, consensus solutions at every slot
//!   with the voting range `r_v`; and a solution at a ticket slot is also within `r_t ≥ r_v`, so it
//!   is the same ticket (same identifier), while one at another slot adds one.
//! - `R̄_b = tickets on b at ticket slots / (256 n_b Σ_{blocks since v_b is active} q_t)`: the
//!   cumulative `Σ q_t` is one number ([`crate::pallet::CumulativeTicketRate`]). It starts at the
//!   first block at which the blob's first live-set version `v_b` is active for verification
//!   (created `D_v` blocks before), not at `Live`: no ticket or consensus solution can name the blob
//!   before then, so `q_t` accrued between `Live` and activation is no evidence either way. Each
//!   version records the cumulative rate before the first block at which it is active
//!   ([`crate::pallet::TicketRateAtActivation`], one entry per version), and a blob's first test
//!   after that reads it ([`BlobTicketState::rate_at_active`]). Until then the blob is not tested. Its
//!   numerator counts only tickets (and consensus solutions) at ticket slots, since `Σ q_t` runs
//!   over blocks; consensus solutions at other slots count for `ρ_b` only.
//! - Per segment: counts until `Recoverable` ([`crate::pallet::SegmentTickets`]); per blob a
//!   histogram of segment counts, giving the segment with the fewest tickets in `O(1)` per ticket
//!   ([`BlobTicketState`]). Deviation: AIP-6 Section 5.7 caps the histogram at `2 E_P` (400 at
//!   `E_P` = 200); here [`TicketParams::segment_count_cap`] = 256, above the weakest segment's
//!   count of an honest blob when it can pass (its segments then hold about `E_P` = 200 tickets,
//!   the weakest fewer). At the cap the test reads every segment's counter for the true minimum.
//! - Per segment also the piece positions its tickets cover, a 256-bit map
//!   ([`crate::pallet::SegmentTicketPositions`]), and per blob the number of segments covering at
//!   least [`MIN_SEGMENT_POSITIONS`] = 128 ([`BlobTicketState::covered_segments`]), both `O(1)`
//!   per ticket. Addition to AIP-6: `Recoverable` needs every segment covered, besides the
//!   `ρ_seg` bound. The bound counts tickets, not distinct pieces, so tickets concentrated on the
//!   at most 127 pieces of a segment that is available (129 withheld) could push it past `ρ_seg`.
//!   An honest segment needs about `256 (H_256 − H_128) ≈ 177` tickets to cover 128 positions at
//!   random (more than the about 46 to 171 the `ρ_seg` bound needs for 1 to 4,096 segments), so
//!   coverage decides when a blob becomes `Recoverable`, and `E_P` = 200 (AIP-6: 48) calibrates
//!   `r_t` for it ([`TicketParams::expected_tickets_per_segment`]).
//!
//! # Rules (AIP-6 Section 5.4.3) and runtime work (Section 5.7)
//!
//! At each era boundary, blobs that received tickets during the era are released for a test, at
//! most `B_test` per block, within [`BLOB_TEST_WEIGHT_BUDGET`] (plus one test, at most
//! [`max_blob_test_weight`]) and within what remains of the block's shared PoC-2 budget; the
//! rest wait for the next block. The Poisson bounds are charged per tail term summed, at most
//! [`poisson::MAX_TAIL_TERMS`] per bound (not settling counts as failing). A blob that passes is
//! queued, and its segments change status at most [`PROMOTION_SEGMENTS_PER_BLOCK`] per block
//! (within the same budget), through a cursor. A test that finds its blob's promotion still in
//! progress requeues the blob for the next era boundary, so tickets counted meanwhile are tested.
//! The minimum segment count comes from the histogram, or, once that is at its cap, from every
//! segment's counter (one read per segment). Once a blob is `Recoverable`, or released, its
//! ticket records are deleted. PoC simplification: a test uses the counts at the time it runs (at
//! or after the boundary), not a snapshot at the boundary.
//!
//! # Tickets proved after the fact
//!
//! A ticket is checked against the chain state at its inclusion, up to `W_t` eras after its
//! slot, so a farmer could plot now and prove tickets for past slots. Partial guard: each ticket
//! slot records the history size and the active live-set version at its block, and a ticket's
//! sector may not be newer and its witness may not name a later version
//! ([`TicketError::PlottedAfterSlot`]). A sector plotted later at an old history size and version
//! still passes; the real lever is a short `W_t` (AIP-6 question).

use crate::pallet::{
    BlobTickets, Blobs, Config, CumulativeTicketRate, DataSegments, DataSlotSolutionsPerVersion,
    Event, LiveSetVersions, Pallet, SegmentTicketPositions, SegmentTickets, SolutionRanges,
    TicketEras, TicketIds, TicketIdsPrunedTo, TicketPromotionBounds, TicketPromotions,
    TicketRateAtActivation, TicketSlotOfBlock, TicketSlots, TicketTestQueue, TicketTestQueueBounds,
    TicketWeightTotal, TicketWeightTree, TicketsInBlock,
};
use crate::poisson::{self, ONE, fraction_q64};
use crate::weights::WeightInfo as _;
#[cfg(not(feature = "std"))]
use alloc::{vec, vec::Vec};
use frame_support::traits::Get;
use frame_support::weights::Weight;
use frame_system::pallet_prelude::BlockNumberFor;
use parity_scale_codec::{Decode, Encode};
use scale_info::TypeInfo;
use sp_consensus_slots::Slot;
use sp_consensus_subspace::{SignedTicket, TicketSubmissionError};
use sp_runtime::helpers_128bit::multiply_by_rational_with_rounding;
use sp_runtime::traits::{CheckedSub, One};
use sp_runtime::transaction_validity::{
    TransactionLongevity, TransactionPriority, TransactionValidityError, ValidTransaction,
};
use sp_runtime::{Rounding, SaturatedConversion, Saturating};
use subspace_core_primitives::data_slots::{DataSegmentStatus, derive_data_slot};
use subspace_core_primitives::pieces::{PieceOffset, Record};
use subspace_core_primitives::pot::PotOutput;
use subspace_core_primitives::sectors::{SectorId, SectorIndex};
use subspace_core_primitives::segments::{ArchivedHistorySegment, DataSegmentIndex, HistorySize};
use subspace_core_primitives::solutions::{DataSlotWitness, Solution, SolutionRange};
use subspace_core_primitives::{PublicKey, TICKET_SIGNING_CONTEXT};
use subspace_verification::{PieceCheckParams, VerifySolutionParams, check_reward_signature};

use crate::data_segments::{BlobId, OnInitializeBudget};

/// Pieces in a segment (`2 × 128` records)
const PIECES_PER_SEGMENT: u64 = ArchivedHistorySegment::NUM_PIECES as u64;
/// One day in blocks, the unit of `R̂` and of the ticket rate (AIP-6 Section 6)
pub const BLOCKS_PER_DAY: u64 = 14_400;
/// Versions the Fenwick tree of `μ_tickets` covers (`1..FENWICK_SIZE`). Versions advance at most
/// once an era: 2^24 eras is thousands of years. Solutions at later versions are not counted.
pub const FENWICK_SIZE: u32 = 1 << 24;
/// Ticket identifiers deleted per block from eras past the inclusion window
pub const TICKET_ID_DELETIONS_PER_BLOCK: u32 = 256;
/// Segment status changes (promotions to `Plotted` / `Recoverable`) applied per block; a blob's
/// promotion spreads over blocks through a cursor
pub const PROMOTION_SEGMENTS_PER_BLOCK: u32 = 256;
/// Weight budget of blob tests per block (ref time, ps): tests stop once it is used, so a block
/// does at most this plus one test ([`max_blob_test_weight`]); the rest wait for the next block
pub const BLOB_TEST_WEIGHT_BUDGET: u64 = 200_000_000_000;
/// Distinct piece positions of a segment its tickets must cover before its blob can become
/// `Recoverable`: the source records of a segment, so that the pieces shown held suffice to recover
/// it (any 128 of its 256 pieces do). Tickets that repeat positions do not count towards it, so
/// tickets concentrated on at most 127 available positions cannot make a segment with 129 pieces
/// withheld pass, however many there are.
pub const MIN_SEGMENT_POSITIONS: u32 = ArchivedHistorySegment::NUM_PIECES as u32 / 2;
/// Poisson bounds a blob test evaluates at most: `ρ_b` and `R̄_b` for `Plotted`, `ρ_seg` for
/// `Recoverable`
const POISSON_BOUNDS_PER_TEST: u64 = 3;

/// Parameters of storage tickets and of the `Plotted` and `Recoverable` rules (AIP-6 Section 8).
/// Fractions are `(numerator, denominator)`.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Encode, Decode, TypeInfo)]
pub struct TicketParams {
    /// `E_P`: tickets per segment that `r_t` is calibrated for. `Recoverable` needs a segment's
    /// tickets to cover [`MIN_SEGMENT_POSITIONS`] = 128 of its 256 positions, which takes 177
    /// uniformly random tickets on average (sd 8.8, 99th percentile 199, 99.9th 208, simulated),
    /// so AIP-6's 48 is raised to 200. A confidence bound on distinct positions in place of the
    /// count would be unsound: farmers choose which tickets to submit, and selective submission
    /// makes few positions look like many.
    pub expected_tickets_per_segment: u32,
    /// `R_min`: copies per piece; `R̄_P = R_min / 2`
    pub min_replication: (u64, u64),
    /// `T_blk`: most tickets per block. Stage E1 capacity is `T_blk · 14,400 / (2 E_P)` segments a
    /// day: at 32 and `E_P` = 200 about 1,152 (0.136 TiB), above today's write quota (0.06 to
    /// 0.13 TiB a day); AIP-6's 16 would give 576 (0.068 TiB).
    pub max_tickets_per_block: u32,
    /// `W_t`: eras within which a ticket must be included after its slot
    pub window_eras: u32,
    /// `h_seg`: tickets every segment needs for `Plotted`
    pub min_segment_tickets: u32,
    /// `ρ_P`
    pub plotted_ratio: (u64, u64),
    /// `ε_P`
    pub plotted_epsilon: (u64, u64),
    /// `ρ_seg`
    pub segment_ratio: (u64, u64),
    /// `ε_seg`
    pub segment_epsilon: (u64, u64),
    /// `B_test`: most blob tests per block
    pub max_tests_per_block: u32,
    /// Floor of `r_t` as a multiple of the voting solution range. AIP-6: 1. Dev chains raise it
    /// so that a single farmer's tickets arrive quickly.
    pub min_range_multiplier: u64,
    /// Cap of the per-blob histogram of segment ticket counts. AIP-6 Section 5.7 says `2 E_P`
    /// (400); see the module documentation for why 256.
    pub segment_count_cap: u32,
}

impl TicketParams {
    /// AIP-6 Section 8: `E_P` = 200 and `T_blk` = 32 (raised from 48 and 16 for the
    /// distinct-position rule); see the fields
    pub const AIP6: Self = Self {
        expected_tickets_per_segment: 200,
        min_replication: (2, 1),
        max_tickets_per_block: 32,
        window_eras: 4,
        min_segment_tickets: 4,
        plotted_ratio: (1, 2),
        plotted_epsilon: (1, 1000),
        segment_ratio: (3, 5),
        segment_epsilon: (1, 1000),
        max_tests_per_block: 1024,
        min_range_multiplier: 1,
        segment_count_cap: 256,
    };

    /// Cap of the per-blob histogram of segment counts
    pub fn histogram_cap(&self) -> u32 {
        self.segment_count_cap.max(1)
    }
}

impl Default for TicketParams {
    fn default() -> Self {
        Self::AIP6
    }
}

/// Ticket parameters of an era, fixed at its first block.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Encode, Decode, TypeInfo)]
pub struct TicketEraInfo<BlockNumber> {
    /// Ticket range `r_t`
    pub range: SolutionRange,
    /// `q_t`: tickets per stored replica-piece per ticket slot (block), Q64.64
    pub rate: u128,
    /// `β`: ticket slots (blocks) per slot, measured over the previous era, Q64.64
    pub ticket_slot_share: u128,
    /// First block of the era
    pub start_block: BlockNumber,
    /// Slot of its first block
    pub start_slot: Slot,
}

/// A ticket slot: the slot of a block on this chain and what tickets from it are checked against.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Encode, Decode, TypeInfo)]
pub struct TicketSlotInfo<BlockNumber> {
    /// PoT output of the slot, from the block's pre-digest (verified by block import)
    pub proof_of_time: PotOutput,
    /// The block
    pub block: BlockNumber,
    /// History size at the block: a ticket's sector may not be newer
    pub history_size: HistorySize,
    /// Live-set version active at the block: a ticket's witness may not name a later one
    pub active_version: Option<u32>,
}

/// Ticket identifier (AIP-6 Section 5.4.1): `(public_key, sector_index, piece_offset, slot)`.
pub type TicketId = (PublicKey, SectorIndex, PieceOffset, Slot);

/// Transaction pool priority of a ticket: the lowest. A signed transaction's priority from
/// `ChargeTransactionPayment` is at least 1 (its tip plus one, scaled by how many such
/// transactions fit a block), and votes and segment headers have `MAX`; so tickets never delay
/// user transactions, take what is left of a block (they are `Operational`, at most `T_blk` a
/// block), and are the first to go when the pool is full.
pub const TICKET_PRIORITY: TransactionPriority = 0;

/// Blocks a ticket stays in the transaction pool at most (less if its `W_t` window ends sooner):
/// 64 blocks, about 6.4 minutes at 6-second blocks, and about three eras of the dev chain's
/// 20-block eras. At `T_blk` = 32 that drains a backlog of 2,048 tickets; one not included by
/// then is beyond what the chain takes and is dropped (farmers do not resubmit). Well within
/// `W_t` = 4 eras (8,064 blocks; 80 on dev chains), so a ticket entering the pool anywhere in its
/// window but its last 64 blocks keeps the full 64 blocks to be included, and one in those last
/// blocks keeps the rest of its window. Before: up to the whole window, about 8,000 blocks.
pub const TICKET_POOL_LONGEVITY: TransactionLongevity = 64;

/// Tickets one farmer (public key) can have in a node's transaction pool at once.
///
/// Besides its identifier, a ticket provides the tag `(public_key, k)` with
/// `k = blake3(identifier) mod TICKET_POOL_QUOTA` ([`ticket_quota_tag`]). The pool keeps at most one
/// transaction per tag (a second one needs a higher priority to replace the first, and tickets all
/// have [`TICKET_PRIORITY`]), so one key holds at most `TICKET_POOL_QUOTA` = 64 tickets in a pool,
/// two blocks' worth of `T_blk`, until they are included or reach [`TICKET_POOL_LONGEVITY`]. Many
/// keys do not get around it cheaply: each ticket is a solution from a sector of that key with a
/// data-slot hit, so more keys mean more plotted sectors, and their tickets are genuine evidence.
///
/// The cost to an honest farmer: a ticket whose `k` is taken by one of its own tickets still in
/// the pool is refused (the farmer logs it). Tickets are normally included in the next block, so
/// a farm has at most a few in the pool (it proves at most `max_tickets_per_slot`, 4 by default,
/// a block): with `m` of its tickets pending a new one is refused with probability `m / 64`.
pub const TICKET_POOL_QUOTA: u32 = 64;

/// Pool tag of a ticket's slot in its farmer's quota (see [`TICKET_POOL_QUOTA`]).
pub fn ticket_quota_tag(id: &TicketId) -> ([u8; 5], PublicKey, u32) {
    let hash = subspace_core_primitives::hashes::blake3_hash(&id.encode());
    let k = u32::from_le_bytes([hash[0], hash[1], hash[2], hash[3]]) % TICKET_POOL_QUOTA;
    (*b"quota", id.0, k)
}

/// What the chain keeps about a blob's tickets from the time it becomes `Live`.
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode, TypeInfo)]
pub struct BlobTicketState<BlockNumber> {
    /// Block at which the blob became `Live`
    pub live_at: BlockNumber,
    /// Slot of that block: only tickets from later slots count
    pub live_slot: Slot,
    /// `CumulativeTicketRate` when it became `Live`: the start of `Σ q_t` only as a conservative
    /// fallback, when the rate at `v_b`'s activation can no longer be read
    pub rate_at_live: u128,
    /// `v_b`: first live-set version listing one of its segments
    pub live_version: Option<u32>,
    /// Tickets counted, consensus solutions on its segments included (the `ρ_b` numerator)
    pub tickets: u32,
    /// Of those, the ones at ticket slots (slots with a block): the `R̄_b` numerator, matching
    /// `Σ q_t`, which runs over blocks. Consensus solutions at other slots are left out of it.
    pub slot_tickets: u32,
    /// Number of its segments with each ticket count `0..=cap` (the last bucket holds `≥ cap`);
    /// emptied once `Recoverable`
    pub histogram: Vec<u32>,
    /// Fewest tickets of any segment, capped at the histogram cap
    pub min_segment_tickets: u32,
    /// Era for which it was last queued for a test
    pub queued_era: Option<u32>,
    /// Whether it passed `Recoverable`; then no more tickets count. The record is deleted once
    /// its segments are `Recoverable`.
    pub recoverable: bool,
    /// Status its segments are being moved to, a few per block
    pub promotion: Option<DataSegmentStatus>,
    /// `CumulativeTicketRate` before the first block at which `v_b` is active for verification:
    /// the start of `Σ q_t` for `R̄_b`. `None` until read at a test after that block (kept after
    /// the fields tools read, so that they are unaffected)
    pub rate_at_active: Option<u128>,
    /// Its segments whose tickets cover at least [`MIN_SEGMENT_POSITIONS`] distinct piece
    /// positions ([`SegmentTicketPositions`]): `Recoverable` needs all of them
    pub covered_segments: u32,
}

/// Later versions searched for the start of `Σ q_t` of a version that was never itself active.
const MAX_ACTIVATION_LOOKAHEAD: u32 = 16;

/// Start of `Σ q_t` for a version (see [`BlobTicketState::rate_at_active`]).
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum RateAtActivation {
    /// The version is not active for verification yet: no ticket can name it
    NotActive,
    /// `CumulativeTicketRate` before the first block at which it is active
    At(u128),
    /// Active, but that block's era is no longer recorded (or the version is unknown)
    Unknown,
}

/// Why a ticket is invalid (defined with the runtime API, which reports it to farmers).
pub use sp_consensus_subspace::TicketError;

/// A verified ticket, ready to count.
pub(crate) struct CheckedTicket<BlockNumber> {
    pub(crate) era: u32,
    pub(crate) id: TicketId,
    pub(crate) data_segment: DataSegmentIndex,
    /// Position of its piece within the segment
    pub(crate) position: u16,
    pub(crate) blob_id: BlobId,
    pub(crate) valid_until: BlockNumber,
}

/// Position within its data segment of the piece a data-slot solution proves (AIP-3 Section 5:
/// derived from the sector, the offset and the witness's live-set version), as
/// `verify_solution` derives it; 0 without a witness. Tickets cover a segment's positions with
/// it ([`MIN_SEGMENT_POSITIONS`]).
pub fn data_slot_position<A>(solution: &Solution<A>) -> u16 {
    let Some(witness) = &solution.data_slot else {
        return 0;
    };
    let sector_id = SectorId::new(
        solution.public_key.hash(),
        solution.sector_index,
        solution.history_size,
    );
    derive_data_slot(
        &sector_id,
        solution.piece_offset,
        witness.version,
        witness.live_set_len,
    )
    .map_or(0, |target| target.position)
}

/// Set `position` in a segment's position bitmap; whether that made it cover exactly
/// [`MIN_SEGMENT_POSITIONS`] (once per segment). `O(1)`: 256 bits.
fn note_position(bits: &mut [u8; 32], position: u16) -> bool {
    let (byte, bit) = (usize::from(position / 8), position % 8);
    let Some(byte) = bits.get_mut(byte) else {
        return false;
    };
    if *byte & (1 << bit) != 0 {
        return false;
    }
    *byte |= 1 << bit;
    bits.iter().map(|byte| byte.count_ones()).sum::<u32>() == MIN_SEGMENT_POSITIONS
}

fn mul_div(a: u128, b: u128, c: u128) -> u128 {
    if c == 0 {
        return u128::MAX;
    }
    multiply_by_rational_with_rounding(a, b, c, Rounding::Down).unwrap_or(u128::MAX)
}

/// `q`: tickets per stored piece per audit at range `r`, Q64.64: `r · chunks / (s_buckets · MAX)`,
/// the per-piece probability `pieces_to_solution_range` uses.
pub fn range_to_rate(range: SolutionRange) -> u128 {
    mul_div(
        u128::from(range),
        ONE * Record::NUM_CHUNKS as u128,
        Record::NUM_S_BUCKETS as u128 * u128::from(SolutionRange::MAX),
    )
}

/// The ticket range of AIP-6 Section 5.4.1, before clamping, per ticket slot (one a block):
///
/// ```text
/// F = (M − H) · R̂               data-slot fills a day
/// λ = 2 E_P · F / N / (256 R_min)²   tickets per stored replica-piece a day
/// q = λ / 14,400                 per ticket slot
/// r_t = q · MAX · s_buckets / chunks
/// ```
///
/// `None` when it cannot be computed (no estimate, no data slots, an empty live set).
pub fn unclamped_ticket_range(
    params: &TicketParams,
    plotting_rate: Option<u64>,
    data_slots_per_sector: u64,
    live_set_len: u64,
) -> Option<SolutionRange> {
    let plotting_rate = plotting_rate?;
    if data_slots_per_sector == 0 || live_set_len == 0 || params.min_replication.0 == 0 {
        return None;
    }
    let (r_num, r_den) = (
        u128::from(params.min_replication.0),
        u128::from(params.min_replication.1),
    );
    // MAX · s_buckets/chunks · 2 E_P (M − H) R̂ r_den² / (N (256 r_num)² 14,400)
    let numerator = 2u128
        .saturating_mul(u128::from(params.expected_tickets_per_segment))
        .saturating_mul(u128::from(data_slots_per_sector))
        .saturating_mul(u128::from(plotting_rate))
        .saturating_mul(r_den * r_den)
        .saturating_mul(Record::NUM_S_BUCKETS as u128);
    let denominator = u128::from(live_set_len)
        .saturating_mul(u128::from(PIECES_PER_SEGMENT) * u128::from(PIECES_PER_SEGMENT))
        .saturating_mul(r_num * r_num)
        .saturating_mul(u128::from(BLOCKS_PER_DAY))
        .saturating_mul(Record::NUM_CHUNKS as u128);
    let range = mul_div(u128::from(SolutionRange::MAX), numerator, denominator);
    Some(range.min(u128::from(SolutionRange::MAX)) as SolutionRange)
}

/// `r_t` clamped to `[floor, MAX]`, the floor being the voting range times the multiplier. Without
/// an estimate `R̂` (or data slots, or live segments), the floor.
pub fn ticket_range_for(
    params: &TicketParams,
    plotting_rate: Option<u64>,
    data_slots_per_sector: u64,
    live_set_len: u64,
    voting_range: SolutionRange,
) -> SolutionRange {
    let floor = voting_range.saturating_mul(params.min_range_multiplier.max(1));
    unclamped_ticket_range(params, plotting_rate, data_slots_per_sector, live_set_len)
        .map_or(floor, |range| range.max(floor))
}

/// Fenwick tree over live-set versions (`1..FENWICK_SIZE`) in storage.
fn fenwick_add<T: Config>(version: u32, value: u128) -> u64 {
    let mut i = version;
    let mut writes = 0;
    while i > 0 && i < FENWICK_SIZE {
        TicketWeightTree::<T>::mutate(i, |node| *node = node.saturating_add(value));
        writes += 1;
        i += i.isolate_lowest_one();
    }
    TicketWeightTotal::<T>::mutate(|total| *total = total.saturating_add(value));
    writes
}

/// Sum over versions `1..=version`.
fn fenwick_prefix<T: Config>(version: u32) -> u128 {
    let mut i = version.min(FENWICK_SIZE - 1);
    let mut sum = 0u128;
    while i > 0 {
        sum = sum.saturating_add(TicketWeightTree::<T>::get(i));
        i &= i - 1;
    }
    sum
}

impl<T: Config> Pallet<T> {
    /// Ticket era of a block: blocks `e·D + 1 ..= (e+1)·D` form era `e`, so an era starts the block
    /// after the pallet's era change (at which the plotting-rate estimator closes its era).
    pub fn ticket_era_of(block_number: BlockNumberFor<T>) -> u32 {
        let block: u64 = block_number.saturated_into();
        let era: u64 = T::EraDuration::get().saturated_into();
        (block.saturating_sub(1) / era.max(1)).saturated_into()
    }

    fn window_blocks() -> BlockNumberFor<T> {
        T::EraDuration::get().saturating_mul(T::TicketParams::get().window_eras.into())
    }

    /// PoC-2 interface: the ticket range `r_t` that tickets in the next block are verified at, for
    /// farmers (AIP-6 Section 5.4.1). At an era boundary the new era's range is known only once its
    /// first block is built; until then this is the current era's.
    pub fn ticket_range() -> Option<SolutionRange> {
        let now = frame_system::Pallet::<T>::block_number();
        TicketEras::<T>::get(Self::ticket_era_of(now.saturating_add(One::one())))
            .or_else(|| TicketEras::<T>::get(Self::ticket_era_of(now)))
            .map(|info| info.range)
    }

    /// Compute the era's ticket parameters at its first block (AIP-6 Section 5.4.1), after the
    /// estimator closed the previous era and the solution ranges moved to the new era's.
    pub(crate) fn start_ticket_era(
        era: u32,
        block_number: BlockNumberFor<T>,
        slot: Slot,
    ) -> Weight {
        let params = T::TicketParams::get();
        let voting_range = SolutionRanges::<T>::get().voting_current;
        let data_slots =
            u64::from(T::MaxPiecesInSector::get().saturating_sub(Self::history_slots()));
        let live_set_len = crate::pallet::CurrentLiveSetVersion::<T>::get()
            .and_then(LiveSetVersions::<T>::get)
            .map_or(0, |info| info.len);
        let range = ticket_range_for(
            &params,
            Self::plotting_rate_estimate(),
            data_slots,
            live_set_len,
            voting_range,
        );
        // β of the previous era: its blocks over its slots
        let ticket_slot_share = era
            .checked_sub(1)
            .and_then(TicketEras::<T>::get)
            .and_then(|previous| {
                let blocks: u64 = block_number
                    .saturating_sub(previous.start_block)
                    .saturated_into();
                let slots = u64::from(slot).checked_sub(u64::from(previous.start_slot))?;
                (slots > 0).then(|| fraction_q64(blocks.min(slots), slots))
            })
            .unwrap_or_else(|| {
                let (num, den) = T::SlotProbability::get();
                fraction_q64(num, den)
            });
        TicketEras::<T>::insert(
            era,
            TicketEraInfo {
                range,
                rate: range_to_rate(range),
                ticket_slot_share,
                start_block: block_number,
                start_slot: slot,
            },
        );
        // Release blobs that received tickets so far for a test (AIP-6 Section 5.7)
        TicketTestQueueBounds::<T>::mutate(|(_head, released, tail)| *released = *tail);
        // Eras whose tickets can no longer be included
        if let Some(old) = era.checked_sub(params.window_eras.saturating_add(2)) {
            TicketEras::<T>::remove(old);
        }
        // Measured with the plotting-rate window full (benchmark `start_ticket_era`)
        T::WeightInfo::start_ticket_era()
    }

    /// Per block, from `on_initialize` (after the solution ranges and the era change): record the
    /// block's slot as a ticket slot, start the ticket era at its first block, add its rate, prune,
    /// and run queued blob tests. Returns the weight.
    ///
    /// The first call on the block's PoC-2 budget: its fixed work is spent unconditionally,
    /// identifier pruning, promotions and blob tests within what remains, in that order.
    pub(crate) fn tickets_on_initialize(
        block_number: BlockNumberFor<T>,
        slot: Slot,
        proof_of_time: PotOutput,
        budget: &mut OnInitializeBudget,
    ) -> Weight {
        let db = T::DbWeight::get();
        let params = T::TicketParams::get();
        let mut weight = Weight::zero();
        TicketsInBlock::<T>::kill();

        // The block's slot and PoT output, verified by block import, with what a sector audited
        // at it could at most name
        let active_version = Self::active_live_set_version_at(block_number);
        TicketSlots::<T>::insert(
            slot,
            TicketSlotInfo {
                proof_of_time,
                block: block_number,
                history_size: Self::history_size(),
                active_version,
            },
        );
        // First block at which a version is active: the start of `Σ q_t` for blobs it lists, before
        // this block's rate is added
        if let Some(version) = active_version
            && !TicketRateAtActivation::<T>::contains_key(version)
        {
            TicketRateAtActivation::<T>::insert(version, CumulativeTicketRate::<T>::get());
            weight.saturating_accrue(db.reads_writes(1, 1));
        }
        weight.saturating_accrue(db.reads(1));
        TicketSlotOfBlock::<T>::insert(block_number, slot);
        let window = Self::window_blocks();
        if let Some(expired) = block_number.checked_sub(&window.saturating_add(One::one()))
            && let Some(expired_slot) = TicketSlotOfBlock::<T>::take(expired)
        {
            TicketSlots::<T>::remove(expired_slot);
        }
        // History size and active version reads
        weight.saturating_accrue(db.reads_writes(6, 5));

        let era = Self::ticket_era_of(block_number);
        if !TicketEras::<T>::contains_key(era) {
            weight.saturating_accrue(Self::start_ticket_era(era, block_number, slot));
        }
        let rate = TicketEras::<T>::get(era).map_or(0, |info| info.rate);
        CumulativeTicketRate::<T>::mutate(|cumulative| {
            *cumulative = cumulative.saturating_add(rate)
        });
        weight.saturating_accrue(db.reads_writes(2, 1));

        budget.consume(weight);

        weight.saturating_accrue(Self::prune_ticket_ids_within(
            era,
            params.window_eras,
            budget,
        ));
        weight.saturating_accrue(Self::process_promotions_within(
            PROMOTION_SEGMENTS_PER_BLOCK,
            budget,
        ));
        weight.saturating_accrue(Self::run_blob_tests_within(
            params.max_tests_per_block,
            budget,
        ));
        weight
    }

    /// Delete identifiers of eras whose tickets can no longer be included: era `p` once the current
    /// era is past `p + W_t`. At most [`TICKET_ID_DELETIONS_PER_BLOCK`] a block.
    #[cfg(feature = "runtime-benchmarks")]
    pub(crate) fn prune_ticket_ids(era: u32, window_eras: u32) -> Weight {
        Self::prune_ticket_ids_within(era, window_eras, &mut OnInitializeBudget::unlimited())
    }

    /// [`Self::prune_ticket_ids`] within what remains of `budget` (none if no deletion fits).
    pub(crate) fn prune_ticket_ids_within(
        era: u32,
        window_eras: u32,
        budget: &mut OnInitializeBudget,
    ) -> Weight {
        let db = T::DbWeight::get();
        let pruned_to = TicketIdsPrunedTo::<T>::get();
        let base = T::WeightInfo::prune_ticket_ids(0);
        let limit = budget.affordable(
            base,
            T::WeightInfo::prune_ticket_ids(1).saturating_sub(base),
            0,
            TICKET_ID_DELETIONS_PER_BLOCK,
        );
        if pruned_to.saturating_add(window_eras) >= era || limit == 0 {
            budget.consume(db.reads(1));
            return db.reads(1);
        }
        let result = TicketIds::<T>::clear_prefix(pruned_to, limit, None);
        if result.maybe_cursor.is_none() {
            TicketIdsPrunedTo::<T>::put(pruned_to + 1);
        }
        // Benchmark `prune_ticket_ids`: `loops` identifiers deleted
        let weight = T::WeightInfo::prune_ticket_ids(result.loops.max(result.backend));
        budget.consume(weight);
        weight
    }

    /// Verify a ticket for inclusion in block `at` (AIP-6 Section 5.4.1). Cheapest checks first;
    /// the solution's proofs last.
    pub(crate) fn check_ticket(
        signed_ticket: &SignedTicket<T::AccountId>,
        at: BlockNumberFor<T>,
        in_block: bool,
    ) -> Result<CheckedTicket<BlockNumberFor<T>>, TicketError> {
        let params = T::TicketParams::get();
        let solution = signed_ticket.ticket.solution();
        let slot = *signed_ticket.ticket.slot();
        let sp_consensus_subspace::Ticket::V0 { proof_of_time, .. } = &signed_ticket.ticket;
        let witness = solution
            .data_slot
            .as_ref()
            .ok_or(TicketError::NotDataSlot)?;

        if in_block && TicketsInBlock::<T>::get() >= params.max_tickets_per_block {
            return Err(TicketError::BlockFull);
        }

        // A slot with a block on this chain, and that block's PoT output
        let ticket_slot = TicketSlots::<T>::get(slot).ok_or(TicketError::UnknownTicketSlot)?;
        if ticket_slot.proof_of_time != *proof_of_time {
            return Err(TicketError::UnknownTicketSlot);
        }
        let block = ticket_slot.block;
        // Data plotted after the slot cannot have been audited at it (partial guard: a sector
        // plotted later at an old history size and version still passes)
        if solution.history_size > ticket_slot.history_size
            || ticket_slot
                .active_version
                .is_none_or(|active| witness.version > active)
        {
            return Err(TicketError::PlottedAfterSlot);
        }
        let valid_until = block.saturating_add(Self::window_blocks());
        if at > valid_until {
            return Err(TicketError::OutsideWindow);
        }
        let era = Self::ticket_era_of(block);
        let era_info = TicketEras::<T>::get(era).ok_or(TicketError::OutsideWindow)?;

        let id = (
            solution.public_key,
            solution.sector_index,
            solution.piece_offset,
            slot,
        );
        if TicketIds::<T>::contains_key(era, id) {
            return Err(TicketError::Duplicate);
        }

        let (data_segment, blob_id) = Self::candidate_blob(witness, slot)?;

        check_reward_signature(
            signed_ticket.ticket.hash().as_bytes(),
            &signed_ticket.signature,
            &solution.public_key,
            &schnorrkel::signing_context(TICKET_SIGNING_CONTEXT),
        )
        .map_err(|_| TicketError::BadSignature)?;

        Self::verify_ticket_solution(solution, slot, *proof_of_time, era_info.range, at)?;

        Ok(CheckedTicket {
            era,
            id,
            data_segment,
            position: data_slot_position(solution),
            blob_id,
            valid_until,
        })
    }

    /// The data segment a witness names and its blob, if the segment takes tickets and `slot` is
    /// after the blob became `Live`.
    fn candidate_blob(
        witness: &DataSlotWitness,
        slot: Slot,
    ) -> Result<(DataSegmentIndex, BlobId), TicketError> {
        let info = DataSegments::<T>::get(witness.data_segment).ok_or(TicketError::NotCandidate)?;
        if !info.status.takes_tickets() {
            return Err(TicketError::NotCandidate);
        }
        let blob_id = info.blob.ok_or(TicketError::NotCandidate)?;
        let state = BlobTickets::<T>::get(blob_id).ok_or(TicketError::NotCandidate)?;
        if state.recoverable {
            return Err(TicketError::NotCandidate);
        }
        if slot <= state.live_slot {
            return Err(TicketError::SlotBeforeLive);
        }
        Ok((witness.data_segment, blob_id))
    }

    /// `verify_solution` as for votes, at the ticket range, with the chain state the data-slot
    /// witness names at block `at`.
    fn verify_ticket_solution(
        solution: &Solution<T::AccountId>,
        slot: Slot,
        proof_of_time: PotOutput,
        range: SolutionRange,
        at: BlockNumberFor<T>,
    ) -> Result<(), TicketError> {
        let sector_id = SectorId::new(
            solution.public_key.hash(),
            solution.sector_index,
            solution.history_size,
        );
        let recent_segments = T::RecentSegments::get();
        let recent_history_fraction = T::RecentHistoryFraction::get();
        let history_slots = Self::history_slots();
        // Tickets come from data slots only: an offset below `H` names a history piece
        if subspace_verification::history_piece_index(
            &sector_id,
            solution.piece_offset,
            solution.history_size,
            history_slots,
            recent_segments,
            recent_history_fraction,
        )
        .is_some()
        {
            return Err(TicketError::InvalidSolution);
        }
        let sector_expiration_check_segment_commitment = Self::segment_commitment(
            solution
                .history_size
                .sector_expiration_check(T::MinSectorLifetime::get())
                .ok_or(TicketError::InvalidSolution)?
                .segment_index(),
        );
        let data_slot = solution
            .data_slot
            .as_ref()
            .map(|witness| Self::data_slot_piece_check_params_at(witness, at));
        sp_consensus_subspace::consensus::verify_solution(
            solution.into(),
            slot.into(),
            (&VerifySolutionParams {
                proof_of_time,
                solution_range: range,
                piece_check_params: Some(PieceCheckParams {
                    max_pieces_in_sector: T::MaxPiecesInSector::get(),
                    history_slots,
                    // Data slot: its piece is checked against its data segment
                    segment_commitment: Default::default(),
                    recent_segments,
                    recent_history_fraction,
                    min_sector_lifetime: T::MinSectorLifetime::get(),
                    current_history_size: Self::history_size(),
                    sector_expiration_check_segment_commitment,
                    data_slot,
                }),
            })
                .into(),
        )
        .map(|_distance| ())
        .map_err(|error| {
            log::debug!("Ticket verification error: {error:?}");
            TicketError::InvalidSolution
        })
    }

    /// Pool validity of a ticket (on the parent's state, for the next block).
    pub(crate) fn validate_ticket(
        signed_ticket: &SignedTicket<T::AccountId>,
    ) -> Result<(ValidTransaction, Weight), TransactionValidityError> {
        let now = frame_system::Pallet::<T>::block_number();
        let at = now.saturating_add(One::one());
        let checked = Self::check_ticket(signed_ticket, at, false)?;
        let longevity: TransactionLongevity = checked
            .valid_until
            .saturating_sub(now)
            .saturated_into::<u64>()
            .clamp(1, TICKET_POOL_LONGEVITY);
        ValidTransaction::with_tag_prefix("SubspaceTicket")
            .priority(TICKET_PRIORITY)
            .longevity(longevity)
            // Identical tickets once
            .and_provides(checked.id)
            // The farmer's pool quota
            .and_provides(ticket_quota_tag(&checked.id))
            .build()
            .map(|validity| (validity, ticket_verification_weight::<T>()))
    }

    /// Validity of a ticket in a block being built or imported.
    pub(crate) fn pre_dispatch_ticket(
        signed_ticket: &SignedTicket<T::AccountId>,
    ) -> Result<Weight, TransactionValidityError> {
        Self::check_ticket(
            signed_ticket,
            frame_system::Pallet::<T>::block_number(),
            true,
        )?;
        Ok(ticket_verification_weight::<T>())
    }

    /// Count a ticket the extension verified in this block.
    pub(crate) fn do_submit_ticket(
        signed_ticket: SignedTicket<T::AccountId>,
    ) -> frame_support::dispatch::DispatchResult {
        // Verified by the extension in this block's state; re-derive what counting needs
        let checked = Self::check_ticket_for_count(&signed_ticket)
            .ok_or(crate::pallet::Error::<T>::InvalidTicket)?;
        TicketsInBlock::<T>::mutate(|count| *count = count.saturating_add(1));
        Self::count_ticket(
            checked.era,
            checked.id,
            checked.data_segment,
            checked.blob_id,
            checked.position,
            true,
        );
        Ok(())
    }

    /// The counting part of [`Self::check_ticket`] without the proofs, which the extension checked
    /// in this block: era, identifier, segment and blob.
    fn check_ticket_for_count(
        signed_ticket: &SignedTicket<T::AccountId>,
    ) -> Option<CheckedTicket<BlockNumberFor<T>>> {
        let solution = signed_ticket.ticket.solution();
        let slot = *signed_ticket.ticket.slot();
        let witness = solution.data_slot.as_ref()?;
        let block = TicketSlots::<T>::get(slot)?.block;
        let era = Self::ticket_era_of(block);
        let id = (
            solution.public_key,
            solution.sector_index,
            solution.piece_offset,
            slot,
        );
        if TicketIds::<T>::contains_key(era, id) {
            return None;
        }
        let (data_segment, blob_id) = Self::candidate_blob(witness, slot).ok()?;
        Some(CheckedTicket {
            era,
            id,
            data_segment,
            position: data_slot_position(solution),
            blob_id,
            valid_until: block,
        })
    }

    /// Count a ticket on piece `position` of `data_segment` of `blob_id`: its identifier, the
    /// segment's count and positions, the blob's total, histogram and covered segments, and queue
    /// the blob for a test at the next era boundary.
    pub(crate) fn count_ticket(
        era: u32,
        id: TicketId,
        data_segment: DataSegmentIndex,
        blob_id: BlobId,
        position: u16,
        at_ticket_slot: bool,
    ) {
        TicketIds::<T>::insert(era, id, ());
        let Some(mut state) = BlobTickets::<T>::get(blob_id) else {
            return;
        };
        let cap = T::TicketParams::get().histogram_cap();
        let count = SegmentTickets::<T>::mutate(data_segment, |count| {
            *count = count.saturating_add(1);
            *count
        });
        let (old, new) = ((count - 1).min(cap), count.min(cap));
        if old != new {
            if let Some(from) = state.histogram.get_mut(old as usize) {
                *from = from.saturating_sub(1);
            }
            if let Some(to) = state.histogram.get_mut(new as usize) {
                *to = to.saturating_add(1);
            }
            while state.min_segment_tickets < cap
                && state
                    .histogram
                    .get(state.min_segment_tickets as usize)
                    .is_some_and(|n| *n == 0)
            {
                state.min_segment_tickets += 1;
            }
        }
        if SegmentTicketPositions::<T>::mutate(data_segment, |bits| note_position(bits, position)) {
            state.covered_segments = state.covered_segments.saturating_add(1);
        }
        state.tickets = state.tickets.saturating_add(1);
        if at_ticket_slot {
            state.slot_tickets = state.slot_tickets.saturating_add(1);
        }
        Self::queue_blob_test(blob_id, &mut state);
        BlobTickets::<T>::insert(blob_id, state);
        Self::deposit_event(Event::TicketCounted {
            blob_id,
            data_segment,
        });
    }

    /// Start counting tickets for a blob that became `Live` (AIP-6 Section 5.4).
    pub(crate) fn start_blob_tickets(blob_id: BlobId, segments: u32) {
        if BlobTickets::<T>::contains_key(blob_id) {
            return;
        }
        let cap = T::TicketParams::get().histogram_cap() as usize;
        let mut histogram = vec![0u32; cap + 1];
        histogram[0] = segments;
        BlobTickets::<T>::insert(
            blob_id,
            BlobTicketState {
                live_at: frame_system::Pallet::<T>::block_number(),
                live_slot: Self::current_slot(),
                rate_at_live: CumulativeTicketRate::<T>::get(),
                live_version: None,
                tickets: 0,
                slot_tickets: 0,
                histogram,
                min_segment_tickets: 0,
                queued_era: None,
                recoverable: false,
                promotion: None,
                rate_at_active: None,
                covered_segments: 0,
            },
        );
    }

    /// A segment of `blob_id` was first listed at `version`: `v_b` is the first such version. The
    /// start of its `Σ q_t` is recorded per version when the version becomes active
    /// ([`crate::pallet::TicketRateAtActivation`]), so nothing per blob is needed here.
    pub(crate) fn note_blob_listed(blob_id: BlobId, version: u32) {
        BlobTickets::<T>::mutate(blob_id, |state| {
            if let Some(state) = state
                && state.live_version.is_none()
            {
                state.live_version = Some(version);
            }
        });
    }

    /// Queue a blob for a test at the next era boundary, once per era.
    fn queue_blob_test(blob_id: BlobId, state: &mut BlobTicketState<BlockNumberFor<T>>) {
        let current_era = Self::ticket_era_of(frame_system::Pallet::<T>::block_number());
        if state.queued_era != Some(current_era) {
            state.queued_era = Some(current_era);
            TicketTestQueueBounds::<T>::mutate(|(_head, _released, tail)| {
                TicketTestQueue::<T>::insert(*tail, blob_id);
                *tail += 1;
            });
        }
    }

    /// `CumulativeTicketRate` before the first block at which `version` is active for
    /// verification, `created_at + D_v` (the first block whose ticket slot can carry a ticket or
    /// solution naming it), from that block's era record.
    pub fn rate_at_activation(version: u32) -> RateAtActivation {
        let Some(info) = LiveSetVersions::<T>::get(version) else {
            return RateAtActivation::Unknown;
        };
        let active_at = info
            .created_at
            .saturating_add(T::LiveSetActivationDelay::get());
        if active_at > frame_system::Pallet::<T>::block_number() {
            return RateAtActivation::NotActive;
        }
        // `version` itself may never have been the active one, if a later version was created
        // within `D_v`; then the first later version to become active starts its `Σ q_t`
        (version..version.saturating_add(MAX_ACTIVATION_LOOKAHEAD))
            .find_map(TicketRateAtActivation::<T>::get)
            .map_or(RateAtActivation::Unknown, RateAtActivation::At)
    }

    /// Count a verified consensus data-slot solution, from a block or a vote, once (AIP-6
    /// Section 5.4.2): it adds `w / |live_v|` to the expected tickets at its version, and counts as
    /// a ticket on piece `position` ([`data_slot_position`]) if its segment is a candidate.
    pub(crate) fn note_data_slot_solution(
        public_key: PublicKey,
        sector_index: SectorIndex,
        piece_offset: PieceOffset,
        slot: Slot,
        witness: &DataSlotWitness,
        position: u16,
    ) {
        DataSlotSolutionsPerVersion::<T>::mutate(witness.version, |count| {
            *count = count.saturating_add(1)
        });
        let now = frame_system::Pallet::<T>::block_number();
        let current_era = Self::ticket_era_of(now);
        let ticket_slot = TicketSlots::<T>::get(slot);
        if let (Some(era_info), Some(live)) = (
            TicketEras::<T>::get(current_era),
            LiveSetVersions::<T>::get(witness.version),
        ) && live.len > 0
        {
            let voting_range = SolutionRanges::<T>::get().voting_current.max(1);
            let mut weight = mul_div(
                era_info.ticket_slot_share,
                u128::from(era_info.range),
                u128::from(voting_range),
            );
            if ticket_slot.is_none() {
                weight = weight.saturating_add(ONE);
            }
            fenwick_add::<T>(witness.version, weight / u128::from(live.len));
        }
        // Counts as a ticket, once per identifier
        let era = ticket_slot.map_or(current_era, |info| Self::ticket_era_of(info.block));
        let id = (public_key, sector_index, piece_offset, slot);
        if TicketIds::<T>::contains_key(era, id) {
            return;
        }
        if let Ok((data_segment, blob_id)) = Self::candidate_blob(witness, slot) {
            Self::count_ticket(
                era,
                id,
                data_segment,
                blob_id,
                position,
                ticket_slot.is_some(),
            );
        }
    }

    /// Upper bound on the weight of [`Self::note_data_slot_solution`]: the Fenwick update and a
    /// ticket count. Charged when the solution is queued.
    pub(crate) fn data_slot_hit_weight(_witness: &DataSlotWitness) -> Weight {
        // Benchmark `note_data_slot_solution`: every Fenwick node of a version and a ticket counted,
        // completing the segment's positions
        T::WeightInfo::note_data_slot_solution()
    }

    /// `μ_tickets(b) = n_b · Σ_{v ≥ v_b}` of the Fenwick tree, Q64.64.
    pub fn expected_blob_tickets(segments: u32, live_version: u32) -> u128 {
        let total = TicketWeightTotal::<T>::get();
        let before = fenwick_prefix::<T>(live_version.saturating_sub(1));
        total
            .saturating_sub(before)
            .saturating_mul(u128::from(segments))
    }

    /// Run up to `max` released blob tests. Returns the weight.
    #[cfg(feature = "runtime-benchmarks")]
    pub(crate) fn run_blob_tests(max: u32) -> Weight {
        Self::run_blob_tests_within(max, &mut OnInitializeBudget::unlimited())
    }

    /// Run up to `max` released blob tests, until [`BLOB_TEST_WEIGHT_BUDGET`] is used, each
    /// only if a test of the largest blob ([`max_blob_test_weight`] of `B_max`) still fits what
    /// remains of `budget`. Returns the weight, all spent from `budget`.
    pub(crate) fn run_blob_tests_within(max: u32, budget: &mut OnInitializeBudget) -> Weight {
        let db = T::DbWeight::get();
        let (mut head, released, _tail) = TicketTestQueueBounds::<T>::get();
        let mut weight = db.reads(1);
        let mut done = 0;
        // A test of the largest blob, its queue entry taken and the bounds written
        let largest = max_blob_test_weight::<T>(T::MaxBlobSegments::get())
            .saturating_add(db.reads_writes(1, 2));
        while head < released
            && done < max
            && weight.ref_time() < BLOB_TEST_WEIGHT_BUDGET
            && budget.admits(weight.saturating_add(largest))
        {
            if let Some(blob_id) = TicketTestQueue::<T>::take(head) {
                weight.saturating_accrue(Self::test_blob(blob_id));
            }
            head += 1;
            done += 1;
        }
        if done > 0 {
            // A test may requeue its blob at the tail: write back only the head
            TicketTestQueueBounds::<T>::mutate(|bounds| bounds.0 = head);
            weight.saturating_accrue(db.reads_writes(u64::from(done), u64::from(done) + 1));
        }
        budget.consume(weight);
        weight
    }

    /// The rules of AIP-6 Section 5.4.3 for one blob. A blob that passes is queued for promotion,
    /// applied a few segments per block ([`Self::process_promotions`]). A `Live` blob whose
    /// version `v_b` is not active yet is not tested but requeued for the next era: `Σ q_t` starts
    /// at activation. So is a blob whose `Plotted` promotion is still in progress. Returns the weight, at most [`max_blob_test_weight`] for the blob's segment
    /// count.
    pub fn test_blob(blob_id: BlobId) -> Weight {
        let db = T::DbWeight::get();
        let params = T::TicketParams::get();
        // The benchmark `test_blob` of a one-segment blob until the blob is known
        let weight = T::WeightInfo::test_blob(1);
        let Some(mut state) = BlobTickets::<T>::get(blob_id) else {
            return weight;
        };
        let Some(blob) = Blobs::<T>::get(blob_id) else {
            return weight;
        };
        // Benchmark `test_blob`: the most expensive path for the blob's segment count (every
        // segment's counter read, the activation rate looked up, a promotion queued), with the
        // Poisson bounds' tail terms charged on top
        let mut weight = T::WeightInfo::test_blob(blob.segments);
        if state.promotion.is_some() && !state.recoverable {
            // A `Plotted` promotion in progress: this test, queued by tickets counted after the
            // passing one, cannot run now. Requeued for the next boundary; otherwise the blob
            // would not be tested again until more tickets arrive (review finding).
            Self::queue_blob_test(blob_id, &mut state);
            BlobTickets::<T>::insert(blob_id, state);
            // The queue: its bounds and entry
            return weight.saturating_add(db.reads_writes(1, 2));
        }
        let (Some(live_version), false, None) =
            (state.live_version, state.recoverable, state.promotion)
        else {
            return weight;
        };
        let Some(status) = blob
            .data_segments
            .first()
            .and_then(DataSegments::<T>::get)
            .map(|info| info.status)
        else {
            return weight;
        };
        let segments = blob.segments;
        let mu = Self::expected_blob_tickets(segments, live_version);
        let mut terms = 0;

        let plotted = match status {
            DataSegmentStatus::Live => {
                let rate_at_active = match state.rate_at_active {
                    Some(rate) => rate,
                    None => {
                        let rate = match Self::rate_at_activation(live_version) {
                            RateAtActivation::At(rate) => rate,
                            RateAtActivation::NotActive => {
                                // Not testable yet: no ticket can name it, and `Σ q_t` has not
                                // started. Requeued so that the start is read while recorded.
                                Self::queue_blob_test(blob_id, &mut state);
                                BlobTickets::<T>::insert(blob_id, state);
                                // The queue: its bounds and entry
                                return weight.saturating_add(db.reads_writes(1, 2));
                            }
                            RateAtActivation::Unknown => {
                                // Conservative: a longer `Σ q_t` only makes `R̄_b` harder to pass
                                log::warn!(
                                    "Ticket rate at activation of version {live_version} unknown; \
                                     counting from Live"
                                );
                                state.rate_at_live
                            }
                        };
                        state.rate_at_active = Some(rate);
                        BlobTickets::<T>::insert(blob_id, state.clone());
                        rate
                    }
                };
                let rate_since_active =
                    CumulativeTicketRate::<T>::get().saturating_sub(rate_at_active);
                let (passed, used) = is_plotted(
                    &params,
                    state.tickets,
                    state.slot_tickets,
                    state.min_segment_tickets,
                    mu,
                    segments,
                    rate_since_active,
                );
                terms += used;
                passed
            }
            DataSegmentStatus::Plotted => true,
            _ => return weight,
        };
        // Every segment's tickets cover enough distinct positions for recovery (an `O(1)` count),
        // and the per-segment bound holds
        let recoverable = plotted && state.covered_segments >= segments && {
            // The histogram is capped: at the cap, the true minimum decides (one read per
            // segment), so a slow blob whose expectation outgrew the cap can still pass
            let min = if state.min_segment_tickets >= params.histogram_cap() {
                blob.data_segments
                    .iter()
                    .map(SegmentTickets::<T>::get)
                    .min()
                    .unwrap_or_default()
            } else {
                state.min_segment_tickets
            };
            let (passed, used) = is_recoverable(&params, min, mu, segments);
            terms += used;
            passed
        };
        weight.saturating_accrue(poisson_bounds_weight::<T>(POISSON_BOUNDS_PER_TEST, terms));

        let target = if recoverable {
            DataSegmentStatus::Recoverable
        } else if plotted && status == DataSegmentStatus::Live {
            DataSegmentStatus::Plotted
        } else {
            return weight;
        };
        state.recoverable = recoverable;
        state.promotion = Some(target);
        BlobTickets::<T>::insert(blob_id, state);
        TicketPromotionBounds::<T>::mutate(|(_head, tail, _next)| {
            TicketPromotions::<T>::insert(
                *tail,
                (blob_id, target, status == DataSegmentStatus::Live),
            );
            *tail += 1;
        });
        weight
    }

    /// Apply queued promotions, up to `max_segments` segments. Each segment moves to the target
    /// status (`Live → Plotted`, and on to `Recoverable` with its counter deleted). When a blob's
    /// last segment is done its events are deposited, and a `Recoverable` blob's ticket record is
    /// deleted. Returns the weight.
    #[cfg(any(test, feature = "runtime-benchmarks"))]
    pub(crate) fn process_promotions(max_segments: u32) -> Weight {
        Self::process_promotions_within(max_segments, &mut OnInitializeBudget::unlimited())
    }

    /// [`Self::process_promotions`] within what remains of `weight_budget`: an entry is visited,
    /// and a segment promoted, only if the weight with it fits. Returns the weight, all spent from
    /// `weight_budget`.
    pub(crate) fn process_promotions_within(
        max_segments: u32,
        weight_budget: &mut OnInitializeBudget,
    ) -> Weight {
        let db = T::DbWeight::get();
        let (mut head, tail, mut next) = TicketPromotionBounds::<T>::get();
        if head == tail {
            weight_budget.consume(db.reads(1));
            return db.reads(1);
        }
        // Benchmark `process_promotions`: one blob's segments promoted (with their counters and
        // position bitmaps deleted) and the blob finished; each further entry visited adds its
        // reads and writes
        let weight_of = |promoted: u32, entries: u64| {
            T::WeightInfo::process_promotions(promoted).saturating_add(
                db.reads_writes(3, 2)
                    .saturating_mul(entries.saturating_sub(1)),
            )
        };
        let mut entries = 0u64;
        let mut promoted = 0u32;
        let mut budget = max_segments;
        while head < tail && budget > 0 && weight_budget.admits(weight_of(promoted, entries + 1)) {
            let entry = TicketPromotions::<T>::get(head);
            let blob = entry.and_then(|(blob_id, ..)| Blobs::<T>::get(blob_id));
            entries += 1;
            // A blob released (or dropped) since it was queued is not promoted: its predicate fired,
            // its ticket counting is gone, and no promotion event may be emitted for it
            let (Some((blob_id, target, from_live)), Some(blob)) = (entry, blob) else {
                TicketPromotions::<T>::remove(head);
                head += 1;
                next = 0;
                continue;
            };
            if blob.released || !BlobTickets::<T>::contains_key(blob_id) {
                TicketPromotions::<T>::remove(head);
                head += 1;
                next = 0;
                continue;
            }
            while (next as usize) < blob.data_segments.len()
                && budget > 0
                && weight_budget.admits(weight_of(promoted + 1, entries))
            {
                let index = blob.data_segments[next as usize];
                // A segment that left `Live` / `Plotted` meanwhile (released) stays as it is
                if DataSegments::<T>::get(index).map(|info| info.status)
                    == Some(DataSegmentStatus::Live)
                {
                    let _ = Self::do_set_data_segment_status(index, DataSegmentStatus::Plotted);
                }
                if target == DataSegmentStatus::Recoverable {
                    let _ = Self::do_set_data_segment_status(index, DataSegmentStatus::Recoverable);
                    // Per-segment counters only until `Recoverable` (AIP-6 Section 5.7)
                    SegmentTickets::<T>::remove(index);
                    SegmentTicketPositions::<T>::remove(index);
                }
                promoted += 1;
                next += 1;
                budget -= 1;
            }
            if (next as usize) < blob.data_segments.len() {
                break;
            }
            // The blob is done. Its ticket state is gone if it was released in the meantime; then
            // nothing was promoted for it and no event is emitted
            let Some(state) = BlobTickets::<T>::get(blob_id) else {
                TicketPromotions::<T>::remove(head);
                head += 1;
                next = 0;
                continue;
            };
            let state = Some(state);
            if from_live {
                let tickets = state.as_ref().map_or(0, |state| state.tickets);
                Self::deposit_event(Event::BlobPlotted {
                    blob_id,
                    hits: tickets,
                });
            }
            if target == DataSegmentStatus::Recoverable {
                // Nothing more counts for it (AIP-6 Section 5.7: counters only until `Recoverable`)
                BlobTickets::<T>::remove(blob_id);
                Self::deposit_event(Event::BlobRecoverable { blob_id });
            } else if let Some(mut state) = state {
                state.promotion = None;
                BlobTickets::<T>::insert(blob_id, state);
            }
            TicketPromotions::<T>::remove(head);
            head += 1;
            next = 0;
        }
        TicketPromotionBounds::<T>::put((head, tail, next));
        // The entry, its blob and blob state read, the entry and blob state written
        let weight = weight_of(promoted, entries);
        weight_budget.consume(weight);
        weight
    }

    /// Delete a blob's ticket counting when its predicate fires (soft expiry): it takes no more
    /// tickets. Returns the weight.
    pub(crate) fn clear_blob_tickets(blob_id: BlobId, segments: &[DataSegmentIndex]) -> Weight {
        BlobTickets::<T>::remove(blob_id);
        for index in segments {
            SegmentTickets::<T>::remove(index);
            SegmentTicketPositions::<T>::remove(index);
        }
        T::DbWeight::get().writes(1 + 2 * segments.len() as u64)
    }
}

/// Most weight of one [`Pallet::test_blob`] (ref time) on a blob of `segments`: its reads, the
/// true minimum read from every segment, three bounds of [`poisson::MAX_TAIL_TERMS`] terms each,
/// and queueing the promotion. A block's tests use at most [`BLOB_TEST_WEIGHT_BUDGET`] plus one
/// such test.
pub fn max_blob_test_weight<T: Config>(segments: u32) -> Weight {
    T::WeightInfo::test_blob(segments).saturating_add(poisson_bounds_weight::<T>(
        POISSON_BOUNDS_PER_TEST,
        POISSON_BOUNDS_PER_TEST * poisson::MAX_TAIL_TERMS,
    ))
}

/// Compute of `bounds` Poisson bounds summing `terms` tail terms in all (benchmark
/// `poisson_tail`: a fixed part per bound, the logarithms and exponential of its first term, and
/// a part per term).
pub fn poisson_bounds_weight<T: Config>(bounds: u64, terms: u64) -> Weight {
    let base = T::WeightInfo::poisson_tail(0);
    let per_term = T::WeightInfo::poisson_tail(1).saturating_sub(base);
    base.saturating_mul(bounds)
        .saturating_add(per_term.saturating_mul(terms))
}

/// Weight of verifying a ticket (benchmark `ticket` of the extension: a data-slot solution at
/// the ticket range, its signature and the ticket's own lookups).
pub fn ticket_verification_weight<T: Config>() -> Weight {
    use crate::extensions::weights::WeightInfo as _;
    T::ExtensionWeightInfo::ticket()
}

/// Weight of counting a ticket at dispatch (benchmark `ticket`: the ticket completes its segment's
/// positions).
pub fn submit_ticket_weight<T: Config>() -> Weight {
    T::WeightInfo::ticket()
}

/// `Plotted` (AIP-6 Section 5.4.3): the lower `1 − ε_P` bounds of `ρ_b` and of `R̄_b` clear `ρ_P`
/// and `R_min / 2`, and every segment has `h_seg` tickets.
///
/// `tickets` (every counted ticket) is the `ρ_b` numerator, against `μ_tickets`, which includes
/// consensus solutions at slots without a block; `slot_tickets` (those at ticket slots) is the
/// `R̄_b` numerator, against `256 n_b Σ q_t`, which runs over blocks since `v_b` became active.
/// With no `Σ q_t` yet there is no replication evidence, and the blob does not pass. Returns the
/// result and the Poisson tail terms summed.
pub fn is_plotted(
    params: &TicketParams,
    tickets: u32,
    slot_tickets: u32,
    min_segment_tickets: u32,
    expected_tickets: u128,
    segments: u32,
    rate_since_active: u128,
) -> (bool, u64) {
    let epsilon = fraction_q64(params.plotted_epsilon.0, params.plotted_epsilon.1);
    if min_segment_tickets < params.min_segment_tickets {
        return (false, 0);
    }
    let (relative, terms) = poisson::lower_bound_at_least_counted(
        tickets,
        expected_tickets,
        params.plotted_ratio,
        epsilon,
    );
    if !relative || rate_since_active == 0 {
        return (false, terms);
    }
    // Expected tickets at one replica per piece: 256 n_b Σ q_t
    let per_replica = rate_since_active
        .saturating_mul(u128::from(PIECES_PER_SEGMENT))
        .saturating_mul(u128::from(segments));
    let (absolute, more) = poisson::lower_bound_at_least_counted(
        slot_tickets,
        per_replica,
        (
            params.min_replication.0,
            params.min_replication.1.saturating_mul(2),
        ),
        epsilon,
    );
    (absolute, terms + more)
}

/// `Recoverable` (AIP-6 Section 5.4.3): the segment with the fewest tickets has a lower `1 − ε_seg`
/// bound of `ρ_j` of at least `ρ_seg`; the bound is monotone in the count, so that segment decides.
pub fn is_recoverable(
    params: &TicketParams,
    min_segment_tickets: u32,
    expected_tickets: u128,
    segments: u32,
) -> (bool, u64) {
    let epsilon = fraction_q64(params.segment_epsilon.0, params.segment_epsilon.1);
    poisson::lower_bound_at_least_counted(
        min_segment_tickets,
        expected_tickets / u128::from(segments.max(1)),
        params.segment_ratio,
        epsilon,
    )
}

/// Ticket submission through the offchain pool, as votes are submitted.
impl<T> Pallet<T>
where
    T: Config + subspace_runtime_primitives::CreateUnsigned<crate::pallet::Call<T>>,
{
    /// PoC-2: submit a storage ticket as an unsigned extrinsic (AIP-6 Section 5.4.4, stage E1).
    ///
    /// The ticket is checked here first, at the state this is called at, as the pool would for
    /// the next block, so that a farmer learns why an invalid ticket was rejected (the pool's
    /// offchain submission reports only that it refused). A ticket is therefore verified twice
    /// on submission; tickets are few (at most `T_blk` a block are useful) and the RPC is unsafe.
    pub fn submit_ticket(
        signed_ticket: SignedTicket<T::AccountId>,
    ) -> Result<(), TicketSubmissionError> {
        let at = frame_system::Pallet::<T>::block_number().saturating_add(One::one());
        Self::check_ticket(&signed_ticket, at, false).map_err(|error| {
            log::debug!("Storage ticket rejected: {error:?}");
            TicketSubmissionError::Invalid(error)
        })?;
        let call = crate::pallet::Call::ticket {
            signed_ticket: sp_std::boxed::Box::new(signed_ticket),
        };
        let ext = T::create_unsigned(call.into());
        frame_system::offchain::SubmitTransaction::<T, crate::pallet::Call<T>>::submit_transaction(
            ext,
        )
        .map_err(|()| {
            log::debug!("Storage ticket refused by the transaction pool");
            TicketSubmissionError::RefusedByPool
        })
    }
}
