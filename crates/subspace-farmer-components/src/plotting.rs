//! Plotting utilities
//!
//! This module contains functions and data structures that can be used for plotting purposes
//! (primarily with CPU).
//!
//! Plotted sectors can be written to plot and later [`read`](crate::reading) and/or
//! [`audited`](crate::auditing)/[`proven`](crate::proving) using other modules of this crate.

use crate::FarmerProtocolInfo;
use crate::data_slots::{
    DataPieceSource, DataSlotsOptions, HISTORY_SLOT_VERSION, check_data_piece,
    err as data_slots_err, record_metadata_pos_seed,
};
use crate::sector::{
    EncodedChunksUsed, RawSector, RecordMetadata, SectorContentsMap, SectorMetadata,
    SectorMetadataChecksummed, sector_record_chunks_size, sector_record_metadata_size, sector_size,
};
use crate::segment_reconstruction::recover_missing_piece;
use async_lock::{Mutex as AsyncMutex, Semaphore};
use backon::{ExponentialBuilder, Retryable};
use futures::stream::FuturesUnordered;
use futures::{StreamExt, select};
use parity_scale_codec::{Decode, Encode};
use parking_lot::Mutex;
use rayon::prelude::*;
use std::collections::HashMap;
use std::simd::Simd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use subspace_core_primitives::hashes::{Blake3Hash, blake3_hash, blake3_hash_parallel};
use subspace_core_primitives::pieces::{Piece, PieceIndex, PieceOffset, Record};
use subspace_core_primitives::pos::PosSeed;
use subspace_core_primitives::sectors::{EMPTY_DATA_SLOT_VERSION, SBucket, SectorId, SectorIndex};
use subspace_core_primitives::segments::HistorySize;
use subspace_core_primitives::{PublicKey, ScalarBytes};
use subspace_data_retrieval::piece_getter::PieceGetter;
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::{Kzg, Scalar};
use subspace_proof_of_space::{Table, TableGenerator};
use thiserror::Error;
use tracing::{debug, trace, warn};

const RECONSTRUCTION_CONCURRENCY_LIMIT: usize = 1;

/// Information about sector that was plotted
#[derive(Debug, Clone, Encode, Decode)]
pub struct PlottedSector {
    /// Sector ID
    pub sector_id: SectorId,
    /// Sector index
    pub sector_index: SectorIndex,
    /// Sector metadata
    pub sector_metadata: SectorMetadataChecksummed,
    /// Indexes of pieces that were plotted.
    ///
    /// PoC-2: history slots only, indexed by offset (`piece_indexes.len() == min(H,
    /// pieces_in_sector)`); data slots hold no history piece.
    pub piece_indexes: Vec<PieceIndex>,
}

/// Plotting status
#[derive(Debug, Error)]
pub enum PlottingError {
    /// Records encoder error
    #[error("Records encoder error: {error}")]
    RecordsEncoderError {
        /// Lower-level error
        error: anyhow::Error,
    },
    /// Bad sector output size
    #[error("Bad sector output size: provided {provided}, expected {expected}")]
    BadSectorOutputSize {
        /// Actual size
        provided: usize,
        /// Expected size
        expected: usize,
    },
    /// Can't recover missing piece
    #[error("Can't recover missing piece {piece_index}: {error}")]
    PieceRecoveryFailed {
        /// Piece index
        piece_index: PieceIndex,
        /// Lower-level error
        error: anyhow::Error,
    },
    /// Failed to retrieve piece
    #[error("Failed to retrieve pieces: {error}")]
    FailedToRetrievePieces {
        /// Lower-level error
        error: anyhow::Error,
    },
    /// Abort early
    #[error("Abort early")]
    AbortEarly,
}

/// Options for plotting a sector.
///
/// Sector output and sector metadata output should be either empty (in which case they'll be
/// resized to correct size automatically) or correctly sized from the beginning or else error will
/// be returned.
#[derive(Debug)]
pub struct PlotSectorOptions<'a, RE, PG> {
    /// Public key corresponding to sector
    pub public_key: &'a PublicKey,
    /// Sector index
    pub sector_index: SectorIndex,
    /// Getter for pieces of archival history
    pub piece_getter: &'a PG,
    /// Farmer protocol info
    pub farmer_protocol_info: FarmerProtocolInfo,
    /// KZG instance
    pub kzg: &'a Kzg,
    /// Erasure coding instance
    pub erasure_coding: &'a ErasureCoding,
    /// How many pieces should sector contain
    pub pieces_in_sector: u16,
    /// Where plotted sector should be written, vector must either be empty (in which case it'll be
    /// resized to correct size automatically) or correctly sized from the beginning
    pub sector_output: &'a mut Vec<u8>,
    /// Semaphore for part of the plotting when farmer downloads new sector, allows to limit memory
    /// usage of the plotting process, permit will be held until the end of the plotting process
    pub downloading_semaphore: Option<Arc<Semaphore>>,
    /// Semaphore for part of the plotting when farmer encodes downloaded sector, should typically
    /// allow one permit at a time for efficient CPU utilization
    pub encoding_semaphore: Option<&'a Semaphore>,
    /// Proof of space table generators
    pub records_encoder: &'a mut RE,
    /// Whether encoding should be aborted early
    pub abort_early: &'a AtomicBool,
}

