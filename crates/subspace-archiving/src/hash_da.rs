//! Hash-based data availability for data segments (AIP-6 Sections 2 and 5.1a, AIP-7 Sections 2–4;
//! the revision of 2026-12-08 in `aip/pq-analysis/hash_da`).
//!
//! A data segment is 128 source records, extended across records by the column code to 256
//! (source records at even positions, parity at odd, as the archiver lays out pieces) and within
//! each record by the row code to `2^16` s-bucket chunks. The writer commits:
//!
//! - `segment_root`: AIP-8's tree over the 256 record roots ([`super::hash_commitments`]);
//! - `y_digest = H("aip6/y" ‖ y_1 ‖ y_2)`, where `y_l = X̃ γ_l` is one scalar per source record,
//!   `X̃` the source records and `γ_l = H("aip6/gamma" ‖ segment_root ‖ l)` expanded to `2^15`
//!   scalars ([`combination`]).
//!
//! The 256 record roots and `y_1, y_2` (16 KiB) form the [`SegmentManifest`], published off chain
//! and checked against both commitments before use.
//!
//! Holders check every record they take ([`check_record`]):
//!
//! - (a) the record's root, computed over its row extension, is the manifest's root at its
//!   position; this also makes the record a row codeword, since the parity half is recomputed;
//! - (c) `⟨record, γ_l⟩ = (G y_l)_i` for `l = 1, 2`, with `G` the column code.
//!
//! A record that passes (a) but fails (c) proves the segment inconsistent with its source half
//! alone ([`FraudEvidence::Inconsistent`], about 1 MiB). A record whose committed chunks are not a
//! row codeword (check (b)) can only be proven with all `2^16` committed chunks
//! ([`FraudEvidence::NotRowCodeword`], about 2 MiB): with the source half alone the recomputed
//! root differs from the committed one, so (a) would fail.
//!
//! Samples ([`GroupSample`]) are 16 consecutive chunks with the path of their subtree to the
//! record root and the record root's path to `segment_root` (1,184 bytes); they check membership
//! only.

extern crate alloc;

use crate::hash_commitments::{
    RECORD_TREE_DEPTH, SEGMENT_TREE_DEPTH, chunk_leaf, path, record_leaf, root, segment_tree,
    tree_levels, verify_path,
};
use alloc::vec::Vec;
use kzg::Fr;
use parity_scale_codec::{Decode, Encode};
#[cfg(feature = "parallel")]
use rayon::prelude::*;
use rust_kzg_blst::types::fr::FsFr;
use subspace_core_primitives::ScalarBytes;
use subspace_core_primitives::hashes::{Blake3Hash, blake3_hash_list};
use subspace_core_primitives::pieces::Record;
use subspace_core_primitives::segments::ArchivedHistorySegment;
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::Scalar;

/// A 32-byte chunk (one scalar).
pub type Chunk = [u8; ScalarBytes::FULL_BYTES];

/// Records in a data segment, source and parity.
pub const RECORDS: usize = ArchivedHistorySegment::NUM_PIECES;
/// Source records in a data segment.
pub const SOURCE_RECORDS: usize = RECORDS / 2;
/// Chunks in a record's source half.
pub const SOURCE_CHUNKS: usize = Record::NUM_CHUNKS;
/// Chunks in an extended record (s-buckets).
pub const RECORD_CHUNKS: usize = Record::NUM_S_BUCKETS;
/// Independent random combinations (`t`; one is not enough, `hybrid_security.md` Section 5).
pub const COMBINATIONS: usize = 2;
/// Chunks in a sample group.
pub const GROUP_CHUNKS: usize = 16;
/// Groups in an extended record.
pub const GROUPS: usize = RECORD_CHUNKS / GROUP_CHUNKS;
/// Depth of a group's subtree.
pub const GROUP_TREE_DEPTH: usize = GROUP_CHUNKS.ilog2() as usize;
/// Length of a group subtree's path to the record root.
pub const GROUP_PATH_LEN: usize = RECORD_TREE_DEPTH - GROUP_TREE_DEPTH;

const GAMMA_TAG: &[u8] = b"aip6/gamma";
const Y_TAG: &[u8] = b"aip6/y";

fn fr(s: &Scalar) -> &FsFr {
    &Scalar::slice_to_repr(core::slice::from_ref(s))[0]
}

fn dot(a: &[Scalar], b: &[Scalar]) -> Scalar {
    let mut acc = FsFr::zero();
    for (x, y) in a.iter().zip(b) {
        acc = acc.add(&fr(x).mul(fr(y)));
    }
    Scalar::slice_from_repr(core::slice::from_ref(&acc))[0]
}

