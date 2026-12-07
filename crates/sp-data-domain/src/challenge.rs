//! The retrieval challenge `aigg:storage:kzg-we-challenge:v1`: derivations, encapsulation,
//! decapsulation, the answer check, and the disputes D1 and D2.

use crate::curve::{self, Fr, GT_BYTES};
#[cfg(feature = "std")]
use crate::{Record, Setup};
use crate::{Verifier, check_opening};
use alloc::vec::Vec;
use alloc::{format, vec};
use kzg::Fr as _;
use rust_kzg_blst::types::g1::FsG1;
use rust_kzg_blst::types::g2::FsG2;
#[cfg(feature = "std")]
use {
    kzg::{G1, G1Mul, G2, G2Mul},
    rust_kzg_blst::consts::{G1_GENERATOR, G2_GENERATOR},
};

/// The scheme identifier.
pub const SCHEME_ID: &str = "aigg:storage:kzg-we-challenge:v1";

/// `H_T(x) = BLAKE3(LE32(len(T)) ‖ T ‖ x)` with `T = SCHEME_ID ‖ ":" ‖ suffix`.
pub fn tagged(suffix: &str, parts: &[&[u8]]) -> [u8; 32] {
    let tag = format!("{SCHEME_ID}:{suffix}");
    let mut h = blake3::Hasher::new();
    h.update(&(tag.len() as u32).to_le_bytes());
    h.update(tag.as_bytes());
    for p in parts {
        h.update(p);
    }
    *h.finalize().as_bytes()
}

/// `salt_commit = H[salt](salt)`.
pub fn salt_commit(salt: &[u8; 32]) -> [u8; 32] {
    tagged("salt", &[salt])
}

/// The fields of a challenge fixed at commit (the scheme's Section 8.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Commit {
    pub deployment_id: [u8; 32],
    pub object_id: [u8; 32],
    pub respondent_id: [u8; 32],
    pub challenger_id: [u8; 32],
    pub nonce: u64,
    pub salt_commit: [u8; 32],
    /// `ℓ`, the number of constraints.
    pub width: u32,
    pub commit_height: u64,
}

impl Commit {
    /// `challenge_id`.
    pub fn id(&self) -> [u8; 32] {
        tagged(
            "id",
            &[
                &self.deployment_id,
                &self.object_id,
                &self.respondent_id,
                &self.challenger_id,
                &self.nonce.to_le_bytes(),
                &self.salt_commit,
                &self.width.to_le_bytes(),
                &self.commit_height.to_le_bytes(),
            ],
        )
    }
}

/// What the derivations of the scheme's Section 8.3 give: the record and the points.
#[derive(Debug, Clone)]
pub struct Derived {
    pub record_index: u32,
    pub alphas: Vec<Fr>,
    /// Candidates rejected on the way (zero, in a power-of-two subgroup, or repeated).
    pub rejected: u32,
}

/// The scheme's derivations from `challenge_id`, the beacon value `R`, and the salt.
pub fn derive(
    challenge_id: &[u8; 32],
    beacon: &[u8; 32],
    salt: &[u8; 32],
    n_records: u32,
    width: u32,
) -> Derived {
    let seed = tagged("seed", &[challenge_id, beacon, salt]);
    let rec = tagged("rec", &[&seed]);
    let mut idx = [0u8; 16];
    blake3::Hasher::new()
        .update(&rec)
        .finalize_xof()
        .fill(&mut idx);
    let record_index = (u128::from_be_bytes(idx) % u128::from(n_records)) as u32;
    let alpha_seed = tagged("alpha", &[&seed]);
    let mut alphas: Vec<Fr> = Vec::with_capacity(width as usize);
    let mut rejected = 0;
    for j in 1..=width {
        let mut c = 0u32;
        loop {
            let mut x = Vec::with_capacity(40);
            x.extend_from_slice(&alpha_seed);
            x.extend_from_slice(&j.to_le_bytes());
            x.extend_from_slice(&c.to_le_bytes());
            let cand = curve::hash_to_fr(&x);
            if acceptable(&cand, &alphas) {
                alphas.push(cand);
                break;
            }
            rejected += 1;
            c += 1;
        }
    }
    Derived {
        record_index,
        alphas,
        rejected,
    }
}

/// The acceptance rule for a candidate point.
pub fn acceptable(cand: &Fr, accepted: &[Fr]) -> bool {
    !cand.is_zero()
        && !curve::in_power_of_two_subgroup(cand)
        && !accepted.iter().any(|a| a.equals(cand))
}

/// What the challenger publishes (besides salt and the commitment's path).
#[derive(Debug, Clone)]
pub struct Published {
    pub com: [u8; 48],
    pub betas: Vec<[u8; 32]>,
    pub cts: Vec<[u8; 96]>,
    pub key_hash: [u8; 32],
}

fn kem_key(challenge_id: &[u8; 32], shares: &[[u8; GT_BYTES]]) -> [u8; 32] {
    let width = (shares.len() as u32).to_le_bytes();
    let mut parts: Vec<&[u8]> = vec![challenge_id, &width];
    parts.extend(shares.iter().map(|s| s.as_slice()));
    tagged("kem", &parts)
}

/// `key_hash = H[key-hash](k)`.
pub fn key_hash(k: &[u8; 32]) -> [u8; 32] {
    tagged("key-hash", &[k])
}