/// Plot a single sector.
///
/// This is a convenient wrapper around [`download_sector`] and [`encode_sector`] functions.
///
/// NOTE: Even though this function is async, it has blocking code inside and must be running in a
/// separate thread in order to prevent blocking an executor.
pub async fn plot_sector<RE, PG>(
    options: PlotSectorOptions<'_, RE, PG>,
) -> Result<PlottedSector, PlottingError>
where
    RE: RecordsEncoder,
    PG: PieceGetter + Send + Sync,
{
    // PoC-2: no data slots (`H = M`), as today
    let history_slots = options.farmer_protocol_info.max_pieces_in_sector;
    plot_sector_with_data_slots(
        options,
        DataSlotsOptions {
            history_slots,
            version: EMPTY_DATA_SLOT_VERSION,
            data_piece_source: &(),
        },
    )
    .await
}

/// PoC-2 (AIP-3 Section 5): [`plot_sector`] with the `φ` split. History slots (offsets below
/// `data_slots.history_slots`) are drawn over `H`; data slots are filled from
/// `data_slots.data_piece_source` at `data_slots.version`, or left empty (AIP-6 Section 5.6).
pub async fn plot_sector_with_data_slots<RE, PG, DS>(
    options: PlotSectorOptions<'_, RE, PG>,
    data_slots: DataSlotsOptions<'_, DS>,
) -> Result<PlottedSector, PlottingError>
where
    RE: RecordsEncoder,
    PG: PieceGetter + Send + Sync,
    DS: DataPieceSource,
{
    let PlotSectorOptions {
        public_key,
        sector_index,
        piece_getter,
        farmer_protocol_info,
        kzg,
        erasure_coding,
        pieces_in_sector,
        sector_output,
        downloading_semaphore,
        encoding_semaphore,
        records_encoder,
        abort_early,
    } = options;

    let _downloading_permit = match downloading_semaphore {
        Some(downloading_semaphore) => Some(downloading_semaphore.acquire_arc().await),
        None => None,
    };

    let download_sector_fut = download_sector_with_data_slots(
        DownloadSectorOptions {
            public_key,
            sector_index,
            piece_getter,
            farmer_protocol_info,
            kzg,
            erasure_coding,
            pieces_in_sector,
        },
        data_slots,
    );

    let _encoding_permit = match encoding_semaphore {
        Some(encoding_semaphore) => Some(encoding_semaphore.acquire().await),
        None => None,
    };

    let encoded_sector = encode_sector(
        download_sector_fut.await?,
        EncodeSectorOptions::<RE> {
            sector_index,
            records_encoder,
            abort_early,
        },
    )?;

    if abort_early.load(Ordering::Acquire) {
        return Err(PlottingError::AbortEarly);
    }

    write_sector(&encoded_sector, sector_output)?;

    Ok(encoded_sector.plotted_sector)
}

/// Opaque sector downloading result and ready for writing
#[derive(Debug)]
pub struct DownloadedSector {
    sector_id: SectorId,
    piece_indices: Vec<PieceIndex>,
    raw_sector: RawSector,
    history_size: HistorySize,
    // PoC-2: `H`; records at offsets from `H` up are data slots
    history_slots: u16,
}

/// Options for sector downloading
#[derive(Debug)]
pub struct DownloadSectorOptions<'a, PG> {
    /// Public key corresponding to sector
    pub public_key: &'a PublicKey,
    /// Sector index
    pub sector_index: SectorIndex,
    /// Getter for pieces of archival history
    pub piece_getter: &'a PG,
    /// Farmer protocol info
    pub farmer_protocol_info: FarmerProtocolInfo,
    /// KZG instance
    pub kzg: &'a Kzg,
    /// Erasure coding instance
    pub erasure_coding: &'a ErasureCoding,
    /// How many pieces should sector contain
    pub pieces_in_sector: u16,
}

/// Download sector for plotting.
///
/// This will identify necessary pieces and download them using provided piece getter, after which
/// they can be encoded using [`encode_sector`] and written to the plot.
pub async fn download_sector<PG>(
    options: DownloadSectorOptions<'_, PG>,
) -> Result<DownloadedSector, PlottingError>
where
    PG: PieceGetter + Send + Sync,
{
    // PoC-2: no data slots (`H = M`), as today
    let history_slots = options.farmer_protocol_info.max_pieces_in_sector;
    download_sector_with_data_slots(
        options,
        DataSlotsOptions {
            history_slots,
            version: EMPTY_DATA_SLOT_VERSION,
            data_piece_source: &(),
        },
    )
    .await
}

