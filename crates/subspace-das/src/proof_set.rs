//! FK20 multi-proofs of a row, the proof-set format, and its batched check.
//!
//! A group's multi-proof is the KZG proof that `f` agrees on the coset `x_g · H` (`x_g = ω^g`,
//! `H = ⟨ζ⟩` the 16th roots of unity, `ζ = ω^4096`) with the polynomial `I_g` of degree < 16
//! interpolating the group's cells: `π_g = [q_g(τ)]_1` with
//! `f(X) − I_g(X) = q_g(X) · (X^16 − x_g^16)`. It is checked by
//! `e(C − [I_g(τ)]_1, [1]_2) = e(π_g, [τ^16 − x_g^16]_2)`.

use crate::curve::{g1_decode, hash_to_fr};
use crate::grid::{CELLS_PER_GROUP, COLUMNS, GROUPS_PER_ROW, GroupIndex};
use crate::row::{ExtendedRow, Row};
use crate::setup::DasSetup;
use kzg::{FFTFr, FK20MultiSettings, Fr as _, G1, G1LinComb, G1Mul, KZGSettings};
use rust_kzg_blst::kzg_proofs::pairings_verify;
use rust_kzg_blst::types::fr::FsFr;
use rust_kzg_blst::types::g1::FsG1;
use rust_kzg_blst::types::poly::FsPoly;

/// Bytes per proof (compressed G1).
pub const PROOF_BYTES: usize = 48;
/// Bytes of a proof set: 4,096 × 48 = 196,608 (192 KiB).
pub const PROOF_SET_BYTES: usize = GROUPS_PER_ROW * PROOF_BYTES;
/// Domain separator of the batched check's Fiat–Shamir challenge.
pub const BATCH_DOMAIN: &[u8] = b"aip7-proof-set-batch-v1";

/// The multi-proofs of all 4,096 groups of a row, in **natural group order**: proof `g` at
/// bytes `48·g .. 48·g + 48` of the encoding. (`rust-kzg`'s `data_availability` would give
/// them bit-reversed; see [`GroupIndex::bit_reversed`].)
#[derive(Debug, Clone, PartialEq)]
pub struct ProofSet {
    proofs: Vec<FsG1>,
    bytes: Vec<u8>,
}

impl ProofSet {
    /// The writer's computation: all 4,096 multi-proofs by FK20 (Feist–Khovratovich), via
    /// `rust-kzg`'s `FsFK20MultiSettings::data_availability_optimized`, whose output is in
    /// natural order of `x_g^16 = ω^(16g)`, hence of `g`.
    pub fn compute(setup: &DasSetup, row: &Row) -> Self {
        let proofs = setup
            .fk20()
            .data_availability_optimized(&row.poly)
            .expect("row has 2^15 coefficients");
        assert_eq!(proofs.len(), GROUPS_PER_ROW);
        Self::from_proofs(proofs)
    }

    /// From proofs in natural group order.
    pub fn from_proofs(proofs: Vec<FsG1>) -> Self {
        assert_eq!(proofs.len(), GROUPS_PER_ROW);
        let bytes = proofs.iter().flat_map(|p| p.to_bytes()).collect();
        Self { proofs, bytes }
    }

    /// Strict decoding of a received proof set: exact length, every point canonical, on the
    /// curve and in the subgroup.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() != PROOF_SET_BYTES {
            return Err(format!(
                "expected {PROOF_SET_BYTES} bytes, got {}",
                bytes.len()
            ));
        }
        let proofs = bytes
            .as_chunks::<PROOF_BYTES>()
            .0
            .iter()
            .enumerate()
            .map(|(g, b)| g1_decode(b).ok_or_else(|| format!("proof {g} is not a G1 point")))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            proofs,
            bytes: bytes.to_vec(),
        })
    }

    /// The 192 KiB encoding.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The proofs, in natural group order.
    pub fn proofs(&self) -> &[FsG1] {
        &self.proofs
    }

    /// One group's proof.
    pub fn proof(&self, group: GroupIndex) -> &FsG1 {
        &self.proofs[usize::from(group.get())]
    }

    /// One group's proof as bytes.
    pub fn proof_bytes(&self, group: GroupIndex) -> [u8; PROOF_BYTES] {
        let g = usize::from(group.get());
        self.bytes[g * PROOF_BYTES..(g + 1) * PROOF_BYTES]
            .try_into()
            .expect("length is correct")
    }

    /// Replace one proof (for adversarial tests).
    pub fn with_proof(mut self, group: GroupIndex, proof: FsG1) -> Self {
        let g = usize::from(group.get());
        self.proofs[g] = proof;
        self.bytes[g * PROOF_BYTES..(g + 1) * PROOF_BYTES].copy_from_slice(&proof.to_bytes());
        self
    }
}

/// One group's multi-proof on demand: a division by `X^16 − x_g^16` and one MSM of about
/// 2^15 points (`compute_proof_multi`), what a server would pay per sample without proof sets.
pub fn group_proof(setup: &DasSetup, row: &Row, group: GroupIndex) -> FsG1 {
    setup
        .ks
        .compute_proof_multi(
            &row.poly,
            &setup.root(usize::from(group.get())),
            CELLS_PER_GROUP,
        )
        .expect("non-empty polynomial, c a power of two")
}

