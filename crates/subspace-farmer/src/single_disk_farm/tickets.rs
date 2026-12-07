//! PoC-2 storage tickets of one farm (AIP-6 Sections 5.4.1 and 5.4.4, stage E1), see
//! [`crate::tickets`].
//!
//! Kept apart from consensus farming: its own subscriptions, its own small thread pool, sector
//! metadata locks held only while auditing (not while proving), the global mutex taken only
//! briefly before each proof (so consensus proving goes first), and every error is logged and
//! skipped, never returned: a ticket failure never affects farming or the farm.

use crate::data_slots::DataSlots;
use crate::node_client::NodeClient;
use crate::single_disk_farm::direct_io_file::DirectIoFile;
use crate::single_disk_farm::identity::Identity;
use crate::single_disk_farm::is_post_cutover;
use crate::tickets::{
    ExcludingSentSolutions, RecentSlots, SentSolutions, Ticket, TicketWitnesses, sign_ticket,
};
use async_lock::{Mutex as AsyncMutex, RwLock as AsyncRwLock};
use futures::{FutureExt, StreamExt};
use parity_scale_codec::Encode;
use parking_lot::Mutex;
use rayon::ThreadPool;
use std::any::Any;
use std::collections::HashSet;
use std::ops::Range;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use subspace_core_primitives::hashes::{Blake3Hash, blake3_hash};
use subspace_core_primitives::pos::PosSeed;
use subspace_core_primitives::sectors::SectorIndex;
use subspace_core_primitives::segments::HistorySize;
use subspace_core_primitives::solutions::SolutionRange;
use subspace_core_primitives::{PublicKey, SlotNumber};
use subspace_erasure_coding::ErasureCoding;
use subspace_farmer_components::ReadAtSync;
use subspace_farmer_components::auditing::{AuditingError, audit_plot_sync, audit_sector_sync};
use subspace_farmer_components::data_slots::DataSlotWitnessProvider;
use subspace_farmer_components::proving::SolutionCandidates;
use subspace_farmer_components::reading::ReadSectorRecordChunksMode;
use subspace_farmer_components::sector::{SectorMetadataChecksummed, sector_size};
use subspace_kzg::Kzg;
use subspace_process::AsyncJoinOnDrop;
use subspace_proof_of_space::{Table, TableGenerator};
use subspace_rpc_primitives::{SlotInfo, TicketSubmission};
use tracing::{debug, error, info, warn};

/// Sectors with ticket candidates whose metadata is copied per block slot at most (about 128 KiB
/// each): bounds the work and memory of one slot when `r_t` is wide
const MAX_TICKET_SECTORS_PER_SLOT: usize = 64;

/// Sectors audited per hold of the sector metadata locks
const TICKET_AUDIT_BATCH_SECTORS: usize = 32;

pub(super) struct FarmTicketsOptions<NC> {
    pub(super) public_key: PublicKey,
    pub(super) reward_address: PublicKey,
    pub(super) identity: Identity,
    pub(super) node_client: NC,
    pub(super) plot_file: Arc<DirectIoFile>,
    pub(super) sectors_metadata: Arc<AsyncRwLock<Vec<SectorMetadataChecksummed>>>,
    pub(super) sectors_being_modified: Arc<AsyncRwLock<HashSet<SectorIndex>>>,
    pub(super) global_mutex: Arc<AsyncMutex<()>>,
    pub(super) kzg: Kzg,
    pub(super) erasure_coding: ErasureCoding,
    pub(super) data_slots: Arc<DataSlots>,
    pub(super) cutover: Option<HistorySize>,
    pub(super) history_slots: u16,
    pub(super) read_sector_record_chunks_mode: ReadSectorRecordChunksMode,
    /// Small pool for ticket audits and proofs, apart from the farming pool
    pub(super) thread_pool: ThreadPool,
    /// Consensus solutions the farm sent: their `(slot, sector_index, piece_offset)` are skipped
    /// before proving, since the runtime rejects a ticket with a consensus solution's identifier
    pub(super) sent_solutions: Arc<Mutex<SentSolutions>>,
}

