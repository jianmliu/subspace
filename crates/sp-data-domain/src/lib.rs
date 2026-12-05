//! PoC-5 for AIP-4, step 1: the cryptography of Data Domain challenges on Subspace records.
//!
//! - [`Record`]: a record of the `subspace-record-v1` profile, 2^15 scalars, as a polynomial
//!   and its KZG commitment, computed as the archiver computes source-record commitments.
//! - [`challenge`]: the retrieval challenge of `aigg:storage:kzg-we-challenge:v1`: tagged
//!   hashes, derivation of the record index and of evaluation points outside every
//!   power-of-two subgroup, witness-encryption encapsulation (challenger) and decapsulation
//!   (replica), the answer check, and the disputes D1 and D2.
//! - [`publish`]: the publish challenge of AIP-4 Section 5a with a Fiat–Shamir point
//!   (PoC-5 design, Section 5.4): a published record checked against its commitment.
//! - [`merkle`]: the registry's root over an object's record commitments.
//!
//! Encodings pinned here (the scheme's open issues 1 and 2): `GT` elements as the 576-byte
//! `blst_bendian_from_fp12` serialization; record scalars as the archiver's 32-byte
//! big-endian field elements, interpolated over the 2^15 domain in natural order.

pub mod challenge;
pub mod curve;
pub mod merkle;
pub mod publish;

use curve::Fr;
use kzg::{FFTFr, FFTSettings, Fr as _, G1, G2, KZGSettings};
use rust_kzg_blst::types::fft_settings::FsFFTSettings;
use rust_kzg_blst::types::fr::FsFr;
use rust_kzg_blst::types::g1::FsG1;
use rust_kzg_blst::types::g2::FsG2;
use rust_kzg_blst::types::kzg_settings::FsKZGSettings;
use rust_kzg_blst::types::poly::FsPoly;
use std::sync::{Arc, OnceLock};
use subspace_kzg::{EMBEDDED_KZG_SETTINGS_BYTES, NUM_G1_POWERS, NUM_G2_POWERS};

/// Scalars per record (2^15).
pub const RECORD_SCALARS: usize = 1 << 15;

/// The reference string Subspace embeds, with an FFT domain of 2^15.
pub struct Setup {
    /// KZG settings (monomial G1 powers, G2 powers).
    pub kzg: FsKZGSettings,
    /// The record domain.
    pub fft: FsFFTSettings,
}

impl Setup {
    fn load() -> Self {
        let (g1_bytes, g2_bytes) = EMBEDDED_KZG_SETTINGS_BYTES.split_at(48 * NUM_G1_POWERS);
        let secret_g1 = g1_bytes
            .as_chunks::<48>()
            .0
            .iter()
            .map(|b| FsG1::from_bytes(b))
            .collect::<Result<Vec<_>, _>>()
            .expect("embedded parameters are valid");
        let secret_g2 = g2_bytes
            .as_chunks::<96>()
            .0
            .iter()
            .map(|b| FsG2::from_bytes(b))
            .collect::<Result<Vec<_>, _>>()
            .expect("embedded parameters are valid");
        assert_eq!(secret_g2.len(), NUM_G2_POWERS);
        let fft = FsFFTSettings::new(RECORD_SCALARS.ilog2() as usize).expect("valid scale");
        // As `subspace-kzg` builds it (its `bytes_to_kzg_settings`).
        let kzg = FsKZGSettings {
            fs: FsFFTSettings::new((NUM_G1_POWERS - 1).ilog2() as usize).expect("valid scale"),
            secret_g1,
            secret_g2,
            precomputation: None,
        };
        Self { kzg, fft }
    }

    /// The shared instance (loading takes about a second).
    pub fn get() -> Arc<Setup> {
        static SETUP: OnceLock<Arc<Setup>> = OnceLock::new();
        SETUP.get_or_init(|| Arc::new(Self::load())).clone()
    }

