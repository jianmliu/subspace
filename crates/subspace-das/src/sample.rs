//! The sample (AIP-7 Section 2) and its verification.
//!
//! Encoding, 664 bytes for `c` = 16:
//!
//! | Bytes | Field |
//! |---|---|
//! | 0..5 | `data_index`, 40-bit little-endian (data indices must be below 2^40) |
//! | 5 | `row` |
//! | 6..8 | `group`, little-endian u16 (below 4,096) |
//! | 8..520 | the 16 cells, 32-byte big-endian scalars, in the order `j = 0 … 15` (columns `g + j · 4096`) |
//! | 520..568 | the group's multi-proof against `C_row` |
//! | 568..616 | `C_row`, the record commitment |
//! | 616..664 | `C_row`'s witness against the segment commitment (position `row` of 256) |
//!
//! AIP-7 budgets 8 bytes for the index fields; a full u64 `data_index` with a u8 row and a
//! u16 group would take 11. The PoC packs `data_index` into 40 bits (2^40 data segments of
//! 128 MiB is 2^67 bytes), keeping 664.

use crate::curve::{fr_decode, g1_decode};
use crate::grid::{CELL_BYTES, CELLS_PER_GROUP, DataIndex, GroupIndex, RowIndex, SampleId};
use crate::proof_set::{PROOF_BYTES, ProofSet, verify_group};
use crate::row::ExtendedRow;
use crate::setup::DasSetup;
use subspace_core_primitives::hashes::blake3_254_hash_to_scalar;
use subspace_core_primitives::pieces::RecordWitness;
use subspace_core_primitives::segments::SegmentCommitment;
use subspace_kzg::Scalar;
use subspace_verification::is_record_commitment_hash_valid;

/// Bits of `data_index` in the encoding.
pub const DATA_INDEX_BITS: u32 = 40;
/// Bytes of the index fields.
pub const INDEX_BYTES: usize = 8;
/// Bytes of an encoded sample: 8 + 32 · 16 + 3 · 48 = 664.
pub const SAMPLE_BYTES: usize = INDEX_BYTES + CELL_BYTES * CELLS_PER_GROUP + 3 * PROOF_BYTES;

/// Why a sample was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleError {
    /// Wrong encoded length
    Length,
    /// `data_index` too large to encode, or group out of range
    IndexOutOfRange,
    /// The response is for another `(data_index, row, group)` than requested
    WrongId,
    /// Cell `j` is not a canonical scalar
    InvalidCell(usize),
    /// The multi-proof is not a valid G1 point
    InvalidProofEncoding,
    /// `C_row` is not a valid G1 point
    InvalidCommitmentEncoding,
    /// The witness is not a valid G1 point
    InvalidWitnessEncoding,
    /// The cells do not open `C_row` on the group's coset
    MultiProof,
    /// `C_row` is not the segment's record commitment at position `row`
    RowWitness,
}

/// A sample: one group's 16 cells with its multi-proof, the row commitment, and the row
/// commitment's witness against the segment commitment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    /// What the sample is of.
    pub id: SampleId,
    /// The cells, `j = 0 … 15`.
    pub cells: [[u8; CELL_BYTES]; CELLS_PER_GROUP],
    /// Multi-proof of the cells against `row_commitment` on the group's coset.
    pub proof: [u8; PROOF_BYTES],
    /// `C_row`.
    pub row_commitment: [u8; PROOF_BYTES],
    /// Witness of `C_row` against the segment commitment.
    pub row_witness: [u8; PROOF_BYTES],
}

impl Sample {
    /// A server's answer: cells from the extended row, the proof looked up in the proof set,
    /// and the row's commitment and witness as the piece carries them.
    pub fn new(
        id: SampleId,
        row: &ExtendedRow,
        proof_set: &ProofSet,
        row_commitment: [u8; PROOF_BYTES],
        row_witness: [u8; PROOF_BYTES],
    ) -> Self {
        Self {
            id,
            cells: row.group_cell_bytes(id.group),
            proof: proof_set.proof_bytes(id.group),
            row_commitment,
            row_witness,
        }
    }