/// Check one group's multi-proof against the row commitment with `rust-kzg`'s
/// `check_proof_multi(C, π, x_g, ys, 16)`: an inverse FFT of 16 cells, a 16-point MSM for
/// `[I_g(τ)]_1`, `[x_g^16]_2`, and two pairings.
pub fn verify_group(
    setup: &DasSetup,
    commitment: &FsG1,
    group: GroupIndex,
    cells: &[FsFr; CELLS_PER_GROUP],
    proof: &FsG1,
) -> bool {
    setup
        .ks
        .check_proof_multi(
            commitment,
            proof,
            &setup.root(usize::from(group.get())),
            cells,
            CELLS_PER_GROUP,
        )
        .unwrap_or(false)
}

/// Batched check of a whole proof set against the row commitment `C` and the extended row,
/// with one random linear combination (the "universal verification" of EIP-7594's
/// `verify_cell_kzg_proof_batch`, specialised to one commitment).
///
/// Algorithm. For each group `g` the check is
/// `e(C − [I_g(τ)]_1 + x_g^16 · π_g, [1]_2) = e(π_g, [τ^16]_2)`
/// (move `x_g^16 · π_g` across). With random weights `r_g`, all 4,096 hold (except with
/// probability about 4,096 / r) iff
///
/// `e(R·C − [A(τ)]_1 + Σ r_g x_g^16 π_g, [1]_2) = e(Σ r_g π_g, [τ^16]_2)`,
///
/// where `R = Σ r_g` and `A(X) = Σ r_g I_g(X)`, a polynomial of degree < 16:
///
/// 1. `r_g = r^g`, with `r = HashToFr(BLAKE3-XOF(BATCH_DOMAIN ‖ C ‖ cells ‖ proof set))`,
///    so the weights depend on everything checked (Fiat–Shamir, as EIP-7594). Powers of one
///    `r` suffice: a false set passes only if `r` is a root of a nonzero polynomial of degree
///    < 4,096.
/// 2. `I_g`: the inverse FFT of the 16 cells over `H` gives `c_{g,k}` with
///    `I_g(x_g ζ^j) = Σ_k c_{g,k} ζ^{jk}`, so `I_g(X) = Σ_k c_{g,k} x_g^{−k} X^k`; and
///    `A_k = Σ_g r_g c_{g,k} ω^{−gk}`. 4,096 FFTs of size 16 and 2 × 65,536 field
///    multiplications.
/// 3. Two MSMs of 4,096 points (`Σ r_g π_g` and `Σ r_g ω^(16g) π_g`), one 16-point MSM for
///    `[A(τ)]_1`, one scalar multiplication of `C`, and one two-pairing check.
///
/// Proofs must be in the subgroup ([`ProofSet::from_bytes`] checks), as must `C`.
pub fn verify_proof_set(
    setup: &DasSetup,
    commitment: &FsG1,
    row: &ExtendedRow,
    proof_set: &ProofSet,
) -> bool {
    if row.cells.len() != COLUMNS || proof_set.proofs.len() != GROUPS_PER_ROW {
        return false;
    }
    // 1. Fiat–Shamir weights.
    let mut hasher = blake3::Hasher::new();
    hasher.update(BATCH_DOMAIN);
    hasher.update(&commitment.to_bytes());
    for cell in &row.cells {
        hasher.update(&cell.to_bytes());
    }
    hasher.update(&proof_set.bytes);
    let r = hash_to_fr(&hasher);
    let mut weights = Vec::with_capacity(GROUPS_PER_ROW);
    let mut acc = FsFr::one();
    for _ in 0..GROUPS_PER_ROW {
        weights.push(acc);
        acc = acc.mul(&r);
    }

    // 2. The aggregated interpolation polynomial A and R = Σ r_g.
    let mut aggregate = vec![FsFr::zero(); CELLS_PER_GROUP];
    let mut sum_weights = FsFr::zero();
    let mut ys = [FsFr::zero(); CELLS_PER_GROUP];
    for (g, weight) in weights.iter().enumerate() {
        for (j, y) in ys.iter_mut().enumerate() {
            *y = row.cells[g + j * GROUPS_PER_ROW];
        }
        let coeffs = match setup.ks.fs.fft_fr(&ys, true) {
            Ok(c) => c,
            Err(_) => return false,
        };
        for (k, (a, c)) in aggregate.iter_mut().zip(coeffs.iter()).enumerate() {
            // ω^{−gk} = ω^{(2^16 − gk mod 2^16)}
            let inv_x_pow = setup.root(COLUMNS - (g * k) % COLUMNS);
            *a = a.add(&weight.mul(&c.mul(&inv_x_pow)));
        }
        sum_weights = sum_weights.add(weight);
    }
    let a_commitment = match setup.ks.commit_to_poly(&FsPoly { coeffs: aggregate }) {
        Ok(c) => c,
        Err(_) => return false,
    };

    // 3. MSMs and the pairing check.
    let shifted_weights: Vec<FsFr> = weights
        .iter()
        .enumerate()
        .map(|(g, w)| w.mul(&setup.root(CELLS_PER_GROUP * g)))
        .collect();
    let sum_proofs = FsG1::g1_lincomb(&proof_set.proofs, &weights, GROUPS_PER_ROW, None);
    let sum_shifted = FsG1::g1_lincomb(&proof_set.proofs, &shifted_weights, GROUPS_PER_ROW, None);
    let lhs = commitment
        .mul(&sum_weights)
        .sub(&a_commitment)
        .add_or_dbl(&sum_shifted);
    pairings_verify(&lhs, setup.g2_generator(), &sum_proofs, setup.tau_c_g2())
}
