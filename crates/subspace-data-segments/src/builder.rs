//! Building data segments (AIP-6 Section 3, writer side in Section 4).
//!
//! `build_from_commitments` is what every node runs: it needs only the 128 source record
//! commitments carried in blocks. `build_from_bytes` is what the writer runs to produce pieces.
//! Both follow the second and first halves of `Archiver::produce_archived_segment`.

use crate::header::{DataSegmentHeader, DataSegmentMeta};
use subspace_core_primitives::ScalarBytes;
use subspace_core_primitives::hashes::blake3_254_hash_to_scalar;
use subspace_core_primitives::pieces::{RawRecord, RecordCommitment, RecordWitness};
use subspace_core_primitives::segments::{
    ArchivedHistorySegment, RecordedHistorySegment, SegmentCommitment,
};
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::{Commitment, Kzg, Scalar};

/// Number of source records per data segment
pub const SOURCE_RECORDS: usize = RecordedHistorySegment::NUM_RAW_RECORDS;
/// Number of pieces (source and parity) per data segment
pub const PIECES: usize = ArchivedHistorySegment::NUM_PIECES;
/// Source bytes per data segment
pub const SEGMENT_SOURCE_BYTES: usize = RecordedHistorySegment::SIZE;

/// A data segment's header with the commitments and witnesses of all its records.
#[derive(Debug, Clone)]
pub struct DataSegment {
    /// Header
    pub header: DataSegmentHeader,
    /// Record commitments, source and parity interleaved (positions 0, 2, … are source)
    pub record_commitments: Vec<RecordCommitment>,
    /// Record witnesses against the segment commitment
    pub record_witnesses: Vec<RecordWitness>,
}

/// Build a data segment from its 128 source record commitments alone.
pub fn build_from_commitments(
    kzg: &Kzg,
    erasure_coding: &ErasureCoding,
    source_commitments: &[RecordCommitment],
    meta: DataSegmentMeta,
) -> Result<DataSegment, String> {
    if source_commitments.len() != SOURCE_RECORDS {
        return Err(format!(
            "expected {SOURCE_RECORDS} source commitments, got {}",
            source_commitments.len()
        ));
    }
    let source = source_commitments
        .iter()
        .map(|c| Commitment::try_from(c).map_err(|e| format!("bad commitment: {e:?}")))
        .collect::<Result<Vec<_>, _>>()?;
    let extended = erasure_coding.extend_commitments(&source)?;
    let polynomial = kzg.poly(
        &extended
            .iter()
            .map(|commitment| {
                Scalar::try_from(blake3_254_hash_to_scalar(&commitment.to_bytes()))
                    .expect("Created by dedicated hash function; qed")
            })
            .collect::<Vec<_>>(),
    )?;
    let segment_commitment = SegmentCommitment::from(kzg.commit(&polynomial)?);
    let record_witnesses = (0..PIECES)
        .map(|position| {
            kzg.create_witness(&polynomial, PIECES, position as u32)
                .map(RecordWitness::from)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(DataSegment {
        header: DataSegmentHeader::new(meta, segment_commitment),
        record_commitments: extended.into_iter().map(RecordCommitment::from).collect(),
        record_witnesses,
    })
}

/// Commitment to one record's chunks, as the archiver computes it.
pub fn record_commitment(
    kzg: &Kzg,
    record_chunks: &[[u8; ScalarBytes::FULL_BYTES]],
) -> Result<Commitment, String> {
    let mut scalars = record_chunks
        .iter()
        .map(|c| Scalar::try_from(c).map_err(|e| format!("bad scalar: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    scalars.resize(scalars.len().next_power_of_two(), Scalar::default());
    kzg.commit(&kzg.poly(&scalars)?)
}

/// Writer side: build the 256 pieces of a data segment from exactly
/// `SEGMENT_SOURCE_BYTES` of blob bytes, and the segment from their source commitments.
pub fn build_from_bytes(
    kzg: &Kzg,
    erasure_coding: &ErasureCoding,
    source_bytes: &[u8],
    meta: DataSegmentMeta,
) -> Result<(DataSegment, ArchivedHistorySegment), String> {
    if source_bytes.len() != SEGMENT_SOURCE_BYTES {
        return Err(format!("expected {SEGMENT_SOURCE_BYTES} bytes"));
    }
    let mut pieces = ArchivedHistorySegment::default();
    let mut column = Vec::<Scalar>::with_capacity(SOURCE_RECORDS);
    for record_offset in 0..RawRecord::NUM_CHUNKS {
        column.clear();
        column.extend(
            source_bytes
                .as_chunks::<{ RawRecord::SIZE }>()
                .0
                .iter()
                .map(|record| {
                    Scalar::from(
                        &record.as_chunks::<{ ScalarBytes::SAFE_BYTES }>().0[record_offset],
                    )
                }),
        );
        let parity = erasure_coding.extend(&column)?;
        for (piece, value) in pieces
            .iter_mut()
            .zip(column.iter().zip(parity.iter()).flat_map(|(a, b)| [*a, *b]))
        {
            piece.record_mut()[record_offset].copy_from_slice(&value.to_bytes());
        }
    }
    let source_commitments = pieces
        .source()
        .map(|piece| record_commitment(kzg, piece.record().as_slice()).map(RecordCommitment::from))
        .collect::<Result<Vec<_>, _>>()?;
    let segment = build_from_commitments(kzg, erasure_coding, &source_commitments, meta)?;
    for ((piece, commitment), witness) in pieces
        .iter_mut()
        .zip(&segment.record_commitments)
        .zip(&segment.record_witnesses)
    {
        let (_record, c, w) = piece.split_mut();
        *c = *commitment;
        *w = *witness;
    }
    Ok((segment, pieces))
}

/// Split a blob into segment-sized chunks, zero-padding the last one.
pub fn split_blob(blob: &[u8]) -> Vec<Vec<u8>> {
    blob.chunks(SEGMENT_SOURCE_BYTES)
        .map(|chunk| {
            let mut v = chunk.to_vec();
            v.resize(SEGMENT_SOURCE_BYTES, 0);
            v
        })
        .collect()
}
