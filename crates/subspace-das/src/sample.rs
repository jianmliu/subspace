//! The sample on the wire (AIP-7 Section 2) and its verification.
//!
//! Encoding, 1,192 bytes for `c` = 16:
//!
//! | Bytes | Field |
//! |---|---|
//! | 0..5 | `data_index`, 40-bit little-endian (data indices must be below 2^40) |
//! | 5 | `row` |
//! | 6..8 | `group`, little-endian u16 (below 4,096) |
//! | 8..1,192 | [`GroupSample`]: the 16 cells (columns `16 g … 16 g + 15`), the group subtree's 12-hash path to the record root, the record root, and its 8-hash path to `segment_root` |
//!
//! A sample checks membership under the segment root only. Consistency of the encoding is
//! checked by holders, and an inconsistent record becomes a fraud proof
//! (`subspace_archiving::hash_da`).

use crate::grid::{DataIndex, GroupIndex, RowIndex, SampleId};
use parity_scale_codec::{Decode, Encode};
use subspace_archiving::hash_da::{CheckedManifest, GroupSample, RecordTree};
use subspace_core_primitives::hashes::Blake3Hash;

/// Bits of `data_index` in the encoding.
pub const DATA_INDEX_BITS: u32 = 40;
/// Bytes of the index fields.
pub const INDEX_BYTES: usize = 8;
/// Bytes of an encoded sample: 8 + 1,184 = 1,192.
pub const SAMPLE_BYTES: usize = INDEX_BYTES + GroupSample::SIZE;

/// Why a sample was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleError {
    /// Wrong encoded length
    Length,
    /// `data_index` too large to encode, or group out of range
    IndexOutOfRange,
    /// The response is for another `(data_index, row, group)` than requested
    WrongId,
    /// The cells are not at the group's place under the segment root
    Membership,
}

/// A sample: one group's 16 cells with their Merkle paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    /// What the sample is of.
    pub id: SampleId,
    /// The cells and paths.
    pub body: GroupSample,
}

impl Sample {
    /// A server's answer, from the row's tree and the segment's manifest.
    pub fn new(id: SampleId, tree: &RecordTree, manifest: &CheckedManifest) -> Self {
        Self {
            id,
            body: GroupSample::new(
                tree,
                manifest,
                usize::from(id.row.0),
                usize::from(id.group.get()),
            ),
        }
    }

    /// The 1,192-byte encoding.
    pub fn encode(&self) -> Result<Vec<u8>, SampleError> {
        if self.id.data_index.0 >> DATA_INDEX_BITS != 0 {
            return Err(SampleError::IndexOutOfRange);
        }
        let mut out = Vec::with_capacity(SAMPLE_BYTES);
        out.extend_from_slice(&self.id.data_index.0.to_le_bytes()[..5]);
        out.push(self.id.row.0);
        out.extend_from_slice(&self.id.group.get().to_le_bytes());
        self.body.encode_to(&mut out);
        debug_assert_eq!(out.len(), SAMPLE_BYTES);
        Ok(out)
    }

    /// Decode 1,192 bytes (no cryptographic checks).
    pub fn decode(bytes: &[u8]) -> Result<Self, SampleError> {
        if bytes.len() != SAMPLE_BYTES {
            return Err(SampleError::Length);
        }
        let mut di = [0u8; 8];
        di[..5].copy_from_slice(&bytes[0..5]);
        let group = GroupIndex::new(u16::from_le_bytes([bytes[6], bytes[7]]))
            .ok_or(SampleError::IndexOutOfRange)?;
        let body =
            GroupSample::decode(&mut &bytes[INDEX_BYTES..]).map_err(|_| SampleError::Length)?;
        Ok(Self {
            id: SampleId {
                data_index: DataIndex(u64::from_le_bytes(di)),
                row: RowIndex(bytes[5]),
                group,
            },
            body,
        })
    }

    /// Verify the sample as the answer to `requested`, against the segment root.
    pub fn verify(
        &self,
        requested: &SampleId,
        segment_root: &Blake3Hash,
    ) -> Result<(), SampleError> {
        if &self.id != requested {
            return Err(SampleError::WrongId);
        }
        if !self.body.verify(
            segment_root,
            usize::from(requested.row.0),
            usize::from(requested.group.get()),
        ) {
            return Err(SampleError::Membership);
        }
        Ok(())
    }
}