fn scalars(chunks: &[Chunk]) -> Option<Vec<Scalar>> {
    chunks.iter().map(|c| Scalar::try_from(c).ok()).collect()
}

fn to_chunks(scalars: &[Scalar]) -> Vec<Chunk> {
    scalars.iter().map(Scalar::to_bytes).collect()
}

/// Interleaved extension: source at even positions, parity at odd (row and column code alike).
fn extend(erasure_coding: &ErasureCoding, source: &[Scalar]) -> Vec<Scalar> {
    let parity = erasure_coding
        .extend(source)
        .expect("erasure coding configured for 2^16 shards; qed");
    source
        .iter()
        .zip(&parity)
        .flat_map(|(s, p)| [*s, *p])
        .collect()
}

#[cfg(feature = "parallel")]
fn map_indices<U: Send>(n: usize, f: impl Fn(usize) -> U + Sync + Send) -> Vec<U> {
    (0..n).into_par_iter().map(f).collect()
}

#[cfg(not(feature = "parallel"))]
fn map_indices<U>(n: usize, f: impl Fn(usize) -> U) -> Vec<U> {
    (0..n).map(f).collect()
}

/// `γ_l` for combination `l` (1 or 2): `2^15` scalars read from BLAKE3's output stream over
/// `"aip6/gamma" ‖ segment_root ‖ l`, 31 bytes per scalar.
pub fn combination(segment_root: &Blake3Hash, l: u8) -> Vec<Scalar> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(GAMMA_TAG);
    hasher.update(segment_root.as_ref());
    hasher.update(&[l]);
    let mut reader = hasher.finalize_xof();
    (0..SOURCE_CHUNKS)
        .map(|_| {
            let mut bytes = [0u8; ScalarBytes::SAFE_BYTES];
            reader.fill(&mut bytes);
            Scalar::from(&bytes)
        })
        .collect()
}

/// `y_digest = H("aip6/y" ‖ y_1 ‖ y_2)`.
pub fn y_digest(y: &[Vec<Chunk>; COMBINATIONS]) -> Blake3Hash {
    blake3_hash_list(&[Y_TAG, y[0].as_flattened(), y[1].as_flattened()])
}

/// The segment manifest: the 256 record roots and `y_1, y_2` (16 KiB).
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct SegmentManifest {
    /// Record roots in record order.
    pub record_roots: Vec<Blake3Hash>,
    /// `y_1, y_2`, one scalar per source record each.
    pub y: [Vec<Chunk>; COMBINATIONS],
}

impl SegmentManifest {
    /// Encoded size in bytes, without length prefixes.
    pub const SIZE: usize =
        RECORDS * Blake3Hash::SIZE + COMBINATIONS * SOURCE_RECORDS * ScalarBytes::FULL_BYTES;

    /// Check the manifest against the segment's commitments.
    pub fn check(
        &self,
        erasure_coding: &ErasureCoding,
        segment_root: &Blake3Hash,
        y_digest_committed: &Blake3Hash,
    ) -> Result<CheckedManifest, ManifestError> {
        if self.record_roots.len() != RECORDS || self.y.iter().any(|y| y.len() != SOURCE_RECORDS) {
            return Err(ManifestError::Shape);
        }
        let segment_levels = segment_tree(&self.record_roots);
        if root(&segment_levels) != *segment_root {
            return Err(ManifestError::SegmentRoot);
        }
        if y_digest(&self.y) != *y_digest_committed {
            return Err(ManifestError::YDigest);
        }
        let y = [
            scalars(&self.y[0]).ok_or(ManifestError::Shape)?,
            scalars(&self.y[1]).ok_or(ManifestError::Shape)?,
        ];
        Ok(CheckedManifest {
            segment_root: *segment_root,
            segment_levels,
            gy: [extend(erasure_coding, &y[0]), extend(erasure_coding, &y[1])],
            gamma: [combination(segment_root, 1), combination(segment_root, 2)],
            manifest: self.clone(),
        })
    }
}

/// Why a manifest was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestError {
    /// Wrong number of roots or scalars, or a scalar out of range.
    Shape,
    /// The record roots do not hash to the segment root.
    SegmentRoot,
    /// `y_1, y_2` do not hash to `y_digest`.
    YDigest,
}

/// A manifest checked against its commitments, with what the record check needs precomputed.
#[derive(Debug, Clone)]
pub struct CheckedManifest {
    segment_root: Blake3Hash,
    segment_levels: Vec<Vec<Blake3Hash>>,
    /// `G y_l`: 256 scalars each.
    gy: [Vec<Scalar>; COMBINATIONS],
    gamma: [Vec<Scalar>; COMBINATIONS],
    manifest: SegmentManifest,
}

