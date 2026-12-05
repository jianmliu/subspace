//! The commitment-manifest consistency check (AIP-7 Section 3, AIP-6 Section 5.1a).
//!
//! A segment's manifest is its 128 source record commitments (6 KiB). The segment is a
//! consistent erasure code iff its 256 record commitments are `extend_commitments` of the 128
//! (source and parity interleaved, as the archiver extends them), and its segment commitment is
//! the KZG commitment over the 256-point domain of `blake3_254_hash_to_scalar` of each. Both
//! steps reuse the archiver's code paths (`ErasureCoding::extend_commitments` with the nodes' instance,
//! `Kzg::poly` and `Kzg::commit`), as `subspace-data-segments::builder::build_from_commitments`
//! does.

use crate::grid::{ROWS, SOURCE_ROWS};
use crate::setup::DasSetup;
use subspace_core_primitives::hashes::blake3_254_hash_to_scalar;
use subspace_core_primitives::pieces::RecordCommitment;
use subspace_core_primitives::segments::SegmentCommitment;
use subspace_kzg::{Commitment, Scalar};

/// Why a manifest was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    /// Not 128 source or 256 extended commitments
    Length,
    /// A commitment does not decode
    Encoding(usize),
    /// The extended commitment at this row differs from the extension of the source
    Mismatch(usize),
    /// The segment commitment differs from the one derived from the manifest
    SegmentCommitment,
    /// Internal error from the KZG library
    Kzg(String),
}

/// The 256 record commitments implied by 128 source commitments.
pub fn extend_manifest(
    setup: &DasSetup,
    source: &[RecordCommitment],
) -> Result<Vec<RecordCommitment>, ManifestError> {
    if source.len() != SOURCE_ROWS {
        return Err(ManifestError::Length);
    }
    let source = source
        .iter()
        .enumerate()
        .map(|(i, c)| Commitment::try_from(c).map_err(|_| ManifestError::Encoding(i)))
        .collect::<Result<Vec<_>, _>>()?;
    let extended = setup
        .erasure_coding
        .extend_commitments(&source)
        .map_err(ManifestError::Kzg)?;
    Ok(extended.into_iter().map(RecordCommitment::from).collect())
}

/// Check that 256 record commitments are the extension of 128 source commitments.
pub fn check_extended(
    setup: &DasSetup,
    source: &[RecordCommitment],
    all: &[RecordCommitment],
) -> Result<(), ManifestError> {
    if all.len() != ROWS {
        return Err(ManifestError::Length);
    }
    let expected = extend_manifest(setup, source)?;
    match expected.iter().zip(all).position(|(a, b)| a != b) {
        Some(row) => Err(ManifestError::Mismatch(row)),
        None => Ok(()),
    }
}

/// The segment commitment over 256 record commitments, as the archiver computes it.
pub fn segment_commitment(
    setup: &DasSetup,
    all: &[RecordCommitment],
) -> Result<SegmentCommitment, ManifestError> {
    if all.len() != ROWS {
        return Err(ManifestError::Length);
    }
    let polynomial = setup
        .kzg
        .poly(
            &all.iter()
                .map(|c| {
                    Scalar::try_from(blake3_254_hash_to_scalar(c.as_ref()))
                        .expect("created by the dedicated hash function")
                })
                .collect::<Vec<_>>(),
        )
        .map_err(ManifestError::Kzg)?;
    Ok(SegmentCommitment::from(
        setup.kzg.commit(&polynomial).map_err(ManifestError::Kzg)?,
    ))
}

/// A sampler's check of a segment from its manifest alone: extend the 128 source commitments
/// and compare the derived segment commitment with the one in the header.
pub fn check_manifest(
    setup: &DasSetup,
    source: &[RecordCommitment],
    header_commitment: &SegmentCommitment,
) -> Result<(), ManifestError> {
    let all = extend_manifest(setup, source)?;
    if &segment_commitment(setup, &all)? != header_commitment {
        return Err(ManifestError::SegmentCommitment);
    }
    Ok(())
}