/// PoC-2 (AIP-3 Section 5): [`download_sector`] with the `φ` split.
///
/// History pieces fill offsets below `H` and are drawn with `derive_piece_index` over `H`, so the
/// recent-history share stays within history slots. Each data slot gets the piece
/// `data_slots.data_piece_source` returns for it at `data_slots.version`, with that version in its
/// record metadata; without a piece (or at `EMPTY_DATA_SLOT_VERSION`) it is left empty: a zero
/// record with version `EMPTY_DATA_SLOT_VERSION` (AIP-6 Section 5.6).
///
/// PoC-2: each data piece is checked with
/// [`is_data_piece_valid`](crate::data_slots::is_data_piece_valid) first; an invalid one leaves
/// the slot empty and is reported to the source. `data_slots.version` `0` is rejected.
pub async fn download_sector_with_data_slots<PG, DS>(
    options: DownloadSectorOptions<'_, PG>,
    data_slots: DataSlotsOptions<'_, DS>,
) -> Result<DownloadedSector, PlottingError>
where
    PG: PieceGetter + Send + Sync,
    DS: DataPieceSource,
{
    let DataSlotsOptions {
        history_slots,
        version,
        data_piece_source,
    } = data_slots;
    // PoC-2: version 0 is the history marker; live-set versions start at 1
    if version == HISTORY_SLOT_VERSION {
        return Err(data_slots_err(
            "cannot fill data slots at version 0 (the history marker)",
        ));
    }
    let DownloadSectorOptions {
        public_key,
        sector_index,
        piece_getter,
        farmer_protocol_info,
        kzg,
        erasure_coding,
        pieces_in_sector,
    } = options;

    let sector_id = SectorId::new(
        public_key.hash(),
        sector_index,
        farmer_protocol_info.history_size,
    );

    // PoC-2: history pieces over the history slots only (AIP-3 Section 5)
    let piece_indices = history_piece_indices(
        &sector_id,
        &farmer_protocol_info,
        pieces_in_sector,
        history_slots,
    );

    let raw_sector = {
        let mut raw_sector = RawSector::new(pieces_in_sector);
        let mut pieces_to_download =
            HashMap::<PieceIndex, Vec<_>>::with_capacity(usize::from(pieces_in_sector));
        for (piece_index, (record, metadata)) in piece_indices
            .iter()
            .copied()
            .zip(raw_sector.records.iter_mut().zip(&mut raw_sector.metadata))
        {
            pieces_to_download
                .entry(piece_index)
                .or_default()
                .push((record, metadata));
        }
        // This map will be mutated, removing piece indices we have already processed
        let pieces_to_download = AsyncMutex::new(pieces_to_download);

        (|| async {
            let mut pieces_to_download = pieces_to_download.lock().await;

            if let Err(error) =
                download_sector_internal(&mut pieces_to_download, piece_getter, kzg, erasure_coding)
                    .await
            {
                warn!(
                    %sector_index,
                    %error,
                    %pieces_in_sector,
                    remaining_pieces = %pieces_to_download.len(),
                    "Sector downloading attempt failed, will retry later"
                );

                return Err(error);
            }

            debug!(%sector_index, "Sector downloaded successfully");

            Ok(())
        })
        .retry(
            ExponentialBuilder::default()
                .with_min_delay(Duration::from_secs(15))
                .with_max_delay(Duration::from_mins(10))
                // Try until we get a valid piece
                .without_max_times(),
        )
        .await?;

        // Releases the borrows of history records
        drop(pieces_to_download);

        // PoC-2: data slots, at the current version or empty (AIP-6 Section 5.6)
        let first_data_slot = piece_indices.len();
        let data_pieces = futures::future::join_all(
            (PieceOffset::ZERO..)
                .take(pieces_in_sector.into())
                .skip(first_data_slot)
                .map(|piece_offset| async move {
                    if version == EMPTY_DATA_SLOT_VERSION {
                        return None;
                    }
                    let data_piece = data_piece_source
                        .data_piece(&sector_id, piece_offset, version)
                        .await?;
                    // PoC-2: a piece that does not open the data segment commitment at the slot's
                    // position (wrong, corrupted, or not made of canonical scalars) is never
                    // encoded: the slot is left empty and the piece reported
                    check_data_piece(
                        kzg,
                        data_piece_source,
                        &sector_id,
                        piece_offset,
                        version,
                        &data_piece,
                    )
                    .then_some(data_piece.piece)
                }),
        )
        .await;
        for ((record, metadata), maybe_piece) in raw_sector
            .records
            .iter_mut()
            .zip(&mut raw_sector.metadata)
            .skip(first_data_slot)
            .zip(data_pieces)
        {
            match maybe_piece {
                Some(piece) => {
                    record
                        .as_flattened_mut()
                        .copy_from_slice(piece.record().as_flattened());
                    *metadata = RecordMetadata {
                        commitment: *piece.commitment(),
                        witness: *piece.witness(),
                        piece_checksum: blake3_hash(piece.as_ref()),
                        version,
                    };
                }
                None => {
                    record.as_flattened_mut().fill(0);
                    *metadata = RecordMetadata {
                        version: EMPTY_DATA_SLOT_VERSION,
                        ..RecordMetadata::default()
                    };
                }
            }
        }

        raw_sector
    };

    Ok(DownloadedSector {
        sector_id,
        piece_indices,
        raw_sector,
        history_size: farmer_protocol_info.history_size,
        history_slots,
    })
}