impl CheckedManifest {
    /// The segment root.
    pub fn segment_root(&self) -> &Blake3Hash {
        &self.segment_root
    }

    /// The manifest, to serve to others.
    pub fn manifest(&self) -> &SegmentManifest {
        &self.manifest
    }

    /// Record root at `index`.
    pub fn record_root(&self, index: usize) -> &Blake3Hash {
        &self.manifest.record_roots[index]
    }

    /// Path of record `index`'s root to the segment root.
    pub fn record_path(&self, index: usize) -> Vec<Blake3Hash> {
        path(&self.segment_levels, index)
    }

    /// The combination that `chunks` (a source half) fails, if any.
    fn failing_combination(&self, index: usize, source: &[Scalar]) -> Option<u8> {
        (0..COMBINATIONS)
            .find(|&l| dot(source, &self.gamma[l]).to_bytes() != self.gy[l][index].to_bytes())
            .map(|l| l as u8 + 1)
    }

    /// Fraud proof for record `index`, whose source half fails a combination.
    pub fn fraud_proof(&self, index: usize, evidence: FraudEvidence) -> FraudProof {
        FraudProof {
            record_index: index as u16,
            evidence,
            record_path: self.record_path(index),
            y: self.manifest.y.clone(),
        }
    }
}

/// A record's tree over its `2^16` s-bucket chunks, kept by holders to serve samples.
#[derive(Debug, Clone)]
pub struct RecordTree {
    chunks: Vec<Chunk>,
    levels: Vec<Vec<Blake3Hash>>,
}

impl RecordTree {
    fn new(chunks: Vec<Chunk>) -> Self {
        let levels = tree_levels(chunks.iter().map(chunk_leaf).collect());
        Self { chunks, levels }
    }

    /// Extend a record (its source half) and build its tree. `None` if a chunk is not a scalar.
    pub fn from_record(erasure_coding: &ErasureCoding, record: &Record) -> Option<Self> {
        let source = scalars(record.as_slice())?;
        Some(Self::new(to_chunks(&extend(erasure_coding, &source))))
    }

    /// The record root.
    pub fn root(&self) -> Blake3Hash {
        root(&self.levels)
    }

    /// The `2^16` chunks in s-bucket order.
    pub fn chunks(&self) -> &[Chunk] {
        &self.chunks
    }

    /// Chunks of group `group` and the path of its subtree to the record root.
    pub fn group(&self, group: usize) -> ([Chunk; GROUP_CHUNKS], [Blake3Hash; GROUP_PATH_LEN]) {
        let start = group * GROUP_CHUNKS;
        let chunks = self.chunks[start..start + GROUP_CHUNKS]
            .try_into()
            .expect("group within record; qed");
        let group_path = path(&self.levels[GROUP_TREE_DEPTH..], group)
            .try_into()
            .expect("record tree has 16 levels above the leaves; qed");
        (chunks, group_path)
    }
}

/// Why a record failed the record check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordCheckError {
    /// (a): the record's root is not the committed one (or a chunk is not a scalar). Not provable:
    /// the record may simply be corrupt.
    NotCommitted,
    /// (b): the committed chunks are not a row codeword. Provable with the full record.
    NotRowCodeword,
    /// (c): the record is committed but fails combination `l`. Provable with the source half.
    Inconsistent {
        /// The failing combination, 1 or 2.
        combination: u8,
    },
}

/// The record check of AIP-6 Section 5.1a for record `index` given its source half, as custodians
/// and reconstructors receive it. On success returns the record's tree, to serve samples from.
pub fn check_record(
    erasure_coding: &ErasureCoding,
    manifest: &CheckedManifest,
    index: usize,
    record: &Record,
) -> Result<RecordTree, RecordCheckError> {
    let source = scalars(record.as_slice()).ok_or(RecordCheckError::NotCommitted)?;
    let tree = RecordTree::new(to_chunks(&extend(erasure_coding, &source)));
    if index >= RECORDS || tree.root() != *manifest.record_root(index) {
        return Err(RecordCheckError::NotCommitted);
    }
    if let Some(combination) = manifest.failing_combination(index, &source) {
        return Err(RecordCheckError::Inconsistent { combination });
    }
    Ok(tree)
}

