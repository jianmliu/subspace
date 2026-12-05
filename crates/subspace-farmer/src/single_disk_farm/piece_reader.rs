//! Piece reader for single disk farm

use crate::farm::{FarmError, PieceReader};
use crate::single_disk_farm::direct_io_file::DirectIoFile;
use async_lock::{Mutex as AsyncMutex, RwLock as AsyncRwLock};
use async_trait::async_trait;
use futures::channel::{mpsc, oneshot};
use futures::{SinkExt, StreamExt};
use parity_scale_codec::Decode;
use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;
use subspace_core_primitives::PublicKey;
use subspace_core_primitives::pieces::{Piece, PieceOffset, RecordCommitment};
use subspace_core_primitives::pos::PosSeed;
use subspace_core_primitives::sectors::{SectorId, SectorIndex};
use subspace_core_primitives::segments::HistorySize;
use subspace_erasure_coding::ErasureCoding;
use subspace_farmer_components::data_slots::{is_data_slot, record_pos_seed};
use subspace_farmer_components::reading::{ReadSectorRecordChunksMode, ReadingError};
use subspace_farmer_components::sector::{
    SectorContentsMap, SectorMetadataChecksummed, sector_record_chunks_size,
    sector_record_metadata_size, sector_size,
};
use subspace_farmer_components::{ReadAt, ReadAtAsync, ReadAtSync, reading};
use subspace_proof_of_space::Table;
use tracing::{debug, error, warn};

#[derive(Debug)]
struct ReadPieceRequest {
    sector_index: SectorIndex,
    piece_offset: PieceOffset,
    response_sender: oneshot::Sender<Option<Piece>>,
}

/// Wrapper data structure that can be used to read pieces from single disk farm
#[derive(Debug, Clone)]
pub struct DiskPieceReader {
    read_piece_sender: mpsc::Sender<ReadPieceRequest>,
}

#[async_trait]
impl PieceReader for DiskPieceReader {
    #[inline]
    async fn read_piece(
        &self,
        sector_index: SectorIndex,
        piece_offset: PieceOffset,
    ) -> Result<Option<Piece>, FarmError> {
        Ok(self.read_piece(sector_index, piece_offset).await)
    }
}

impl DiskPieceReader {
    /// Creates new piece reader instance and background future that handles reads internally.
    ///
    /// NOTE: Background future is async, but does blocking operations and should be running in
    /// dedicated thread.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new<PosTable>(
        public_key: PublicKey,
        pieces_in_sector: u16,
        plot_file: Arc<DirectIoFile>,
        sectors_metadata: Arc<AsyncRwLock<Vec<SectorMetadataChecksummed>>>,
        erasure_coding: ErasureCoding,
        sectors_being_modified: Arc<AsyncRwLock<HashSet<SectorIndex>>>,
        read_sector_record_chunks_mode: ReadSectorRecordChunksMode,
        cutover: Option<HistorySize>,
        global_mutex: Arc<AsyncMutex<()>>,
        history_slots: u16,
    ) -> (Self, impl Future<Output = ()>)
    where
        PosTable: Table,
    {
        let (read_piece_sender, read_piece_receiver) = mpsc::channel(10);

        let reading_fut = async move {
            read_pieces::<PosTable, _>(
                public_key,
                pieces_in_sector,
                &*plot_file,
                sectors_metadata,
                erasure_coding,
                sectors_being_modified,
                read_piece_receiver,
                read_sector_record_chunks_mode,
                cutover,
                global_mutex,
                history_slots,
            )
            .await
        };

        (Self { read_piece_sender }, reading_fut)
    }

    pub(super) fn close_all_readers(&mut self) {
        self.read_piece_sender.close_channel();
    }

    /// Read piece from sector by offset, `None` means input parameters are incorrect or piece
    /// reader was shut down
    pub async fn read_piece(
        &self,
        sector_index: SectorIndex,
        piece_offset: PieceOffset,
    ) -> Option<Piece> {
        let (response_sender, response_receiver) = oneshot::channel();
        self.read_piece_sender
            .clone()
            .send(ReadPieceRequest {
                sector_index,
                piece_offset,
                response_sender,
            })
            .await
            .ok()?;
        response_receiver.await.ok()?
    }
}

