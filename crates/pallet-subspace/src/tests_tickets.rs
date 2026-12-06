//! PoC-2: storage tickets and the `Plotted` / `Recoverable` rules (AIP-6 Section 5.4).

use crate::data_segments::{BlobId, DATA_SEGMENT_SOURCE_BYTES, RetentionPredicate};
use crate::mock::{
    RuntimeEvent, RuntimeOrigin, Subspace, System, Test, allow_all_pot_extension,
    create_archived_segment, create_data_slot_signed_vote, new_test_ext, progress_to_block,
};
use crate::poisson::{self, ONE, fraction_q64, poisson_tail_at_most};
use crate::tickets::{
    MIN_SEGMENT_POSITIONS, RateAtActivation, TICKET_POOL_LONGEVITY, TICKET_POOL_QUOTA,
    TICKET_PRIORITY, TicketError, TicketParams, data_slot_position, is_plotted, is_recoverable,
    range_to_rate, ticket_quota_tag, ticket_range_for, unclamped_ticket_range,
};
use crate::{Blobs, DataSegments, Event, pallet};
use frame_support::assert_ok;
use schnorrkel::Keypair;
use sp_consensus_slots::Slot;
use sp_consensus_subspace::{SignedTicket, Ticket};
use subspace_core_primitives::data_slots::DataSegmentStatus;
use subspace_core_primitives::pieces::RecordCommitment;
use subspace_core_primitives::pot::PotOutput;
use subspace_core_primitives::segments::DataSegmentIndex;
use subspace_core_primitives::solutions::{DataSlotWitness, RewardSignature, SolutionRange};
use subspace_core_primitives::{REWARD_SIGNING_CONTEXT, TICKET_SIGNING_CONTEXT};

fn q(x: f64) -> u128 {
    (x * ONE as f64) as u128
}

/// Garwood lower bounds `λ_L(k) = ½ χ²_{2k}(10^-3)`, computed with mpmath (40 digits) and checked
/// against scipy's `chi2.ppf`; the Wilson-Hilferty approximation `plotted_stats/sim.py` uses is
/// listed for comparison (it is off by up to 0.025 absolute at small `k`, and negative at `k = 1`).
#[allow(clippy::excessive_precision)]
const GARWOOD_1E3: [(u32, f64, f64); 15] = [
    // (k, exact λ_L, Wilson-Hilferty in sim.py)
    (1, 0.0010005003335835335, -0.0028138375745075488),
    (2, 0.045402017769489557, 0.020177044224004164),
    (4, 0.42855241362842297, 0.3822495587573278),
    (5, 0.73937173191783252, 0.6914151147666491),
    (10, 2.9605203727437596, 2.9163633020623854),
    (20, 8.958213267626013, 8.922886721147755),
    (40, 23.259937964583782, 23.233339816781182),
    (48, 29.39943915459496, 29.374899059155553),
    (60, 38.877570212654556, 38.8553887511171),
    (96, 68.54511805107091, 68.5273263238425),
    (100, 71.921397495000407, 71.9039511631907),
    (200, 159.12980117448907, 159.11742977940213),
    (1000, 905.12079093497662, 905.115910515695),
    (10000, 9693.8243858237259, 9693.825684696803),
    (100000, 99025.631890500918, 99025.64144836113),
];

#[test]
fn poisson_bound_matches_reference_vectors() {
    let epsilon = fraction_q64(1, 1000);
    for (k, lambda_lower, _wilson_hilferty) in GARWOOD_1E3 {
        // The bound clears λ just below λ_L and not just above: agreement to a relative 10^-6
        assert!(
            poisson_tail_at_most(k, q(lambda_lower * (1.0 - 1e-6)), epsilon),
            "k = {k}: λ just below λ_L must pass"
        );
        assert!(
            !poisson_tail_at_most(k, q(lambda_lower * (1.0 + 1e-6)), epsilon),
            "k = {k}: λ just above λ_L must fail"
        );
    }
    // Tighter at moderate k: a relative 10^-9
    for (k, lambda_lower, _) in GARWOOD_1E3.iter().filter(|(k, ..)| (4..=1000).contains(k)) {
        assert!(poisson_tail_at_most(
            *k,
            q(lambda_lower * (1.0 - 1e-9)),
            epsilon
        ));
        assert!(!poisson_tail_at_most(
            *k,
            q(lambda_lower * (1.0 + 1e-9)),
            epsilon
        ));
    }
}

#[test]
fn poisson_bound_edges() {
    let epsilon = fraction_q64(1, 1000);
    // No observations never pass; no expectation always does for k ≥ 1
    assert!(!poisson_tail_at_most(0, q(0.5), epsilon));
    assert!(poisson_tail_at_most(1, 0, epsilon));
    // At or above the mean never passes
    assert!(!poisson_tail_at_most(10, q(10.0), epsilon));
    assert!(!poisson_tail_at_most(10, q(11.0), epsilon));
    // Far above the mean passes at once (first term underflows)
    assert!(poisson_tail_at_most(u32::MAX, q(1.0), epsilon));
    assert!(poisson_tail_at_most(1_000_000, q(10.0), epsilon));
    // Relative rates: λ = ratio · mean
    assert!(poisson::lower_bound_at_least(48, q(48.0), (3, 5), epsilon));
    assert!(!poisson::lower_bound_at_least(40, q(40.0), (3, 5), epsilon));
    assert!(!poisson::lower_bound_at_least(48, 0, (3, 5), epsilon));
}

/// Exhaustive cross-check of the bound against the exact tail computed in floating point (log
/// domain, summed to convergence), away from the threshold.
#[test]
fn poisson_bound_matches_float_tail() {
    fn ln_factorial(k: u32) -> f64 {
        (1..=k).map(|i| f64::from(i).ln()).sum()
    }
    fn tail(k: u32, lambda: f64) -> f64 {
        let mut ln_term = -lambda + f64::from(k) * lambda.ln() - ln_factorial(k);
        let mut sum = 0.0;
        let mut i = k;
        loop {
            let term = ln_term.exp();
            sum += term;
            if term < sum * 1e-17 || i > k + 1_000_000 {
                return sum;
            }
            i += 1;
            ln_term += lambda.ln() - f64::from(i).ln();
        }
    }
    let epsilon = 1e-3;
    let mut checked = 0;
    for lambda in [0.01, 0.3, 1.0, 2.5, 7.0, 20.0, 64.0, 333.3, 5_000.0] {
        for k in (0..400u32).chain([1_000, 6_000, 10_000]) {
            let exact = if k == 0 { 1.0 } else { tail(k, lambda) };
            if (exact - epsilon).abs() < epsilon * 1e-6 {
                continue;
            }
            assert_eq!(
                poisson_tail_at_most(k, q(lambda), fraction_q64(1, 1000)),
                exact <= epsilon,
                "k {k}, λ {lambda}, tail {exact}"
            );
            checked += 1;
        }
    }
    assert!(checked > 3_000);
}