/// The record check given all `2^16` committed chunks of record `index`.
pub fn check_extended_record(
    erasure_coding: &ErasureCoding,
    manifest: &CheckedManifest,
    index: usize,
    chunks: &[Chunk],
) -> Result<(), RecordCheckError> {
    if index >= RECORDS
        || chunks.len() != RECORD_CHUNKS
        || root(&tree_levels(chunks.iter().map(chunk_leaf).collect()))
            != *manifest.record_root(index)
    {
        return Err(RecordCheckError::NotCommitted);
    }
    let all = scalars(chunks).ok_or(RecordCheckError::NotRowCodeword)?;
    let source: Vec<Scalar> = all.iter().step_by(2).copied().collect();
    if to_chunks(&extend(erasure_coding, &source)) != chunks {
        return Err(RecordCheckError::NotRowCodeword);
    }
    match manifest.failing_combination(index, &source) {
        Some(combination) => Err(RecordCheckError::Inconsistent { combination }),
        None => Ok(()),
    }
}

/// A sample: group `g` of record `i` (16 consecutive chunks), the path of the group's subtree to
/// the record root, and the record root with its path to the segment root.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct GroupSample {
    /// The group's chunks.
    pub chunks: [Chunk; GROUP_CHUNKS],
    /// Path of the group's subtree root to the record root.
    pub group_path: [Blake3Hash; GROUP_PATH_LEN],
    /// The record root.
    pub record_root: Blake3Hash,
    /// Path of the record root to the segment root.
    pub record_path: [Blake3Hash; SEGMENT_TREE_DEPTH],
}

impl GroupSample {
    /// Encoded size in bytes.
    pub const SIZE: usize = GROUP_CHUNKS * ScalarBytes::FULL_BYTES
        + (GROUP_PATH_LEN + 1 + SEGMENT_TREE_DEPTH) * Blake3Hash::SIZE;

    /// Build a sample from a record's tree and the manifest.
    pub fn new(tree: &RecordTree, manifest: &CheckedManifest, record: usize, group: usize) -> Self {
        let (chunks, group_path) = tree.group(group);
        Self {
            chunks,
            group_path,
            record_root: tree.root(),
            record_path: manifest
                .record_path(record)
                .try_into()
                .expect("segment tree has 8 levels above the leaves; qed"),
        }
    }

    /// Check membership of group `group` of record `record` under `segment_root`.
    pub fn verify(&self, segment_root: &Blake3Hash, record: usize, group: usize) -> bool {
        if record >= RECORDS || group >= GROUPS {
            return false;
        }
        let subtree = root(&tree_levels(self.chunks.iter().map(chunk_leaf).collect()));
        verify_path(&self.record_root, &subtree, group, &self.group_path)
            && verify_path(
                segment_root,
                &record_leaf(&self.record_root),
                record,
                &self.record_path,
            )
    }
}

/// What a fraud proof carries of the failing record.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub enum FraudEvidence {
    /// The source half (`2^15` chunks) of a committed record that fails a combination.
    Inconsistent(Vec<Chunk>),
    /// All `2^16` committed chunks of a record that is not a row codeword, or fails a combination.
    NotRowCodeword(Vec<Chunk>),
}

/// Proof that a data segment is inconsistent (AIP-6 Section 5.1a): one record, its path to the
/// segment root, and `y_1, y_2`.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct FraudProof {
    /// Position of the failing record.
    pub record_index: u16,
    /// The record.
    pub evidence: FraudEvidence,
    /// Path of the record's root to the segment root.
    pub record_path: Vec<Blake3Hash>,
    /// `y_1, y_2`.
    pub y: [Vec<Chunk>; COMBINATIONS],
}

