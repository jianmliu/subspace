//! PoC-2 storage tickets (AIP-6 Sections 5.4.1 and 5.4.4, stage E1): the farmer side.
//!
//! A ticket is a data-slot audit result within the era's ticket range `r_t` (wider than the
//! consensus ranges), for a piece of a segment that takes tickets (its blob is `Live` or
//! `Plotted`, not yet `Recoverable`). It carries the solution with its data-slot witness, the slot
//! and the slot's proof of time, and is signed with the farm's reward key over its hash.
//!
//! The runtime accepts tickets only for slots that have a block (it knows the proof of time of
//! those only, from their pre-digests), from the block after that block on. Each farm therefore
//! keeps the [`SlotInfo`] of recent slots ([`RecentSlots`]) and, when the node imports a new best
//! block at slot `s` (`NodeClient::subscribe_block_slots`), audits slot `s` again with `r_t`
//! (see `single_disk_farm::tickets`), proves at most `DataSlots::max_tickets_per_slot` tickets
//! and submits them (`NodeClient::submit_ticket`). Chunks within the voting range are left out:
//! they are consensus solutions, which count as tickets on chain by themselves.
//!
//! The farmer does not depend on `sp-consensus-subspace` (a runtime crate): [`Ticket`] and
//! [`SignedTicket`] here have exactly the SCALE encoding of `sp_consensus_subspace::Ticket` and
//! `SignedTicket` with `PublicKey` as reward address, which is the interface of
//! `subspace_submitTicket` (tests check this against the real types).

use crate::single_disk_farm::identity::Identity;
use blake2::digest::typenum::U32;
use blake2::{Blake2b, Digest};
use parity_scale_codec::{Compact, Decode, Encode};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use subspace_core_primitives::pieces::PieceOffset;
use subspace_core_primitives::pot::PotOutput;
use subspace_core_primitives::sectors::{SectorId, SectorIndex};
use subspace_core_primitives::segments::DataSegmentIndex;
use subspace_core_primitives::solutions::{DataSlotWitness, RewardSignature, Solution};
use subspace_core_primitives::{PublicKey, SlotNumber};
use subspace_farmer_components::data_slots::DataSlotWitnessProvider;
use subspace_rpc_primitives::SlotInfo;

/// Slots whose [`SlotInfo`] a farm keeps for tickets: a block at an older slot gets no tickets
/// from it. Blocks arrive within a few slots of their slot.
pub const RECENT_SLOTS: usize = 256;

/// Consensus engine id of Subspace digests (`sp_consensus_subspace::SUBSPACE_ENGINE_ID`)
const SUBSPACE_ENGINE_ID: [u8; 4] = *b"SUB_";

/// Index of `DigestItem::PreRuntime` in the SCALE encoding of `sp_runtime::DigestItem`
const DIGEST_ITEM_PRE_RUNTIME: u8 = 6;

/// A storage ticket, SCALE-identical to `sp_consensus_subspace::Ticket<PublicKey>`
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub enum Ticket {
    /// V0 of the storage ticket
    #[codec(index = 0)]
    V0 {
        /// Slot whose audit produced the ticket (`sp_consensus_slots::Slot` encodes as `u64`)
        slot: SlotNumber,
        /// The data-slot solution (`Solution::data_slot` is present)
        solution: Solution<PublicKey>,
        /// Proof of time of `slot`
        proof_of_time: PotOutput,
    },
}

impl Ticket {
    /// Hash the reward signature is over: blake2b-256 of the SCALE encoding, as
    /// `sp_consensus_subspace::Ticket::hash`
    pub fn hash(&self) -> [u8; 32] {
        Blake2b::<U32>::digest(self.encode()).into()
    }

    /// Slot of the ticket
    pub fn slot(&self) -> SlotNumber {
        let Self::V0 { slot, .. } = self;
        *slot
    }

    /// Solution of the ticket
    pub fn solution(&self) -> &Solution<PublicKey> {
        let Self::V0 { solution, .. } = self;
        solution
    }
}

/// A signed storage ticket, SCALE-identical to `sp_consensus_subspace::SignedTicket<PublicKey>`:
/// what `subspace_submitTicket` takes, SCALE-encoded
#[derive(Debug, Clone, Eq, PartialEq, Encode, Decode)]
pub struct SignedTicket {
    /// The ticket
    pub ticket: Ticket,
    /// Signature with the reward key, in the ticket signing context, over `ticket.hash()`
    pub signature: RewardSignature,
}

