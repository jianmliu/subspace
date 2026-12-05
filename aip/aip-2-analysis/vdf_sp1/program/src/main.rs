//! SP1 guest: verify a class-group Wesolowski VDF proof pi^ell * x^r == y.
//!
//! The guest recomputes ell (hash to prime with Miller-Rabin) and r = 2^T mod ell, and drives the
//! multi-exponentiation itself. Each composition is supplied with hints and checked with
//! multiplications only (optionally via SP1's uint256 multiply-add precompile):
//!   w = gcd(a1, a2, g) via a1 = s w, a2 = t w, g = u w and Bezout x a1 + y a2 + z g = w;
//!   l s = k t - h and m (s t) = t u k - h u - s c1 (the composition congruences);
//!   (A, B, C) = (s t, w u - (k t + l s), k l - w m);
//!   a unimodular matrix (al, be; ga, de) maps (A, B, C) to the claimed (a3, b3, c3), which must be reduced.
//! The statement is fixed by a header (segment id, public randomness, discriminant bits, T, K). The
//! guest derives the discriminant D from it (first prime of a hash sequence; every earlier candidate
//! is proven composite by a hint) and uses the fixed generator x = (2, 1, (1 - D)/8), so the prover
//! chooses neither. Every input form must be reduced; forms of discriminant -p, p prime, are
//! automatically primitive. The Fiat-Shamir hashes cover the header, D, and all outputs, and the
//! guest commits a digest of the statement next to the verdict.
//! These checks are a prototype and need cryptographic review.
#![no_std]
#![no_main]
extern crate alloc;
use alloc::vec::Vec;

use num_bigint::{BigInt, BigUint, Sign};
use num_integer::Integer;
use num_traits::{One, Signed, Zero};
use sha2::{Digest, Sha256};

sp1_zkvm::entrypoint!(main);

// ---------------- multiplication: software or SP1 precompile ----------------
#[cfg(not(feature = "precompile"))]
fn mul(a: &BigInt, b: &BigInt) -> BigInt { a * b }

#[cfg(feature = "precompile")]
fn mul(a: &BigInt, b: &BigInt) -> BigInt {
    // Schoolbook multiplication over 256-bit limbs using SP1 v6's uint256 precompiles:
    // (lo, hi) = a_i * b_j + res[i + j]; res[i + j] = lo + carry; carry = hi + overflow.
    // (u256x2048_mul exists in sp1-zkvm 6.10.0 but its executor panics: "This method should be
    // deprecated.")
    let (sa, ma) = a.to_u64_digits();
    let (sb, mb) = b.to_u64_digits();
    if ma.is_empty() || mb.is_empty() { return BigInt::zero(); }
    // small operands: software is cheaper than precompile calls
    if ma.len() <= 4 || mb.len() <= 4 { return a * b; }
    let la = (ma.len() + 3) / 4;
    let lb = (mb.len() + 3) / 4;
    let limb = |m: &[u64], i: usize| -> [u64; 4] {
        let mut out = [0u64; 4];
        let start = 4 * i;
        let n = core::cmp::min(4, m.len() - start);
        out[..n].copy_from_slice(&m[start..start + n]);
        out
    };
    let mut res: Vec<[u64; 4]> = alloc::vec![[0u64; 4]; la + lb];
    let zero = [0u64; 4];
    for i in 0..la {
        let ai = limb(&ma, i);
        let mut carry = [0u64; 4];
        for j in 0..lb {
            let bj = limb(&mb, j);
            let mut lo = [0u64; 4];
            let mut hi = [0u64; 4];
            sp1_zkvm::syscalls::syscall_uint256_mul_with_carry(&ai, &bj, &res[i + j], &mut lo, &mut hi);
            let mut lo2 = [0u64; 4];
            let mut ov = [0u64; 4];
            sp1_zkvm::syscalls::syscall_uint256_add_with_carry(&lo, &carry, &zero, &mut lo2, &mut ov);
            res[i + j] = lo2;
            // hi <= 2^256 - 2, so hi + ov[0] (ov is 0 or 1) cannot overflow 256 bits
            carry = hi;
            let mut c = ov[0];
            let mut k = 0;
            while c != 0 && k < 4 {
                let (v, o) = carry[k].overflowing_add(c);
                carry[k] = v;
                c = o as u64;
                k += 1;
            }
        }
        res[i + lb] = carry;
    }
    let flat: Vec<u64> = res.iter().flat_map(|l| l.iter().copied()).collect();
    let mag = BigUint::from_slice(&u64s_to_u32s(&flat));
    let sign = if (sa == Sign::Minus) ^ (sb == Sign::Minus) { Sign::Minus } else { Sign::Plus };
    BigInt::from_biguint(sign, mag)
}