/// `r_t` from AIP-6 Section 5.4.1, against `aip-6-analysis/tickets/ticket_capacity.py`: at today's
/// plotting (10,000 sectors a day of 1,000 pieces, φ = 0.5) and N = 541,000, at `E_P` = 200,
/// λ ≈ 0.0141 tickets per replica-piece a day, about 620 times the consensus rate per piece.
#[test]
fn ticket_range_follows_aip6() {
    let params = TicketParams::AIP6;
    let range = unclamped_ticket_range(&params, Some(10_000), 500, 541_000).unwrap();
    let per_day = range_to_rate(range) as f64 / ONE as f64 * 14_400.0;
    let e_p = f64::from(params.expected_tickets_per_segment);
    assert_eq!(e_p, 200.0);
    let expected = 2.0 * e_p * (500.0 * 10_000.0 / 541_000.0) / (512.0f64 * 512.0);
    assert!(
        (per_day / expected - 1.0).abs() < 1e-6,
        "{per_day} vs {expected}"
    );
    // Consensus rate per piece: 14,400 (1 + 9.93) solutions a day over 6.9e9 pieces
    let consensus = 14_400.0 * 10.93 / 6.9e9;
    let ratio = per_day / consensus;
    assert!((600.0..640.0).contains(&ratio), "ratio {ratio}");

    // Clamping: no estimate, no data slots or no live set give the floor
    let floor = 1_000;
    assert_eq!(ticket_range_for(&params, None, 500, 1, floor), floor);
    assert_eq!(ticket_range_for(&params, Some(10), 0, 1, floor), floor);
    assert_eq!(ticket_range_for(&params, Some(10), 500, 0, floor), floor);
    let dev = TicketParams {
        min_range_multiplier: 16,
        ..params
    };
    assert_eq!(ticket_range_for(&dev, None, 500, 1, floor), 16 * floor);
    // Capped at MAX
    assert_eq!(
        ticket_range_for(&params, Some(u64::MAX), 1000, 1, floor),
        SolutionRange::MAX
    );
}

// ---------------------------------------------------------------------------------------------
// Rules, by simulation (as `aip-6-analysis/plotted_stats/sim.py`, with the exact bound)

/// SplitMix64 and Poisson sampling by inversion, deterministic.
struct Rng(u64);
impl Rng {
    fn next_f64(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn poisson(&mut self, lambda: f64) -> u32 {
        // Sum of unit-rate Poissons for large λ keeps exp(-λ) representable
        let mut total = 0;
        let mut rest = lambda;
        while rest > 0.0 {
            let step = rest.min(20.0);
            rest -= step;
            let (mut k, mut p, l) = (0, 1.0, (-step).exp());
            loop {
                p *= self.next_f64();
                if p <= l {
                    break;
                }
                k += 1;
            }
            total += k;
        }
        total
    }
}

/// Outcome of one simulated blob: era at which it became `Plotted`, and `Recoverable`.
fn simulate_blob(
    rng: &mut Rng,
    rho_segments: &[f64],
    tickets_per_era: f64,
    replication: f64,
    eras: u32,
) -> (Option<u32>, Option<u32>) {
    let params = TicketParams::AIP6;
    let n = rho_segments.len() as u32;
    let cap = params.histogram_cap();
    let mut counts = vec![0u32; rho_segments.len()];
    let mut mu = 0.0;
    let (mut plotted, mut recoverable) = (None, None);
    for era in 1..=eras {
        // Expected tickets on the whole blob at ρ = 1 this era
        mu += tickets_per_era;
        for (count, rho) in counts.iter_mut().zip(rho_segments) {
            *count += rng.poisson(rho * tickets_per_era / f64::from(n));
        }
        let total: u32 = counts.iter().sum();
        let min = counts.iter().copied().min().unwrap().min(cap);
        // 256 n Σ q: expected tickets at one replica per piece
        let rate_since_live = q(mu / replication / 256.0 / f64::from(n));
        if plotted.is_none() && is_plotted(&params, total, total, min, q(mu), n, rate_since_live).0
        {
            plotted = Some(era);
        }
        if plotted.is_some() && is_recoverable(&params, min, q(mu), n).0 {
            recoverable = Some(era);
            break;
        }
    }
    (plotted, recoverable)
}

/// AIP-6 Section 5.4.3: honest blobs (every piece held by `R_min` = 2 replicas) become `Plotted`
/// and then `Recoverable` by the Poisson bounds (position coverage is tested separately).
#[test]
fn honest_blobs_become_plotted_then_recoverable() {
    let mut rng = Rng(1);
    for (segments, median_bound) in [(1usize, 20), (8, 30), (64, 40)] {
        let mut eras = (0..50)
            .map(|_| {
                // About 4 tickets per segment an era
                let (plotted, recoverable) = simulate_blob(
                    &mut rng,
                    &vec![1.0; segments],
                    4.0 * segments as f64,
                    2.0,
                    200,
                );
                let (plotted, recoverable) = (plotted.unwrap(), recoverable.unwrap());
                assert!(plotted <= recoverable);
                recoverable
            })
            .collect::<Vec<_>>();
        eras.sort();
        // Single-test pass at the median: about 46 expected tickets per segment for 1 segment,
        // 96 for 8, 144 for 64 (the weakest of many segments decides; covering 128 positions,
        // about 177 tickets a segment, is not simulated here)
        assert!(
            eras[25] <= median_bound,
            "{segments} segments: median era {}",
            eras[25]
        );
    }
}

/// AIP-6 Section 5.4.3: a blob with one segment withheld 129/256 (ρ_j ≈ 0.496) never becomes
/// `Recoverable`, while the blob-wide rule lets it become `Plotted`.
#[test]
fn blob_with_withheld_segment_never_becomes_recoverable() {
    let mut rng = Rng(2);
    let withheld = 127.0 / 256.0;
    for segments in [8usize, 64] {
        let mut plotted = 0;
        for _ in 0..50 {
            let mut rho = vec![1.0; segments];
            rho[segments / 2] = withheld;
            let (p, r) = simulate_blob(&mut rng, &rho, 4.0 * segments as f64, 2.0, 200);
            assert_eq!(r, None, "{segments} segments");
            plotted += usize::from(p.is_some());
        }
        assert!(
            plotted >= 45,
            "{segments} segments: {plotted} of 50 plotted"
        );
    }
}

/// The replication floor: tickets from one replica per piece of a quarter of the pieces (`R̄ =
/// 0.25 < R_min / 2`) never make a blob `Plotted`, even when `ρ_b` passes.
#[test]
fn replication_floor_blocks_plotted() {
    let mut rng = Rng(3);
    for _ in 0..20 {
        let (plotted, _) = simulate_blob(&mut rng, &[1.0; 4], 16.0, 0.25, 100);
        assert_eq!(plotted, None);
    }
}

// ---------------------------------------------------------------------------------------------
// The pallet: ticket verification, counting and the rules

const BLOB: BlobId = [7; 32];

fn source_commitments(rotate: usize) -> Vec<RecordCommitment> {
    let archived = create_archived_segment();
    let mut commitments = archived
        .pieces
        .source_pieces()
        .map(|piece| *piece.commitment())
        .collect::<Vec<_>>();
    commitments.rotate_left(rotate);
    commitments
}

/// A `Live` blob of `segments` segments; returns its data segments.
fn live_blob(blob_id: BlobId, segments: u32) -> Vec<DataSegmentIndex> {
    assert_ok!(Subspace::open_blob(
        RuntimeOrigin::signed(1),
        blob_id,
        RetentionPredicate::Never,
        [0; 32],
        1,
        segments,
        1 + u64::from(segments - 1) * DATA_SEGMENT_SOURCE_BYTES,
        1,
    ));
    for segment in 0..segments {
        assert_ok!(Subspace::add_records(
            RuntimeOrigin::signed(1),
            blob_id,
            segment,
            source_commitments(segment as usize)
        ));
    }
    assert_ok!(Subspace::close_blob(RuntimeOrigin::signed(1), blob_id));
    assert_ok!(Subspace::set_blob_live(RuntimeOrigin::root(), blob_id));
    Blobs::<Test>::get(blob_id).unwrap().data_segments
}

fn status(index: DataSegmentIndex) -> DataSegmentStatus {
    DataSegments::<Test>::get(index).unwrap().status
}

/// `H = 0`; a one-segment blob `Live` at block 2 whose data segment holds the mock archived
/// segment's pieces, listed at version 1 (active from block 5); every era's ticket range `MAX`.
/// At block 6, returns the witness.
fn setup(keypair: &Keypair) -> DataSlotWitness {
    progress_to_block(keypair, 2, 1);
    assert_ok!(Subspace::set_history_slots(RuntimeOrigin::root(), 0));
    let segment = live_blob(BLOB, 1)[0];
    // The mock's solutions use the archived segment's pieces
    DataSegments::<Test>::mutate(segment, |info| {
        info.as_mut().unwrap().commitment = create_archived_segment()
            .segment_header
            .segment_commitment()
    });
    assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
    progress_to_block(keypair, 6, 1);
    open_ranges();
    let (data_segment, live_set_proof) = Subspace::live_set_membership(1, 0).unwrap();
    assert_eq!(data_segment, segment);
    DataSlotWitness {
        version: 1,
        live_set_len: 1,
        live_set_proof,
        data_segment,
    }
}

/// Every known ticket era at range `MAX`, any solution a vote
fn open_ranges() {
    for era in 0..10 {
        pallet::TicketEras::<Test>::mutate(era, |info| {
            if let Some(info) = info {
                info.range = SolutionRange::MAX;
            }
        });
    }
    pallet::SolutionRanges::<Test>::mutate(|ranges| {
        ranges.current = 0;
        ranges.voting_current = u64::MAX;
    });
}

fn slot_of_block(block: u64) -> Slot {
    pallet::TicketSlotOfBlock::<Test>::get(block).unwrap()
}

fn sign(keypair: &Keypair, ticket: Ticket<u64>) -> SignedTicket<u64> {
    let signature = RewardSignature::from(
        keypair
            .sign(schnorrkel::signing_context(TICKET_SIGNING_CONTEXT).bytes(ticket.hash().as_ref()))
            .to_bytes(),
    );
    SignedTicket { ticket, signature }
}

/// A signed ticket at `slot` from the mock's data-slot solution.
fn make_ticket(keypair: &Keypair, slot: Slot, witness: DataSlotWitness) -> SignedTicket<u64> {
    let vote = create_data_slot_signed_vote(
        keypair,
        2,
        Default::default(),
        slot,
        create_archived_segment(),
        witness,
        1,
    );
    sign(
        keypair,
        Ticket::V0 {
            slot,
            solution: vote.vote.solution().clone(),
            proof_of_time: PotOutput::default(),
        },
    )
}

fn check(ticket: &SignedTicket<u64>) -> Result<(), TicketError> {
    Subspace::check_ticket(ticket, System::block_number(), true).map(|_| ())
}

#[test]
fn ticket_slots_are_recorded_and_pruned() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 3, 1);
        for block in 1..=3 {
            let slot = slot_of_block(block);
            let info = pallet::TicketSlots::<Test>::get(slot).unwrap();
            assert_eq!(
                (info.proof_of_time, info.block),
                (PotOutput::default(), block)
            );
            assert_eq!(info.history_size, Subspace::history_size());
            assert_eq!(info.active_version, None);
        }
        // W_t = 4 eras of 4 blocks: block 1 is dropped at block 18
        progress_to_block(&keypair, 17, 1);
        assert!(pallet::TicketSlotOfBlock::<Test>::get(1).is_some());
        progress_to_block(&keypair, 18, 1);
        assert!(pallet::TicketSlotOfBlock::<Test>::get(1).is_none());
        assert_eq!(pallet::TicketSlots::<Test>::iter().count(), 17);
        // Eras 0..=4 have parameters; the first blocks of eras start them
        assert!(pallet::TicketEras::<Test>::get(4).is_some());
        assert_eq!(pallet::TicketEras::<Test>::get(1).unwrap().start_block, 5);
    });
}