/// The range whose chunks are not submitted as tickets: the voting range when votes are possible
/// (voting range above the block range), since consensus counts those chunks as votes. When the
/// ranges are equal (development chains) no vote exists, and a chunk within the range is a ticket
/// unless the farm sent it as a consensus solution: those are skipped before proving
/// ([`SentSolutions`]), since the runtime counts a consensus solution under the same ticket
/// identifier and would reject the ticket as a duplicate.
fn ticket_exclusion_range(slot_info: &SlotInfo) -> Option<SolutionRange> {
    (slot_info.voting_solution_range > slot_info.solution_range)
        .then_some(slot_info.voting_solution_range)
}

/// Candidates outside [`ticket_exclusion_range`], if any.
fn without_consensus<'a, Sector>(
    candidates: SolutionCandidates<'a, Sector>,
    exclusion_range: Option<SolutionRange>,
) -> SolutionCandidates<'a, Sector>
where
    Sector: ReadAtSync + 'a,
{
    match exclusion_range {
        Some(range) => candidates.excluding_solution_range(range),
        None => candidates,
    }
}

/// Where the ticket scan of `slot` starts among `sector_count` sectors: a slot-keyed hash, so that
/// over many slots every sector is scanned first equally often and none is left to the end of the
/// scan (where [`MAX_TICKET_SECTORS_PER_SLOT`] may stop it) every slot.
fn scan_start(slot: SlotNumber, sector_count: usize) -> usize {
    if sector_count == 0 {
        return 0;
    }
    let hash = blake3_hash(&slot.to_le_bytes());
    let value = u64::from_le_bytes(hash[..8].try_into().expect("8 bytes; qed"));
    (value % sector_count as u64) as usize
}

/// Batches of sector positions one slot's ticket scan audits, in order: from `start`, wrapping
/// around, each of the `sector_count` sectors once, [`TICKET_AUDIT_BATCH_SECTORS`] at a time (a
/// batch across the end of the sectors is split in two, so that every slot audits the same number
/// of sectors before the cap is checked, wherever it starts).
fn scan_batches(start: usize, sector_count: usize) -> impl Iterator<Item = Range<usize>> {
    let start = if sector_count == 0 {
        0
    } else {
        start % sector_count
    };
    (0..sector_count)
        .step_by(TICKET_AUDIT_BATCH_SECTORS)
        .flat_map(move |offset| {
            let first = (start + offset) % sector_count;
            let end = first + TICKET_AUDIT_BATCH_SECTORS.min(sector_count - offset);
            if end <= sector_count {
                [first..end, 0..0]
            } else {
                [first..sector_count, 0..end - sector_count]
            }
        })
        .filter(|batch| !batch.is_empty())
}

/// Scan sectors in [`scan_batches`] order, `audit_batch` returning the sectors of a batch with
/// ticket candidates (or `None` to give up the slot), until [`MAX_TICKET_SECTORS_PER_SLOT`] of
/// them are found or every sector was scanned.
async fn scan_ticket_sectors<T>(
    start: usize,
    sector_count: usize,
    mut audit_batch: impl AsyncFnMut(Range<usize>) -> Option<Vec<T>>,
) -> Option<Vec<T>> {
    let mut found = Vec::new();
    for batch in scan_batches(start, sector_count) {
        if found.len() >= MAX_TICKET_SECTORS_PER_SLOT {
            break;
        }
        let room = MAX_TICKET_SECTORS_PER_SLOT - found.len();
        found.extend(audit_batch(batch).await?.into_iter().take(room));
    }
    Some(found)
}

/// Proving order of the candidate sectors of `slot`: a slot-keyed hash of the sector index
fn proving_order_key(slot: SlotNumber, sector_index: SectorIndex) -> Blake3Hash {
    blake3_hash(&(slot, sector_index).encode())
}

/// Proofs a sector may take: its share of `remaining_proofs` among `remaining_sectors`, rounded up
fn proof_budget(remaining_proofs: usize, remaining_sectors: usize) -> usize {
    remaining_proofs.div_ceil(remaining_sectors.max(1))
}