    /// The 664-byte encoding.
    pub fn encode(&self) -> Result<[u8; SAMPLE_BYTES], SampleError> {
        if self.id.data_index.0 >> DATA_INDEX_BITS != 0 {
            return Err(SampleError::IndexOutOfRange);
        }
        let mut out = [0u8; SAMPLE_BYTES];
        out[0..5].copy_from_slice(&self.id.data_index.0.to_le_bytes()[..5]);
        out[5] = self.id.row.0;
        out[6..8].copy_from_slice(&self.id.group.get().to_le_bytes());
        for (dst, cell) in out[INDEX_BYTES..INDEX_BYTES + CELL_BYTES * CELLS_PER_GROUP]
            .as_chunks_mut::<CELL_BYTES>()
            .0
            .iter_mut()
            .zip(&self.cells)
        {
            *dst = *cell;
        }
        let o = INDEX_BYTES + CELL_BYTES * CELLS_PER_GROUP;
        out[o..o + 48].copy_from_slice(&self.proof);
        out[o + 48..o + 96].copy_from_slice(&self.row_commitment);
        out[o + 96..o + 144].copy_from_slice(&self.row_witness);
        Ok(out)
    }

    /// Decode 664 bytes (no cryptographic checks).
    pub fn decode(bytes: &[u8]) -> Result<Self, SampleError> {
        if bytes.len() != SAMPLE_BYTES {
            return Err(SampleError::Length);
        }
        let mut di = [0u8; 8];
        di[..5].copy_from_slice(&bytes[0..5]);
        let group = GroupIndex::new(u16::from_le_bytes([bytes[6], bytes[7]]))
            .ok_or(SampleError::IndexOutOfRange)?;
        let cell_bytes = &bytes[INDEX_BYTES..INDEX_BYTES + CELL_BYTES * CELLS_PER_GROUP];
        let cells = core::array::from_fn(|j| {
            cell_bytes[j * CELL_BYTES..(j + 1) * CELL_BYTES]
                .try_into()
                .expect("length is correct")
        });
        let o = INDEX_BYTES + CELL_BYTES * CELLS_PER_GROUP;
        let g1 = |i: usize| -> [u8; 48] {
            bytes[o + 48 * i..o + 48 * (i + 1)]
                .try_into()
                .expect("length is correct")
        };
        Ok(Self {
            id: SampleId {
                data_index: DataIndex(u64::from_le_bytes(di)),
                row: RowIndex(bytes[5]),
                group,
            },
            cells,
            proof: g1(0),
            row_commitment: g1(1),
            row_witness: g1(2),
        })
    }

    /// Verify the sample as the answer to `requested`, given the segment commitment of
    /// `requested.data_index` from the data segment header chain.
    pub fn verify(
        &self,
        setup: &DasSetup,
        requested: &SampleId,
        segment_commitment: &SegmentCommitment,
    ) -> Result<(), SampleError> {
        if &self.id != requested {
            return Err(SampleError::WrongId);
        }
        self.verify_crypto(setup, segment_commitment)
    }

    /// The cryptographic checks alone, for the sample's own index fields:
    /// 1. the cells open `C_row` on the coset `ω^g · ⟨ω^4096⟩` (`check_proof_multi`, needs
    ///    `[τ^16]_2`);
    /// 2. `C_row` is the record commitment at position `row` of the segment commitment, as
    ///    `subspace-verification::is_record_commitment_hash_valid` checks pieces: the KZG
    ///    opening at `ω_256^row` of `blake3_254_hash_to_scalar(C_row)`.
    pub fn verify_crypto(
        &self,
        setup: &DasSetup,
        segment_commitment: &SegmentCommitment,
    ) -> Result<(), SampleError> {
        let mut cells = [Default::default(); CELLS_PER_GROUP];
        for (j, (dst, src)) in cells.iter_mut().zip(&self.cells).enumerate() {
            *dst = fr_decode(src).ok_or(SampleError::InvalidCell(j))?;
        }
        let proof = g1_decode(&self.proof).ok_or(SampleError::InvalidProofEncoding)?;
        let commitment =
            g1_decode(&self.row_commitment).ok_or(SampleError::InvalidCommitmentEncoding)?;
        g1_decode(&self.row_witness).ok_or(SampleError::InvalidWitnessEncoding)?;

        if !verify_group(setup, &commitment, self.id.group, &cells, &proof) {
            return Err(SampleError::MultiProof);
        }

        let hash = Scalar::try_from(blake3_254_hash_to_scalar(&self.row_commitment))
            .expect("created by the dedicated hash function");
        if !is_record_commitment_hash_valid(
            &setup.kzg,
            &hash,
            segment_commitment,
            &RecordWitness::from(self.row_witness),
            self.id.row.position(),
        ) {
            return Err(SampleError::RowWitness);
        }
        Ok(())
    }
}