#[test]
fn valid_ticket_is_counted_once() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let witness = setup(&keypair);
        let ticket = make_ticket(&keypair, slot_of_block(5), witness);
        assert_eq!(check(&ticket), Ok(()));
        // The pool sees it valid for the next block, tagged by its identifier and its slot in the
        // farmer's quota, at the lowest priority, for at most `TICKET_POOL_LONGEVITY` blocks
        let (validity, _) = Subspace::validate_ticket(&ticket).unwrap();
        assert_eq!(validity.provides.len(), 2);
        assert_eq!(validity.priority, TICKET_PRIORITY);
        assert!((1..=TICKET_POOL_LONGEVITY).contains(&validity.longevity));

        assert_ok!(Subspace::ticket(
            RuntimeOrigin::from(crate::RawOrigin::ValidatedUnsigned),
            Box::new(ticket.clone())
        ));
        let segment = DataSegmentIndex(0);
        assert_eq!(pallet::SegmentTickets::<Test>::get(segment), 1);
        // Its piece's position, as verification derives it, is the one bit set
        let position = data_slot_position(ticket.ticket.solution());
        let bits = pallet::SegmentTicketPositions::<Test>::get(segment);
        assert_eq!(bits.iter().map(|byte| byte.count_ones()).sum::<u32>(), 1);
        assert_ne!(bits[usize::from(position / 8)] & (1 << (position % 8)), 0);
        let state = pallet::BlobTickets::<Test>::get(BLOB).unwrap();
        assert_eq!(state.tickets, 1);
        assert_eq!(state.min_segment_tickets, 1);
        assert_eq!(state.live_version, Some(1));
        assert_eq!(pallet::TicketsInBlock::<Test>::get(), 1);
        System::assert_has_event(RuntimeEvent::Subspace(Event::TicketCounted {
            blob_id: BLOB,
            data_segment: segment,
        }));
        // Duplicate
        assert_eq!(check(&ticket), Err(TicketError::Duplicate));
        // Only through the extension's origin
        assert!(Subspace::ticket(RuntimeOrigin::none(), Box::new(ticket)).is_err());
    });
}