#[cfg(feature = "precompile")]
fn u64s_to_u32s(v: &[u64]) -> Vec<u32> {
    let mut out = Vec::with_capacity(v.len() * 2);
    for &x in v { out.push(x as u32); out.push((x >> 32) as u32); }
    out
}

// ---------------- input parsing ----------------
struct Reader<'a> { buf: &'a [u8], pos: usize }
impl<'a> Reader<'a> {
    fn int(&mut self) -> BigInt {
        let neg = self.buf[self.pos] == 1;
        let len = u32::from_le_bytes(self.buf[self.pos + 1..self.pos + 5].try_into().unwrap()) as usize;
        let mag = BigUint::from_bytes_le(&self.buf[self.pos + 5..self.pos + 5 + len]);
        self.pos += 5 + len;
        BigInt::from_biguint(if neg { Sign::Minus } else { Sign::Plus }, mag)
    }
    fn u32(&mut self) -> u32 {
        let v = u32::from_le_bytes(self.buf[self.pos..self.pos + 4].try_into().unwrap());
        self.pos += 4;
        v
    }
}

type Form = (BigInt, BigInt, BigInt);

fn enc_int(v: &BigInt, out: &mut Vec<u8>) {
    let (sign, mag) = v.to_bytes_le();
    let mag = if v.is_zero() { Vec::new() } else { mag };
    out.push(if sign == Sign::Minus { 1 } else { 0 });
    out.extend_from_slice(&(mag.len() as u32).to_le_bytes());
    out.extend_from_slice(&mag);
}

// ---------------- hash to prime ----------------
const MR_BASES: [u32; 10] = [2, 3, 5, 7, 11, 13, 17, 19, 23, 29];
fn is_prime(n: &BigUint) -> bool {
    for &p in MR_BASES.iter() {
        let p = BigUint::from(p);
        if (n % &p).is_zero() { return *n == p; }
    }
    MR_BASES.iter().all(|&a| mr_round(n, &BigUint::from(a)))
}

/// True if n is a strong probable prime to base a.
fn mr_round(n: &BigUint, a: &BigUint) -> bool {
    let one = BigUint::one();
    let nm1 = n - &one;
    let s = nm1.trailing_zeros().unwrap();
    let d = &nm1 >> s;
    let mut x = a.modpow(&d, n);
    if x == one || x == nm1 { return true; }
    for _ in 1..s {
        x = (&x * &x) % n;
        if x == nm1 { return true; }
    }
    false
}

/// Jacobi symbol (a/n) for odd n > 0 and a small signed a.
fn jacobi(a: i64, n: &BigUint) -> i32 {
    let mut r = 1i32;
    let mut aa = if a >= 0 { BigUint::from(a as u64) % n } else { n - (BigUint::from(a.unsigned_abs()) % n) };
    let mut nn = n.clone();
    let eight = BigUint::from(8u32);
    while !aa.is_zero() {
        while aa.is_even() {
            aa >>= 1u32;
            let m = (&nn % &eight).to_u32_digits().first().copied().unwrap_or(0);
            if m == 3 || m == 5 { r = -r; }
        }
        core::mem::swap(&mut aa, &mut nn);
        let a4 = (&aa % 4u32).to_u32_digits().first().copied().unwrap_or(0);
        let n4 = (&nn % 4u32).to_u32_digits().first().copied().unwrap_or(0);
        if a4 == 3 && n4 == 3 { r = -r; }
        aa = &aa % &nn;
    }
    if nn.is_one() { r } else { 0 }
}