/// Whether `candidates` include a data slot of a segment that takes tickets (the same filter as
/// [`SolutionCandidates::into_data_slot_solutions`] when proving, without proving anything)
#[allow(clippy::too_many_arguments)]
fn has_ticket_candidates<'a, PosTable, Sector, WP>(
    candidates: SolutionCandidates<'a, Sector>,
    reward_address: &'a PublicKey,
    kzg: &'a Kzg,
    erasure_coding: &'a ErasureCoding,
    mode: ReadSectorRecordChunksMode,
    cutover: Option<HistorySize>,
    history_slots: u16,
    witnesses: &WP,
) -> bool
where
    PosTable: Table,
    Sector: ReadAtSync + 'a,
    WP: DataSlotWitnessProvider + ?Sized,
{
    if candidates.is_empty() {
        return false;
    }
    let is_post_cutover = is_post_cutover(cutover, candidates.history_size());
    candidates
        .into_data_slot_solutions(
            reward_address,
            kzg,
            erasure_coding,
            mode,
            // Never called: nothing is proven here
            move |seed: &PosSeed| PosTable::generator_for(is_post_cutover).generate_parallel(seed),
            history_slots,
            witnesses,
        )
        .is_ok_and(|solutions| solutions.len() > 0)
}

/// Submit storage tickets for every new block slot. Returns only if the node offers no slots or
/// block slots (then the farm submits no tickets); never fails.
///
/// NOTE: async, but does blocking operations: run it in a dedicated thread.
pub(super) async fn farm_tickets<PosTable, NC>(options: FarmTicketsOptions<NC>)
where
    PosTable: Table,
    NC: NodeClient + Clone,
{
    let node_client = options.node_client.clone();
    let mut slot_infos = match node_client.subscribe_slot_info().await {
        Ok(slot_infos) => slot_infos,
        Err(error) => {
            warn!(%error, "PoC-2: no slot info for storage tickets, none will be submitted");
            return;
        }
    };
    let mut block_slots = match node_client.subscribe_block_slots().await {
        Ok(block_slots) => block_slots,
        Err(error) => {
            warn!(%error, "PoC-2: no block slots from the node, no storage tickets");
            return;
        }
    };
    info!(
        max_tickets_per_slot = %options.data_slots.max_tickets_per_slot(),
        "PoC-2: submitting storage tickets for block slots"
    );

    // Slot infos are collected all along, also while tickets are proven
    let recent_slots = Arc::new(Mutex::new(RecentSlots::default()));
    let _collector = AsyncJoinOnDrop::new(
        tokio::spawn({
            let recent_slots = Arc::clone(&recent_slots);
            async move {
                while let Some(slot_info) = slot_infos.next().await {
                    recent_slots.lock().insert(slot_info);
                }
            }
        }),
        true,
    );

    while let Some(mut slot) = block_slots.next().await {
        // Bounded work: if proving fell behind, skip to the newest block slot
        let mut skipped = 0_usize;
        while let Some(Some(newer)) = block_slots.next().now_or_never() {
            slot = newer;
            skipped += 1;
        }
        if skipped > 0 {
            debug!(%slot, %skipped, "PoC-2: storage tickets behind, skipped block slots");
        }

        let Some(slot_info) = recent_slots.lock().take_for_tickets(slot) else {
            debug!(%slot, "PoC-2: block slot unknown or already ticketed");
            continue;
        };
        // A panic while ticketing one slot is logged; farming and later slots are unaffected
        if let Err(panic) = AssertUnwindSafe(tickets_for_slot::<PosTable, _>(&options, slot_info))
            .catch_unwind()
            .await
        {
            error!(%slot, panic = ?panic_message(&panic), "PoC-2: storage tickets panicked");
        }
    }
}