#[test]
fn invalid_tickets_are_rejected() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let witness = setup(&keypair);
        let slot = slot_of_block(5);
        let ticket = make_ticket(&keypair, slot, witness.clone());
        assert_eq!(check(&ticket), Ok(()));

        // Out of range: the era's range is too narrow for this solution
        let era = Subspace::ticket_era_of(5);
        pallet::TicketEras::<Test>::mutate(era, |info| info.as_mut().unwrap().range = 1);
        assert_eq!(check(&ticket), Err(TicketError::InvalidSolution));
        open_ranges();

        // History slot instead of data slot: no data-slot witness
        let mut history = ticket.ticket.clone();
        let Ticket::V0 { solution, .. } = &mut history;
        solution.data_slot = None;
        assert_eq!(
            check(&sign(&keypair, history)),
            Err(TicketError::NotDataSlot)
        );

        // Wrong version in the witness: a later one than active at the slot, and an earlier one
        // (version 0) whose seed and list do not match the solution
        for (version, error) in [
            (2, TicketError::PlottedAfterSlot),
            (0, TicketError::InvalidSolution),
        ] {
            let mut wrong_version = ticket.ticket.clone();
            let Ticket::V0 { solution, .. } = &mut wrong_version;
            solution.data_slot.as_mut().unwrap().version = version;
            assert_eq!(check(&sign(&keypair, wrong_version)), Err(error));
        }

        // Bad signature
        let mut bad_signature = ticket.clone();
        bad_signature.signature = RewardSignature::from([1; RewardSignature::SIZE]);
        assert_eq!(check(&bad_signature), Err(TicketError::BadSignature));
        // A signature over another ticket
        let mut resigned = ticket.clone();
        resigned.signature = make_ticket(&keypair, slot_of_block(4), witness.clone()).signature;
        assert_eq!(check(&resigned), Err(TicketError::BadSignature));

        // A slot with no block, and a wrong PoT output for a block's slot
        let no_block = make_ticket(&keypair, Slot::from(10_000), witness.clone());
        assert_eq!(check(&no_block), Err(TicketError::UnknownTicketSlot));
        let mut wrong_pot = ticket.ticket.clone();
        let Ticket::V0 { proof_of_time, .. } = &mut wrong_pot;
        *proof_of_time = PotOutput::from([1; PotOutput::SIZE]);
        assert_eq!(
            check(&sign(&keypair, wrong_pot)),
            Err(TicketError::UnknownTicketSlot)
        );

        // Slot not after the blob became `Live` (block 2)
        let mut state = pallet::BlobTickets::<Test>::get(BLOB).unwrap();
        let live_slot = state.live_slot;
        state.live_slot = slot;
        pallet::BlobTickets::<Test>::insert(BLOB, state.clone());
        assert_eq!(check(&ticket), Err(TicketError::SlotBeforeLive));
        state.live_slot = live_slot;
        pallet::BlobTickets::<Test>::insert(BLOB, state);

        // Plotted after the slot: at block 4 no version was active yet (version 1 is active from
        // block 5), and a sector newer than the slot's history size
        let before_version = make_ticket(&keypair, slot_of_block(4), witness.clone());
        assert_eq!(check(&before_version), Err(TicketError::PlottedAfterSlot));
        pallet::TicketSlots::<Test>::mutate(slot, |info| {
            info.as_mut().unwrap().history_size =
                subspace_core_primitives::segments::HistorySize::new(
                    core::num::NonZeroU64::new(1).unwrap(),
                );
        });
        assert_eq!(check(&ticket), Ok(()));
        let mut newer = ticket.ticket.clone();
        let Ticket::V0 { solution, .. } = &mut newer;
        solution.history_size = subspace_core_primitives::segments::HistorySize::new(
            core::num::NonZeroU64::new(2).unwrap(),
        );
        assert_eq!(
            check(&sign(&keypair, newer)),
            Err(TicketError::PlottedAfterSlot)
        );

        // Outside W_t: 4 eras of 4 blocks after block 5
        assert!(Subspace::check_ticket(&ticket, 21, true).is_ok());
        assert_eq!(
            Subspace::check_ticket(&ticket, 22, true).map(|_| ()),
            Err(TicketError::OutsideWindow)
        );

        // More than T_blk in the block (pool validation does not count the block)
        pallet::TicketsInBlock::<Test>::put(TicketParams::AIP6.max_tickets_per_block);
        assert_eq!(check(&ticket), Err(TicketError::BlockFull));
        assert!(Subspace::validate_ticket(&ticket).is_ok());
        pallet::TicketsInBlock::<Test>::kill();

        // Non-candidate: a root-registered segment (no blob), and a `Recoverable` blob
        let mut state = pallet::BlobTickets::<Test>::get(BLOB).unwrap();
        state.recoverable = true;
        pallet::BlobTickets::<Test>::insert(BLOB, state.clone());
        assert_eq!(check(&ticket), Err(TicketError::NotCandidate));
        state.recoverable = false;
        pallet::BlobTickets::<Test>::insert(BLOB, state);
        DataSegments::<Test>::mutate(witness.data_segment, |info| {
            info.as_mut().unwrap().blob = None
        });
        assert_eq!(check(&ticket), Err(TicketError::NotCandidate));
        DataSegments::<Test>::mutate(witness.data_segment, |info| {
            info.as_mut().unwrap().blob = Some(BLOB)
        });
        for to in [DataSegmentStatus::Plotted, DataSegmentStatus::Recoverable] {
            assert_ok!(Subspace::force_data_segment_status(
                RuntimeOrigin::root(),
                witness.data_segment,
                to
            ));
        }
        assert_eq!(check(&ticket), Err(TicketError::NotCandidate));
    });
}

/// Ticket identifiers are deleted once their era's tickets can no longer be included.
#[test]
fn ticket_ids_are_pruned_after_the_window() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let witness = setup(&keypair);
        let ticket = make_ticket(&keypair, slot_of_block(5), witness);
        assert_ok!(Subspace::ticket(
            RuntimeOrigin::from(crate::RawOrigin::ValidatedUnsigned),
            Box::new(ticket)
        ));
        // Block 5 is in era 1; tickets of era 1 can be included up to era 5, deleted in era 6
        assert_eq!(pallet::TicketIds::<Test>::iter_prefix(1).count(), 1);
        progress_to_block(&keypair, 24, 1);
        assert_eq!(pallet::TicketIds::<Test>::iter_prefix(1).count(), 1);
        progress_to_block(&keypair, 26, 1);
        assert_eq!(pallet::TicketIds::<Test>::iter_prefix(1).count(), 0);
    });
}

/// Consensus data-slot solutions add to `μ_tickets` at their version, in a Fenwick tree: suffix
/// sums from `v_b` count only solutions at or after it; and on a candidate segment they count as
/// tickets, once per identifier.
#[test]
fn consensus_solutions_feed_expectation_and_count_as_tickets() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let witness = setup(&keypair);
        let era = pallet::TicketEras::<Test>::get(Subspace::ticket_era_of(6)).unwrap();
        let public_key = subspace_core_primitives::PublicKey::from(keypair.public.to_bytes());
        let at_version = |version| DataSlotWitness {
            version,
            ..witness.clone()
        };
        // At a ticket slot: weight β · r_t / r_v = β (both MAX), over |live_1| = 1
        Subspace::note_data_slot_solution(
            public_key,
            0,
            Default::default(),
            slot_of_block(5),
            &witness,
            0,
        );
        let beta = era.ticket_slot_share;
        assert_eq!(Subspace::expected_blob_tickets(1, 1), beta);
        // It also counted as a ticket
        assert_eq!(pallet::BlobTickets::<Test>::get(BLOB).unwrap().tickets, 1);
        // The same identifier again: expectation grows, the ticket is not counted again
        Subspace::note_data_slot_solution(
            public_key,
            0,
            Default::default(),
            slot_of_block(5),
            &witness,
            0,
        );
        assert_eq!(pallet::BlobTickets::<Test>::get(BLOB).unwrap().tickets, 1);
        // At a slot without a block: weight β + 1
        Subspace::note_data_slot_solution(
            public_key,
            0,
            Default::default(),
            Slot::from(9_999),
            &witness,
            0,
        );
        assert_eq!(Subspace::expected_blob_tickets(1, 1), 3 * beta + ONE);
        assert_eq!(pallet::BlobTickets::<Test>::get(BLOB).unwrap().tickets, 2);
        // Only the one at a ticket slot is evidence of replication
        assert_eq!(
            pallet::BlobTickets::<Test>::get(BLOB).unwrap().slot_tickets,
            1
        );
        // A later version adds to suffixes from it and before it, not after
        assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
        Subspace::note_data_slot_solution(
            public_key,
            1,
            Default::default(),
            slot_of_block(6),
            &at_version(2),
            0,
        );
        assert_eq!(Subspace::expected_blob_tickets(1, 1), 4 * beta + ONE);
        assert_eq!(Subspace::expected_blob_tickets(1, 2), beta);
        assert_eq!(Subspace::expected_blob_tickets(1, 3), 0);
        // n_b scales it
        assert_eq!(Subspace::expected_blob_tickets(3, 2), 3 * beta);
    });
}

/// Count `n` tickets on `segment` of `BLOB`, at distinct identifiers, on positions following
/// the identifiers (`n` consecutive tickets cover `min(n, 256)` distinct positions).
fn add_tickets(segment: DataSegmentIndex, n: u32, first: &mut u64) {
    for _ in 0..n {
        *first += 1;
        add_ticket_at(segment, (*first % 256) as u16, *first);
    }
}

/// Count a ticket with identifier slot `id` on piece `position` of `segment` of `BLOB`.
fn add_ticket_at(segment: DataSegmentIndex, position: u16, id: u64) {
    Subspace::count_ticket(
        0,
        (Default::default(), 0, Default::default(), Slot::from(id)),
        segment,
        BLOB,
        position,
        true,
    );
}

