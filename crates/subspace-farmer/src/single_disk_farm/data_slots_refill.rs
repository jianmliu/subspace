//! PoC-2 (AIP-3 Section 6): refill of dead and empty data slots of a single disk farm.
//!
//! Every time the active live-set version changes, and every `DataSlots::refill_interval`, each
//! plotted sector is checked: data slots that are empty, or filled at an older version whose data
//! segment no longer counts, are refilled at the active version with
//! [`refill_dead_slots`] in one rewrite per sector.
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
use std::path::PathBuf;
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
    // Versions stored in data slots before this pass, of every sector read; complete only if no
    // sector failed. Sectors skipped as being modified are being plotted at a recent version.
    let mut versions_in_use = HashSet::new();
    let mut complete = true;
    for sector_index in 0..sector_count {
        match refill_sector::<PosTable>(options, &context, sector_index, &mut versions_in_use).await
        {
            Ok(Some(outcome)) => {
                if outcome.sector_metadata.is_some() {
                    sectors_rewritten += 1;
                }
                slots_refilled += outcome.refilled.len();
                slots_unavailable += outcome.unavailable.len();
            }
            Ok(None) => {}
            Err(error) => {
                complete = false;
                warn!(%sector_index, %error, "PoC-2: failed to refill data slots of sector");
            }
        }
    }

    // Kept live lists no data slot of this farm uses any more
    if complete {
        options
            .data_slots
            .prune_live_sets(&options.directory, &versions_in_use);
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

/// Refill one sector; `None` if it was skipped (being modified, or nothing to refill)
async fn refill_sector<PosTable>(
    options: &DataSlotsRefillOptions,
    context: &DataSlotsContext,
    sector_index: SectorIndex,
    versions_in_use: &mut HashSet<u32>,
) -> anyhow::Result<Option<RefillOutcome>>
where
    PosTable: Table,
{
    // Neither audited nor read while it is rewritten, and not replotted concurrently
    if !options
        .sectors_being_modified
        .write()
        .await
        .insert(sector_index)
    {
        debug!(%sector_index, "PoC-2: sector is being modified, refill skipped");
        return Ok(None);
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

async fn refill_sector_inner<PosTable>(
    options: &DataSlotsRefillOptions,
    context: &DataSlotsContext,
    sector_index: SectorIndex,
    versions_in_use: &mut HashSet<u32>,
) -> anyhow::Result<Option<RefillOutcome>>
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
        return Ok(None);
    };
    let history_slots = data_slots.history_slots();
    if *pieces_in_sector <= history_slots {
        return Ok(None);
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
        return Ok(None);
    }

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
        // PoC-2: in-place rewrite, see module docs
        plot_file.write_all_at(&sector_output, sector_offset)?;
        let encoded_sector_metadata = new_sector_metadata.encode();
        metadata_file.write_all_at(
            &encoded_sector_metadata,
            RESERVED_PLOT_METADATA + u64::from(sector_index) * encoded_sector_metadata.len() as u64,
        )?;
        if let Some(existing) = sectors_metadata
            .write()
            .await
            .get_mut(sector_index as usize)
        {
            *existing = new_sector_metadata.clone();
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

    Ok(Some(outcome))
}