/// Audit `slot_info` with the ticket range, then prove, sign and submit at most
/// `max_tickets_per_slot` tickets (proofs attempted, also those that fail or that the node
/// rejects). Errors are logged.
async fn tickets_for_slot<PosTable, NC>(options: &FarmTicketsOptions<NC>, slot_info: SlotInfo)
where
    PosTable: Table,
    NC: NodeClient,
{
    let FarmTicketsOptions {
        public_key,
        reward_address,
        identity,
        node_client,
        plot_file,
        sectors_metadata,
        sectors_being_modified,
        global_mutex,
        kzg,
        erasure_coding,
        data_slots,
        cutover,
        history_slots,
        read_sector_record_chunks_mode,
        thread_pool,
        sent_solutions,
    } = options;
    let slot = slot_info.slot_number;
    let max_tickets = data_slots.max_tickets_per_slot();
    // PoC-2 limit: the range is the current era's as of the last refresh (every few seconds),
    // not necessarily the era of `slot`: around an era boundary a ticket may be audited with the
    // neighbouring era's range, so a few may be missed or rejected by the runtime. Ticket slots
    // are recent block slots, so this affects only the slots right at the boundary.
    let Some(ticket_range) = data_slots.ticket_range() else {
        return;
    };
    // Everything within the voting range is a consensus solution already, if votes are possible
    let exclusion_range = ticket_exclusion_range(&slot_info);
    if max_tickets == 0 || exclusion_range.is_some_and(|range| ticket_range <= range) {
        return;
    }

    // Consensus proving of `slot` holds the global mutex until it is done, so once it is free
    // every consensus solution this farm sent for `slot` is in `sent_solutions` (a block at `slot`
    // means its farmer proved it already; consensus proving of `slot` still to come, as when
    // another farmer won the block while this farm audited, is left to the runtime's
    // deduplication)
    drop(global_mutex.lock().await);

    let start = Instant::now();
    let plot = &**plot_file;
    let witnesses = TicketWitnesses {
        witnesses: &**data_slots,
        takes_tickets: |segment| data_slots.segment_takes_tickets(segment),
    };
    // Ticket witnesses of one sector, withheld from the piece offsets of consensus solutions sent
    // for `slot`: those candidates are dropped before proving
    let sector_witnesses = |sector_index| ExcludingSentSolutions {
        witnesses: &witnesses,
        sent_solutions,
        slot,
        sector_index,
        skipped: AtomicUsize::new(0),
    };

    // Audit in batches of sectors, each under short-lived metadata locks, and copy the metadata
    // of the sectors with data-slot candidates of segments that take tickets, so that no lock is
    // held while proving. A plotting writer waiting for the locks (they prefer writers) waits for
    // one batch at most, and so does the consensus audit queued behind it.
    let sector_count = sectors_metadata.read().await.len();
    // Candidates skipped, never proven, for duplicating a consensus solution the farm sent: here
    // those of sectors left with no ticket candidate (the others count when proving below)
    let scan_duplicates = AtomicUsize::new(0);
    let audit_batch = async |range: Range<usize>| {
        let sectors_metadata = sectors_metadata.read().await;
        // Fewer sectors than when the scan started (not expected): nothing left to audit here
        let Some(batch) = sectors_metadata.get(range) else {
            return Some(Vec::new());
        };
        let sectors_being_modified = sectors_being_modified.read().await;
        let found = thread_pool.install(|| {
            let audit_results = audit_plot_sync(
                public_key,
                &slot_info.global_challenge,
                ticket_range,
                &plot,
                batch,
                &sectors_being_modified,
            )?;
            Ok::<_, AuditingError>(
                audit_results
                    .into_iter()
                    .filter_map(|audit_result| {
                        let sector_index = audit_result.sector_index;
                        let candidates =
                            without_consensus(audit_result.solution_candidates, exclusion_range);
                        // Only data slots of segments that take tickets, not sent as consensus
                        // solutions, count toward the cap: sectors with history-slot candidates
                        // only are skipped here
                        let witnesses = sector_witnesses(sector_index);
                        let found = has_ticket_candidates::<PosTable, _, _>(
                            candidates,
                            reward_address,
                            kzg,
                            erasure_coding,
                            *read_sector_record_chunks_mode,
                            *cutover,
                            *history_slots,
                            &witnesses,
                        );
                        if !found {
                            scan_duplicates
                                .fetch_add(witnesses.skipped.into_inner(), Ordering::Relaxed);
                        }
                        found
                            .then(|| {
                                batch
                                    .iter()
                                    .find(|metadata| metadata.sector_index == sector_index)
                                    .cloned()
                            })
                            .flatten()
                    })
                    .collect::<Vec<_>>(),
            )
        });
        match found {
            Ok(found) => Some(found),
            Err(error) => {
                warn!(%slot, %error, "PoC-2: ticket audit failed");
                None
            }
        }
    };
    let Some(mut candidate_sectors) =
        scan_ticket_sectors(scan_start(slot, sector_count), sector_count, audit_batch).await
    else {
        return;
    };
    // Which sectors get the per-slot proof cap: a slot-keyed order, not the scan order, so that
    // no sector is preferred for following a run of sectors without candidates
    candidate_sectors.sort_by_cached_key(|metadata| proving_order_key(slot, metadata.sector_index));

    // Proofs attempted, whether or not the node takes the ticket: bounds the work per slot
    let mut proven = 0_usize;
    // Taken into the node's pool; rejected by the node (invalid, or refused by its pool); not
    // submitted (connection or RPC failure)
    let (mut submitted, mut rejected, mut failed) = (0_usize, 0_usize, 0_usize);
    let mut duplicates = scan_duplicates.into_inner();
    'sectors: for (position, sector_metadata) in candidate_sectors.iter().enumerate() {
        let sector_index = sector_metadata.sector_index;
        // Spread the proofs over the sectors: a sector's share of the proofs still allowed,
        // rounded up, so that proofs a sector does not use go to the sectors after it
        let sector_budget = proof_budget(
            max_tickets.saturating_sub(proven),
            candidate_sectors.len() - position,
        );
        let mut sector_proven = 0_usize;
        if sectors_being_modified.read().await.contains(&sector_index) {
            continue;
        }
        let sector = plot
            .offset(u64::from(sector_index) * sector_size(sector_metadata.pieces_in_sector) as u64);
        let solutions = thread_pool.install(|| {
            let Some(audit_result) = audit_sector_sync(
                public_key,
                &slot_info.global_challenge,
                ticket_range,
                sector,
                sector_metadata,
            )
            .map_err(|error| error.to_string())?
            else {
                return Ok(None);
            };
            let candidates = without_consensus(audit_result.solution_candidates, exclusion_range);
            let table_generator =
                PosTable::generator_for(is_post_cutover(*cutover, candidates.history_size()));
            // Data slots of segments that take tickets only, not sent as consensus solutions,
            // filtered before any proving
            let witnesses = sector_witnesses(sector_index);
            let solutions = candidates
                .into_data_slot_solutions(
                    reward_address,
                    kzg,
                    erasure_coding,
                    *read_sector_record_chunks_mode,
                    move |seed: &PosSeed| table_generator.generate_parallel(seed),
                    *history_slots,
                    &witnesses,
                )
                .map_err(|error| error.to_string())?;
            Ok::<_, String>(Some((solutions, witnesses.skipped.load(Ordering::Relaxed))))
        });
        let mut solutions = match solutions {
            Ok(Some((solutions, skipped))) => {
                if skipped > 0 {
                    debug!(
                        %slot,
                        %sector_index,
                        %skipped,
                        "PoC-2: ticket candidates skipped, sent as consensus solutions"
                    );
                }
                duplicates += skipped;
                solutions
            }
            Ok(None) => continue,
            Err(error) => {
                debug!(%slot, %sector_index, %error, "PoC-2: no ticket candidates from sector");
                continue;
            }
        };

        loop {
            if proven >= max_tickets {
                break 'sectors;
            }
            if sector_proven >= sector_budget {
                break;
            }
            // Consensus proving holds the global mutex: wait for it, without holding it
            drop(global_mutex.lock().await);
            let Some(solution) = thread_pool.install(|| solutions.next()) else {
                break;
            };
            proven += 1;
            sector_proven += 1;
            let solution = match solution {
                Ok(solution) => solution,
                Err(error) => {
                    // Not a farming error: the sector is not scheduled for replotting here
                    warn!(%slot, %sector_index, %error, "PoC-2: failed to prove ticket");
                    continue;
                }
            };
            let signed_ticket = sign_ticket(
                identity,
                Ticket::V0 {
                    slot,
                    solution,
                    proof_of_time: slot_info.proof_of_time,
                },
            );
            let piece_offset = signed_ticket.ticket.solution().piece_offset;
            match node_client.submit_ticket(signed_ticket.encode()).await {
                Ok(TicketSubmission::Submitted) => {
                    submitted += 1;
                    debug!(%slot, %sector_index, %piece_offset, "PoC-2: ticket submitted");
                }
                Ok(TicketSubmission::Rejected(reason)) => {
                    rejected += 1;
                    warn!(
                        %slot,
                        %sector_index,
                        %piece_offset,
                        %reason,
                        "PoC-2: ticket rejected by the node"
                    );
                }
                Err(error) => {
                    failed += 1;
                    warn!(
                        %slot,
                        %sector_index,
                        %piece_offset,
                        %error,
                        "PoC-2: failed to submit ticket"
                    );
                }
            }
        }
    }

    if submitted > 0 || rejected > 0 || failed > 0 || !candidate_sectors.is_empty() {
        info!(
            %slot,
            candidate_sectors = %candidate_sectors.len(),
            %submitted,
            %rejected,
            %failed,
            skipped_duplicates = %duplicates,
            time = ?start.elapsed(),
            "PoC-2: storage tickets"
        );
    }
}