/// End to end through the pallet: an honest two-segment blob becomes `Plotted`, then
/// `Recoverable` at an era boundary, and its per-segment counters are deleted; a blob with a
/// withheld segment becomes `Plotted` and never `Recoverable`.
#[test]
fn blobs_are_tested_at_era_boundaries() {
    for withheld in [false, true] {
        new_test_ext(allow_all_pot_extension()).execute_with(|| {
            let keypair = Keypair::generate();
            progress_to_block(&keypair, 2, 1);
            let segments = live_blob(BLOB, 2);
            assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
            assert_eq!(
                pallet::BlobTickets::<Test>::get(BLOB).unwrap().live_version,
                Some(1)
            );
            progress_to_block(&keypair, 6, 1);
            // μ = 2 · 130 expected tickets at ρ = 1, and enough replication for R̄
            pallet::TicketWeightTotal::<Test>::put(q(130.0));
            // Its version became active at block 5, which recorded the start of `Σ q_t`
            let rate_at_active = pallet::TicketRateAtActivation::<Test>::get(1).unwrap();
            pallet::CumulativeTicketRate::<Test>::put(rate_at_active + q(0.1));

            let mut id = 0;
            // Era 1 (blocks 5..=8): segment 0 gets 130, segment 1 gets 130 or 65 (ρ_j = 0.5), each
            // on as many distinct positions (`Recoverable` needs 128 of them per segment)
            add_tickets(segments[0], 130, &mut id);
            add_tickets(segments[1], if withheld { 65 } else { 130 }, &mut id);
            assert_eq!(status(segments[0]), DataSegmentStatus::Live);
            // Tested in the first block of the next era
            progress_to_block(&keypair, 8, 1);
            assert_eq!(status(segments[0]), DataSegmentStatus::Live);
            progress_to_block(&keypair, 9, 1);
            // Tested at block 9; its segments move at the next block
            assert_eq!(status(segments[0]), DataSegmentStatus::Live);
            progress_to_block(&keypair, 10, 1);
            // Honest: `Plotted` and `Recoverable` in the same test
            assert_eq!(
                status(segments[0]),
                if withheld {
                    DataSegmentStatus::Plotted
                } else {
                    DataSegmentStatus::Recoverable
                }
            );
            System::assert_has_event(RuntimeEvent::Subspace(Event::BlobPlotted {
                blob_id: BLOB,
                hits: if withheld { 195 } else { 260 },
            }));
            if withheld {
                assert_eq!(status(segments[1]), DataSegmentStatus::Plotted);
                assert_eq!(pallet::SegmentTickets::<Test>::get(segments[1]), 65);
                // More tickets on the good segment only never help the withheld one
                add_tickets(segments[0], 500, &mut id);
                progress_to_block(&keypair, 14, 1);
                assert_eq!(status(segments[1]), DataSegmentStatus::Plotted);
            } else {
                for segment in &segments {
                    assert_eq!(status(*segment), DataSegmentStatus::Recoverable);
                    assert_eq!(pallet::SegmentTickets::<Test>::get(segment), 0);
                    assert!(!pallet::SegmentTicketPositions::<Test>::contains_key(
                        segment
                    ));
                }
                System::assert_has_event(RuntimeEvent::Subspace(Event::BlobRecoverable {
                    blob_id: BLOB,
                }));
                // Its ticket record is deleted
                assert!(pallet::BlobTickets::<Test>::get(BLOB).is_none());
                // Still counts for solutions
                assert_eq!(pallet::CountingDataSegments::<Test>::get(), 2);
            }
        });
    }
}

/// Only blobs that received tickets in an era are tested at its end, and at most `B_test` per block.
#[test]
fn only_touched_blobs_are_tested() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 2, 1);
        live_blob(BLOB, 1);
        // Listing queues nothing
        assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
        progress_to_block(&keypair, 6, 1);
        assert_eq!(pallet::TicketTestQueueBounds::<Test>::get(), (0, 0, 0));
        let mut id = 0;
        add_tickets(DataSegmentIndex(0), 3, &mut id);
        // Queued once per era
        assert_eq!(pallet::TicketTestQueueBounds::<Test>::get(), (0, 0, 1));
        progress_to_block(&keypair, 9, 1);
        assert_eq!(pallet::TicketTestQueueBounds::<Test>::get(), (1, 1, 1));
        // Its test read the start of `Σ q_t` recorded at activation
        assert_eq!(
            pallet::BlobTickets::<Test>::get(BLOB)
                .unwrap()
                .rate_at_active,
            pallet::TicketRateAtActivation::<Test>::get(1)
        );
        add_tickets(DataSegmentIndex(0), 1, &mut id);
        assert_eq!(pallet::TicketTestQueueBounds::<Test>::get(), (1, 1, 2));
    });
}

/// Dev-chain finding: `R̄_b`'s `Σ q_t` starts when the blob's version becomes active, not at
/// `Live`. Before that the blob is not tested (and requeued), and `q_t` accrued between `Live` and
/// activation does not count.
#[test]
fn ticket_rate_counts_from_activation() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 2, 1);
        let segments = live_blob(BLOB, 1);
        let rate_at_live = pallet::BlobTickets::<Test>::get(BLOB).unwrap().rate_at_live;
        // Listed at version 1, created at block 2: active from block 5 (D_v = 3)
        assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
        progress_to_block(&keypair, 3, 1);
        // A large `Σ q_t` accrues before activation
        let before_activation = q(1_000.0);
        pallet::CumulativeTicketRate::<Test>::mutate(|rate| *rate += before_activation);
        assert_eq!(Subspace::rate_at_activation(1), RateAtActivation::NotActive);
        assert_eq!(pallet::TicketRateAtActivation::<Test>::get(1), None);

        // Not testable before activation, however many tickets (μ = 0 here keeps the automatic
        // test at block 5 from passing)
        let mut id = 0;
        add_tickets(segments[0], 100, &mut id);
        Subspace::test_blob(BLOB);
        let state = pallet::BlobTickets::<Test>::get(BLOB).unwrap();
        assert_eq!((state.promotion, state.rate_at_active), (None, None));
        // Still queued (once for era 0)
        assert_eq!(state.queued_era, Some(0));

        // The start is `CumulativeTicketRate` before block 5, recorded at block 5 and read by the
        // test at block 5 (the tickets above queued the blob in era 0)
        progress_to_block(&keypair, 4, 1);
        let before_block_5 = pallet::CumulativeTicketRate::<Test>::get();
        progress_to_block(&keypair, 6, 1);
        assert_eq!(
            pallet::TicketRateAtActivation::<Test>::get(1),
            Some(before_block_5)
        );
        assert_eq!(
            Subspace::rate_at_activation(1),
            RateAtActivation::At(before_block_5)
        );
        let state = pallet::BlobTickets::<Test>::get(BLOB).unwrap();
        assert_eq!(state.rate_at_active, Some(before_block_5));
        assert_eq!(state.promotion, None);
        assert!(before_block_5 >= rate_at_live + before_activation);

        // 100 tickets against 50 expected at one replica per piece since activation: `Plotted`.
        // Counted from `Live`, the expectation would include the large accrual and fail.
        pallet::TicketWeightTotal::<Test>::put(q(40.0));
        let since_active = q(50.0 / 256.0);
        pallet::CumulativeTicketRate::<Test>::put(before_block_5 + since_active);
        let mu = Subspace::expected_blob_tickets(1, 1);
        let params = TicketParams::AIP6;
        assert!(
            !is_plotted(
                &params,
                100,
                100,
                100,
                mu,
                1,
                before_block_5 + since_active - rate_at_live
            )
            .0
        );
        Subspace::test_blob(BLOB);
        // (Not `Recoverable`: 100 positions, fewer than 128)
        assert_eq!(
            pallet::BlobTickets::<Test>::get(BLOB).unwrap().promotion,
            Some(DataSegmentStatus::Plotted)
        );
    });
}