impl FraudProof {
    /// Verify the proof against the segment's commitments. Membership (a) is checked first: a
    /// proof about a record that is not committed is refused, whatever the record holds.
    pub fn verify(
        &self,
        erasure_coding: &ErasureCoding,
        segment_root: &Blake3Hash,
        y_digest_committed: &Blake3Hash,
    ) -> bool {
        let index = usize::from(self.record_index);
        if index >= RECORDS
            || self.record_path.len() != SEGMENT_TREE_DEPTH
            || self.y.iter().any(|y| y.len() != SOURCE_RECORDS)
            || y_digest(&self.y) != *y_digest_committed
        {
            return false;
        }
        let (Some(y1), Some(y2)) = (scalars(&self.y[0]), scalars(&self.y[1])) else {
            return false;
        };
        let (record_root, source, row_codeword) = match &self.evidence {
            FraudEvidence::Inconsistent(source) => {
                if source.len() != SOURCE_CHUNKS {
                    return false;
                }
                let Some(source) = scalars(source) else {
                    return false;
                };
                let tree = RecordTree::new(to_chunks(&extend(erasure_coding, &source)));
                (tree.root(), source, true)
            }
            FraudEvidence::NotRowCodeword(chunks) => {
                if chunks.len() != RECORD_CHUNKS {
                    return false;
                }
                let record_root = root(&tree_levels(chunks.iter().map(chunk_leaf).collect()));
                let Some(all) = scalars(chunks) else {
                    // Committed chunks that are not scalars: not a row codeword. Membership
                    // still has to hold.
                    return verify_path(
                        segment_root,
                        &record_leaf(&record_root),
                        index,
                        &self.record_path,
                    );
                };
                let source: Vec<Scalar> = all.iter().step_by(2).copied().collect();
                let row_codeword = to_chunks(&extend(erasure_coding, &source)) == *chunks;
                (record_root, source, row_codeword)
            }
        };
        if !verify_path(
            segment_root,
            &record_leaf(&record_root),
            index,
            &self.record_path,
        ) {
            return false;
        }
        if !row_codeword {
            return true;
        }
        let gy = [extend(erasure_coding, &y1), extend(erasure_coding, &y2)];
        (0..COMBINATIONS).any(|l| {
            dot(&source, &combination(segment_root, l as u8 + 1)).to_bytes()
                != gy[l][index].to_bytes()
        })
    }
}

/// A data segment as its writer produces it.
#[derive(Debug, Clone)]
pub struct WrittenSegment {
    /// The 256 records (source halves), source records at even positions.
    pub records: Vec<Record>,
    /// The manifest.
    pub manifest: SegmentManifest,
    /// The segment root.
    pub segment_root: Blake3Hash,
    /// `y_digest`.
    pub y_digest: Blake3Hash,
}

/// Write a data segment from its 128 source records: column extension, record roots, segment
/// root, `y_1, y_2` (AIP-6 Section 2). Panics if a source chunk is not a scalar.
pub fn write_segment(erasure_coding: &ErasureCoding, source: &[Record]) -> WrittenSegment {
    assert_eq!(source.len(), SOURCE_RECORDS, "128 source records");
    let source_scalars: Vec<Vec<Scalar>> = source
        .iter()
        .map(|r| scalars(r.as_slice()).expect("source chunks are scalars"))
        .collect();
    let columns: Vec<Vec<Scalar>> = map_indices(SOURCE_CHUNKS, |j| {
        let column: Vec<Scalar> = source_scalars.iter().map(|r| r[j]).collect();
        extend(erasure_coding, &column)
    });
    // `Record` is 1 MiB: fill records on the heap rather than building them on a stack.
    let mut records = Record::new_zero_vec(RECORDS);
    for (j, column) in columns.iter().enumerate() {
        for (record, value) in records.iter_mut().zip(column) {
            record[j] = value.to_bytes();
        }
    }
    drop(columns);
    finish_segment(erasure_coding, records, &source_scalars)
}

/// Commit to 256 records as given, which need not be a column codeword (for tests of dishonest
/// writers). `y` is computed over the even records, as an honest writer would.
pub fn commit_records(erasure_coding: &ErasureCoding, records: Vec<Record>) -> WrittenSegment {
    assert_eq!(records.len(), RECORDS, "256 records");
    let source_scalars: Vec<Vec<Scalar>> = records
        .iter()
        .step_by(2)
        .map(|r| scalars(r.as_slice()).expect("chunks are scalars"))
        .collect();
    finish_segment(erasure_coding, records, &source_scalars)
}

fn finish_segment(
    erasure_coding: &ErasureCoding,
    records: Vec<Record>,
    source: &[Vec<Scalar>],
) -> WrittenSegment {
    let record_roots: Vec<Blake3Hash> = map_indices(RECORDS, |i| {
        RecordTree::from_record(erasure_coding, &records[i])
            .expect("chunks are scalars")
            .root()
    });
    let (manifest, segment_root, y_digest) = commit_roots(record_roots, source);
    WrittenSegment {
        records,
        manifest,
        segment_root,
        y_digest,
    }
}

/// The manifest and commitments for the given record roots and source records.
fn commit_roots(
    record_roots: Vec<Blake3Hash>,
    source: &[Vec<Scalar>],
) -> (SegmentManifest, Blake3Hash, Blake3Hash) {
    let segment_root = root(&segment_tree(&record_roots));
    let y: [Vec<Chunk>; COMBINATIONS] = core::array::from_fn(|l| {
        let gamma = combination(&segment_root, l as u8 + 1);
        source.iter().map(|r| dot(r, &gamma).to_bytes()).collect()
    });
    let digest = y_digest(&y);
    (SegmentManifest { record_roots, y }, segment_root, digest)
}

#[cfg(test)]
mod tests;