/// Text of a panic payload, if it has one
fn panic_message(panic: &(dyn Any + Send)) -> Option<&str> {
    panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot_info(solution_range: SolutionRange, voting_solution_range: SolutionRange) -> SlotInfo {
        SlotInfo {
            slot_number: 1,
            global_challenge: Default::default(),
            solution_range,
            voting_solution_range,
            proof_of_time: Default::default(),
        }
    }

    /// Chunks within the voting range are left to consensus only when votes are possible; with
    /// the voting range equal to the block range (no votes, as on development chains) they are
    /// tickets.
    #[test]
    fn voting_range_excluded_only_when_votes_are_possible() {
        assert_eq!(ticket_exclusion_range(&slot_info(100, 1_000)), Some(1_000));
        assert_eq!(ticket_exclusion_range(&slot_info(100, 100)), None);
        // Not expected, but no exclusion either
        assert_eq!(ticket_exclusion_range(&slot_info(100, 50)), None);
    }

    /// Every sector exactly once per slot, from the rotated start, in batches of at most
    /// [`TICKET_AUDIT_BATCH_SECTORS`]
    #[test]
    fn scan_batches_cover_every_sector_once_from_start() {
        for sector_count in [0, 1, 31, 32, 33, 64, 200] {
            for start in 0..sector_count.max(1) {
                let batches = scan_batches(start, sector_count).collect::<Vec<_>>();
                let positions = batches.iter().cloned().flatten().collect::<Vec<_>>();
                let expected = (start..sector_count).chain(0..start).collect::<Vec<_>>();
                assert_eq!(positions, expected, "{sector_count} sectors from {start}");
                assert!(batches.iter().all(|batch| {
                    !batch.is_empty() && batch.len() <= TICKET_AUDIT_BATCH_SECTORS
                }));
            }
        }
        assert!(scan_start(7, 0) == 0);
        assert!((0..1_000).all(|slot| scan_start(slot, 200) < 200));
    }

    #[test]
    fn proof_budget_spreads_remaining_proofs() {
        assert_eq!(proof_budget(4, 64), 1);
        assert_eq!(proof_budget(4, 3), 2);
        assert_eq!(proof_budget(4, 1), 4);
        assert_eq!(proof_budget(0, 5), 0);
        assert_eq!(proof_budget(3, 0), 3);
    }

    /// Scan of one slot over `sector_count` sectors, `has_candidates` telling which sectors have
    /// data-slot candidates: the positions scanned and the sectors found, in scan order
    fn scan(
        slot: SlotNumber,
        sector_count: usize,
        has_candidates: impl Fn(usize) -> bool,
    ) -> (Vec<usize>, Vec<usize>) {
        let mut scanned = Vec::new();
        let found = futures::executor::block_on(scan_ticket_sectors(
            scan_start(slot, sector_count),
            sector_count,
            async |batch: Range<usize>| {
                scanned.extend(batch.clone());
                Some(batch.filter(|&position| has_candidates(position)).collect())
            },
        ))
        .expect("Never gives up; qed");
        (scanned, found)
    }

    /// Proofs per sector of one slot with the proof cap `max_tickets`, every sector found having
    /// `solutions` solutions: as in `tickets_for_slot`, a slot-keyed proving order and each
    /// sector's share of the remaining proofs
    fn prove(
        slot: SlotNumber,
        mut found: Vec<usize>,
        max_tickets: usize,
        solutions: usize,
    ) -> Vec<(usize, usize)> {
        found.sort_by_cached_key(|&sector| proving_order_key(slot, sector as SectorIndex));
        let mut proven = 0;
        let mut proofs = Vec::new();
        for (position, &sector) in found.iter().enumerate() {
            let budget = proof_budget(max_tickets - proven, found.len() - position);
            let sector_proofs = budget.min(solutions);
            proven += sector_proofs;
            if sector_proofs > 0 {
                proofs.push((sector, sector_proofs));
            }
        }
        assert!(proven <= max_tickets);
        proofs
    }

    /// Large farm, candidates in every sector: over many slots every sector is scanned about
    /// equally often (not only the first [`MAX_TICKET_SECTORS_PER_SLOT`]), and the per-slot proof
    /// cap goes to every sector about equally often, with no preference for low indices
    #[test]
    fn scan_and_proof_cap_spread_over_all_sectors() {
        const SECTORS: usize = 200;
        const SLOTS: u64 = 20_000;
        const MAX_TICKETS: usize = 4;
        let mut scanned = [0_u64; SECTORS];
        let mut proofs = [0_u64; SECTORS];
        for slot in 0..SLOTS {
            let (slot_scanned, found) = scan(slot, SECTORS, |_| true);
            assert_eq!(found.len(), MAX_TICKET_SECTORS_PER_SLOT);
            for position in slot_scanned {
                scanned[position] += 1;
            }
            for (sector, count) in prove(slot, found, MAX_TICKETS, 3) {
                proofs[sector] += count as u64;
            }
        }

        let expected_scans = SLOTS * MAX_TICKET_SECTORS_PER_SLOT as u64 / SECTORS as u64;
        let expected_proofs = SLOTS * MAX_TICKETS as u64 / SECTORS as u64;
        for sector in 0..SECTORS {
            assert!(
                scanned[sector].abs_diff(expected_scans) < expected_scans / 20,
                "sector {sector} scanned {} times, expected about {expected_scans}",
                scanned[sector]
            );
            assert!(
                proofs[sector].abs_diff(expected_proofs) < expected_proofs / 4,
                "sector {sector} proven {} times, expected about {expected_proofs}",
                proofs[sector]
            );
        }
        // No index bias: low and high halves get the same share of the proofs
        let low = proofs[..SECTORS / 2].iter().sum::<u64>();
        let high = proofs[SECTORS / 2..].iter().sum::<u64>();
        assert_eq!(low + high, SLOTS * MAX_TICKETS as u64);
        assert!(
            low.abs_diff(high) < (low + high) / 20,
            "low {low}, high {high}"
        );
    }

    /// A proof cap of one sector: a sector with many solutions takes only its share when other
    /// sectors have solutions too, and the proofs a sector does not use go to the next ones
    #[test]
    fn proof_cap_shared_between_sectors() {
        let proofs = prove(1, vec![10, 20, 30], 4, 10);
        assert_eq!(proofs.iter().map(|(_, count)| count).sum::<usize>(), 4);
        assert!(proofs.iter().all(|&(_, count)| count <= 2));
        // One sector with a single solution: the other two share the rest
        let proofs = prove(1, vec![10, 20], 4, 1);
        assert_eq!(proofs.iter().map(|(_, count)| count).sum::<usize>(), 2);
    }

    /// Sectors whose candidates are all history slots (here 150 of 200, the low ones) are not
    /// found and do not use up [`MAX_TICKET_SECTORS_PER_SLOT`]: every sector with data-slot
    /// candidates is found, whichever sector the scan starts at
    #[test]
    fn history_only_sectors_do_not_use_up_the_cap() {
        const SECTORS: usize = 200;
        let has_data_slot_candidates = |position: usize| position >= 150;
        for slot in 0..500 {
            let (scanned, mut found) = scan(slot, SECTORS, has_data_slot_candidates);
            assert_eq!(scanned.len(), SECTORS);
            found.sort_unstable();
            assert_eq!(found, (150..SECTORS).collect::<Vec<_>>());
        }

        // With more such sectors than the cap, the cap counts sectors with data-slot candidates
        // only
        let has_data_slot_candidates = |position: usize| position.is_multiple_of(3);
        for slot in 0..500 {
            let (_, found) = scan(slot, SECTORS, has_data_slot_candidates);
            assert_eq!(found.len(), MAX_TICKET_SECTORS_PER_SLOT);
            assert!(
                found
                    .iter()
                    .all(|&position| has_data_slot_candidates(position))
            );
        }
    }
}
