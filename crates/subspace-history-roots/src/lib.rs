//! AIP-8: recompute the hash (BLAKE3 Merkle) roots of archived history from pieces checked against
//! the KZG segment commitments on chain.
//!
//! Every recomputing party runs the same steps on segments `0 … S_c − 1` (AIP-8, Section 3):
//!
//! 1. check each of a segment's 256 pieces with `is_piece_valid` against the segment commitment;
//! 2. compute each record root and the segment root ([`subspace_archiving::hash_commitments`]);
//! 3. after the last segment, compute the digest
//!    `D = BLAKE3("pq-dual/legacy" ‖ S_c ‖ root_0 ‖ … ‖ root_{S_c − 1})` ([`legacy_digest`]).
//!
//! This crate holds the offline part (steps 1–3 and the output files); the binary fetches pieces
//! from the DSN and segment commitments from a node.

use rayon::prelude::*;
use std::fs;
use std::path::Path;
use subspace_archiving::hash_commitments::{record_root, root, segment_tree};
use subspace_core_primitives::hashes::{Blake3Hash, blake3_hash_list};
use subspace_core_primitives::pieces::Piece;
use subspace_core_primitives::segments::{ArchivedHistorySegment, SegmentCommitment, SegmentIndex};
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::Kzg;

const LEGACY: &[u8] = b"pq-dual/legacy";

/// Roots of one segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentRoots {
    /// Segment index.
    pub segment_index: SegmentIndex,
    /// The segment's KZG commitment the pieces were checked against.
    pub segment_commitment: SegmentCommitment,
    /// Merkle root over the record roots.
    pub segment_root: Blake3Hash,
    /// Record roots in piece order.
    pub record_roots: Vec<Blake3Hash>,
}

/// Why a segment could not be recomputed.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RecomputeError {
    /// Not exactly 256 pieces.
    #[error("segment {segment_index}: {count} pieces instead of 256")]
    PieceCount {
        /// Segment index.
        segment_index: SegmentIndex,
        /// Pieces given.
        count: usize,
    },
    /// A piece failed `is_piece_valid` against the segment commitment: the piece source is wrong
    /// (AIP-8, Section 3, step 1); fetch it elsewhere.
    #[error("segment {segment_index}: piece at position {position} fails the KZG check")]
    InvalidPiece {
        /// Segment index.
        segment_index: SegmentIndex,
        /// Position of the piece in the segment.
        position: u32,
    },
}

/// Check every piece of a segment against its KZG commitment and compute its hash roots. `pieces`
/// are in position order.
pub fn recompute_segment(
    kzg: &Kzg,
    erasure_coding: &ErasureCoding,
    segment_index: SegmentIndex,
    segment_commitment: SegmentCommitment,
    pieces: &[Piece],
) -> Result<SegmentRoots, RecomputeError> {
    if pieces.len() != ArchivedHistorySegment::NUM_PIECES {
        return Err(RecomputeError::PieceCount {
            segment_index,
            count: pieces.len(),
        });
    }
    let record_roots = pieces
        .par_iter()
        .enumerate()
        .map(|(position, piece)| {
            let position = position as u32;
            if !subspace_verification::is_piece_valid(kzg, piece, &segment_commitment, position) {
                return Err(RecomputeError::InvalidPiece {
                    segment_index,
                    position,
                });
            }
            Ok(record_root(piece.record(), erasure_coding))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SegmentRoots {
        segment_index,
        segment_commitment,
        segment_root: root(&segment_tree(&record_roots)),
        record_roots,
    })
}

/// Segment root from a record-root list (to check a list against a recorded root).
pub fn segment_root_of(record_roots: &[Blake3Hash]) -> Blake3Hash {
    root(&segment_tree(record_roots))
}

/// The digest the recomputing parties compare (AIP-8, Section 3):
/// `BLAKE3("pq-dual/legacy" ‖ S_c ‖ root_0 ‖ … ‖ root_{S_c − 1})`, `S_c` as 8 bytes little-endian.
pub fn legacy_digest(segment_roots: &[Blake3Hash]) -> Blake3Hash {
    let count = (segment_roots.len() as u64).to_le_bytes();
    let mut parts: Vec<&[u8]> = Vec::with_capacity(segment_roots.len() + 2);
    parts.push(LEGACY);
    parts.push(&count);
    parts.extend(segment_roots.iter().map(AsRef::<[u8]>::as_ref));
    blake3_hash_list(&parts)
}

/// Output directory of a recomputation:
///
/// - `segment_roots.csv`: `segment_index,segment_root,segment_commitment` (hex), one line per
///   segment in order;
/// - `record_roots/<segment_index>.bin`: the 256 record roots, 32 bytes each (8 KiB);
/// - `digest.txt`: `S_c` and the digest.
pub struct Output<'a> {
    dir: &'a Path,
}