/// A version that was never itself active (a later one was created within `D_v`) starts its
/// `Σ q_t` when the first later version becomes active.
#[test]
fn skipped_version_counts_from_next_activation() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 2, 1);
        live_blob(BLOB, 1);
        // Versions 1 and 2 created at block 2: both active from block 5, version 2 the active one
        assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
        assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
        progress_to_block(&keypair, 6, 1);
        assert_eq!(pallet::TicketRateAtActivation::<Test>::get(1), None);
        let start = pallet::TicketRateAtActivation::<Test>::get(2).unwrap();
        assert_eq!(Subspace::rate_at_activation(1), RateAtActivation::At(start));
        // Nothing recorded at or after an unknown version
        assert_eq!(Subspace::rate_at_activation(100), RateAtActivation::Unknown);
    });
}

/// No `Σ q_t` means no replication evidence: a zero expectation never passes `R̄_b`.
#[test]
fn zero_ticket_rate_is_not_plotted() {
    let params = TicketParams::AIP6;
    assert!(!is_plotted(&params, 100, 100, 100, q(40.0), 1, 0).0);
    assert!(is_plotted(&params, 100, 100, 100, q(40.0), 1, q(50.0 / 256.0)).0);
}

/// Live blob of `segments` segments listed at version 1, at block 6, with `μ_j` expected tickets
/// per segment and enough blocks' rate for one replica per piece to yield `per_replica` tickets.
fn blob_with_expectation(
    keypair: &Keypair,
    segments: u32,
    mu_j: f64,
    per_replica: f64,
) -> Vec<DataSegmentIndex> {
    progress_to_block(keypair, 2, 1);
    let indexes = live_blob(BLOB, segments);
    assert_ok!(Subspace::advance_live_set_version(RuntimeOrigin::root()));
    progress_to_block(keypair, 6, 1);
    pallet::TicketWeightTotal::<Test>::put(q(mu_j));
    // Version 1 became active at block 5, which recorded the start of `Σ q_t`
    let rate_at_active = pallet::TicketRateAtActivation::<Test>::get(1).unwrap();
    pallet::CumulativeTicketRate::<Test>::put(
        rate_at_active + q(per_replica / 256.0 / f64::from(segments)),
    );
    indexes
}

/// Review finding 1: consensus solutions at slots without a block count for `ρ_b` (their weight
/// is in `μ_tickets`) but not for `R̄_b`, whose expectation `Σ q_t` runs over blocks. A blob whose
/// only evidence is such solutions has no replication evidence.
#[test]
fn replication_floor_counts_ticket_slots_only() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        // ρ_b alone would pass (μ = 40, 100 counted); R̄ needs λ_L(tickets at ticket slots) ≥ 50
        let segments = blob_with_expectation(&keypair, 1, 40.0, 50.0);
        let public_key = subspace_core_primitives::PublicKey::from(keypair.public.to_bytes());
        let witness = DataSlotWitness {
            version: 1,
            live_set_len: 1,
            live_set_proof: Default::default(),
            data_segment: segments[0],
        };
        let total = pallet::TicketWeightTotal::<Test>::get();
        for slot in 0..100u64 {
            // Slots far ahead have no block
            Subspace::note_data_slot_solution(
                public_key,
                0,
                Default::default(),
                Slot::from(1_000_000 + slot),
                &witness,
                0,
            );
        }
        pallet::TicketWeightTotal::<Test>::put(total);
        let state = pallet::BlobTickets::<Test>::get(BLOB).unwrap();
        assert_eq!((state.tickets, state.slot_tickets), (100, 0));
        Subspace::test_blob(BLOB);
        assert!(
            pallet::BlobTickets::<Test>::get(BLOB)
                .unwrap()
                .promotion
                .is_none()
        );
        // The same count at ticket slots passes `Plotted` (not `Recoverable`: 101 positions)
        let mut id = 0;
        add_tickets(segments[0], 100, &mut id);
        Subspace::test_blob(BLOB);
        assert!(
            pallet::BlobTickets::<Test>::get(BLOB)
                .unwrap()
                .promotion
                .is_some()
        );
    });
}

/// Review finding 4: once `μ_j` outgrows the histogram cap (256), the capped minimum alone could
/// never pass; the test reads the true minimum then, so a slow blob still becomes `Recoverable`.
#[test]
fn slow_blob_becomes_recoverable_past_the_cap() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        // μ_j = 400: needs λ_L(min) ≥ 240, i.e. min ≥ about 292; λ_L(256) ≈ 207
        let segments = blob_with_expectation(&keypair, 2, 400.0, 400.0);
        let mut id = 0;
        add_tickets(segments[0], 310, &mut id);
        add_tickets(segments[1], 300, &mut id);
        let state = pallet::BlobTickets::<Test>::get(BLOB).unwrap();
        assert_eq!(state.min_segment_tickets, 256);
        assert!(!is_recoverable(&TicketParams::AIP6, 256, q(800.0), 2).0);
        Subspace::test_blob(BLOB);
        assert_eq!(
            pallet::BlobTickets::<Test>::get(BLOB).unwrap().promotion,
            Some(DataSegmentStatus::Recoverable)
        );
        Subspace::process_promotions(16);
        for segment in &segments {
            assert_eq!(status(*segment), DataSegmentStatus::Recoverable);
        }
    });
}

/// Review finding: a test that finds its blob's `Plotted` promotion in progress requeues the blob,
/// so the tickets counted meanwhile are tested once the promotion is done. Before, that test was
/// dropped, and a blob that received no further tickets stayed `Plotted`.
#[test]
fn test_during_promotion_is_requeued() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        // Block 6, era 1 (blocks 5..=8): μ_j = 130, and 100 tickets expected at one replica
        let segments = blob_with_expectation(&keypair, 2, 130.0, 100.0);
        let mut id = 0;
        // Segment 1 covers 100 positions only: `Plotted`, not `Recoverable`
        add_tickets(segments[0], 130, &mut id);
        add_tickets(segments[1], 100, &mut id);
        assert_eq!(pallet::TicketTestQueueBounds::<Test>::get(), (0, 0, 1));
        Subspace::test_blob(BLOB);
        assert_eq!(
            pallet::BlobTickets::<Test>::get(BLOB).unwrap().promotion,
            Some(DataSegmentStatus::Plotted)
        );
        // Hold the promotion back, as a backlog of earlier promotions would
        let entry = pallet::TicketPromotions::<Test>::take(0).unwrap();
        pallet::TicketPromotionBounds::<Test>::put((0, 0, 0));
        // Segment 1 reaches 160 positions while promoting; the blob is already queued for era 1
        add_tickets(segments[1], 60, &mut id);
        assert_eq!(pallet::TicketTestQueueBounds::<Test>::get(), (0, 0, 1));

        // Era 1's test, at block 9, finds the promotion in progress: requeued for era 2
        progress_to_block(&keypair, 9, 1);
        let state = pallet::BlobTickets::<Test>::get(BLOB).unwrap();
        assert_eq!(state.promotion, Some(DataSegmentStatus::Plotted));
        assert_eq!(state.queued_era, Some(2));
        assert_eq!(pallet::TicketTestQueueBounds::<Test>::get(), (1, 1, 2));
        assert!(Subspace::test_blob(BLOB).all_lte(crate::tickets::max_blob_test_weight::<Test>(2)));

        // The promotion completes at block 10
        pallet::TicketPromotions::<Test>::insert(0, entry);
        pallet::TicketPromotionBounds::<Test>::put((0, 1, 0));
        progress_to_block(&keypair, 10, 1);
        assert_eq!(status(segments[1]), DataSegmentStatus::Plotted);
        assert_eq!(
            pallet::BlobTickets::<Test>::get(BLOB).unwrap().promotion,
            None
        );

        // Era 2's test at block 13 passes `Recoverable`, applied at block 14
        progress_to_block(&keypair, 14, 1);
        for segment in &segments {
            assert_eq!(status(*segment), DataSegmentStatus::Recoverable);
        }
        System::assert_has_event(RuntimeEvent::Subspace(Event::BlobRecoverable {
            blob_id: BLOB,
        }));
    });
}

