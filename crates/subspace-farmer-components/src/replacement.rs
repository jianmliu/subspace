//! PoC-1 (AIP-3 Section 6): replace chosen records of a plotted sector.
//!
//! Records that are kept are not re-encoded: their stored chunks are extracted from the s-bucket
//! layout and written back. Only replacement records are encoded. The sector is then rewritten
//! with the existing writer.
//!
//! PoC-2: only data slots are replaced. Each replacement carries the live-set version it is filled
//! at; the version is stored in the record metadata and the proof-of-space seed is derived here
//! from `(offset, version, record commitment)`, never taken from the caller.

use crate::data_slots::is_fill_version;
use crate::plotting::{EncodedSector, PlottedSector, PlottingError, record_encoding, write_sector};
use crate::sector::{
    RawSector, RecordMetadata, SectorContentsMap, SectorMetadata, SectorMetadataChecksummed,
    sector_record_chunks_size, sector_record_metadata_size,
};
use parity_scale_codec::Decode;
use std::time::{Duration, Instant};
use subspace_core_primitives::ScalarBytes;
use subspace_core_primitives::hashes::blake3_hash;
use subspace_core_primitives::pieces::{Piece, PieceIndex, PieceOffset, Record};
use subspace_core_primitives::sectors::{SBucket, SectorId};
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::Scalar;
use subspace_proof_of_space::Table;

/// Timings of one replacement.
#[derive(Debug, Clone, Default)]
pub struct ReplacementStats {
    /// Records encoded
    pub encoded_records: usize,
    /// Extracting kept records from the s-bucket layout
    pub extract_time: Duration,
    /// Encoding replacement records
    pub encode_time: Duration,
    /// Rebuilding the layout and writing the sector (in memory)
    pub write_time: Duration,
    /// Bytes of the new sector
    pub bytes_written: usize,
}

fn err(msg: impl Into<String>) -> PlottingError {
    PlottingError::RecordsEncoderError {
        error: anyhow::anyhow!(msg.into()),
    }
}

/// PoC-2: a data slot to (re)fill: the piece and the live-set version it is filled at.
#[derive(Debug, Clone)]
pub struct DataSlotFill {
    /// Offset of the data slot, at or above `history_slots`
    pub piece_offset: PieceOffset,
    /// Live-set version the slot is filled at; neither `EMPTY_DATA_SLOT_VERSION` nor
    /// `HISTORY_SLOT_VERSION` (`0`): versions start at 1
    pub version: u32,
    /// The piece `derive_data_slot` selects for this slot at `version`. PoC-2: the caller must
    /// have checked it with [`is_data_piece_valid`](crate::data_slots::is_data_piece_valid)
    /// (`refill_dead_slots` does); a record that is not made of canonical scalars is rejected here
    pub piece: Piece,
}

