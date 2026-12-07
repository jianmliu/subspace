//! PoC-2 (AIP-3 Section 6): refill of dead and empty data slots of a single disk farm.
//!
//! Every time the active live-set version changes, and every `DataSlots::refill_interval`, each
//! plotted sector is checked: data slots that are empty, or filled at an older version whose data
//! segment no longer counts, are refilled at the active version with
//! [`refill_dead_slots`] in one rewrite per sector.
//!
//! A sector that is being modified by another task (plotted, replotted, or marked by farming) is
//! skipped, and so is a sector farming found problematic (its metadata replaced by a dummy one,
//! pending replot): a refill never clears another task's mark nor overrides that metadata. Kept
//! live lists no data slot of the farm uses are pruned only after a pass that read the versions of
//! every sector, with no sector being modified or appended meanwhile.
//!
//! PoC-2: the sector is rewritten in place (plot file, then its metadata) while it is marked as
//! being modified, so it is neither audited nor read meanwhile. This is not crash-safe: a crash
//! between the two writes leaves a sector whose metadata does not match its contents. A staging
//! sector with an atomic swap is left for later.

use crate::data_slots::{DataSlots, DataSlotsContext};
use crate::single_disk_farm::direct_io_file::DirectIoFile;
use crate::single_disk_farm::{RESERVED_PLOT_METADATA, is_post_cutover};
use anyhow::anyhow;
use async_lock::{Mutex as AsyncMutex, RwLock as AsyncRwLock};
use parity_scale_codec::Encode;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use subspace_core_primitives::PublicKey;
use subspace_core_primitives::pieces::PieceOffset;
use subspace_core_primitives::sectors::{SectorId, SectorIndex};
use subspace_core_primitives::segments::HistorySize;
use subspace_erasure_coding::ErasureCoding;
use subspace_farmer_components::data_slots::{
    EMPTY_DATA_SLOT_VERSION, RefillOutcome, is_data_slot, read_record_versions, refill_dead_slots,
};
use subspace_farmer_components::file_ext::FileExt;
use subspace_farmer_components::sector::SectorMetadataChecksummed;
use subspace_kzg::Kzg;
use subspace_proof_of_space::Table;
use tokio::task;
use tracing::{debug, info, warn};

pub(super) struct DataSlotsRefillOptions {
    /// Farm directory, where the live lists of the versions its data slots use are kept
    pub(super) directory: PathBuf,
    pub(super) public_key: PublicKey,
    pub(super) pieces_in_sector: u16,
    pub(super) sector_size: usize,
    pub(super) plot_file: Arc<DirectIoFile>,
    pub(super) metadata_file: Arc<DirectIoFile>,
    pub(super) sectors_metadata: Arc<AsyncRwLock<Vec<SectorMetadataChecksummed>>>,
    pub(super) sectors_being_modified: Arc<AsyncRwLock<HashSet<SectorIndex>>>,
    pub(super) global_mutex: Arc<AsyncMutex<()>>,
    pub(super) data_slots: Arc<DataSlots>,
    pub(super) kzg: Kzg,
    pub(super) erasure_coding: ErasureCoding,
    pub(super) cutover: Option<HistorySize>,
}

/// Refill data slots on every new active version and every refill interval; never returns.
///
/// NOTE: Returned future is async, but does blocking operations (encoding, file I/O) and should be
/// running in dedicated thread.
pub(super) async fn data_slots_refill<PosTable>(options: DataSlotsRefillOptions)
where
    PosTable: Table,
{
    let mut active_version = options.data_slots.subscribe_active_version();
    let refill_interval = options.data_slots.refill_interval();
    loop {
        if let Err(error) = refill_pass::<PosTable>(&options).await {
            warn!(%error, "PoC-2: data slot refill pass failed");
        }
        // New active version or interval, whichever comes first
        let _ = tokio::time::timeout(refill_interval, active_version.changed()).await;
    }
}