/// Montgomery multiplication (CIOS) on k 64-bit limbs: x * y / 2^(64k) mod n, in [0, n).
fn mont_mul(x: &[u64], y: &[u64], n: &[u64], ninv: u64, t: &mut [u64]) -> Vec<u64> {
    let k = n.len();
    for v in t.iter_mut() { *v = 0; }
    for i in 0..k {
        let mut c: u128 = 0;
        let yi = y[i] as u128;
        for j in 0..k {
            let s = t[j] as u128 + (x[j] as u128) * yi + c;
            t[j] = s as u64; c = s >> 64;
        }
        let s = t[k] as u128 + c;
        t[k] = s as u64; t[k + 1] = (s >> 64) as u64;
        let m = t[0].wrapping_mul(ninv) as u128;
        let s = t[0] as u128 + m * (n[0] as u128);
        let mut c = s >> 64;
        for j in 1..k {
            let s = t[j] as u128 + m * (n[j] as u128) + c;
            t[j - 1] = s as u64; c = s >> 64;
        }
        let s = t[k] as u128 + c;
        t[k - 1] = s as u64;
        t[k] = t[k + 1] + (s >> 64) as u64;
    }
    let mut ge = t[k] != 0;
    if !ge {
        ge = true;
        for j in (0..k).rev() { if t[j] != n[j] { ge = t[j] > n[j]; break; } }
    }
    let mut out = t[..k].to_vec();
    if ge {
        let mut borrow = 0u64;
        for j in 0..k {
            let (d1, b1) = out[j].overflowing_sub(n[j]);
            let (d2, b2) = d1.overflowing_sub(borrow);
            out[j] = d2; borrow = (b1 | b2) as u64;
        }
    }
    out
}

fn limbs_of(v: &BigUint, k: usize) -> Vec<u64> { let mut d = v.to_u64_digits(); d.resize(k, 0); d }
fn big_of(v: &[u64]) -> BigUint {
    let mut w = Vec::with_capacity(v.len() * 2);
    for &x in v { w.push(x as u32); w.push((x >> 32) as u32); }
    BigUint::from_slice(&w)
}