/// Sign `ticket` with the farm's reward key: the schnorrkel signature with the ticket signing
/// context (`TICKET_SIGNING_CONTEXT`, not the reward context of block and vote seals) over
/// [`Ticket::hash`]
pub fn sign_ticket(identity: &Identity, ticket: Ticket) -> SignedTicket {
    let signature = identity.sign_ticket_hash(&ticket.hash());
    SignedTicket {
        ticket,
        signature: RewardSignature::from(signature.to_bytes()),
    }
}

/// Slot of a block from its digest logs (hex-encoded SCALE `DigestItem`s, as
/// `chain_subscribeNewHeads` returns them): the Subspace pre-runtime digest is a `PreDigest`
/// whose `V0` variant starts with the slot. `None` if there is none or it does not decode.
pub fn block_slot_from_digest_logs<S>(logs: &[S]) -> Option<SlotNumber>
where
    S: AsRef<str>,
{
    logs.iter().find_map(|log| {
        let log = log.as_ref();
        let bytes = hex::decode(log.strip_prefix("0x").unwrap_or(log)).ok()?;
        let mut input = bytes.as_slice();
        if u8::decode(&mut input).ok()? != DIGEST_ITEM_PRE_RUNTIME
            || <[u8; 4]>::decode(&mut input).ok()? != SUBSPACE_ENGINE_ID
        {
            return None;
        }
        let len = Compact::<u32>::decode(&mut input).ok()?.0 as usize;
        let mut pre_digest = input.get(..len)?;
        // `PreDigest::V0` has index 0
        if u8::decode(&mut pre_digest).ok()? != 0 {
            return None;
        }
        SlotNumber::decode(&mut pre_digest).ok()
    })
}

/// Witnesses for tickets: those of `witnesses` (which already withholds them from segments that
/// no longer count for solutions), for segments that take tickets only
pub struct TicketWitnesses<'a, P, F>
where
    P: ?Sized,
{
    /// Witnesses of data slots
    pub witnesses: &'a P,
    /// Whether a data segment takes tickets
    pub takes_tickets: F,
}

impl<P, F> fmt::Debug for TicketWitnesses<'_, P, F>
where
    P: ?Sized,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TicketWitnesses").finish_non_exhaustive()
    }
}

impl<P, F> DataSlotWitnessProvider for TicketWitnesses<'_, P, F>
where
    P: DataSlotWitnessProvider + ?Sized,
    F: Fn(DataSegmentIndex) -> bool,
{
    fn data_slot_witness(
        &self,
        sector_id: &SectorId,
        piece_offset: PieceOffset,
        version: u32,
    ) -> Option<DataSlotWitness> {
        self.witnesses
            .data_slot_witness(sector_id, piece_offset, version)
            .filter(|witness| (self.takes_tickets)(witness.data_segment))
    }
}

/// [`SlotInfo`] of the last [`RECENT_SLOTS`] slots, and which block slots were already ticketed
#[derive(Debug, Default)]
pub struct RecentSlots {
    slots: VecDeque<SlotInfo>,
    ticketed: VecDeque<SlotNumber>,
}

impl RecentSlots {
    /// Keep `slot_info` (slots arrive in increasing order; an older or repeated one is ignored)
    pub fn insert(&mut self, slot_info: SlotInfo) {
        if self
            .slots
            .back()
            .is_some_and(|last| last.slot_number >= slot_info.slot_number)
        {
            return;
        }
        if self.slots.len() == RECENT_SLOTS {
            self.slots.pop_front();
        }
        self.slots.push_back(slot_info);
    }

    /// [`SlotInfo`] of `slot`, once: `None` if it is not kept or `slot` was taken before (a block
    /// slot repeats after a reorg; its tickets were submitted already)
    pub fn take_for_tickets(&mut self, slot: SlotNumber) -> Option<SlotInfo> {
        if self.ticketed.contains(&slot) {
            return None;
        }
        let slot_info = *self
            .slots
            .iter()
            .rev()
            .find(|slot_info| slot_info.slot_number == slot)?;
        if self.ticketed.len() == RECENT_SLOTS {
            self.ticketed.pop_front();
        }
        self.ticketed.push_back(slot);
        Some(slot_info)
    }
}

/// Consensus solutions (blocks or votes) one farm can send for one slot that
/// [`SentSolutions`] keeps: more than a farm sends in a slot (proving is bounded by the farming
/// timeout); any beyond are not kept, the runtime's own deduplication rejects their tickets
pub const MAX_SENT_SOLUTIONS_PER_SLOT: usize = 64;