async fn refill_pass<PosTable>(options: &DataSlotsRefillOptions) -> anyhow::Result<()>
where
    PosTable: Table,
{
    let context = options.data_slots.context().await?;
    if !context.can_fill() {
        debug!("PoC-2: no active live-set version, nothing to refill");
        return Ok(());
    }

    let start = Instant::now();
    let sector_count = options.sectors_metadata.read().await.len() as SectorIndex;
    let mut sectors_rewritten = 0_usize;
    let mut slots_refilled = 0_usize;
    let mut slots_unavailable = 0_usize;
    // Versions stored in data slots before this pass, of every sector read; complete only if every
    // sector was read (none failed or was skipped as being modified by another task)
    let mut versions_in_use = HashSet::new();
    let mut complete = true;
    for sector_index in 0..sector_count {
        match refill_sector::<PosTable>(options, &context, sector_index, &mut versions_in_use).await
        {
            Ok(SectorRefill::Refilled(outcome)) => {
                if outcome.sector_metadata.is_some() {
                    sectors_rewritten += 1;
                }
                slots_refilled += outcome.refilled.len();
                slots_unavailable += outcome.unavailable.len();
            }
            Ok(SectorRefill::Unchanged) => {}
            Ok(SectorRefill::BeingModified) => {
                complete = false;
            }
            Err(error) => {
                complete = false;
                warn!(%sector_index, %error, "PoC-2: failed to refill data slots of sector");
            }
        }
    }

    // Kept live lists no data slot of this farm uses any more
    if complete {
        prune_live_sets(
            &options.data_slots,
            &options.directory,
            &options.sectors_metadata,
            &options.sectors_being_modified,
            sector_count,
            &versions_in_use,
        )
        .await;
    }

    info!(
        version = %context.version(),
        %sector_count,
        %sectors_rewritten,
        %slots_refilled,
        %slots_unavailable,
        time = ?start.elapsed(),
        "PoC-2: data slot refill pass done"
    );
    Ok(())
}

/// Prune the farm's kept live lists after a pass that read the versions of the first
/// `sector_count` sectors (`versions_in_use`), only if every sector was accounted for: none
/// appended since, and none being plotted, replotted or refilled by another task, whose versions
/// were not read (a run pinned before the active version changed may still fill slots at an older
/// version). Whether it pruned.
///
/// The check and the version to keep from ([`DataSlots::keep_from`]) are taken together under
/// both locks; the files are then removed on the blocking thread pool without holding them. A
/// sector that starts being modified after the check pins the active version at that time, at
/// least as recent as the one the check saw, and versions from the one before that are never
/// pruned, so dropping the locks first prunes nothing such a sector uses.
///
/// Lock order (as in farming and the piece reader): `sectors_metadata`, then
/// `sectors_being_modified`.
async fn prune_live_sets(
    data_slots: &Arc<DataSlots>,
    directory: &Path,
    sectors_metadata: &AsyncRwLock<Vec<SectorMetadataChecksummed>>,
    sectors_being_modified: &AsyncRwLock<HashSet<SectorIndex>>,
    sector_count: SectorIndex,
    versions_in_use: &HashSet<u32>,
) -> bool {
    let keep_from = {
        let sectors_metadata = sectors_metadata.read().await;
        let sectors_being_modified = sectors_being_modified.read().await;
        if sectors_metadata.len() as SectorIndex != sector_count
            || !sectors_being_modified.is_empty()
        {
            debug!("PoC-2: sectors changed during the refill pass, kept live lists not pruned");
            return false;
        }
        data_slots.keep_from()
    };
    let Some(keep_from) = keep_from else {
        // No active version: nothing is pruned
        return false;
    };
    let result = task::spawn_blocking({
        let data_slots = Arc::clone(data_slots);
        let directory = directory.to_path_buf();
        let versions_in_use = versions_in_use.clone();
        move || data_slots.prune_live_sets(&directory, keep_from, &versions_in_use)
    })
    .await;
    if let Err(error) = result {
        warn!(%error, "PoC-2: kept live list pruning task failed");
        return false;
    }
    true
}

