//! The sample (AIP-7 Section 2) and its verification.
//!
//! Encoding, 568 bytes for `c` = 16:
//!
//! | Bytes | Field |
//! |---|---|
//! | 0..5 | `data_index`, 40-bit little-endian (data indices must be below 2^40) |
//! | 5 | `row` |
//! | 6..8 | `group`, little-endian u16 (below 4,096) |
//! | 8..520 | the 16 cells, 32-byte big-endian scalars, in the order `j = 0 … 15` (columns `g + j · 4096`) |
//! | 520..568 | the group's multi-proof against `C_row` |
//!
//! The sample carries neither `C_row` nor its witness against the segment commitment: a sampler
//! has checked the segment's commitment manifest once ([`crate::manifest::CheckedManifest`]) and
//! takes `C_row` from it (AIP-7 Sections 2 and 3).

use crate::curve::{fr_decode, g1_decode};
use crate::grid::{CELL_BYTES, CELLS_PER_GROUP, DataIndex, GroupIndex, RowIndex, SampleId};
use crate::manifest::CheckedManifest;
use crate::proof_set::{PROOF_BYTES, ProofSet, verify_group};
use crate::row::ExtendedRow;
use crate::setup::DasSetup;
use rust_kzg_blst::types::g1::FsG1;

/// Bits of `data_index` in the encoding.
pub const DATA_INDEX_BITS: u32 = 40;
/// Bytes of the index fields.
pub const INDEX_BYTES: usize = 8;
/// Bytes of the cells of a group: 32 · 16 = 512.
pub const GROUP_CELL_BYTES: usize = CELL_BYTES * CELLS_PER_GROUP;
/// Bytes of an encoded sample: 8 + 32 · 16 + 48 = 568.
pub const SAMPLE_BYTES: usize = INDEX_BYTES + GROUP_CELL_BYTES + PROOF_BYTES;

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
    /// The cells do not open `C_row` on the group's coset
    MultiProof,
}

/// A sample: one group's 16 cells with its multi-proof against the row commitment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    /// What the sample is of.
    pub id: SampleId,
    /// The cells, `j = 0 … 15`.
    pub cells: [[u8; CELL_BYTES]; CELLS_PER_GROUP],
    /// Multi-proof of the cells against `C_row` on the group's coset.
    pub proof: [u8; PROOF_BYTES],
}

impl Sample {
    /// A server's answer: cells from the extended row and the proof looked up in the proof set.
    pub fn new(id: SampleId, row: &ExtendedRow, proof_set: &ProofSet) -> Self {
        Self {
            id,
            cells: row.group_cell_bytes(id.group),
            proof: proof_set.proof_bytes(id.group),
        }
    }

    /// The 568-byte encoding.
    pub fn encode(&self) -> Result<[u8; SAMPLE_BYTES], SampleError> {
        if self.id.data_index.0 >> DATA_INDEX_BITS != 0 {
            return Err(SampleError::IndexOutOfRange);
        }
        let mut out = [0u8; SAMPLE_BYTES];
        out[0..5].copy_from_slice(&self.id.data_index.0.to_le_bytes()[..5]);
        out[5] = self.id.row.0;
        out[6..8].copy_from_slice(&self.id.group.get().to_le_bytes());
        for (dst, cell) in out[INDEX_BYTES..INDEX_BYTES + GROUP_CELL_BYTES]
            .as_chunks_mut::<CELL_BYTES>()
            .0
            .iter_mut()
            .zip(&self.cells)
        {
            *dst = *cell;
        }
        out[INDEX_BYTES + GROUP_CELL_BYTES..].copy_from_slice(&self.proof);
        Ok(out)
    }

    /// Decode 568 bytes (no cryptographic checks).
    pub fn decode(bytes: &[u8]) -> Result<Self, SampleError> {
        if bytes.len() != SAMPLE_BYTES {
            return Err(SampleError::Length);
        }
        let mut di = [0u8; 8];
        di[..5].copy_from_slice(&bytes[0..5]);
        let group = GroupIndex::new(u16::from_le_bytes([bytes[6], bytes[7]]))
            .ok_or(SampleError::IndexOutOfRange)?;
        let cell_bytes = &bytes[INDEX_BYTES..INDEX_BYTES + GROUP_CELL_BYTES];
        let cells = core::array::from_fn(|j| {
            cell_bytes[j * CELL_BYTES..(j + 1) * CELL_BYTES]
                .try_into()
                .expect("length is correct")
        });
        Ok(Self {
            id: SampleId {
                data_index: DataIndex(u64::from_le_bytes(di)),
                row: RowIndex(bytes[5]),
                group,
            },
            cells,
            proof: bytes[INDEX_BYTES + GROUP_CELL_BYTES..]
                .try_into()
                .expect("length is correct"),
        })
    }

    /// Verify the sample as the answer to `requested`, with `C_row` taken from the segment's
    /// checked commitment manifest.
    pub fn verify(
        &self,
        setup: &DasSetup,
        requested: &SampleId,
        manifest: &CheckedManifest,
    ) -> Result<(), SampleError> {
        if &self.id != requested {
            return Err(SampleError::WrongId);
        }
        self.verify_against(setup, manifest.row_commitment(requested.row))
    }

    /// The cryptographic check alone, for the sample's own group, against a given `C_row`: the
    /// cells open `C_row` on the coset `ω^g · ⟨ω^4096⟩` (`check_proof_multi`, needs
    /// `[τ^16]_2`).
    pub fn verify_against(
        &self,
        setup: &DasSetup,
        row_commitment: &FsG1,
    ) -> Result<(), SampleError> {
        let mut cells = [Default::default(); CELLS_PER_GROUP];
        for (j, (dst, src)) in cells.iter_mut().zip(&self.cells).enumerate() {
            *dst = fr_decode(src).ok_or(SampleError::InvalidCell(j))?;
        }
        let proof = g1_decode(&self.proof).ok_or(SampleError::InvalidProofEncoding)?;
        if !verify_group(setup, row_commitment, self.id.group, &cells, &proof) {
            return Err(SampleError::MultiProof);
        }
        Ok(())
    }
}