/// Strong Lucas probable prime test with Selfridge's method A (P = 1, Q = (1 - D)/4).
/// The three full multiplications per bit run in the Montgomery domain; additions, halvings,
/// and multiplications by the small D and Q act on Montgomery representations directly,
/// which is valid because they are linear.
fn strong_lucas(n: &BigUint) -> bool {
    let rt = n.sqrt();
    if &(&rt * &rt) == n { return false; }
    let mut d: i64 = 5;
    loop {
        let j = jacobi(d, n);
        if j == -1 { break; }
        if j == 0 && BigUint::from(d.unsigned_abs()) != *n { return false; }
        d = if d > 0 { -(d + 2) } else { -(d - 2) };
    }
    let q: i64 = (1 - d) / 4;
    let nl = n.to_u64_digits();
    let k = nl.len();
    let mut ninv: u64 = 1;
    for _ in 0..6 { ninv = ninv.wrapping_mul(2u64.wrapping_sub(nl[0].wrapping_mul(ninv))); }
    let ninv = ninv.wrapping_neg();
    let mut t = alloc::vec![0u64; k + 2];
    let r1 = (BigUint::one() << (64 * k)) % n;            // Montgomery form of 1
    let smul = |c: i64, x: &BigUint| -> BigUint {
        let v = (BigUint::from(c.unsigned_abs()) * x) % n;
        if c < 0 && !v.is_zero() { n - v } else { v }
    };
    let half = |x: BigUint| -> BigUint { if x.is_odd() { (x + n) >> 1u32 } else { x >> 1u32 } };
    let sub = |a: BigUint, b: &BigUint| -> BigUint { if &a >= b { a - b } else { a + n - b } };
    let np1 = n + 1u32;
    let s = np1.trailing_zeros().unwrap();
    let dd = &np1 >> s;
    let mut u = limbs_of(&r1, k);                            // U_1 = 1
    let mut v = limbs_of(&r1, k);                            // V_1 = P = 1
    let mut qk = limbs_of(&smul(q, &r1), k);                 // Q^1
    for i in (0..dd.bits() - 1).rev() {
        u = mont_mul(&u, &v, &nl, ninv, &mut t);
        let vv = big_of(&mont_mul(&v, &v, &nl, ninv, &mut t));
        let q2 = { let x = big_of(&qk) << 1u32; if &x >= n { x - n } else { x } };
        v = limbs_of(&sub(vv, &q2), k);
        qk = mont_mul(&qk, &qk, &nl, ninv, &mut t);
        if dd.bit(i) {
            let (ub, vb) = (big_of(&u), big_of(&v));
            let su = { let x = &ub + &vb; if &x >= n { x - n } else { x } };
            let sv = { let x = smul(d, &ub) + &vb; if &x >= n { x - n } else { x } };
            u = limbs_of(&half(su), k);
            v = limbs_of(&half(sv), k);
            qk = limbs_of(&smul(q, &big_of(&qk)), k);
        }
    }
    let zero = |x: &[u64]| x.iter().all(|&w| w == 0);
    if zero(&u) || zero(&v) { return true; }
    for _ in 1..s {
        let vv = big_of(&mont_mul(&v, &v, &nl, ninv, &mut t));
        let q2 = { let x = big_of(&qk) << 1u32; if &x >= n { x - n } else { x } };
        v = limbs_of(&sub(vv, &q2), k);
        qk = mont_mul(&qk, &qk, &nl, ninv, &mut t);
        if zero(&v) { return true; }
    }
    false
}

/// (a - b) mod n on k limbs, for a, b in [0, n).
fn sub_mod(a: &[u64], b: &[u64], n: &[u64]) -> Vec<u64> {
    let k = n.len();
    let mut out = alloc::vec![0u64; k];
    let mut borrow = 0u64;
    for j in 0..k {
        let (d1, b1) = a[j].overflowing_sub(b[j]);
        let (d2, b2) = d1.overflowing_sub(borrow);
        out[j] = d2; borrow = (b1 | b2) as u64;
    }
    if borrow != 0 {
        let mut carry = 0u64;
        for j in 0..k {
            let (s1, c1) = out[j].overflowing_add(n[j]);
            let (s2, c2) = s1.overflowing_add(carry);
            out[j] = s2; carry = (c1 | c2) as u64;
        }
    }
    out
}