/// Result of [`refill_sector`]
enum SectorRefill {
    /// Data slots refilled (or none of the pieces was available); the sector's versions were read
    Refilled(RefillOutcome),
    /// Nothing to refill, or the sector is pending replot; its versions are accounted for
    Unchanged,
    /// Being modified by another task: skipped, its versions were not read
    BeingModified,
}

/// Refill one sector
async fn refill_sector<PosTable>(
    options: &DataSlotsRefillOptions,
    context: &DataSlotsContext,
    sector_index: SectorIndex,
    versions_in_use: &mut HashSet<u32>,
) -> anyhow::Result<SectorRefill>
where
    PosTable: Table,
{
    // Neither audited nor read while it is rewritten, and not replotted concurrently. A mark set
    // by another task is never touched here.
    if !options
        .sectors_being_modified
        .write()
        .await
        .insert(sector_index)
    {
        debug!(%sector_index, "PoC-2: sector is being modified, refill skipped");
        return Ok(SectorRefill::BeingModified);
    }
    let result =
        refill_sector_inner::<PosTable>(options, context, sector_index, versions_in_use).await;
    options
        .sectors_being_modified
        .write()
        .await
        .remove(&sector_index);
    result
}

/// Whether `sector_metadata` is the dummy farming puts in place of a problematic sector's
/// metadata so that it is replotted (no s-bucket has any chunk, which a plotted sector never has)
fn is_pending_replot(sector_metadata: &SectorMetadataChecksummed) -> bool {
    sector_metadata.s_bucket_sizes.iter().all(|&size| size == 0)
}

/// Whether the in-memory metadata of `sector_index` is still `expected` (not replaced, e.g. by
/// farming's dummy metadata, since it was read)
fn metadata_unchanged(
    sectors_metadata: &[SectorMetadataChecksummed],
    sector_index: SectorIndex,
    expected: &[u8],
) -> bool {
    sectors_metadata
        .get(sector_index as usize)
        .is_some_and(|current| current.encode() == expected)
}

