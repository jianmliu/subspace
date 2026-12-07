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

//!
//! Without `std`, only the verifier's side is built ([`Verifier`], derivations, answer and
//! dispute checks, the publish check), for the runtime. Provers (records, openings,
//! encapsulation, decapsulation) need `std`.

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

pub mod challenge;
pub mod curve;
pub mod merkle;
pub mod publish;

use curve::Fr;
use kzg::{G1, G1Mul, G2, G2Mul};
use rust_kzg_blst::consts::{G1_GENERATOR, G2_GENERATOR};
use rust_kzg_blst::types::g1::FsG1;
use rust_kzg_blst::types::g2::FsG2;
#[cfg(feature = "std")]
use {
    kzg::{FFTFr, FFTSettings, Fr as _, KZGSettings},
    rust_kzg_blst::types::fft_settings::FsFFTSettings,
    rust_kzg_blst::types::fr::FsFr,
    rust_kzg_blst::types::kzg_settings::FsKZGSettings,
    rust_kzg_blst::types::poly::FsPoly,
    std::sync::{Arc, OnceLock},
    subspace_kzg::{EMBEDDED_KZG_SETTINGS_BYTES, NUM_G1_POWERS, NUM_G2_POWERS},
};

/// `[τ]_2` of `subspace-kzg`'s embedded parameters (`EMBEDDED_KZG_SETTINGS_BYTES` at
/// `48 · NUM_G1_POWERS + 96`), compressed. A constant, so that the runtime does not link
/// `subspace-kzg` (which is `std` only) or its 1.5 MB of parameters; a test checks it.
pub const TAU_G2: [u8; 96] = [
    0xa7, 0x8b, 0x94, 0x34, 0x2f, 0x7d, 0x47, 0xa9, 0x2f, 0x86, 0x18, 0xd0, 0xcf, 0x60, 0xcd, 0x3f,
    0x8c, 0x77, 0x27, 0x9f, 0xfa, 0xfb, 0x2f, 0x0d, 0x71, 0xe4, 0xbe, 0x07, 0x49, 0x79, 0xf1, 0xb2,
    0xf5, 0x36, 0x00, 0x7e, 0x9d, 0xcd, 0x23, 0x6a, 0xba, 0xab, 0xca, 0xc3, 0x76, 0x99, 0x30, 0x79,
    0x12, 0x24, 0x55, 0x68, 0x39, 0xc0, 0xc3, 0xb5, 0xbf, 0x3f, 0x3b, 0xad, 0x97, 0x27, 0xdf, 0xc5,
    0xc3, 0x32, 0x65, 0x39, 0x88, 0x3a, 0x6b, 0x79, 0x8b, 0xef, 0x53, 0x02, 0x77, 0x6e, 0xde, 0x7b,
    0x93, 0x93, 0x74, 0xa2, 0x36, 0xe9, 0x66, 0x58, 0xb2, 0x69, 0xc3, 0xf4, 0xa2, 0xea, 0x85, 0x9e,
];

/// What a verifier needs from the reference string: `[τ]_2`.
#[derive(Clone)]
pub struct Verifier {
    /// `[τ]_2`.
    pub tau_g2: FsG2,
}

impl Verifier {
    /// `[τ]_2` of the embedded parameters (one point, no other setup).
    pub fn new() -> Self {
        let tau_g2 = FsG2::from_bytes(&TAU_G2).expect("embedded parameters are valid");
        Self { tau_g2 }
    }
}

impl Default for Verifier {
    fn default() -> Self {
        Self::new()
    }
}

/// `e(com − [y]_1, [1]_2) == e(π, [τ]_2 − [x]_2)`.
pub fn check_opening(verifier: &Verifier, com: &FsG1, x: &Fr, y: &Fr, proof: &FsG1) -> bool {
    let s_minus_x = verifier.tau_g2.sub(&G2_GENERATOR.mul(x));
    let com_minus_y = com.sub(&G1_GENERATOR.mul(y));
    rust_kzg_blst::kzg_proofs::pairings_verify(&com_minus_y, &G2_GENERATOR, proof, &s_minus_x)
}

/// Scalars per record (2^15).
pub const RECORD_SCALARS: usize = 1 << 15;

/// The reference string Subspace embeds, with an FFT domain of 2^15.
#[cfg(feature = "std")]
pub struct Setup {
    /// KZG settings (monomial G1 powers, G2 powers).
    pub kzg: FsKZGSettings,
    /// The record domain.
    pub fft: FsFFTSettings,
}

#[cfg(feature = "std")]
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

    /// The verifier's part.
    pub fn verifier(&self) -> Verifier {
        Verifier {
            tau_g2: self.kzg.secret_g2[1],
        }
    }
}

/// A record: its scalars (evaluations on the 2^15 domain), its polynomial, and its commitment.
#[cfg(feature = "std")]
pub struct Record {
    /// The 2^15 scalars.
    pub values: Vec<FsFr>,
    /// The polynomial in coefficient form.
    pub poly: FsPoly,
    /// The KZG commitment.
    pub commitment: FsG1,
}

#[cfg(feature = "std")]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tau_g2_is_the_embedded_one() {
        let off = 48 * NUM_G1_POWERS + 96;
        assert_eq!(&EMBEDDED_KZG_SETTINGS_BYTES[off..off + 96], &TAU_G2[..]);
        assert_eq!(Setup::get().tau_g2().to_bytes(), TAU_G2);
    }

    #[test]
    fn commitment_matches_subspace_kzg() {
        let setup = Setup::get();
        let mut scalars = vec![[0u8; 32]; RECORD_SCALARS];
        for (i, s) in scalars.iter_mut().enumerate() {
            s[1..9].copy_from_slice(&(i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15).to_be_bytes());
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