/// Review finding 2: a passing blob's segments move under a per-block budget through a cursor,
/// and a test's weight is within its bound.
#[test]
fn promotions_are_spread_over_blocks() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let segments = blob_with_expectation(&keypair, 4, 130.0, 260.0);
        let mut id = 0;
        for segment in &segments {
            add_tickets(*segment, 130, &mut id);
        }
        let weight = Subspace::test_blob(BLOB);
        assert!(weight.all_lte(crate::tickets::max_blob_test_weight::<Test>(4)));
        assert_eq!(pallet::TicketPromotionBounds::<Test>::get(), (0, 1, 0));
        // Tickets still count while promoting, tests wait
        assert!(Subspace::test_blob(BLOB).ref_time() > 0);
        assert_eq!(pallet::TicketPromotionBounds::<Test>::get(), (0, 1, 0));

        Subspace::process_promotions(3);
        assert_eq!(pallet::TicketPromotionBounds::<Test>::get(), (0, 1, 3));
        for (i, segment) in segments.iter().enumerate() {
            let expected = if i < 3 {
                DataSegmentStatus::Recoverable
            } else {
                DataSegmentStatus::Live
            };
            assert_eq!(status(*segment), expected);
        }
        System::reset_events();
        Subspace::process_promotions(3);
        assert_eq!(pallet::TicketPromotionBounds::<Test>::get(), (1, 1, 0));
        assert_eq!(status(segments[3]), DataSegmentStatus::Recoverable);
        System::assert_has_event(RuntimeEvent::Subspace(Event::BlobPlotted {
            blob_id: BLOB,
            hits: 520,
        }));
        System::assert_has_event(RuntimeEvent::Subspace(Event::BlobRecoverable {
            blob_id: BLOB,
        }));
    });
}

/// Review finding 5: a released blob's ticket counters are deleted.
#[test]
fn released_blob_ticket_counters_are_deleted() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        progress_to_block(&keypair, 2, 1);
        assert_ok!(Subspace::open_blob(
            RuntimeOrigin::signed(1),
            BLOB,
            RetentionPredicate::OnRelease {
                source: 0,
                object: [0; 32],
            },
            [0; 32],
            1,
            1,
            1,
            1,
        ));
        assert_ok!(Subspace::add_records(
            RuntimeOrigin::signed(1),
            BLOB,
            0,
            source_commitments(0)
        ));
        assert_ok!(Subspace::close_blob(RuntimeOrigin::signed(1), BLOB));
        assert_ok!(Subspace::set_blob_live(RuntimeOrigin::root(), BLOB));
        let segment = Blobs::<Test>::get(BLOB).unwrap().data_segments[0];
        let mut id = 0;
        add_tickets(segment, 5, &mut id);
        assert_eq!(pallet::SegmentTickets::<Test>::get(segment), 5);
        assert!(pallet::SegmentTicketPositions::<Test>::contains_key(
            segment
        ));
        assert_ok!(Subspace::release_blob(RuntimeOrigin::signed(1), BLOB));
        assert!(pallet::BlobTickets::<Test>::get(BLOB).is_none());
        assert!(!pallet::SegmentTickets::<Test>::contains_key(segment));
        assert!(!pallet::SegmentTicketPositions::<Test>::contains_key(
            segment
        ));
        // Its segment is `SoftExpired`: no more tickets
        assert_eq!(status(segment), DataSegmentStatus::SoftExpired);
    });
}

/// Review: a data-slot witness at a history offset (below `H`) is not a ticket.
#[test]
fn history_offset_with_data_slot_witness_is_rejected() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let witness = setup(&keypair);
        let ticket = make_ticket(&keypair, slot_of_block(5), witness);
        assert_eq!(check(&ticket), Ok(()));
        // Offset 0 is a history slot once `H ≥ 1` (`H` is set once: written directly); the
        // ticket still carries its witness
        pallet::HistorySlots::<Test>::put(1);
        assert_eq!(check(&ticket), Err(TicketError::InvalidSolution));
    });
}

/// Review: tickets have their own signing context. A ticket signed in the reward context of
/// block seals and votes is rejected, a valid ticket's signature is not a reward signature over
/// the same bytes, and a vote's (reward) signature is not a ticket signature.
#[test]
fn ticket_and_reward_signatures_are_not_interchangeable() {
    use subspace_verification::check_reward_signature;

    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let witness = setup(&keypair);
        let public_key = subspace_core_primitives::PublicKey::from(keypair.public.to_bytes());
        let reward = schnorrkel::signing_context(REWARD_SIGNING_CONTEXT);
        let tickets = schnorrkel::signing_context(TICKET_SIGNING_CONTEXT);

        let ticket = make_ticket(&keypair, slot_of_block(5), witness.clone());
        assert_eq!(check(&ticket), Ok(()));
        let hash = ticket.ticket.hash();
        assert!(
            check_reward_signature(hash.as_bytes(), &ticket.signature, &public_key, &tickets)
                .is_ok()
        );
        assert!(
            check_reward_signature(hash.as_bytes(), &ticket.signature, &public_key, &reward)
                .is_err()
        );

        // Signed as a seal or vote would be
        let mut reward_signed = ticket.clone();
        reward_signed.signature =
            RewardSignature::from(keypair.sign(reward.bytes(hash.as_ref())).to_bytes());
        assert_eq!(check(&reward_signed), Err(TicketError::BadSignature));

        // A vote's signature (the mock signs votes in the reward context)
        let vote = create_data_slot_signed_vote(
            &keypair,
            2,
            Default::default(),
            slot_of_block(5),
            create_archived_segment(),
            witness,
            1,
        );
        let vote_hash = vote.vote.hash();
        assert!(
            check_reward_signature(vote_hash.as_bytes(), &vote.signature, &public_key, &reward)
                .is_ok()
        );
        assert!(
            check_reward_signature(vote_hash.as_bytes(), &vote.signature, &public_key, &tickets)
                .is_err()
        );
    });
}

/// Review: a segment that is not `Live` or `Plotted` takes no tickets, whatever else holds.
#[test]
fn segments_out_of_candidacy_reject_tickets() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let witness = setup(&keypair);
        let ticket = make_ticket(&keypair, slot_of_block(5), witness.clone());
        assert_eq!(check(&ticket), Ok(()));
        for status in [
            DataSegmentStatus::Pending,
            DataSegmentStatus::SoftExpired,
            DataSegmentStatus::HardExpired,
            DataSegmentStatus::Demoted,
            DataSegmentStatus::Dropped,
            DataSegmentStatus::Recoverable,
        ] {
            DataSegments::<Test>::mutate(witness.data_segment, |info| {
                info.as_mut().unwrap().status = status
            });
            assert_eq!(check(&ticket), Err(TicketError::NotCandidate), "{status:?}");
        }
        DataSegments::<Test>::mutate(witness.data_segment, |info| {
            info.as_mut().unwrap().status = DataSegmentStatus::Plotted
        });
        assert_eq!(check(&ticket), Ok(()));
    });
}

