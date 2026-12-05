//! Strict decoding and hashing helpers over `blst` (as in `sp-data-domain`'s `curve`).

use blst::{
    BLST_ERROR, blst_fr, blst_fr_from_scalar, blst_p1, blst_p1_affine, blst_p1_from_affine,
    blst_p1_in_g1, blst_p1_uncompress, blst_scalar, blst_scalar_from_be_bytes,
};
use kzg::Fr as _;
use rust_kzg_blst::types::fr::FsFr;
use rust_kzg_blst::types::g1::FsG1;

/// A `G1` point from 48 compressed bytes: canonical, on the curve, and in the prime-order
/// subgroup. The identity is accepted (it is the commitment of the zero record and the proof
/// of a zero polynomial).
pub(crate) fn g1_decode(bytes: &[u8; 48]) -> Option<FsG1> {
    let mut aff = blst_p1_affine::default();
    let mut p = blst_p1::default();
    // SAFETY: valid pointers to initialised values of the right types and sizes.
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

/// A canonical scalar: 32 bytes big-endian, below `r`.
pub(crate) fn fr_decode(bytes: &[u8; 32]) -> Option<FsFr> {
    FsFr::from_bytes(bytes).ok()
}

/// `OS2IP(BLAKE3-XOF(data, 64)) mod r`.
pub(crate) fn hash_to_fr(hasher: &blake3::Hasher) -> FsFr {
    let mut out = [0u8; 64];
    hasher.finalize_xof().fill(&mut out);
    let mut s = blst_scalar::default();
    let mut f = blst_fr::default();
    // SAFETY: valid pointers; `out` has the stated length.
    unsafe {
        blst_scalar_from_be_bytes(&mut s, out.as_ptr(), out.len());
        blst_fr_from_scalar(&mut f, &s);
    }
    FsFr(f)
}