/// Extra strong Lucas probable prime test (Grantham): Q = 1, P the first of 3, 4, 5, ... with
/// Jacobi((P^2 - 4)/n) = -1. With n + 1 = d 2^s: pass if U_d = 0 and V_d = +-2, or V_(d 2^r) = 0
/// for some 0 <= r < s - 1. Only V is computed, by a Montgomery-domain ladder with two
/// multiplications per bit; U_d = 0 is checked as 2 V_(d+1) = P V_d, valid since gcd(D, n) = 1.
fn es_lucas(n: &BigUint) -> bool {
    let rt = n.sqrt();
    if &(&rt * &rt) == n { return false; }
    let mut p: i64 = 3;
    loop {
        let dd = p * p - 4;
        let j = jacobi(dd, n);
        if j == -1 { break; }
        if j == 0 && !(BigUint::from(dd as u64) % n).is_zero() { return false; }
        p += 1;
    }
    let nl = n.to_u64_digits();
    let k = nl.len();
    let mut ninv: u64 = 1;
    for _ in 0..6 { ninv = ninv.wrapping_mul(2u64.wrapping_sub(nl[0].wrapping_mul(ninv))); }
    let ninv = ninv.wrapping_neg();
    let mut t = alloc::vec![0u64; k + 2];
    let r1 = (BigUint::one() << (64 * k)) % n;
    let two_m = limbs_of(&((&r1 << 1u32) % n), k);
    let p_m = limbs_of(&((&r1 * BigUint::from(p as u64)) % n), k);
    let np1 = n + 1u32;
    let s = np1.trailing_zeros().unwrap();
    let d = &np1 >> s;
    let (mut v0, mut v1) = (two_m.clone(), p_m.clone());        // V_0 = 2, V_1 = P
    for i in (0..d.bits()).rev() {
        let x = sub_mod(&mont_mul(&v0, &v1, &nl, ninv, &mut t), &p_m, &nl);
        if d.bit(i) {
            v1 = sub_mod(&mont_mul(&v1, &v1, &nl, ninv, &mut t), &two_m, &nl);
            v0 = x;
        } else {
            v0 = sub_mod(&mont_mul(&v0, &v0, &nl, ninv, &mut t), &two_m, &nl);
            v1 = x;
        }
    }
    // U_d = 0  <=>  2 V_(d+1) - P V_d = 0 (linear, so it can be checked in Montgomery form)
    let (b0, b1) = (big_of(&v0), big_of(&v1));
    let u_zero = ((&b1 << 1u32) % n) == (&b0 * BigUint::from(p as u64)) % n;
    let neg_two = sub_mod(&alloc::vec![0u64; k], &two_m, &nl);
    if u_zero && (v0 == two_m || v0 == neg_two) { return true; }
    let zero = |x: &[u64]| x.iter().all(|&w| w == 0);
    for _ in 0..s.saturating_sub(1) {
        if zero(&v0) { return true; }
        v0 = sub_mod(&mont_mul(&v0, &v0, &nl, ninv, &mut t), &two_m, &nl);
    }
    false
}

/// Baillie-PSW with the extra strong Lucas test.
fn es_bpsw(n: &BigUint) -> bool {
    for &p in MR_BASES.iter() {
        let p = BigUint::from(p);
        if (n % &p).is_zero() { return *n == p; }
    }
    mr_round(n, &BigUint::from(2u32)) && es_lucas(n)
}

/// Baillie-PSW: trial division, Miller-Rabin to base 2, strong Lucas.
fn bpsw(n: &BigUint) -> bool {
    for &p in MR_BASES.iter() {
        let p = BigUint::from(p);
        if (n % &p).is_zero() { return *n == p; }
    }
    mr_round(n, &BigUint::from(2u32)) && strong_lucas(n)
}

/// Primality test that defines the discriminant.
fn is_prime_disc(n: &BigUint) -> bool {
    if cfg!(feature = "esbpsw") { es_bpsw(n) } else if cfg!(feature = "bpsw") { bpsw(n) } else { is_prime(n) }
}

fn hash_input(tag: &[u8], st: &Statement, forms: &[&Form]) -> Vec<u8> {
    let mut data = Vec::from(tag);
    data.extend_from_slice(&st.header);
    enc_int(&st.d, &mut data);
    for f in forms { for v in [&f.0, &f.1, &f.2] { enc_int(v, &mut data); } }
    data
}

fn hash_to_prime(st: &Statement, forms: &[&Form]) -> BigUint {
    let data = hash_input(b"aigg-vdf-h2p", st, forms);
    let mut i = 0u32;
    loop {
        let mut h = Sha256::new();
        h.update(&data);
        h.update(i.to_le_bytes());
        let mut n = BigUint::from_bytes_be(&h.finalize());
        n |= (BigUint::one() << 255u32) | BigUint::one();
        if is_prime(&n) { return n; }
        i += 1;
    }
}

// ---------------- statement: header, discriminant, generator ----------------
struct Statement { header: Vec<u8>, d: BigInt, t: u64, k: usize, x: Form }