/// Challenger: computes `β_j = f(α_j)` from the record it holds and encapsulates a key to the
/// constraints. `randomness[j]` (64 bytes each, from a CSPRNG) gives `r_j`. Returns what to
/// publish and the key `k`, which the challenger keeps.
#[cfg(feature = "std")]
pub fn encapsulate(
    setup: &Setup,
    challenge_id: &[u8; 32],
    record: &Record,
    alphas: &[Fr],
    randomness: &[[u8; 64]],
) -> (Published, [u8; 32]) {
    assert_eq!(alphas.len(), randomness.len());
    let mut betas = Vec::new();
    let mut cts = Vec::new();
    let mut shares = Vec::new();
    for (alpha, rnd) in alphas.iter().zip(randomness) {
        let beta = record.evaluate(alpha);
        let mut r = curve::fr_from_be_bytes_mod_r(rnd);
        if r.is_zero() {
            r = Fr::one();
        }
        // ct = r · ([τ]_2 − α·[1]_2)
        let ct = setup.tau_g2().sub(&G2_GENERATOR.mul(alpha)).mul(&r);
        // s = e(r · (com − β·[1]_1), [1]_2)
        let lhs = record.commitment.sub(&G1_GENERATOR.mul(&beta)).mul(&r);
        shares.push(curve::pairing(&lhs, &G2_GENERATOR));
        betas.push(beta.to_bytes());
        cts.push(curve::g2_encode(&ct));
    }
    let k = kem_key(challenge_id, &shares);
    (
        Published {
            com: record.commitment_bytes(),
            betas,
            cts,
            key_hash: key_hash(&k),
        },
        k,
    )
}

/// Why a publication is malformed (the scheme's Section 8.4, check 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Malformed {
    Commitment,
    Beta(usize),
    Ciphertext(usize),
    Width,
}

/// Decoded, checked publication.
pub struct Checked {
    pub com: FsG1,
    pub betas: Vec<Fr>,
    pub cts: Vec<FsG2>,
}

/// The verifier's encoding checks of a publication.
pub fn check_published(p: &Published, width: usize) -> Result<Checked, Malformed> {
    if p.betas.len() != width || p.cts.len() != width {
        return Err(Malformed::Width);
    }
    // The identity is allowed: an all-zero record commits to it. Every share is then the unit
    // of GT and the key is public, which is sound because the record is determined by its
    // commitment (anyone can produce it), as for any constant record (`com = β·[1]_1`).
    let com = curve::g1_decode_or_identity(&p.com).ok_or(Malformed::Commitment)?;
    let betas = p
        .betas
        .iter()
        .enumerate()
        .map(|(j, b)| curve::fr_decode(b).ok_or(Malformed::Beta(j)))
        .collect::<Result<Vec<_>, _>>()?;
    let cts = p
        .cts
        .iter()
        .enumerate()
        .map(|(j, c)| curve::g2_decode(c).ok_or(Malformed::Ciphertext(j)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Checked { com, betas, cts })
}

/// Replica: opens the record at each `α_j` and decapsulates. Returns the key and the openings
/// (kept for a dispute D2 if the key does not match).
#[cfg(feature = "std")]
pub fn decapsulate(
    setup: &Setup,
    challenge_id: &[u8; 32],
    record: &Record,
    alphas: &[Fr],
    cts: &[FsG2],
) -> ([u8; 32], Vec<FsG1>) {
    let proofs: Vec<FsG1> = alphas.iter().map(|a| record.open(setup, a)).collect();
    let shares: Vec<[u8; GT_BYTES]> = proofs
        .iter()
        .zip(cts)
        .map(|(p, ct)| curve::pairing(p, ct))
        .collect();
    (kem_key(challenge_id, &shares), proofs)
}

/// The verifier's answer check: one tagged hash.
pub fn answer_ok(published_key_hash: &[u8; 32], answer: &[u8; 32]) -> bool {
    &key_hash(answer) == published_key_hash
}

/// D1: the respondent shows `f(α_j) = β' ≠ β_j`. Upheld means `ChallengerFault`.
pub fn dispute_d1(
    verifier: &Verifier,
    checked: &Checked,
    alpha: &Fr,
    j: usize,
    beta_prime: &Fr,
    proof: &FsG1,
) -> bool {
    !beta_prime.equals(&checked.betas[j])
        && check_opening(verifier, &checked.com, alpha, beta_prime, proof)
}

/// Outcome of D2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum D2 {
    /// An opening did not verify: no effect.
    Rejected,
    /// The key derived from valid openings does not match: `ChallengerFault`.
    ChallengerFault,
    /// It matches: `Passed` (the respondent could have answered).
    Passed,
}

/// D2: the respondent submits openings at every `α_j` for the published `β_j`.
pub fn dispute_d2(
    verifier: &Verifier,
    challenge_id: &[u8; 32],
    checked: &Checked,
    alphas: &[Fr],
    published_key_hash: &[u8; 32],
    proofs: &[FsG1],
) -> D2 {
    if proofs.len() != alphas.len() {
        return D2::Rejected;
    }
    for ((alpha, beta), proof) in alphas.iter().zip(&checked.betas).zip(proofs) {
        if !check_opening(verifier, &checked.com, alpha, beta, proof) {
            return D2::Rejected;
        }
    }
    let shares: Vec<[u8; GT_BYTES]> = proofs
        .iter()
        .zip(&checked.cts)
        .map(|(p, ct)| curve::pairing(p, ct))
        .collect();
    if &key_hash(&kem_key(challenge_id, &shares)) == published_key_hash {
        D2::Passed
    } else {
        D2::ChallengerFault
    }
}
