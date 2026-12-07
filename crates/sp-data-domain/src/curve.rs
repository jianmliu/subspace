//! BLS12-381 helpers over `blst` and `rust-kzg-blst`: strict decoding, pairings with a pinned
//! `GT` encoding, hashing to `Fr`, and the subgroup test for challenge points.

use blst::*;
use kzg::Fr as _;
use rust_kzg_blst::types::fr::FsFr;
use rust_kzg_blst::types::g1::FsG1;
use rust_kzg_blst::types::g2::FsG2;

/// The scalar field.
pub type Fr = FsFr;

/// Bytes of a `GT` element in the pinned encoding (`blst_bendian_from_fp12`).
pub const GT_BYTES: usize = 576;

/// `OS2IP(bytes) mod r`, for any length (the scheme's `HashToFr` uses 64 bytes).
pub fn fr_from_be_bytes_mod_r(bytes: &[u8]) -> Fr {
    let mut s = blst_scalar::default();
    let mut f = blst_fr::default();
    unsafe {
        blst_scalar_from_be_bytes(&mut s, bytes.as_ptr(), bytes.len());
        blst_fr_from_scalar(&mut f, &s);
    }
    FsFr(f)
}

/// `HashToFr(x) = OS2IP(BLAKE3-XOF(x, 64)) mod r`.
pub fn hash_to_fr(x: &[u8]) -> Fr {
    let mut out = [0u8; 64];
    blake3::Hasher::new()
        .update(x)
        .finalize_xof()
        .fill(&mut out);
    fr_from_be_bytes_mod_r(&out)
}

/// A canonical scalar: 32 bytes big-endian, below `r`.
pub fn fr_decode(bytes: &[u8; 32]) -> Option<Fr> {
    FsFr::from_bytes(bytes).ok()
}

/// Whether `x^(2^32) = 1`, i.e. `x` lies in a power-of-two roots-of-unity subgroup of `Fr`
/// (BLS12-381's `Fr` has 2-adicity 32).
pub fn in_power_of_two_subgroup(x: &Fr) -> bool {
    let mut y = *x;
    for _ in 0..32 {
        y = y.sqr();
    }
    y.is_one()
}

/// A `G1` point from 48 compressed bytes: canonical, on the curve, in the subgroup, not the
/// identity.
pub fn g1_decode(bytes: &[u8; 48]) -> Option<FsG1> {
    let mut aff = blst_p1_affine::default();
    let mut p = blst_p1::default();
    unsafe {
        if blst_p1_uncompress(&mut aff, bytes.as_ptr()) != BLST_ERROR::BLST_SUCCESS {
            return None;
        }
        blst_p1_from_affine(&mut p, &aff);
        if !blst_p1_in_g1(&p) || blst_p1_is_inf(&p) {
            return None;
        }
    }
    Some(FsG1(p))
}

/// A `G1` point from 48 compressed bytes: canonical, on the curve, in the subgroup, and the
/// identity allowed. For KZG commitments and openings in the publish check: an all-zero record
/// commits to the identity and opens to it at every point, and the check stays sound with it.
pub fn g1_decode_or_identity(bytes: &[u8; 48]) -> Option<FsG1> {
    let mut aff = blst_p1_affine::default();
    let mut p = blst_p1::default();
    unsafe {
        if blst_p1_uncompress(&mut aff, bytes.as_ptr()) != BLST_ERROR::BLST_SUCCESS {
            return None;
        }
        blst_p1_from_affine(&mut p, &aff);
        if !blst_p1_in_g1(&p) {
            return None;
        }
    }
    Some(FsG1(p))
}

/// A `G2` point from 96 compressed bytes, with the same checks.
pub fn g2_decode(bytes: &[u8; 96]) -> Option<FsG2> {
    let mut aff = blst_p2_affine::default();
    let mut p = blst_p2::default();
    unsafe {
        if blst_p2_uncompress(&mut aff, bytes.as_ptr()) != BLST_ERROR::BLST_SUCCESS {
            return None;
        }
        blst_p2_from_affine(&mut p, &aff);
        if !blst_p2_in_g2(&p) || blst_p2_is_inf(&p) {
            return None;
        }
    }
    Some(FsG2(p))
}

/// 96-byte compressed encoding of a `G2` point.
pub fn g2_encode(p: &FsG2) -> [u8; 96] {
    let mut out = [0u8; 96];
    unsafe { blst_p2_compress(out.as_mut_ptr(), &p.0) };
    out
}

/// `e(p, q)` in the pinned 576-byte encoding.
pub fn pairing(p: &FsG1, q: &FsG2) -> [u8; GT_BYTES] {
    let mut pa = blst_p1_affine::default();
    let mut qa = blst_p2_affine::default();
    let mut out = [0u8; GT_BYTES];
    unsafe {
        blst_p1_to_affine(&mut pa, &p.0);
        blst_p2_to_affine(&mut qa, &q.0);
        let gt = blst_fp12::miller_loop(&qa, &pa).final_exp();
        blst_bendian_from_fp12(out.as_mut_ptr(), &gt);
    }
    out
}