/// PoC-2: piece indices of the history slots of a sector, by offset: offsets below
/// `min(history_slots, pieces_in_sector)`, each drawn with `derive_piece_index` over
/// `history_slots` (`H`), not over `max_pieces_in_sector` (`M`), so the recent-history share is
/// sized by the history slots (AIP-3 Section 5). `verify_solution` derives the same index from
/// `PieceCheckParams::history_slots`.
pub fn history_piece_indices(
    sector_id: &SectorId,
    farmer_protocol_info: &FarmerProtocolInfo,
    pieces_in_sector: u16,
    history_slots: u16,
) -> Vec<PieceIndex> {
    (PieceOffset::ZERO..)
        .take(pieces_in_sector.min(history_slots).into())
        .map(|piece_offset| {
            sector_id.derive_piece_index(
                piece_offset,
                farmer_protocol_info.history_size,
                history_slots,
                farmer_protocol_info.recent_segments,
                farmer_protocol_info.recent_history_fraction,
            )
        })
        .collect()
}

/// Records encoder for plotting purposes
pub trait RecordsEncoder {
    /// Encode provided sector records
    fn encode_records(
        &mut self,
        sector_id: &SectorId,
        records: &mut [Record],
        abort_early: &AtomicBool,
    ) -> anyhow::Result<SectorContentsMap>;

    /// PoC-2: encode records with one proof-of-space seed per record (AIP-3 Section 6). `None`
    /// marks an empty data slot: its zero record is left unencoded (no chunk used), so the
    /// s-bucket layout is unchanged (AIP-6 Section 5.6).
    ///
    /// The default implementation supports only today's per-offset seeds and fails otherwise, so
    /// an encoder without data-slot support (e.g. the GPU one) cannot plot data slots wrongly.
    fn encode_records_with_seeds(
        &mut self,
        sector_id: &SectorId,
        records: &mut [Record],
        pos_seeds: &[Option<PosSeed>],
        abort_early: &AtomicBool,
    ) -> anyhow::Result<SectorContentsMap> {
        let per_offset = pos_seeds.len() == records.len()
            && (PieceOffset::ZERO..)
                .zip(pos_seeds)
                .all(|(piece_offset, pos_seed)| {
                    *pos_seed == Some(sector_id.derive_evaluation_seed(piece_offset))
                });
        if !per_offset {
            return Err(anyhow::anyhow!(
                "This records encoder does not support data slots (PoC-2)"
            ));
        }
        self.encode_records(sector_id, records, abort_early)
    }
}

/// CPU implementation of [`RecordsEncoder`]
#[derive(Debug)]
pub struct CpuRecordsEncoder<'a, PosTable>
where
    PosTable: Table,
{
    table_generators: &'a mut [PosTable::Generator],
    erasure_coding: &'a ErasureCoding,
    global_mutex: &'a AsyncMutex<()>,
}

