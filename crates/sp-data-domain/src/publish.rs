//! Publish challenges (AIP-4 Section 5a) with a Fiat–Shamir point (PoC-5 design, Section 5.4).
//!
//! The respondent publishes a record's 2^15 scalars on chain with an opening at
//! `z = HashToFr(H(com ‖ BLAKE3(data)))`. The runtime evaluates the published values'
//! polynomial at `z` by the barycentric formula over the 2^15 domain and checks the opening.
//! Wrong data would need `z` to be one of at most 2^15 roots of a nonzero polynomial.
//!
//! The same statement ("these 2^15 scalars are the values of the polynomial committed in `com`")
//! is what an operator checks at ingestion and a reader checks on a read, so the same
//! non-interactive proof `(y, π)` serves all three (PoC-5 `poc5_fs_ingest`): the writer computes
//! it once per record and sends it with the record, the operator verifies it ([`verify_encoded`])
//! instead of recomputing the commitment, stores it, returns it with every read, and reuses it to
//! answer a publish challenge. The point depends only on `com` and the data, not on who checks or
//! why, and the proof is unique for a given `(com, data)`, so reusing it reveals nothing and
//! cannot be replayed for other data.

use crate::curve::{self, Fr};
use crate::{RECORD_SCALARS, Verifier, check_opening};
#[cfg(feature = "std")]
use crate::{Record, Setup};
use alloc::vec::Vec;
use kzg::{FFTSettings, Fr as _};
use rust_kzg_blst::types::fft_settings::FsFFTSettings;
use rust_kzg_blst::types::g1::FsG1;

/// Domain tag of the Fiat–Shamir point.
pub const POINT_TAG: &[u8] = b"autonomys-data-domain-publish-point-v1";

/// The point for a commitment and the published scalars.
pub fn point(com: &[u8; 48], data: &[[u8; 32]]) -> Fr {
    let mut h = blake3::Hasher::new();
    for s in data {
        h.update(s);
    }
    let data_hash = h.finalize();
    let mut x = Vec::with_capacity(POINT_TAG.len() + 80);
    x.extend_from_slice(POINT_TAG);
    x.extend_from_slice(com);
    x.extend_from_slice(data_hash.as_bytes());
    curve::hash_to_fr(&x)
}

/// Respondent: `(y, π)` for its record and the published data (its own scalars).
#[cfg(feature = "std")]
pub fn answer(setup: &Setup, record: &Record) -> (Fr, FsG1) {
    let data: Vec<[u8; 32]> = record.values.iter().map(|v| v.to_bytes()).collect();
    let z = point(&record.commitment_bytes(), &data);
    (record.evaluate(&z), record.open(setup, &z))
}

/// Barycentric evaluation at `z` of the polynomial whose values on the domain `ω^i`
/// (natural order) are `values`: `f(z) = (z^n − 1)/n · Σ v_i ω^i / (z − ω^i)`.
/// `None` if `z` is in the domain (then `f(z)` is a value; not reachable with a hashed point
/// except with negligible probability).
pub fn evaluate_barycentric(values: &[Fr], z: &Fr) -> Option<Fr> {
    let n = values.len();
    if !n.is_power_of_two() {
        return None;
    }
    let fft = FsFFTSettings::new(n.ilog2() as usize).ok()?;
    let roots: Vec<Fr> = (0..n)
        .map(|i| fft.get_expanded_roots_of_unity_at(i))
        .collect();
    let mut den: Vec<Fr> = roots.iter().map(|w| z.sub(w)).collect();
    if den.iter().any(|d| d.is_zero()) {
        return None;
    }
    // Batch inversion (Montgomery's trick): one inversion for all n denominators.
    let mut prefix = Vec::with_capacity(n);
    let mut acc = Fr::one();
    for d in &den {
        prefix.push(acc);
        acc = acc.mul(d);
    }
    let mut inv = acc.inverse();
    for i in (0..n).rev() {
        let d = den[i];
        den[i] = inv.mul(&prefix[i]);
        inv = inv.mul(&d);
    }
    let mut sum = Fr::zero();
    for ((v, w), d) in values.iter().zip(&roots).zip(&den) {
        sum = sum.add(&v.mul(w).mul(d));
    }
    let zn = z.pow(n).sub(&Fr::one());
    let n_inv = Fr::from_u64(n as u64).inverse();
    Some(zn.mul(&n_inv).mul(&sum))
}

/// Why a publish answer fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishError {
    Length,
    Scalar(usize),
    Commitment,
    WrongValue,
    BadOpening,
    /// `y` is not a canonical scalar or `π` is not a valid `G1` point (encoded form only).
    Encoding,
}

/// The runtime's check of a publish answer.
pub fn verify(
    verifier: &Verifier,
    com_bytes: &[u8; 48],
    data: &[[u8; 32]],
    y: &Fr,
    proof: &FsG1,
) -> Result<(), PublishError> {
    if data.len() != RECORD_SCALARS {
        return Err(PublishError::Length);
    }
    let values = data
        .iter()
        .enumerate()
        .map(|(i, b)| curve::fr_decode(b).ok_or(PublishError::Scalar(i)))
        .collect::<Result<Vec<_>, _>>()?;
    // The identity is allowed: an all-zero record commits to it (and opens to it).
    let com = curve::g1_decode_or_identity(com_bytes).ok_or(PublishError::Commitment)?;
    let z = point(com_bytes, data);
    let fz = evaluate_barycentric(&values, &z).ok_or(PublishError::WrongValue)?;
    if !fz.equals(y) {
        return Err(PublishError::WrongValue);
    }
    if !check_opening(verifier, &com, &z, y, proof) {
        return Err(PublishError::BadOpening);
    }
    Ok(())
}

/// [`verify`] from the encoded `y` (32-byte canonical scalar) and `π` (48-byte compressed `G1`,
/// in the subgroup; the identity allowed, as for an all-zero record).
pub fn verify_encoded(
    verifier: &Verifier,
    com_bytes: &[u8; 48],
    data: &[[u8; 32]],
    y: &[u8; 32],
    proof: &[u8; 48],
) -> Result<(), PublishError> {
    let y = curve::fr_decode(y).ok_or(PublishError::Encoding)?;
    let proof = curve::g1_decode_or_identity(proof).ok_or(PublishError::Encoding)?;
    verify(verifier, com_bytes, data, &y, &proof)
}
