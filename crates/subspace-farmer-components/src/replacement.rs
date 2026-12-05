//! PoC-1 (AIP-3 Section 6): replace chosen records of a plotted sector.
//!
//! Records that are kept are not re-encoded: their stored chunks are extracted from the s-bucket
//! layout and written back. Only replacement records are encoded, with the same per-offset
//! proof-of-space seed as in plotting. The sector is then rewritten with the existing writer.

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
use subspace_core_primitives::pos::PosSeed;
use subspace_core_primitives::sectors::{SBucket, SectorId};
use subspace_erasure_coding::ErasureCoding;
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

/// Replace the records at the given offsets with new pieces and rewrite the sector.
///
/// Each replacement carries the proof-of-space seed its record is encoded with. For AIP-3 data
/// slots that is `pos_seed_data`, which binds the live-set version and record commitment, so that a
/// farmer cannot plot seed-only masks once and XOR any piece in at audit time.
///
/// `sector` is the full sector as written by [`write_sector`] (contents map, s-buckets, record
/// metadata, checksum). Returns the new sector metadata.
pub fn replace_records<PosTable>(
    sector: &[u8],
    sector_metadata: &SectorMetadataChecksummed,
    sector_id: &SectorId,
    replacements: &[(PieceOffset, Piece, PosSeed)],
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
        .map(|b| RecordMetadata::decode(&mut b.as_slice()).map_err(|e| err(format!("metadata: {e}"))))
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
        for (offset, piece, pos_seed) in replacements {
            let o = usize::from(*offset);
            if o >= n {
                return Err(err("offset out of range"));
            }
            let mut used = bitfields[o]
                .take()
                .ok_or_else(|| err("offset replaced twice"))?;
            for mut bit in used.iter_mut() {
                *bit = false;
            }
            records[o].copy_from_slice(piece.record().as_slice());
            record_encoding::<PosTable>(
                pos_seed,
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
                // PoC-2: the slot's live-set version is passed in and stored in stage B
                version: 0,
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