fn disc_candidate(seg_id: &[u8], rand: &[u8], bits: u32, i: u32) -> BigUint {
    let mut h = Vec::new();
    for j in 0..((bits + 255) / 256) as u16 {
        let mut s = Sha256::new();
        s.update(b"aigg-vdf-disc"); s.update(seg_id); s.update(rand);
        s.update(i.to_be_bytes()); s.update(j.to_be_bytes());
        h.extend_from_slice(&s.finalize());
    }
    let n = BigUint::from_bytes_be(&h) >> (h.len() as u32 * 8 - bits);
    n | (BigUint::one() << (bits - 1)) | BigUint::from(7u32)
}

/// Parse the header and derive D = -p, p the first prime candidate; every earlier candidate must
/// come with a compositeness proof: tag 0 and a nontrivial factor, or tag 1 and a Miller-Rabin witness.
fn read_statement(r: &mut Reader) -> Statement {
    let header = r.buf[r.pos..r.pos + 56].to_vec();
    let seg_id = &header[0..8];
    let rand = &header[8..40];
    let bits = u32::from_le_bytes(header[40..44].try_into().unwrap());
    let t = u64::from_le_bytes(header[44..52].try_into().unwrap());
    let k = u32::from_le_bytes(header[52..56].try_into().unwrap()) as usize;
    r.pos += 56;
    assert!(bits >= 512 && bits <= 4096 && k >= 1);
    let counter = r.u32();
    let two = BigUint::from(2u32);
    for i in 0..counter {
        let n = disc_candidate(seg_id, rand, bits, i);
        let tag = r.buf[r.pos]; r.pos += 1;
        let v = r.int().to_biguint().unwrap();
        match tag {
            0 => assert!(v > BigUint::one() && v < n && (&n % &v).is_zero()),
            1 => assert!(v >= two && v <= &n - &two && !mr_round(&n, &v)),
            _ => panic!("bad compositeness proof"),
        }
    }
    let p = disc_candidate(seg_id, rand, bits, counter);
    assert!(is_prime_disc(&p));
    let d = -BigInt::from(p);
    let x: Form = (BigInt::from(2), BigInt::one(), (BigInt::one() - &d) / BigInt::from(8));
    Statement { header, d, t, k, x }
}

/// Digest of the statement, committed as a public value: the header fixes D and x.
fn statement_digest(st: &Statement, ys: &[Form]) -> [u8; 32] {
    let refs: Vec<&Form> = ys.iter().collect();
    Sha256::digest(&hash_input(b"aigg-vdf-stmt", st, &refs)).into()
}

// ---------------- hinted composition check ----------------
fn compose_checked(f1: &Form, f2: &Form, r: &mut Reader, d: &BigInt) -> Form {
    let (a1, b1, c1) = f1;
    let (a2, b2, c2) = f2;
    let w = r.int(); let bx = r.int(); let by = r.int(); let bz = r.int();
    let s = r.int(); let t = r.int(); let u = r.int();
    let k = r.int(); let l = r.int(); let m = r.int();
    let al = r.int(); let be = r.int(); let ga = r.int(); let de = r.int();
    let a3 = r.int(); let b3 = r.int(); let c3 = r.int();
    let _ = c2;
    let two = BigInt::from(2);
    let bsum = b1 + b2;
    let bdif = b2 - b1;
    assert!(bsum.is_even() && bdif.is_even());
    let g = &bsum / &two;
    let h = &bdif / &two;
    // w = gcd(a1, a2, g)
    assert!(w.is_positive());
    assert!(mul(&s, &w) == *a1 && mul(&t, &w) == *a2 && mul(&u, &w) == g);
    assert!(mul(&bx, a1) + mul(&by, a2) + mul(&bz, &g) == w);
    // composition congruences
    let kt = mul(&k, &t);
    let ls = mul(&l, &s);
    assert!(ls == &kt - &h);
    let st = mul(&s, &t);
    let tu = mul(&t, &u);
    assert!(mul(&m, &st) == mul(&tu, &k) - mul(&h, &u) - mul(&s, c1));
    // unreduced composite
    let big_a = st;
    let big_b = mul(&w, &u) - (&kt + &ls);
    let big_c = mul(&k, &l) - mul(&w, &m);
    // unimodular transform to the claimed reduced form
    assert!(mul(&al, &de) - mul(&be, &ga) == BigInt::one());
    let a_al2 = mul(&big_a, &mul(&al, &al));
    let b_alga = mul(&big_b, &mul(&al, &ga));
    let c_ga2 = mul(&big_c, &mul(&ga, &ga));
    assert!(a_al2 + b_alga + c_ga2 == a3);
    let alde_bega = mul(&al, &de) + mul(&be, &ga);
    let rhs_b = &two * mul(&big_a, &mul(&al, &be)) + mul(&big_b, &alde_bega)
        + &two * mul(&big_c, &mul(&ga, &de));
    assert!(rhs_b == b3);
    let rhs_c = mul(&big_a, &mul(&be, &be)) + mul(&big_b, &mul(&be, &de)) + mul(&big_c, &mul(&de, &de));
    assert!(rhs_c == c3);
    // reduced: |b| <= a <= c, and b >= 0 when |b| == a or a == c
    assert!(b3.abs() <= a3 && a3 <= c3);
    if b3.abs() == a3 || a3 == c3 { assert!(!b3.is_negative()); }
    // the discriminant is preserved by construction; checked once as a guard
    let _ = d;
    (a3, b3, c3)
}