    /// `[τ]_2`.
    pub fn tau_g2(&self) -> &FsG2 {
        &self.kzg.secret_g2[1]
    }
}

/// A record: its scalars (evaluations on the 2^15 domain), its polynomial, and its commitment.
pub struct Record {
    /// The 2^15 scalars.
    pub values: Vec<FsFr>,
    /// The polynomial in coefficient form.
    pub poly: FsPoly,
    /// The KZG commitment.
    pub commitment: FsG1,
}

impl Record {
    /// From 2^15 canonical 32-byte big-endian scalars.
    pub fn from_scalars(setup: &Setup, scalars: &[[u8; 32]]) -> Result<Self, String> {
        if scalars.len() != RECORD_SCALARS {
            return Err(format!("expected {RECORD_SCALARS} scalars"));
        }
        let values = scalars
            .iter()
            .map(|b| FsFr::from_bytes(b))
            .collect::<Result<Vec<_>, _>>()?;
        let coeffs = setup.fft.fft_fr(&values, true)?;
        let poly = FsPoly { coeffs };
        let commitment = setup.kzg.commit_to_poly(&poly)?;
        Ok(Self {
            values,
            poly,
            commitment,
        })
    }

    /// From payload bytes: 31-byte chunks, each a safe scalar (the archiver's mapping),
    /// zero-padded to a full record.
    pub fn from_payload(setup: &Setup, payload: &[u8]) -> Result<Self, String> {
        if payload.len() > RECORD_SCALARS * 31 {
            return Err("payload longer than a record".into());
        }
        let mut scalars = vec![[0u8; 32]; RECORD_SCALARS];
        for (s, chunk) in scalars.iter_mut().zip(payload.chunks(31)) {
            s[1..1 + chunk.len()].copy_from_slice(chunk);
        }
        Self::from_scalars(setup, &scalars)
    }

    /// The commitment's 48-byte encoding.
    pub fn commitment_bytes(&self) -> [u8; 48] {
        self.commitment.to_bytes()
    }

    /// `f(x)`.
    pub fn evaluate(&self, x: &Fr) -> Fr {
        kzg::Poly::eval(&self.poly, x)
    }

    /// A KZG opening at an arbitrary point: one division by `(X − x)` and one 2^15-point MSM.
    pub fn open(&self, setup: &Setup, x: &Fr) -> FsG1 {
        setup
            .kzg
            .compute_proof_single(&self.poly, x)
            .expect("non-empty polynomial")
    }
}

/// `e(com − [y]_1, [1]_2) == e(π, [τ]_2 − [x]_2)`.
pub fn check_opening(setup: &Setup, com: &FsG1, x: &Fr, y: &Fr, proof: &FsG1) -> bool {
    setup
        .kzg
        .check_proof_single(com, proof, x, y)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commitment_matches_subspace_kzg() {
        let setup = Setup::get();
        let mut scalars = vec![[0u8; 32]; RECORD_SCALARS];
        for (i, s) in scalars.iter_mut().enumerate() {
            s[1..9].copy_from_slice(&(i as u64 * 0x9e37_79b9_7f4a_7c15).to_be_bytes());
            s[30] = (i % 251) as u8;
        }
        let rec = Record::from_scalars(&setup, &scalars).unwrap();
        let kzg = subspace_kzg::Kzg::new();
        let ss: Vec<subspace_kzg::Scalar> = scalars
            .iter()
            .map(|b| subspace_kzg::Scalar::try_from(b).unwrap())
            .collect();
        let poly = kzg.poly(&ss).unwrap();
        let com = kzg.commit(&poly).unwrap();
        assert_eq!(com.to_bytes(), rec.commitment_bytes());
        // And the domain openings agree: value i is f(ω^i).
        let w = kzg.create_witness(&poly, RECORD_SCALARS, 5).unwrap();
        assert!(kzg.verify(&com, RECORD_SCALARS, 5, &ss[5], &w));
    }
}