impl<'a> Output<'a> {
    /// Create the directory (and `record_roots/`) and start a fresh `segment_roots.csv`.
    pub fn create(dir: &'a Path) -> std::io::Result<Self> {
        fs::create_dir_all(dir.join("record_roots"))?;
        fs::write(
            dir.join("segment_roots.csv"),
            "segment_index,segment_root,segment_commitment\n",
        )?;
        Ok(Self { dir })
    }

    /// Append one segment.
    pub fn write_segment(&self, roots: &SegmentRoots) -> std::io::Result<()> {
        use std::io::Write;
        let mut csv = fs::OpenOptions::new()
            .append(true)
            .open(self.dir.join("segment_roots.csv"))?;
        writeln!(
            csv,
            "{},{},{}",
            roots.segment_index,
            hex::encode(roots.segment_root),
            hex::encode(roots.segment_commitment)
        )?;
        let bytes: Vec<u8> = roots
            .record_roots
            .iter()
            .flat_map(|r| AsRef::<[u8]>::as_ref(r).to_vec())
            .collect();
        fs::write(
            self.dir
                .join("record_roots")
                .join(format!("{}.bin", roots.segment_index)),
            bytes,
        )
    }

    /// Write `digest.txt`.
    pub fn write_digest(&self, segment_roots: &[Blake3Hash]) -> std::io::Result<Blake3Hash> {
        let digest = legacy_digest(segment_roots);
        fs::write(
            self.dir.join("digest.txt"),
            format!(
                "S_c {}\ndigest {}\n",
                segment_roots.len(),
                hex::encode(digest)
            ),
        )?;
        Ok(digest)
    }
}

/// Re-check an output directory without the pieces: every record-root list hashes to its segment
/// root, segments are consecutive from 0, and the digest matches. Returns `(S_c, digest)`.
pub fn check_output(dir: &Path) -> anyhow::Result<(usize, Blake3Hash)> {
    use anyhow::{Context, bail};
    let csv = fs::read_to_string(dir.join("segment_roots.csv")).context("segment_roots.csv")?;
    let mut roots = Vec::new();
    for (expected, line) in csv.lines().skip(1).enumerate() {
        let mut fields = line.split(',');
        let index: u64 = fields.next().context("index")?.parse()?;
        if index != expected as u64 {
            bail!("segment {expected} missing (found {index})");
        }
        let root = parse_hash(fields.next().context("segment root")?)?;
        let list = fs::read(dir.join("record_roots").join(format!("{index}.bin")))
            .with_context(|| format!("record roots of segment {index}"))?;
        if list.len() != 32 * ArchivedHistorySegment::NUM_PIECES {
            bail!("record roots of segment {index}: {} bytes", list.len());
        }
        let record_roots: Vec<Blake3Hash> = list
            .as_chunks::<32>()
            .0
            .iter()
            .map(|c| Blake3Hash::from(*c))
            .collect();
        if segment_root_of(&record_roots) != root {
            bail!("record roots of segment {index} do not hash to its segment root");
        }
        roots.push(root);
    }
    let digest = legacy_digest(&roots);
    if let Ok(text) = fs::read_to_string(dir.join("digest.txt"))
        && let Some(recorded) = text
            .lines()
            .find_map(|l| l.strip_prefix("digest "))
            .map(str::trim)
        && recorded != hex::encode(digest)
    {
        bail!(
            "digest.txt says {recorded}, recomputed {}",
            hex::encode(digest)
        );
    }
    Ok((roots.len(), digest))
}

fn parse_hash(s: &str) -> anyhow::Result<Blake3Hash> {
    let bytes = hex::decode(s)?;
    Blake3Hash::try_from(bytes.as_slice()).map_err(|_| anyhow::anyhow!("not 32 bytes: {s}"))
}
