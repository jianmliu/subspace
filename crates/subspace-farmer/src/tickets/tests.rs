//! PoC-2: storage tickets against the runtime's own types

use super::*;
use parity_scale_codec::{Decode, Encode};
use sp_consensus_slots::Slot;
use sp_consensus_subspace::digests::{CompatibleDigestItem, PreDigest, PreDigestPotInfo};
use sp_runtime::DigestItem;
use subspace_core_primitives::segments::HistorySize;
use subspace_core_primitives::solutions::LiveSetProof;
use subspace_core_primitives::{REWARD_SIGNING_CONTEXT, TICKET_SIGNING_CONTEXT};
use subspace_verification::check_reward_signature;

type RuntimeTicket = sp_consensus_subspace::Ticket<PublicKey>;
type RuntimeSignedTicket = sp_consensus_subspace::SignedTicket<PublicKey>;

fn new_identity() -> (tempfile::TempDir, Identity) {
    let dir = tempfile::tempdir().unwrap();
    let identity = Identity::create(dir.path()).unwrap();
    (dir, identity)
}

fn key_of(identity: &Identity) -> PublicKey {
    PublicKey::from(identity.public_key().to_bytes())
}

fn pot(byte: u8) -> PotOutput {
    PotOutput::from([byte; PotOutput::SIZE])
}

/// A data-slot solution as a farm would prove it (content does not matter for encoding)
fn solution(public_key: PublicKey) -> Solution<PublicKey> {
    let mut solution = Solution::genesis_solution(public_key, public_key);
    solution.sector_index = 7;
    solution.data_slot = Some(DataSlotWitness {
        version: 3,
        live_set_len: 9,
        live_set_proof: LiveSetProof::default(),
        data_segment: DataSegmentIndex(5),
    });
    solution
}

fn ticket(public_key: PublicKey) -> Ticket {
    Ticket::V0 {
        slot: 1234,
        solution: solution(public_key),
        proof_of_time: pot(9),
    }
}

/// What `subspace_submitTicket` decodes is exactly what the farmer encodes, with the same hash,
/// and the signature verifies as the runtime checks reward signatures
#[test]
fn signed_ticket_matches_runtime_encoding_hash_and_signature() {
    let (_dir, identity) = new_identity();
    let public_key = key_of(&identity);
    let signed = sign_ticket(&identity, ticket(public_key));
    let encoded = signed.encode();

    // Decoded as the RPC does
    let runtime = RuntimeSignedTicket::decode(&mut encoded.as_slice()).unwrap();
    let RuntimeTicket::V0 {
        slot,
        solution: runtime_solution,
        proof_of_time,
    } = &runtime.ticket;
    assert_eq!(*slot, Slot::from(1234));
    assert_eq!(runtime_solution, &solution(public_key));
    assert_eq!(*proof_of_time, pot(9));
    assert_eq!(runtime.signature, signed.signature);
    // Same bytes both ways
    assert_eq!(runtime.encode(), encoded);
    assert_eq!(
        SignedTicket::decode(&mut runtime.encode().as_slice()).unwrap(),
        signed
    );
    assert_eq!(runtime.ticket.hash().as_bytes(), &signed.ticket.hash());

    // The signature over the runtime's hash verifies with the farm's key in the ticket signing
    // context, as the runtime checks it, and not in the reward context of seals and votes
    let context = schnorrkel::signing_context(TICKET_SIGNING_CONTEXT);
    check_reward_signature(
        runtime.ticket.hash().as_bytes(),
        &runtime.signature,
        &public_key,
        &context,
    )
    .unwrap();
    assert!(
        check_reward_signature(
            runtime.ticket.hash().as_bytes(),
            &runtime.signature,
            &public_key,
            &schnorrkel::signing_context(REWARD_SIGNING_CONTEXT),
        )
        .is_err()
    );

    // Any change to the ticket breaks the signature
    let mut other = ticket(public_key);
    let Ticket::V0 { proof_of_time, .. } = &mut other;
    *proof_of_time = pot(10);
    assert!(
        check_reward_signature(&other.hash(), &signed.signature, &public_key, &context).is_err()
    );
    let Ticket::V0 { slot, .. } = &mut other;
    *slot = 1235;
    assert!(
        check_reward_signature(&other.hash(), &signed.signature, &public_key, &context).is_err()
    );
    // Another key does not verify it
    let (_other_dir, other_identity) = new_identity();
    assert!(
        check_reward_signature(
            &signed.ticket.hash(),
            &signed.signature,
            &key_of(&other_identity),
            &context
        )
        .is_err()
    );
}