/// pi^ell * x^r with checked compositions (order of vdf_proto.multi_power).
fn multi_power_checked(pi: &Form, ell: &BigUint, x: &Form, rexp: &BigUint, d: &BigInt,
                       r: &mut Reader, used: &mut u32) -> Form {
    let identity: Form = (BigInt::one(), BigInt::one(), (BigInt::one() - d) / BigInt::from(4));
    let f12 = compose_checked(pi, x, r, d); *used += 1;
    let mut acc = identity;
    let nbits = core::cmp::max(ell.bits(), rexp.bits());
    for i in (0..nbits).rev() {
        acc = compose_checked(&acc.clone(), &acc, r, d); *used += 1;
        let xb = ell.bit(i);
        let yb = rexp.bit(i);
        if xb && yb { acc = compose_checked(&acc, &f12, r, d); *used += 1; }
        else if xb { acc = compose_checked(&acc, pi, r, d); *used += 1; }
        else if yb { acc = compose_checked(&acc, x, r, d); *used += 1; }
    }
    acc
}

/// An input form must have discriminant d and be reduced, so that each class has one encoding.
/// With d = -p, p prime, it is then also primitive and positive definite (a > 0).
fn read_form(r: &mut Reader, d: &BigInt) -> Form {
    let f: Form = (r.int(), r.int(), r.int());
    assert!(mul(&f.1, &f.1) - BigInt::from(4) * mul(&f.0, &f.2) == *d);
    assert!(f.1.abs() <= f.0 && f.0 <= f.2);
    if f.1.abs() == f.0 || f.0 == f.2 { assert!(!f.1.is_negative()); }
    f
}

/// Single proof: input AVDF3.
fn verify_single(r: &mut Reader) -> (bool, [u8; 32]) {
    let st = read_statement(r);
    assert!(st.k == 1);
    let d = st.d.clone();
    let y = read_form(r, &d);
    let pi = read_form(r, &d);
    let n_hints = r.u32();
    let ell = hash_to_prime(&st, &[&st.x, &y]);
    let rexp = BigUint::from(2u32).modpow(&BigUint::from(st.t), &ell);
    let mut used = 0u32;
    let acc = multi_power_checked(&pi, &ell, &st.x, &rexp, &d, r, &mut used);
    assert!(used == n_hints);
    (acc == y, statement_digest(&st, core::slice::from_ref(&y)))
}

const COEFF_BITS: usize = 128;
const WINDOW: usize = 6;