#[allow(clippy::too_many_arguments)]
async fn read_pieces<PosTable, S>(
    public_key: PublicKey,
    pieces_in_sector: u16,
    plot_file: S,
    sectors_metadata: Arc<AsyncRwLock<Vec<SectorMetadataChecksummed>>>,
    erasure_coding: ErasureCoding,
    sectors_being_modified: Arc<AsyncRwLock<HashSet<SectorIndex>>>,
    mut read_piece_receiver: mpsc::Receiver<ReadPieceRequest>,
    mode: ReadSectorRecordChunksMode,
    cutover: Option<HistorySize>,
    global_mutex: Arc<AsyncMutex<()>>,
    history_slots: u16,
) where
    PosTable: Table,
    S: ReadAtSync,
{
    // Keep a warm generator for each proof-of-space so old and new sectors can be read without
    // re-allocating table caches per request.
    let mut table_generator_old = PosTable::generator_for(false);
    let mut table_generator_new = PosTable::generator_for(true);

    while let Some(read_piece_request) = read_piece_receiver.next().await {
        let ReadPieceRequest {
            sector_index,
            piece_offset,
            response_sender,
        } = read_piece_request;

        if response_sender.is_canceled() {
            continue;
        }

        // Lock order, as in farming and the PoC-2 refill: `sectors_metadata`, then
        // `sectors_being_modified`. The metadata lock is released once the sector's metadata is
        // cloned; the being-modified lock is held while the piece is read, so the sector is not
        // modified meanwhile.
        let sectors_metadata_guard = sectors_metadata.read().await;
        let sectors_being_modified = &*sectors_being_modified.read().await;

        if sectors_being_modified.contains(&sector_index) {
            // Skip sector that is being modified right now
            continue;
        }

        let (sector_metadata, sector_count) = {
            let sectors_metadata = sectors_metadata_guard;

            let sector_count = sectors_metadata.len() as SectorIndex;

            let sector_metadata = match sectors_metadata.get(sector_index as usize) {
                Some(sector_metadata) => sector_metadata.clone(),
                None => {
                    error!(
                        %sector_index,
                        %sector_count,
                        "Tried to read piece from sector that is not yet plotted"
                    );
                    continue;
                }
            };

            (sector_metadata, sector_count)
        };

        // Sector must be plotted
        if sector_index >= sector_count {
            warn!(
                %sector_index,
                %piece_offset,
                %sector_count,
                "Incorrect sector offset"
            );
            // Doesn't matter if receiver still cares about it
            let _ = response_sender.send(None);
            continue;
        }
        // Piece must be within sector
        if u16::from(piece_offset) >= pieces_in_sector {
            warn!(
                %sector_index,
                %piece_offset,
                %sector_count,
                "Incorrect piece offset"
            );
            // Doesn't matter if receiver still cares about it
            let _ = response_sender.send(None);
            continue;
        }

        let sector_size = sector_size(pieces_in_sector);
        let sector = plot_file.offset(u64::from(sector_index) * sector_size as u64);

        // Take mutex briefly to make sure piece reading is allowed right now
        global_mutex.lock().await;

        let is_post_cutover = super::is_post_cutover(cutover, sector_metadata.history_size);
        let table_generator = if is_post_cutover {
            &mut table_generator_new
        } else {
            &mut table_generator_old
        };

        let maybe_piece = read_piece::<PosTable, _, _>(
            &public_key,
            piece_offset,
            &sector_metadata,
            // TODO: Async
            &ReadAt::from_sync(&sector),
            &erasure_coding,
            mode,
            table_generator,
            history_slots,
        )
        .await;

        // Doesn't matter if receiver still cares about it
        let _ = response_sender.send(maybe_piece);
    }
}