async fn refill_sector_inner<PosTable>(
    options: &DataSlotsRefillOptions,
    context: &DataSlotsContext,
    sector_index: SectorIndex,
    versions_in_use: &mut HashSet<u32>,
) -> anyhow::Result<SectorRefill>
where
    PosTable: Table,
{
    let DataSlotsRefillOptions {
        directory: _,
        public_key,
        pieces_in_sector,
        sector_size,
        plot_file,
        metadata_file,
        sectors_metadata,
        sectors_being_modified: _,
        global_mutex,
        data_slots,
        kzg,
        erasure_coding,
        cutover,
    } = options;

    let Some(sector_metadata) = sectors_metadata
        .read()
        .await
        .get(sector_index as usize)
        .cloned()
    else {
        return Ok(SectorRefill::Unchanged);
    };
    // Pending replot: the replot fills its data slots at a recent version
    if is_pending_replot(&sector_metadata) {
        debug!(%sector_index, "PoC-2: sector is pending replot, refill skipped");
        return Ok(SectorRefill::Unchanged);
    }
    let encoded_sector_metadata_before = sector_metadata.encode();
    let history_slots = data_slots.history_slots();
    if *pieces_in_sector <= history_slots {
        return Ok(SectorRefill::Unchanged);
    }

    let sector_offset = u64::from(sector_index) * *sector_size as u64;
    let mut sector = vec![0; *sector_size];
    plot_file.read_exact_at(&mut sector, sector_offset)?;

    let sector_id = SectorId::new(
        public_key.hash(),
        sector_index,
        sector_metadata.history_size,
    );
    let versions = read_record_versions(&sector, *pieces_in_sector)
        .map_err(|error| anyhow!("Failed to read record versions: {error}"))?;
    versions_in_use.extend(
        (PieceOffset::ZERO..)
            .zip(&versions)
            .filter(|&(piece_offset, &version)| {
                is_data_slot(piece_offset, history_slots) && version != EMPTY_DATA_SLOT_VERSION
            })
            .map(|(_, &version)| version),
    );

    // Dead slots, decided from chain state at the context's block; empty slots are always refilled
    let mut dead = HashSet::new();
    let mut to_refill = 0_usize;
    for (piece_offset, version) in (PieceOffset::ZERO..).zip(versions) {
        if !is_data_slot(piece_offset, history_slots) || version == context.version() {
            continue;
        }
        if version == EMPTY_DATA_SLOT_VERSION {
            to_refill += 1;
        } else if data_slots
            .is_slot_dead(context, &sector_id, piece_offset, version)
            .await?
        {
            dead.insert(piece_offset);
            to_refill += 1;
        }
    }
    if to_refill == 0 {
        return Ok(SectorRefill::Unchanged);
    }
    // The slots refilled below are written at the context's version: keep its live list even if
    // the active version moves on during the pass (otherwise a pass that started at `v` and ended
    // after `v + 2` became active would prune `v` right after filling slots at it). Recorded
    // before writing, so a failed write keeps more, never less.
    versions_in_use.insert(context.version());

    // Take mutex briefly to make sure encoding is allowed right now
    global_mutex.lock().await;

    let start = Instant::now();
    let mut table_generator =
        PosTable::generator_for(is_post_cutover(*cutover, sector_metadata.history_size));
    let mut sector_output = Vec::new();
    let outcome = refill_dead_slots::<PosTable, _, _>(
        &sector,
        &sector_metadata,
        &sector_id,
        history_slots,
        context.version(),
        |piece_offset, _version| dead.contains(&piece_offset),
        context,
        kzg,
        &mut table_generator,
        erasure_coding,
        &mut sector_output,
    )
    .await
    .map_err(|error| anyhow!("Failed to refill: {error}"))?;

    if let Some(new_sector_metadata) = &outcome.sector_metadata {
        if sector_output.len() != *sector_size {
            return Err(anyhow!(
                "Refilled sector is {} bytes instead of {sector_size}",
                sector_output.len()
            ));
        }
        // Farming may have found the sector problematic meanwhile and replaced its metadata to
        // have it replotted: leave it to the replot
        if !metadata_unchanged(
            &sectors_metadata.read().await,
            sector_index,
            &encoded_sector_metadata_before,
        ) {
            debug!(%sector_index, "PoC-2: sector metadata changed during refill, left to replot");
            return Ok(SectorRefill::Unchanged);
        }
        // PoC-2: in-place rewrite, see module docs
        plot_file.write_all_at(&sector_output, sector_offset)?;
        let encoded_sector_metadata = new_sector_metadata.encode();
        metadata_file.write_all_at(
            &encoded_sector_metadata,
            RESERVED_PLOT_METADATA + u64::from(sector_index) * encoded_sector_metadata.len() as u64,
        )?;
        // On disk plot and metadata match; in memory, a dummy metadata set meanwhile (pending
        // replot) is kept
        {
            let mut sectors_metadata = sectors_metadata.write().await;
            if metadata_unchanged(
                &sectors_metadata,
                sector_index,
                &encoded_sector_metadata_before,
            ) && let Some(existing) = sectors_metadata.get_mut(sector_index as usize)
            {
                *existing = new_sector_metadata.clone();
            }
        }

        info!(
            %sector_index,
            version = %context.version(),
            refilled = %outcome.refilled.len(),
            unavailable = %outcome.unavailable.len(),
            dead = %dead.len(),
            time = ?start.elapsed(),
            "PoC-2: refilled data slots"
        );
    } else {
        debug!(
            %sector_index,
            unavailable = %outcome.unavailable.len(),
            "PoC-2: no data slot piece available, sector unchanged"
        );
    }

    Ok(SectorRefill::Refilled(outcome))
}

#[cfg(test)]
mod tests;