/// `(sector_index, piece_offset)` of the consensus solutions (blocks or votes) a farm sent to the
/// node, for each of the last [`RECENT_SLOTS`] slots: at most [`RECENT_SLOTS`] slots of at most
/// [`MAX_SENT_SOLUTIONS_PER_SLOT`] entries.
///
/// The runtime identifies a ticket by `(public_key, sector_index, piece_offset, slot)` (no chunk)
/// and rejects one whose identifier a consensus solution already has, so the ticket path skips
/// these before proving: any chunk of a sent piece offset, in that sector and slot.
#[derive(Debug, Default)]
pub struct SentSolutions {
    slots: VecDeque<(SlotNumber, Vec<(SectorIndex, PieceOffset)>)>,
}

impl SentSolutions {
    /// Note a consensus solution sent for `slot`. Slots come in increasing order from farming: a
    /// slot newer than every kept slot starts a new entry (the oldest goes beyond
    /// [`RECENT_SLOTS`]), an older slot is noted only if it is kept already.
    pub fn insert(
        &mut self,
        slot: SlotNumber,
        sector_index: SectorIndex,
        piece_offset: PieceOffset,
    ) {
        if self
            .slots
            .back()
            .is_none_or(|(last_slot, _)| *last_slot < slot)
        {
            if self.slots.len() == RECENT_SLOTS {
                self.slots.pop_front();
            }
            self.slots.push_back((slot, Vec::new()));
        }
        let Some((_, sent)) = self
            .slots
            .iter_mut()
            .rev()
            .find(|(kept_slot, _)| *kept_slot == slot)
        else {
            return;
        };
        if sent.len() < MAX_SENT_SOLUTIONS_PER_SLOT && !sent.contains(&(sector_index, piece_offset))
        {
            sent.push((sector_index, piece_offset));
        }
    }

    /// Whether a consensus solution of `piece_offset` in `sector_index` was sent for `slot`
    pub fn contains(
        &self,
        slot: SlotNumber,
        sector_index: SectorIndex,
        piece_offset: PieceOffset,
    ) -> bool {
        self.slots
            .iter()
            .rev()
            .find(|(kept_slot, _)| *kept_slot == slot)
            .is_some_and(|(_, sent)| sent.contains(&(sector_index, piece_offset)))
    }

    /// Slots kept and entries kept in all
    #[cfg(test)]
    fn len(&self) -> (usize, usize) {
        (
            self.slots.len(),
            self.slots.iter().map(|(_, sent)| sent.len()).sum(),
        )
    }
}

/// Witnesses of `witnesses` for one sector and slot, withheld from the piece offsets a consensus
/// solution of that sector and slot was sent for ([`SentSolutions`]): such a candidate is dropped
/// before anything is proven (its ticket would be a duplicate), and counted in `skipped`.
pub struct ExcludingSentSolutions<'a, P>
where
    P: ?Sized,
{
    /// Witnesses of ticket candidates
    pub witnesses: &'a P,
    /// Consensus solutions the farm sent
    pub sent_solutions: &'a Mutex<SentSolutions>,
    /// Slot of the ticket candidates
    pub slot: SlotNumber,
    /// Sector of the ticket candidates
    pub sector_index: SectorIndex,
    /// Candidates dropped for duplicating a sent consensus solution
    pub skipped: AtomicUsize,
}

impl<P> fmt::Debug for ExcludingSentSolutions<'_, P>
where
    P: ?Sized,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExcludingSentSolutions")
            .field("slot", &self.slot)
            .field("sector_index", &self.sector_index)
            .field("skipped", &self.skipped)
            .finish_non_exhaustive()
    }
}

impl<P> DataSlotWitnessProvider for ExcludingSentSolutions<'_, P>
where
    P: DataSlotWitnessProvider + ?Sized,
{
    fn data_slot_witness(
        &self,
        sector_id: &SectorId,
        piece_offset: PieceOffset,
        version: u32,
    ) -> Option<DataSlotWitness> {
        let witness = self
            .witnesses
            .data_slot_witness(sector_id, piece_offset, version)?;
        if self
            .sent_solutions
            .lock()
            .contains(self.slot, self.sector_index, piece_offset)
        {
            self.skipped.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        Some(witness)
    }
}

#[cfg(test)]
mod tests;