/// Review: at most `T_blk` real tickets in a block; the next is rejected in the block (not by the
/// pool) and fits the next block.
#[test]
fn ticket_past_block_limit_is_rejected() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let witness = setup(&keypair);
        let max = TicketParams::AIP6.max_tickets_per_block;
        // Distinct farmers' tickets at one slot
        let tickets = (0..=max)
            .map(|_| make_ticket(&Keypair::generate(), slot_of_block(5), witness.clone()))
            .collect::<Vec<_>>();
        for ticket in &tickets[..max as usize] {
            assert_eq!(check(ticket), Ok(()));
            assert_ok!(Subspace::ticket(
                RuntimeOrigin::from(crate::RawOrigin::ValidatedUnsigned),
                Box::new(ticket.clone())
            ));
        }
        assert_eq!(pallet::TicketsInBlock::<Test>::get(), max);
        let last = &tickets[max as usize];
        assert_eq!(check(last), Err(TicketError::BlockFull));
        assert!(Subspace::validate_ticket(last).is_ok());
        assert_eq!(pallet::BlobTickets::<Test>::get(BLOB).unwrap().tickets, max);
        // The next block takes it
        progress_to_block(&keypair, 7, 1);
        open_ranges();
        assert_eq!(check(last), Ok(()));
    });
}

/// Review: the pool policy. Tickets have the lowest priority, live at most
/// `TICKET_POOL_LONGEVITY` blocks, and each provides a slot of its farmer's quota: at most
/// `TICKET_POOL_QUOTA` distinct slots per key, the same for the same ticket, separate per key.
#[test]
fn ticket_pool_policy() {
    assert_eq!(TICKET_PRIORITY, 0);
    let id = |key: u8, slot: u64| {
        (
            subspace_core_primitives::PublicKey::from([key; 32]),
            0,
            Default::default(),
            Slot::from(slot),
        )
    };
    let mut slots = std::collections::BTreeSet::new();
    for slot in 0..10_000 {
        let (prefix, key, k) = ticket_quota_tag(&id(1, slot));
        assert_eq!((prefix, key), (*b"quota", id(1, slot).0));
        assert!(k < TICKET_POOL_QUOTA);
        slots.insert(k);
    }
    assert_eq!(slots.len(), TICKET_POOL_QUOTA as usize);
    assert_eq!(ticket_quota_tag(&id(1, 5)), ticket_quota_tag(&id(1, 5)));
    assert_ne!(ticket_quota_tag(&id(1, 5)), ticket_quota_tag(&id(2, 5)));

    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let witness = setup(&keypair);
        let ticket = make_ticket(&keypair, slot_of_block(5), witness);
        let (validity, _) = Subspace::validate_ticket(&ticket).unwrap();
        assert_eq!(validity.priority, TICKET_PRIORITY);
        // The mock's window (block 5 + 4 eras of 4 blocks = 21) ends before the cap: the rest of it
        assert_eq!(validity.longevity, 21 - 6);
        assert!(validity.longevity <= TICKET_POOL_LONGEVITY);
        let id = (
            ticket.ticket.solution().public_key,
            ticket.ticket.solution().sector_index,
            ticket.ticket.solution().piece_offset,
            *ticket.ticket.slot(),
        );
        assert_eq!(validity.provides.len(), 2);
        assert!(
            validity.provides[1]
                .ends_with(&parity_scale_codec::Encode::encode(&ticket_quota_tag(&id)))
        );
    });
}

/// Review: `Recoverable` needs every segment's tickets to cover 128 distinct piece positions.
/// A segment whose tickets fall on only 127 positions (129 pieces withheld) never passes, however
/// many tickets it gets, while the per-segment bound alone would pass it; an honest segment does.
/// A consensus data-slot solution sets its position too.
#[test]
fn recoverable_needs_distinct_positions() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let segments = blob_with_expectation(&keypair, 2, 130.0, 260.0);
        let mut id = 0;
        // Honest: 130 tickets on 130 positions
        add_tickets(segments[0], 130, &mut id);
        // Withholding: 2,000 tickets on positions 0..127
        let available = MIN_SEGMENT_POSITIONS as u16 - 1;
        for i in 0..2_000u64 {
            id += 1;
            add_ticket_at(segments[1], (i % u64::from(available)) as u16, id);
        }
        let state = pallet::BlobTickets::<Test>::get(BLOB).unwrap();
        assert_eq!(state.covered_segments, 1);
        // The bound alone passes on the weakest segment's count
        assert!(is_recoverable(&TicketParams::AIP6, state.min_segment_tickets, q(260.0), 2).0);
        Subspace::test_blob(BLOB);
        assert_eq!(
            pallet::BlobTickets::<Test>::get(BLOB).unwrap().promotion,
            Some(DataSegmentStatus::Plotted)
        );
        Subspace::process_promotions(16);
        assert_eq!(status(segments[1]), DataSegmentStatus::Plotted);

        // More of the same never helps
        for i in 0..2_000u64 {
            id += 1;
            add_ticket_at(segments[1], (i % u64::from(available)) as u16, id);
        }
        Subspace::test_blob(BLOB);
        assert_eq!(
            pallet::BlobTickets::<Test>::get(BLOB).unwrap().promotion,
            None
        );

        // A consensus solution on a new position covers the 128th
        let witness = DataSlotWitness {
            version: 1,
            live_set_len: 2,
            live_set_proof: Default::default(),
            data_segment: segments[1],
        };
        Subspace::note_data_slot_solution(
            subspace_core_primitives::PublicKey::from(keypair.public.to_bytes()),
            0,
            Default::default(),
            Slot::from(1_000_000),
            &witness,
            200,
        );
        let bits = pallet::SegmentTicketPositions::<Test>::get(segments[1]);
        assert_ne!(bits[200 / 8] & (1 << (200 % 8)), 0);
        assert_eq!(
            pallet::BlobTickets::<Test>::get(BLOB)
                .unwrap()
                .covered_segments,
            2
        );
        Subspace::test_blob(BLOB);
        assert_eq!(
            pallet::BlobTickets::<Test>::get(BLOB).unwrap().promotion,
            Some(DataSegmentStatus::Recoverable)
        );
        Subspace::process_promotions(16);
        for segment in &segments {
            assert_eq!(status(*segment), DataSegmentStatus::Recoverable);
            assert!(!pallet::SegmentTicketPositions::<Test>::contains_key(
                segment
            ));
        }
    });
}

/// Re-review finding 4: a blob released between its test and the promotion of its segments gets
/// no promotion and no `BlobPlotted` / `BlobRecoverable` event.
#[test]
fn released_blob_is_not_promoted() {
    new_test_ext(allow_all_pot_extension()).execute_with(|| {
        let keypair = Keypair::generate();
        let segments = blob_with_expectation(&keypair, 2, 130.0, 100.0);
        let mut id = 0;
        for segment in &segments {
            add_tickets(*segment, 130, &mut id);
        }
        Subspace::test_blob(BLOB);
        assert_eq!(pallet::TicketPromotionBounds::<Test>::get(), (0, 1, 0));

        // The predicate fires before the promotion is applied
        pallet::Blobs::<Test>::mutate(BLOB, |blob| blob.as_mut().unwrap().released = true);
        Subspace::clear_blob_tickets(BLOB, &segments);
        System::reset_events();

        Subspace::process_promotions(100);
        assert_eq!(pallet::TicketPromotionBounds::<Test>::get(), (1, 1, 0));
        for segment in &segments {
            assert_eq!(status(*segment), DataSegmentStatus::Live);
        }
        assert!(System::events().iter().all(|record| !matches!(
            record.event,
            RuntimeEvent::Subspace(Event::BlobPlotted { .. } | Event::BlobRecoverable { .. })
        )));
    });
}