/// The slot of a block is read from its Subspace pre-runtime digest, as
/// `chain_subscribeNewHeads` returns the logs (hex)
#[test]
fn block_slot_from_real_pre_digest() {
    let public_key = PublicKey::from([1; PublicKey::SIZE]);
    let pre_digest = PreDigest::V0 {
        slot: Slot::from(987_654),
        solution: solution(public_key),
        pot_info: PreDigestPotInfo::V0 {
            proof_of_time: pot(1),
            future_proof_of_time: pot(2),
        },
    };
    let hex_log = |item: DigestItem| format!("0x{}", hex::encode(item.encode()));
    let other_engine = hex_log(DigestItem::PreRuntime(*b"aura", vec![0; 9]));
    let other_item = hex_log(DigestItem::Other(vec![1, 2, 3]));
    let pre_runtime = hex_log(DigestItem::subspace_pre_digest(&pre_digest));
    let seal = hex_log(DigestItem::Seal(*b"SUB_", vec![0; 64]));

    assert_eq!(
        block_slot_from_digest_logs(&[
            other_engine.clone(),
            other_item.clone(),
            pre_runtime.clone(),
            seal.clone()
        ]),
        Some(987_654)
    );
    // Without `0x`
    assert_eq!(
        block_slot_from_digest_logs(&[pre_runtime.trim_start_matches("0x")]),
        Some(987_654)
    );
    // No Subspace pre-digest, malformed or truncated logs
    assert_eq!(
        block_slot_from_digest_logs(&[other_engine, other_item, seal]),
        None
    );
    assert_eq!(block_slot_from_digest_logs(&["0xzz", "", "0x06"]), None);
    assert_eq!(
        block_slot_from_digest_logs(&[&pre_runtime[..pre_runtime.len() - 400]]),
        None
    );
    assert_eq!(block_slot_from_digest_logs::<String>(&[]), None);
}

/// Ticket witnesses are the solution witnesses, for segments that take tickets only
#[test]
fn ticket_witnesses_filter_candidate_segments() {
    let sector_id = SectorId::new(Default::default(), 0, HistorySize::ONE);
    // Data slot `o` targets segment `o % 4`; offset 13 has no witness at all
    let witnesses = |_: &SectorId, offset: PieceOffset, version: u32| {
        let offset = u16::from(offset);
        (offset != 13).then(|| DataSlotWitness {
            version,
            live_set_len: 4,
            live_set_proof: LiveSetProof::default(),
            data_segment: DataSegmentIndex(u64::from(offset % 4)),
        })
    };
    let tickets = TicketWitnesses {
        witnesses: &witnesses,
        takes_tickets: |segment: DataSegmentIndex| segment.0 == 1,
    };
    for offset in 10..20_u16 {
        let witness = tickets.data_slot_witness(&sector_id, PieceOffset::from(offset), 2);
        if offset % 4 == 1 && offset != 13 {
            assert_eq!(
                witness,
                witnesses(&sector_id, PieceOffset::from(offset), 2),
                "offset {offset}"
            );
        } else {
            assert_eq!(witness, None, "offset {offset}");
        }
    }
}

fn slot_info(slot_number: SlotNumber) -> SlotInfo {
    SlotInfo {
        slot_number,
        global_challenge: Default::default(),
        solution_range: 1,
        voting_solution_range: 2,
        proof_of_time: pot(slot_number as u8),
    }
}

/// Recent slots are kept in order and bounded, and each block slot is ticketed once
#[test]
fn recent_slots_bounded_and_ticketed_once() {
    let mut recent = RecentSlots::default();
    for slot in 1..=(RECENT_SLOTS as u64 + 10) {
        recent.insert(slot_info(slot));
    }
    // Older or repeated slots are ignored
    recent.insert(slot_info(5));
    recent.insert(slot_info(RECENT_SLOTS as u64 + 10));
    // The oldest fell out
    assert_eq!(recent.take_for_tickets(10), None);
    let newest = RECENT_SLOTS as u64 + 10;
    assert_eq!(recent.take_for_tickets(11), Some(slot_info(11)));
    assert_eq!(recent.take_for_tickets(newest), Some(slot_info(newest)));
    // Once only (a reorg repeats a block slot)
    assert_eq!(recent.take_for_tickets(newest), None);
    assert_eq!(recent.take_for_tickets(11), None);
    // Not seen yet
    assert_eq!(recent.take_for_tickets(newest + 1), None);
    recent.insert(slot_info(newest + 1));
    assert_eq!(
        recent.take_for_tickets(newest + 1),
        Some(slot_info(newest + 1))
    );
}