impl<PosTable> RecordsEncoder for CpuRecordsEncoder<'_, PosTable>
where
    PosTable: Table,
{
    fn encode_records(
        &mut self,
        sector_id: &SectorId,
        records: &mut [Record],
        abort_early: &AtomicBool,
    ) -> anyhow::Result<SectorContentsMap> {
        let pos_seeds = (PieceOffset::ZERO..)
            .take(records.len())
            .map(|piece_offset| Some(sector_id.derive_evaluation_seed(piece_offset)))
            .collect::<Vec<_>>();
        self.encode_records_with_seeds(sector_id, records, &pos_seeds, abort_early)
    }

    // PoC-2: per-record seeds; `None` (empty data slot) is not encoded
    fn encode_records_with_seeds(
        &mut self,
        _sector_id: &SectorId,
        records: &mut [Record],
        pos_seeds: &[Option<PosSeed>],
        abort_early: &AtomicBool,
    ) -> anyhow::Result<SectorContentsMap> {
        if pos_seeds.len() != records.len() {
            return Err(anyhow::anyhow!(
                "{} seeds for {} records",
                pos_seeds.len(),
                records.len()
            ));
        }

        if self.erasure_coding.max_shards() < Record::NUM_S_BUCKETS {
            return Err(anyhow::anyhow!(
                "Invalid erasure coding instance: {} shards needed, {} supported",
                Record::NUM_S_BUCKETS,
                self.erasure_coding.max_shards()
            ));
        }

        if self.table_generators.is_empty() {
            return Err(anyhow::anyhow!("No table generators"));
        }

        let pieces_in_sector = records
            .len()
            .try_into()
            .map_err(|error| anyhow::anyhow!("Failed to convert pieces in sector: {error}"))?;
        let mut sector_contents_map = SectorContentsMap::new(pieces_in_sector);

        {
            let table_generators = &mut *self.table_generators;
            let global_mutex = self.global_mutex;
            let erasure_coding = self.erasure_coding;

            let iter = Mutex::new(
                pos_seeds
                    .iter()
                    .zip(records.iter_mut())
                    .zip(sector_contents_map.iter_record_bitfields_mut()),
            );

            rayon::scope(|scope| {
                for table_generator in table_generators {
                    scope.spawn(|_scope| {
                        let mut chunks_scratch = Vec::with_capacity(Record::NUM_S_BUCKETS);

                        loop {
                            // Take mutex briefly to make sure encoding is allowed right now
                            global_mutex.lock_blocking();

                            // This instead of `while` above because otherwise mutex will be held
                            // for the duration of the loop and will limit concurrency to 1 record
                            let Some(((pos_seed, record), encoded_chunks_used)) =
                                iter.lock().next()
                            else {
                                return;
                            };
                            // PoC-2: an empty data slot stays a zero record with no encoded
                            // chunk (AIP-6 Section 5.6)
                            let Some(pos_seed) = pos_seed else {
                                record.as_flattened_mut().fill(0);
                                continue;
                            };

                            record_encoding::<PosTable>(
                                pos_seed,
                                record,
                                encoded_chunks_used,
                                table_generator,
                                erasure_coding,
                                &mut chunks_scratch,
                            );

                            if abort_early.load(Ordering::Relaxed) {
                                return;
                            }
                        }
                    });
                }
            });
        }

        Ok(sector_contents_map)
    }
}

impl<'a, PosTable> CpuRecordsEncoder<'a, PosTable>
where
    PosTable: Table,
{
    /// Create new instance
    pub fn new(
        table_generators: &'a mut [PosTable::Generator],
        erasure_coding: &'a ErasureCoding,
        global_mutex: &'a AsyncMutex<()>,
    ) -> Self {
        Self {
            table_generators,
            erasure_coding,
            global_mutex,
        }
    }
}

/// Options for encoding a sector.
///
/// Sector output and sector metadata output should be either empty (in which case they'll be
/// resized to correct size automatically) or correctly sized from the beginning or else error will
/// be returned.
#[derive(Debug)]
pub struct EncodeSectorOptions<'a, RE>
where
    RE: RecordsEncoder,
{
    /// Sector index
    pub sector_index: SectorIndex,
    /// Records encoding instance
    pub records_encoder: &'a mut RE,
    /// Whether encoding should be aborted early
    pub abort_early: &'a AtomicBool,
}

/// Mostly opaque sector encoding result ready for writing
#[derive(Debug)]
pub struct EncodedSector {
    /// Information about sector that was plotted
    pub plotted_sector: PlottedSector,
    // PoC-1: visible to `crate::replacement`
    pub(crate) raw_sector: RawSector,
    pub(crate) sector_contents_map: SectorContentsMap,
}

/// Encode downloaded sector.
///
/// This function encodes downloaded sector records and returns sector encoding result that can be
/// written using [`write_sector`].
pub fn encode_sector<RE>(
    downloaded_sector: DownloadedSector,
    encoding_options: EncodeSectorOptions<'_, RE>,
) -> Result<EncodedSector, PlottingError>
where
    RE: RecordsEncoder,
{
    let DownloadedSector {
        sector_id,
        piece_indices,
        mut raw_sector,
        history_size,
        history_slots,
    } = downloaded_sector;
    let EncodeSectorOptions {
        sector_index,
        records_encoder,
        abort_early,
    } = encoding_options;

    let pieces_in_sector = raw_sector.records.len().try_into().expect(
        "Raw sector can only be created in this crate and it is always done correctly; qed",
    );

    // PoC-2: without data slots, encode as today; otherwise each record's seed follows from its
    // slot and metadata (AIP-3 Section 6)
    let sector_contents_map = if usize::from(history_slots) >= raw_sector.records.len() {
        records_encoder.encode_records(&sector_id, &mut raw_sector.records, abort_early)
    } else {
        let pos_seeds = (PieceOffset::ZERO..)
            .zip(&raw_sector.metadata)
            .map(|(piece_offset, record_metadata)| {
                record_metadata_pos_seed(&sector_id, piece_offset, history_slots, record_metadata)
            })
            .collect::<Vec<_>>();
        records_encoder.encode_records_with_seeds(
            &sector_id,
            &mut raw_sector.records,
            &pos_seeds,
            abort_early,
        )
    }
    .map_err(|error| PlottingError::RecordsEncoderError { error })?;

    let sector_metadata = SectorMetadataChecksummed::from(SectorMetadata {
        sector_index,
        pieces_in_sector,
        s_bucket_sizes: sector_contents_map.s_bucket_sizes(),
        history_size,
    });

    Ok(EncodedSector {
        plotted_sector: PlottedSector {
            sector_id,
            sector_index,
            sector_metadata,
            piece_indexes: piece_indices,
        },
        raw_sector,
        sector_contents_map,
    })
}