/// Fill the data slots at the given offsets with new pieces and rewrite the sector.
///
/// Each record is encoded with `derive_data_slot_evaluation_seed(offset, version, commitment)`,
/// which binds the live-set version and record commitment, so that a farmer cannot plot seed-only
/// masks once and XOR any piece in at audit time (AIP-3 Section 6). The version is stored in the
/// record metadata, from where reading and proving derive the same seed.
///
/// History slots (offsets below `history_slots`) cannot be replaced. PoC-2: a fill at version `0`
/// (the history marker) or `EMPTY_DATA_SLOT_VERSION`, or whose record has a non-canonical scalar,
/// is rejected with an error, before anything is written.
///
/// `sector` is the full sector as written by [`write_sector`] (contents map, s-buckets, record
/// metadata, checksum). Returns the new sector metadata.
#[allow(clippy::too_many_arguments)]
pub fn replace_records<PosTable>(
    sector: &[u8],
    sector_metadata: &SectorMetadataChecksummed,
    sector_id: &SectorId,
    history_slots: u16,
    replacements: &[DataSlotFill],
    table_generator: &mut PosTable::Generator,
    erasure_coding: &ErasureCoding,
    sector_output: &mut Vec<u8>,
) -> Result<(SectorMetadataChecksummed, ReplacementStats), PlottingError>
where
    PosTable: Table,
{
    let mut stats = ReplacementStats::default();
    let pieces_in_sector = sector_metadata.pieces_in_sector;
    let n = usize::from(pieces_in_sector);

    // Regions as laid out by `write_sector`
    let map_size = SectorContentsMap::encoded_size(pieces_in_sector);
    let chunks_size = sector_record_chunks_size(pieces_in_sector);
    let metadata_size = sector_record_metadata_size(pieces_in_sector);
    if sector.len() < map_size + chunks_size + metadata_size {
        return Err(err("sector too short"));
    }
    let (map_bytes, rest) = sector.split_at(map_size);
    let (s_buckets, rest) = rest.split_at(chunks_size);
    let metadata_bytes = &rest[..metadata_size];

    let t = Instant::now();
    let mut sector_contents_map = SectorContentsMap::from_bytes(map_bytes, pieces_in_sector)
        .map_err(|e| err(format!("contents map: {e}")))?;
    // Extract every record's stored chunks, in the order `write_sector` placed them
    let mut records = Record::new_zero_vec(n);
    {
        let num_encoded = sector_contents_map.num_encoded_record_chunks().to_vec();
        let mut next_encoded = vec![0usize; n];
        let mut next_unencoded = vec![0usize; n];
        let chunks = s_buckets.as_chunks::<{ ScalarBytes::FULL_BYTES }>().0;
        for ((piece_offset, encoded_chunk_used), chunk) in (SBucket::ZERO..=SBucket::MAX)
            .flat_map(|s_bucket| {
                sector_contents_map
                    .iter_s_bucket_records(s_bucket)
                    .expect("S-bucket guaranteed to be in range; qed")
            })
            .zip(chunks)
        {
            let o = usize::from(piece_offset);
            let position = if encoded_chunk_used {
                let p = next_encoded[o];
                next_encoded[o] += 1;
                p
            } else {
                let p = usize::from(num_encoded[o]) + next_unencoded[o];
                next_unencoded[o] += 1;
                p
            };
            records[o][position] = *chunk;
        }
    }
    let mut metadata = metadata_bytes
        .as_chunks::<{ RecordMetadata::encoded_size() }>()
        .0
        .iter()
        .map(|b| {
            RecordMetadata::decode(&mut b.as_slice()).map_err(|e| err(format!("metadata: {e}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    stats.extract_time = t.elapsed();

    // Encode replacement records only
    let t = Instant::now();
    let mut scratch = Vec::with_capacity(Record::NUM_S_BUCKETS);
    {
        let mut bitfields = sector_contents_map
            .iter_record_bitfields_mut()
            .map(Some)
            .collect::<Vec<_>>();
        for DataSlotFill {
            piece_offset: offset,
            version,
            piece,
        } in replacements
        {
            let o = usize::from(*offset);
            if o >= n {
                return Err(err("offset out of range"));
            }
            // PoC-2: history slots keep their history pieces (AIP-3 Section 5)
            if u16::from(*offset) < history_slots {
                return Err(err("offset is a history slot"));
            }
            // PoC-2: neither the empty version nor the history marker is a live-set version
            if !is_fill_version(*version) {
                return Err(err(format!("cannot fill a data slot at version {version}")));
            }
            // PoC-2: `record_encoding` expects canonical scalars; reject instead of panicking
            if piece
                .record()
                .iter()
                .any(|chunk| Scalar::try_from(chunk).is_err())
            {
                return Err(err(format!("non-canonical record for data slot {offset}")));
            }
            // PoC-2: the seed follows from the slot, never from the caller (AIP-3 Section 6)
            let pos_seed =
                sector_id.derive_data_slot_evaluation_seed(*offset, *version, piece.commitment());
            let mut used = bitfields[o]
                .take()
                .ok_or_else(|| err("offset replaced twice"))?;
            for mut bit in used.iter_mut() {
                *bit = false;
            }
            records[o].copy_from_slice(piece.record().as_slice());
            record_encoding::<PosTable>(
                &pos_seed,
                &mut records[o],
                used,
                table_generator,
                erasure_coding,
                &mut scratch,
            );
            metadata[o] = RecordMetadata {
                commitment: *piece.commitment(),
                witness: *piece.witness(),
                piece_checksum: blake3_hash(piece.as_ref()),
                // PoC-2: reading and proving derive the seed from it
                version: *version,
            };
            stats.encoded_records += 1;
        }
    }
    stats.encode_time = t.elapsed();

    // Rewrite
    let t = Instant::now();
    let SectorMetadata {
        sector_index,
        history_size,
        ..
    } = **sector_metadata;
    let new_metadata = SectorMetadataChecksummed::from(SectorMetadata {
        sector_index,
        pieces_in_sector,
        s_bucket_sizes: sector_contents_map.s_bucket_sizes(),
        history_size,
    });
    let encoded = EncodedSector {
        plotted_sector: PlottedSector {
            sector_id: *sector_id,
            sector_index,
            sector_metadata: new_metadata.clone(),
            // Data-slot pieces have no history piece index; PoC placeholder
            piece_indexes: vec![PieceIndex::ZERO; n],
        },
        raw_sector: RawSector { records, metadata },
        sector_contents_map,
    };
    write_sector(&encoded, sector_output)?;
    stats.write_time = t.elapsed();
    stats.bytes_written = sector_output.len();
    Ok((new_metadata, stats))
}
