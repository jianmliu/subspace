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
use crate::tickets::{RecentSlots, Ticket, TicketWitnesses, sign_ticket};
use async_lock::{Mutex as AsyncMutex, RwLock as AsyncRwLock};
use futures::{FutureExt, StreamExt};
use parity_scale_codec::Encode;
use parking_lot::Mutex;
use rayon::ThreadPool;
use std::any::Any;
use std::collections::HashSet;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Instant;
use subspace_core_primitives::PublicKey;
use subspace_core_primitives::pos::PosSeed;
use subspace_core_primitives::sectors::SectorIndex;
use subspace_core_primitives::segments::HistorySize;
use subspace_core_primitives::solutions::SolutionRange;
use subspace_erasure_coding::ErasureCoding;
use subspace_farmer_components::ReadAtSync;
use subspace_farmer_components::auditing::{audit_plot_sync, audit_sector_sync};
use subspace_farmer_components::proving::SolutionCandidates;
use subspace_farmer_components::reading::ReadSectorRecordChunksMode;
use subspace_farmer_components::sector::{SectorMetadataChecksummed, sector_size};
use subspace_kzg::Kzg;
use subspace_process::AsyncJoinOnDrop;
use subspace_proof_of_space::{Table, TableGenerator};
use subspace_rpc_primitives::SlotInfo;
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
}

/// The range whose chunks are not submitted as tickets: the voting range when votes are possible
/// (voting range above the block range), since consensus counts those chunks as votes. When the
/// ranges are equal (development chains) no vote exists, and a chunk within the range is a ticket
/// unless it won the block: the farm cannot tell from the slot which of its solutions, if any,
/// authored the slot's block, so it submits them all and the runtime rejects the winner's ticket
/// as a duplicate (it counted the block's own solution under the same identifier).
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

    let start = Instant::now();
    let plot = &**plot_file;

    // Audit in batches of sectors, each under short-lived metadata locks, and copy the metadata
    // of the sectors with candidates, so that no lock is held while proving. A plotting writer
    // waiting for the locks (they prefer writers) waits for one batch at most, and so does the
    // consensus audit queued behind it.
    let mut candidate_sectors = Vec::new();
    let mut batch_start = 0_usize;
    while candidate_sectors.len() < MAX_TICKET_SECTORS_PER_SLOT {
        let sectors_metadata = sectors_metadata.read().await;
        let Some(batch) = sectors_metadata.get(batch_start..) else {
            break;
        };
        let batch = &batch[..batch.len().min(TICKET_AUDIT_BATCH_SECTORS)];
        if batch.is_empty() {
            break;
        }
        batch_start += batch.len();
        let sectors_being_modified = sectors_being_modified.read().await;
        let audit_results = thread_pool.install(|| {
            audit_plot_sync(
                public_key,
                &slot_info.global_challenge,
                ticket_range,
                &plot,
                batch,
                &sectors_being_modified,
            )
        });
        let audit_results = match audit_results {
            Ok(audit_results) => audit_results,
            Err(error) => {
                warn!(%slot, %error, "PoC-2: ticket audit failed");
                return;
            }
        };
        candidate_sectors.extend(
            audit_results
                .into_iter()
                .filter(|audit_result| {
                    !without_consensus(audit_result.solution_candidates.clone(), exclusion_range)
                        .is_empty()
                })
                .filter_map(|audit_result| {
                    batch
                        .iter()
                        .find(|metadata| metadata.sector_index == audit_result.sector_index)
                        .cloned()
                })
                .take(MAX_TICKET_SECTORS_PER_SLOT - candidate_sectors.len()),
        );
    }

    let witnesses = TicketWitnesses {
        witnesses: &**data_slots,
        takes_tickets: |segment| data_slots.segment_takes_tickets(segment),
    };
    // Proofs attempted, whether or not the node takes the ticket: bounds the work per slot
    let mut proven = 0_usize;
    let mut submitted = 0_usize;
    'sectors: for sector_metadata in &candidate_sectors {
        let sector_index = sector_metadata.sector_index;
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
            // Data slots of segments that take tickets only, filtered before any proving
            candidates
                .into_data_slot_solutions(
                    reward_address,
                    kzg,
                    erasure_coding,
                    *read_sector_record_chunks_mode,
                    move |seed: &PosSeed| table_generator.generate_parallel(seed),
                    *history_slots,
                    &witnesses,
                )
                .map(Some)
                .map_err(|error| error.to_string())
        });
        let mut solutions = match solutions {
            Ok(Some(solutions)) => solutions,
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
            // Consensus proving holds the global mutex: wait for it, without holding it
            drop(global_mutex.lock().await);
            let Some(solution) = thread_pool.install(|| solutions.next()) else {
                break;
            };
            proven += 1;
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
                Ok(()) => {
                    submitted += 1;
                    debug!(%slot, %sector_index, %piece_offset, "PoC-2: ticket submitted");
                }
                Err(error) => {
                    warn!(
                        %slot,
                        %sector_index,
                        %piece_offset,
                        %error,
                        "PoC-2: ticket rejected by the node"
                    );
                }
            }
        }
    }

    if submitted > 0 || !candidate_sectors.is_empty() {
        info!(
            %slot,
            candidate_sectors = %candidate_sectors.len(),
            %submitted,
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
}