/// Write encoded sector into sector output
pub fn write_sector(
    encoded_sector: &EncodedSector,
    sector_output: &mut Vec<u8>,
) -> Result<(), PlottingError> {
    let EncodedSector {
        plotted_sector: _,
        raw_sector,
        sector_contents_map,
    } = encoded_sector;

    let pieces_in_sector = raw_sector.records.len().try_into().expect(
        "Raw sector can only be created in this crate and it is always done correctly; qed",
    );

    let sector_size = sector_size(pieces_in_sector);

    if !sector_output.is_empty() && sector_output.len() != sector_size {
        return Err(PlottingError::BadSectorOutputSize {
            provided: sector_output.len(),
            expected: sector_size,
        });
    }

    // Every byte of the sector is written below, there is no need to initialize memory beforehand
    sector_output.clear();
    sector_output.reserve_exact(sector_size);

    // Write sector to disk in form of following regions:
    // * sector contents map
    // * record chunks as s-buckets
    // * record metadata
    // * checksum
    {
        let (sector_contents_map_region, remaining_bytes) = sector_output
            .spare_capacity_mut()
            .split_at_mut(SectorContentsMap::encoded_size(pieces_in_sector));
        // Slice remaining memory into belonging to s-buckets and metadata
        let (s_buckets_region, remaining_bytes) =
            remaining_bytes.split_at_mut(sector_record_chunks_size(pieces_in_sector));
        let (metadata_region, _remaining_bytes) =
            remaining_bytes.split_at_mut(sector_record_metadata_size(pieces_in_sector));

        // Write sector contents map so we can decode it later
        sector_contents_map
            .encode_into(sector_contents_map_region)
            .expect("Chunked into correct size above; qed");

        let s_bucket_chunks = s_buckets_region
            .as_chunks_mut::<{ ScalarBytes::FULL_BYTES }>()
            .0;
        let mut num_written_s_bucket_chunks = 0_usize;
        let num_encoded_record_chunks = sector_contents_map.num_encoded_record_chunks();
        let mut next_encoded_record_chunks_offset = vec![0_usize; pieces_in_sector.into()];
        let mut next_unencoded_record_chunks_offset = vec![0_usize; pieces_in_sector.into()];
        // Write record chunks, one s-bucket at a time
        for ((piece_offset, encoded_chunk_used), output) in (SBucket::ZERO..=SBucket::MAX)
            .flat_map(|s_bucket| {
                sector_contents_map
                    .iter_s_bucket_records(s_bucket)
                    .expect("S-bucket guaranteed to be in range; qed")
            })
            .zip(s_bucket_chunks)
        {
            let num_encoded_record_chunks =
                usize::from(num_encoded_record_chunks[usize::from(piece_offset)]);
            let next_encoded_record_chunks_offset =
                &mut next_encoded_record_chunks_offset[usize::from(piece_offset)];
            let next_unencoded_record_chunks_offset =
                &mut next_unencoded_record_chunks_offset[usize::from(piece_offset)];

            // We know that s-buckets in `raw_sector.records` are stored in order (encoded first,
            // then unencoded), hence we don't need to calculate the position, we can just store a
            // few cursors and know the position that way
            let chunk_position;
            if encoded_chunk_used {
                chunk_position = *next_encoded_record_chunks_offset;
                *next_encoded_record_chunks_offset += 1;
            } else {
                chunk_position = num_encoded_record_chunks + *next_unencoded_record_chunks_offset;
                *next_unencoded_record_chunks_offset += 1;
            }
            output.write_copy_of_slice(
                &raw_sector.records[usize::from(piece_offset)][chunk_position],
            );
            num_written_s_bucket_chunks += 1;
        }
        // Cheap check before exposing the memory as initialized below
        assert_eq!(
            num_written_s_bucket_chunks * ScalarBytes::FULL_BYTES,
            s_buckets_region.len(),
            "`SectorContentsMap` complements encoded chunks of every record with unencoded ones up \
            to `Record::NUM_CHUNKS`, so s-buckets cover all chunks of all records; qed"
        );

        let metadata_chunks = metadata_region
            .as_chunks_mut::<{ RecordMetadata::encoded_size() }>()
            .0;
        let mut num_written_metadata_chunks = 0_usize;
        for (record_metadata, output) in raw_sector.metadata.iter().zip(metadata_chunks) {
            let mut record_metadata_bytes = [0; RecordMetadata::encoded_size()];
            record_metadata.encode_to(&mut record_metadata_bytes.as_mut_slice());
            output.write_copy_of_slice(&record_metadata_bytes);
            num_written_metadata_chunks += 1;
        }
        // Cheap check before exposing the memory as initialized below
        assert_eq!(
            num_written_metadata_chunks * RecordMetadata::encoded_size(),
            metadata_region.len(),
            "Raw sector always has metadata for every record; qed"
        );
    }

    // SAFETY: The sector contents map is written by `encode_into()`, s-buckets and metadata regions
    // are covered by contiguous chunks written from their beginning, which is checked above, and
    // together they are everything except the checksum. The capacity was reserved above.
    unsafe {
        sector_output.set_len(sector_size - Blake3Hash::SIZE);
    }

    // It would be more efficient to not re-read the whole sector again, but it makes above code
    // significantly more convoluted and most likely not worth it
    let sector_checksum = blake3_hash_parallel(sector_output);
    // Doesn't reallocate, the capacity was reserved above
    sector_output.extend_from_slice(sector_checksum.as_ref());

    Ok(())
}