/// A sent consensus solution is found by its slot, sector and piece offset only
#[test]
fn sent_solutions_match_slot_sector_and_offset() {
    let mut sent = SentSolutions::default();
    sent.insert(10, 3, PieceOffset::from(7));
    sent.insert(10, 3, PieceOffset::from(7));
    sent.insert(10, 4, PieceOffset::from(1));
    sent.insert(12, 3, PieceOffset::from(9));
    assert!(sent.contains(10, 3, PieceOffset::from(7)));
    assert!(sent.contains(10, 4, PieceOffset::from(1)));
    assert!(sent.contains(12, 3, PieceOffset::from(9)));
    // Same offset in another sector or slot, or another offset: not sent
    assert!(!sent.contains(10, 4, PieceOffset::from(7)));
    assert!(!sent.contains(11, 3, PieceOffset::from(7)));
    assert!(!sent.contains(12, 3, PieceOffset::from(7)));
    assert!(!sent.contains(10, 3, PieceOffset::from(8)));
    // Repeats are kept once
    assert_eq!(sent.len(), (2, 3));
    // An older slot already kept is noted; one not kept is ignored
    sent.insert(10, 5, PieceOffset::from(2));
    assert!(sent.contains(10, 5, PieceOffset::from(2)));
    sent.insert(11, 5, PieceOffset::from(2));
    assert!(!sent.contains(11, 5, PieceOffset::from(2)));
    assert_eq!(sent.len(), (2, 4));
}

/// At most [`RECENT_SLOTS`] slots of at most [`MAX_SENT_SOLUTIONS_PER_SLOT`] entries are kept
#[test]
fn sent_solutions_bounded() {
    let mut sent = SentSolutions::default();
    let slots = RECENT_SLOTS as u64 * 4;
    for slot in 1..=slots {
        for offset in 0..(MAX_SENT_SOLUTIONS_PER_SLOT as u16 * 2) {
            sent.insert(slot, 0, PieceOffset::from(offset));
        }
    }
    assert_eq!(
        sent.len(),
        (RECENT_SLOTS, RECENT_SLOTS * MAX_SENT_SOLUTIONS_PER_SLOT)
    );
    // The oldest slots fell out, the newest are kept
    assert!(!sent.contains(1, 0, PieceOffset::from(0)));
    assert!(!sent.contains(slots - RECENT_SLOTS as u64, 0, PieceOffset::from(0)));
    assert!(sent.contains(slots - RECENT_SLOTS as u64 + 1, 0, PieceOffset::from(0)));
    assert!(sent.contains(slots, 0, PieceOffset::from(0)));
    // Beyond the per-slot cap: not kept (the runtime rejects those tickets)
    assert!(!sent.contains(
        slots,
        0,
        PieceOffset::from(MAX_SENT_SOLUTIONS_PER_SLOT as u16)
    ));
    // A slot older than every kept slot is ignored, the bound holds
    sent.insert(1, 0, PieceOffset::from(0));
    assert!(!sent.contains(1, 0, PieceOffset::from(0)));
    assert_eq!(sent.len().0, RECENT_SLOTS);
}

/// Ticket candidates of a piece offset sent as a consensus solution in that sector and slot get
/// no witness (dropped before proving) and are counted; all others keep theirs
#[test]
fn ticket_candidates_of_sent_solutions_skipped() {
    let sector_id = SectorId::new(Default::default(), 3, HistorySize::ONE);
    // Every data slot has a witness, but offset 13
    let witnesses = |_: &SectorId, offset: PieceOffset, version: u32| {
        (u16::from(offset) != 13).then(|| DataSlotWitness {
            version,
            live_set_len: 4,
            live_set_proof: LiveSetProof::default(),
            data_segment: DataSegmentIndex(0),
        })
    };
    let sent_solutions = parking_lot::Mutex::new(SentSolutions::default());
    {
        let mut sent = sent_solutions.lock();
        // Sector 3 at slot 10: offsets 11 and 13 were sent
        sent.insert(10, 3, PieceOffset::from(11));
        sent.insert(10, 3, PieceOffset::from(13));
        // Offset 12 was sent from another sector, and at another slot
        sent.insert(10, 4, PieceOffset::from(12));
        sent.insert(9, 3, PieceOffset::from(12));
    }
    let tickets = ExcludingSentSolutions {
        witnesses: &witnesses,
        sent_solutions: &sent_solutions,
        slot: 10,
        sector_index: 3,
        skipped: AtomicUsize::new(0),
    };
    for offset in 10..16_u16 {
        let witness = tickets.data_slot_witness(&sector_id, PieceOffset::from(offset), 2);
        if offset == 11 || offset == 13 {
            assert_eq!(witness, None, "offset {offset}");
        } else {
            assert_eq!(
                witness,
                witnesses(&sector_id, PieceOffset::from(offset), 2),
                "offset {offset}"
            );
        }
    }
    // Offset 13 has no witness anyway: not counted as a duplicate
    assert_eq!(tickets.skipped.load(Ordering::Relaxed), 1);
}
