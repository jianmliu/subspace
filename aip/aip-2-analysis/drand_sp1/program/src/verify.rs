//! Verification of drand quicknet beacons (scheme bls-unchained-g1-rfc9380): signature in G1,
//! public key in G2, message SHA-256(round as 8-byte big-endian), hashed to G1 with RFC 9380
//! (DST "BLS_SIG_BLS12381G1_XMD:SHA-256_SSWU_RO_NUL_"). A beacon is valid iff
//! e(sig, g2) == e(H(m), pk).
//!
//! Input `DRND1`: mode (u8: 0 = each beacon separately, 1 = batch), public key (96 bytes,
//! compressed G2), n (u32 LE), then n records of round (u64 BE) and signature (48 bytes).
//! Batch mode checks e(sum r_i sig_i, -g2) * e(sum r_i H(m_i), pk) == 1 with 128-bit r_i derived
//! by SHA-256 from the whole input after every point is decompressed and subgroup-checked.
use alloc::vec::Vec;
use bls12_381::hash_to_curve::{ExpandMsgXmd, HashToCurve};
use bls12_381::{multi_miller_loop, G1Affine, G1Projective, G2Affine, G2Prepared, Gt};
use sha2::{Digest, Sha256};

const DST: &[u8] = b"BLS_SIG_BLS12381G1_XMD:SHA-256_SSWU_RO_NUL_";

fn hash_round(round: u64) -> G1Projective {
    let msg = Sha256::digest(&round.to_be_bytes());
    // SP1's patched bls12_381 takes the message as a list of parts
    #[cfg(feature = "sp1-patch")]
    return <G1Projective as HashToCurve<ExpandMsgXmd<Sha256>>>::hash_to_curve([msg.as_slice()], DST);
    #[cfg(not(feature = "sp1-patch"))]
    <G1Projective as HashToCurve<ExpandMsgXmd<Sha256>>>::hash_to_curve(msg.as_slice(), DST)
}

/// 128-bit scalar multiplication by double-and-add (the crate's `*` always runs 255 bits).
fn mul128(p: &G1Projective, k: u128) -> G1Projective {
    let mut acc = G1Projective::identity();
    for i in (0..128).rev() {
        acc = acc.double();
        if (k >> i) & 1 == 1 { acc += p; }
    }
    acc
}

/// Pippenger multi-scalar multiplication with 128-bit scalars and c-bit windows.
fn msm128(points: &[G1Projective], scalars: &[u128]) -> G1Projective {
    let n = points.len();
    let c: usize = if n < 32 { 3 } else if n < 256 { 5 } else if n < 2048 { 7 } else { 9 };
    let windows = (128 + c - 1) / c;
    let mut acc = G1Projective::identity();
    for w in (0..windows).rev() {
        for _ in 0..c { acc = acc.double(); }
        let mut buckets = alloc::vec![G1Projective::identity(); (1 << c) - 1];
        for (p, k) in points.iter().zip(scalars.iter()) {
            let d = ((k >> (w * c)) & ((1u128 << c) - 1)) as usize;
            if d != 0 { buckets[d - 1] += p; }
        }
        let mut running = G1Projective::identity();
        let mut total = G1Projective::identity();
        for b in buckets.iter().rev() {
            running += b;
            total += running;
        }
        acc += total;
    }
    acc
}

pub fn verify(input: &[u8]) -> (bool, [u8; 32]) {
    assert!(&input[..5] == b"DRND1");
    let mode = input[5];
    let pk_bytes: [u8; 96] = input[6..102].try_into().unwrap();
    let n = u32::from_le_bytes(input[102..106].try_into().unwrap()) as usize;
    let digest: [u8; 32] = Sha256::digest(input).into();
    let pk = G2Affine::from_compressed(&pk_bytes).unwrap();   // includes the subgroup check
    let pk_prep = G2Prepared::from(pk);
    let neg_g2 = G2Prepared::from(-G2Affine::generator());
    let mut sigs = Vec::with_capacity(n);
    let mut hashes = Vec::with_capacity(n);
    for i in 0..n {
        let off = 106 + i * 56;
        let round = u64::from_be_bytes(input[off..off + 8].try_into().unwrap());
        let sig_bytes: [u8; 48] = input[off + 8..off + 56].try_into().unwrap();
        sigs.push(G1Affine::from_compressed(&sig_bytes).unwrap());  // includes the subgroup check
        hashes.push(hash_round(round));
    }
    let ok = if mode == 0 {
        sigs.iter().zip(hashes.iter()).all(|(s, h)| {
            let h = G1Affine::from(h);
            multi_miller_loop(&[(s, &neg_g2), (&h, &pk_prep)]).final_exponentiation() == Gt::identity()
        })
    } else {
        let rs: Vec<u128> = (0..n).map(|i| {
            let mut hsh = Sha256::new();
            hsh.update(&digest);
            hsh.update(&(i as u32).to_le_bytes());
            u128::from_le_bytes(hsh.finalize()[..16].try_into().unwrap())
        }).collect();
        let sig_proj: Vec<G1Projective> = sigs.iter().map(G1Projective::from).collect();
        let s_acc = if cfg!(feature = "naive-msm") {
            sig_proj.iter().zip(rs.iter()).fold(G1Projective::identity(), |a, (p, r)| a + mul128(p, *r))
        } else { msm128(&sig_proj, &rs) };
        let h_acc = if cfg!(feature = "naive-msm") {
            hashes.iter().zip(rs.iter()).fold(G1Projective::identity(), |a, (p, r)| a + mul128(p, *r))
        } else { msm128(&hashes, &rs) };
        let s = G1Affine::from(s_acc);
        let h = G1Affine::from(h_acc);
        multi_miller_loop(&[(&s, &neg_g2), (&h, &pk_prep)]).final_exponentiation() == Gt::identity()
    };
    (ok, digest)
}