// PoC-1: visible to `crate::replacement`
pub(crate) fn record_encoding<PosTable>(
    pos_seed: &PosSeed,
    record: &mut Record,
    mut encoded_chunks_used: EncodedChunksUsed<'_>,
    table_generator: &mut PosTable::Generator,
    erasure_coding: &ErasureCoding,
    chunks_scratch: &mut Vec<[u8; ScalarBytes::FULL_BYTES]>,
) where
    PosTable: Table,
{
    // Derive PoSpace table
    let pos_table = table_generator.generate_parallel(pos_seed);

    // Erasure code source record chunks
    let parity_record_chunks = erasure_coding
        .extend(
            &record
                .iter()
                .map(|scalar_bytes| {
                    Scalar::try_from(scalar_bytes).expect(
                        "Piece getter must returns valid pieces of history that contain \
                        proper scalar bytes; qed",
                    )
                })
                .collect::<Vec<_>>(),
        )
        .expect("Instance was verified to be able to work with this many values earlier; qed")
        .into_iter()
        .map(<[u8; ScalarBytes::FULL_BYTES]>::from)
        .collect::<Vec<_>>();
    let source_record_chunks = record.to_vec();

    chunks_scratch.clear();
    // For every erasure coded chunk check if there is proof present, if so then encode
    // with PoSpace proof bytes and set corresponding `encoded_chunks_used` bit to `true`
    (u16::from(SBucket::ZERO)..=u16::from(SBucket::MAX))
        .into_par_iter()
        .map(SBucket::from)
        .zip(
            source_record_chunks
                .par_iter()
                .interleave(&parity_record_chunks),
        )
        .map(|(s_bucket, record_chunk)| {
            if let Some(proof) = pos_table.find_proof(s_bucket.into()) {
                (Simd::from(*record_chunk) ^ Simd::from(*proof.hash())).to_array()
            } else {
                // Dummy value indicating no proof
                [0; ScalarBytes::FULL_BYTES]
            }
        })
        .collect_into_vec(chunks_scratch);
    let num_successfully_encoded_chunks = chunks_scratch
        .drain(..)
        .zip(encoded_chunks_used.iter_mut())
        .filter_map(|(maybe_encoded_chunk, mut encoded_chunk_used)| {
            // No proof, see above
            if maybe_encoded_chunk == [0; ScalarBytes::FULL_BYTES] {
                None
            } else {
                *encoded_chunk_used = true;

                Some(maybe_encoded_chunk)
            }
        })
        // Make sure above filter function (and corresponding `encoded_chunk_used` update)
        // happen at most as many times as there is number of chunks in the record,
        // otherwise `n+1` iterations could happen and update extra `encoded_chunk_used`
        // unnecessarily causing issues down the line
        .take(record.len())
        .zip(record.iter_mut())
        // Write encoded chunk back so we can reuse original allocation
        .map(|(input_chunk, output_chunk)| {
            *output_chunk = input_chunk;
        })
        .count();

    // In some cases there is not enough PoSpace proofs available, in which case we add
    // remaining number of unencoded erasure coded record chunks to the end
    source_record_chunks
        .iter()
        .zip(&parity_record_chunks)
        .flat_map(|(a, b)| [a, b])
        .zip(encoded_chunks_used.iter())
        // Skip chunks that were used previously
        .filter_map(|(record_chunk, encoded_chunk_used)| {
            if *encoded_chunk_used {
                None
            } else {
                Some(record_chunk)
            }
        })
        // First `num_successfully_encoded_chunks` chunks are encoded
        .zip(record.iter_mut().skip(num_successfully_encoded_chunks))
        // Write necessary number of unencoded chunks at the end
        .for_each(|(input_chunk, output_chunk)| {
            *output_chunk = *input_chunk;
        });
}