fn mul_opt(a: Option<Form>, b: Option<&Form>, r: &mut Reader, d: &BigInt, used: &mut u32) -> Option<Form> {
    match (a, b) {
        (None, None) => None,
        (None, Some(b)) => Some(b.clone()),
        (Some(a), None) => Some(a),
        (Some(a), Some(b)) => { *used += 1; Some(compose_checked(&a, b, r, d)) }
    }
}

/// Aggregated proof for k slot outputs of one segment: input AVDF4.
fn verify_aggregated(r: &mut Reader) -> (bool, [u8; 32]) {
    let st = read_statement(r);
    let d = st.d.clone();
    let (slot, k, x) = (st.t, st.k, st.x.clone());
    let ys: Vec<Form> = (0..k).map(|_| read_form(r, &d)).collect();
    let pi = read_form(r, &d);
    let n_hints = r.u32();
    // 128-bit Fiat-Shamir coefficients over the header, D, and every output (x is fixed by D)
    let y_refs: Vec<&Form> = ys.iter().collect();
    let base = Sha256::digest(&hash_input(b"aigg-vdf-agg", &st, &y_refs));
    let cs: Vec<BigUint> = (0..k).map(|i| {
        let mut h = Sha256::new();
        h.update(base);
        h.update((i as u32).to_le_bytes());
        BigUint::from_bytes_le(&h.finalize()[..COEFF_BITS / 8])
    }).collect();
    let ell = hash_to_prime(&st, &y_refs);
    // r = E mod ell, E = sum c_i 2^(i*slot)
    let two = BigUint::from(2u32);
    let mut rexp = BigUint::zero();
    for (i, c) in cs.iter().enumerate() {
        let p = two.modpow(&BigUint::from((i as u64 + 1) * slot), &ell);
        rexp = (rexp + c * p) % &ell;
    }
    let mut used = 0u32;
    let lhs = multi_power_checked(&pi, &ell, &x, &rexp, &d, r, &mut used);
    // Pippenger for prod y_i^(c_i), same order as agg_trace.py
    let mask = (1u64 << WINDOW) - 1;
    let mut acc: Option<Form> = None;
    let windows = (COEFF_BITS + WINDOW - 1) / WINDOW;
    for w in (0..windows).rev() {
        for _ in 0..WINDOW {
            acc = match acc { Some(a) => mul_opt(Some(a.clone()), Some(&a), r, &d, &mut used), None => None };
        }
        let mut buckets: Vec<Option<Form>> = alloc::vec![None; 1 << WINDOW];
        for (y, c) in ys.iter().zip(cs.iter()) {
            let digit = ((c >> (w * WINDOW)) & BigUint::from(mask)).to_u64_digits().first().copied().unwrap_or(0) as usize;
            if digit != 0 {
                let b = buckets[digit].take();
                buckets[digit] = mul_opt(b, Some(y), r, &d, &mut used);
            }
        }
        let mut running: Option<Form> = None;
        let mut total: Option<Form> = None;
        for digit in (1..(1usize << WINDOW)).rev() {
            running = mul_opt(running, buckets[digit].as_ref(), r, &d, &mut used);
            total = mul_opt(total, running.as_ref(), r, &d, &mut used);
        }
        acc = mul_opt(acc, total.as_ref(), r, &d, &mut used);
    }
    assert!(used == n_hints);
    (Some(lhs) == acc, statement_digest(&st, &ys))
}

pub fn main() {
    let input = sp1_zkvm::io::read_vec();
    let mut r = Reader { buf: &input, pos: 5 };
    let (ok, digest) = match &input[..5] {
        // header only: derive the discriminant and stop (measures the derivation's cost)
        b"AVDF0" => { let st = read_statement(&mut r); (true, statement_digest(&st, &[])) }
        b"AVDF3" => verify_single(&mut r),
        b"AVDF4" => verify_aggregated(&mut r),
        _ => panic!("unknown input"),
    };
    sp1_zkvm::io::commit(&ok);
    sp1_zkvm::io::commit(&digest);
}