#[allow(clippy::too_many_arguments)]
async fn read_piece<PosTable, S, A>(
    public_key: &PublicKey,
    piece_offset: PieceOffset,
    sector_metadata: &SectorMetadataChecksummed,
    sector: &ReadAt<S, A>,
    erasure_coding: &ErasureCoding,
    mode: ReadSectorRecordChunksMode,
    table_generator: &mut PosTable::Generator,
    history_slots: u16,
) -> Option<Piece>
where
    PosTable: Table,
    S: ReadAtSync,
    A: ReadAtAsync,
{
    let sector_index = sector_metadata.sector_index;

    let sector_id = SectorId::new(
        public_key.hash(),
        sector_index,
        sector_metadata.history_size,
    );

    // PoC-2: the seed follows from the offset against `H` and, for data slots, the stored version
    // and commitment
    let piece = match reading::read_piece_with_history_slots::<PosTable, _, _>(
        piece_offset,
        &sector_id,
        sector_metadata,
        sector,
        erasure_coding,
        mode,
        table_generator,
        history_slots,
    )
    .await
    {
        Ok(piece) => piece,
        // PoC-2: an empty data slot holds no piece, nothing went wrong
        Err(ReadingError::EmptyDataSlot { .. }) => {
            debug!(%sector_index, %piece_offset, "Data slot is empty, no piece to read");
            return None;
        }
        Err(error) => {
            // The evaluation seed regenerates the exact proof-of-space table for this read, making
            // a failure locally reproducible.
            if is_data_slot(piece_offset, history_slots) {
                let data_slot_seed = data_slot_pos_seed(
                    &sector_id,
                    piece_offset,
                    sector_metadata,
                    sector,
                    history_slots,
                )
                .await;
                error!(
                    %sector_index,
                    %piece_offset,
                    data_slot_seed = ?data_slot_seed.map(|seed| hex::encode(*seed)),
                    %error,
                    "Failed to read piece from data slot"
                );
            } else {
                let evaluation_seed = sector_id.derive_evaluation_seed(piece_offset);
                error!(
                    %sector_index,
                    %piece_offset,
                    evaluation_seed = %hex::encode(*evaluation_seed),
                    %error,
                    "Failed to read piece from sector"
                );
            }
            return None;
        }
    };

    Some(piece)
}

/// PoC-2: the seed a data slot was encoded with, from the version and commitment in its record
/// metadata, for logging. `None` if the metadata cannot be read or the slot is empty.
async fn data_slot_pos_seed<S, A>(
    sector_id: &SectorId,
    piece_offset: PieceOffset,
    sector_metadata: &SectorMetadataChecksummed,
    sector: &ReadAt<S, A>,
    history_slots: u16,
) -> Option<PosSeed>
where
    S: ReadAtSync,
    A: ReadAtAsync,
{
    let pieces_in_sector = sector_metadata.pieces_in_sector;
    // Record metadata is SCALE-encoded `commitment ‖ witness ‖ piece checksum ‖ version (u32 LE)`,
    // one fixed-size entry per offset after the contents map and the record chunks
    let entry_size = sector_record_metadata_size(pieces_in_sector) / usize::from(pieces_in_sector);
    let offset = SectorContentsMap::encoded_size(pieces_in_sector)
        + sector_record_chunks_size(pieces_in_sector)
        + usize::from(piece_offset) * entry_size;
    let offset = offset as u64;
    let mut entry = vec![0; entry_size];
    match sector {
        ReadAt::Sync(sector) => sector.read_at(&mut entry, offset).ok()?,
        ReadAt::Async(sector) => entry = sector.read_at(entry, offset).await.ok()?,
    }
    let commitment = RecordCommitment::decode(&mut entry.as_slice()).ok()?;
    let version = u32::from_le_bytes(entry[entry_size - size_of::<u32>()..].try_into().ok()?);
    record_pos_seed(sector_id, piece_offset, history_slots, version, &commitment)
}