async fn download_sector_internal<PG>(
    pieces_to_download: &mut HashMap<PieceIndex, Vec<(&mut Record, &mut RecordMetadata)>>,
    piece_getter: &PG,
    kzg: &Kzg,
    erasure_coding: &ErasureCoding,
) -> Result<(), PlottingError>
where
    PG: PieceGetter + Send + Sync,
{
    // TODO: Make configurable, likely allowing user to specify RAM usage expectations and inferring
    //  concurrency from there
    let recovery_semaphore = &Semaphore::new(RECONSTRUCTION_CONCURRENCY_LIMIT);

    // Allocate to decouple lifetime from `pieces_to_download` that will be modified below
    let piece_indices = pieces_to_download.keys().copied().collect::<Vec<_>>();
    let mut downloaded_pieces = piece_getter
        .get_pieces(piece_indices)
        .await
        .map_err(|error| PlottingError::FailedToRetrievePieces { error })?
        .fuse();
    let mut reconstructed_pieces = FuturesUnordered::new();

    let mut final_result = Ok(());

    loop {
        let (piece_index, result) = select! {
            (piece_index, result) = downloaded_pieces.select_next_some() => {
                match result {
                    Ok(Some(piece)) => (piece_index, Ok(piece)),
                    Ok(None) => {
                        trace!(%piece_index, "Piece was not found, trying reconstruction");

                        reconstructed_pieces.push(reconstruct_piece(
                            piece_index,
                            recovery_semaphore,
                            piece_getter,
                            kzg,
                            erasure_coding,
                        ));
                        continue;
                    }
                    Err(error) => {
                        trace!(
                            %error,
                            %piece_index,
                            "Failed to download piece, trying reconstruction"
                        );

                        reconstructed_pieces.push(reconstruct_piece(
                            piece_index,
                            recovery_semaphore,
                            piece_getter,
                            kzg,
                            erasure_coding,
                        ));
                        continue;
                    }
                }
            },
            (piece_index, result) = reconstructed_pieces.select_next_some() => {
                (piece_index, result)
            },
            complete => {
                break;
            }
        };

        match result {
            Ok(piece) => {
                process_piece(piece_index, piece, pieces_to_download);
            }
            Err(error) => {
                trace!(%error, %piece_index, "Failed to download piece");

                if final_result.is_ok() {
                    final_result = Err(error);
                }
            }
        }
    }

    if final_result.is_ok() && !pieces_to_download.is_empty() {
        return Err(PlottingError::FailedToRetrievePieces {
            error: anyhow::anyhow!(
                "Successful result, but not all pieces were downloaded, this is likely a piece \
                getter implementation bug"
            ),
        });
    }

    final_result
}

async fn reconstruct_piece<PG>(
    piece_index: PieceIndex,
    recovery_semaphore: &Semaphore,
    piece_getter: &PG,
    kzg: &Kzg,
    erasure_coding: &ErasureCoding,
) -> (PieceIndex, Result<Piece, PlottingError>)
where
    PG: PieceGetter + Send + Sync,
{
    let _permit = recovery_semaphore.acquire().await;
    let recovered_piece_fut = recover_missing_piece(
        piece_getter,
        kzg.clone(),
        erasure_coding.clone(),
        piece_index,
    );

    (
        piece_index,
        recovered_piece_fut
            .await
            .map_err(|error| PlottingError::PieceRecoveryFailed {
                piece_index,
                error: error.into(),
            }),
    )
}

fn process_piece(
    piece_index: PieceIndex,
    piece: Piece,
    pieces_to_download: &mut HashMap<PieceIndex, Vec<(&mut Record, &mut RecordMetadata)>>,
) {
    for (record, metadata) in pieces_to_download.remove(&piece_index).unwrap_or_default() {
        // Fancy way to insert value in order to avoid going through stack (if naive
        // de-referencing is used) and potentially causing stack overflow as the
        // result
        record
            .as_flattened_mut()
            .copy_from_slice(piece.record().as_flattened());
        *metadata = RecordMetadata {
            commitment: *piece.commitment(),
            witness: *piece.witness(),
            piece_checksum: blake3_hash(piece.as_ref()),
            // PoC-2: history slot; data slots are filled with their version in stage B
            version: HISTORY_SLOT_VERSION,
        };
    }
}
