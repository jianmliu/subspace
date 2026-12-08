//! Research benchmark: ZODA (Evans, Mohnblatt, Angeris, "ZODA: Zero-Overhead Data
//! Availability", IACR ePrint 2025/034, §3) on an Autonomys data segment, measured against the KZG
//! figures of AIP-7.
//!
//! The segment is `2^22` field elements of BLS12-381's scalar field (the 128 source records of
//! 2^15 elements each), arranged as an `n × n'` matrix `X̃` with `n · n' = 2^22`. Reed–Solomon
//! codes of rate 1/2 (`m = 2n`, `m' = 2n'`), using the FFT erasure coding of
//! `subspace-erasure-coding` (codewords interleave source and parity symbols).
//!
//! Encoder (paper §3.1.1):
//! 1. `X = G X̃` (encode each column), commit to the rows of `X` (BLAKE3 Merkle tree);
//! 2. `r̄` from the commitment (Fiat–Shamir): `n'` field elements;
//! 3. `Y = X̃ D_r̄ G'^T`: scale column `j` of `X̃` by `r̄_j`, encode each row; commit to the
//!    columns of `Y`;
//! 4. `Z = G Y` (encode each column of `Y`), commit to the entries of `Z`.
//!
//! Sampler (§3.1.2): rows `S` of `X`, columns `S'` of `Y`, with Merkle paths; for each `i ∈ S`,
//! encode `X_i ∘ r̄` with `G'` and check its entry `j` against `(G y_j)_i` for each `j ∈ S'`.
//! Unique-decoding error at rate 1/2: `p ≤ (3/4)^|S|` (§4), plus `2n/|F|` (negligible here).
//!
//! `cargo run --release -p pq-das-bench`

use kzg::Fr;
use rand::RngExt;
use rayon::prelude::*;
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};
use subspace_core_primitives::ScalarBytes;
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::Scalar;

const LOG_ELEMENTS: u32 = 22;
const FIELD_BYTES: usize = ScalarBytes::FULL_BYTES;

type Hash = [u8; 32];

fn h_leaf(tag: &[u8], data: &[Scalar]) -> Hash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(tag);
    for s in data {
        hasher.update(&s.to_bytes());
    }
    *hasher.finalize().as_bytes()
}

fn merkle_levels(leaves: Vec<Hash>) -> Vec<Vec<Hash>> {
    let mut levels = vec![leaves];
    while levels.last().unwrap().len() > 1 {
        let next = levels
            .last()
            .unwrap()
            .par_chunks(2)
            .map(|p| {
                let mut h = blake3::Hasher::new();
                h.update(b"zoda/node");
                h.update(&p[0]);
                h.update(&p[1]);
                *h.finalize().as_bytes()
            })
            .collect();
        levels.push(next);
    }
    levels
}

fn merkle_path(levels: &[Vec<Hash>], mut i: usize) -> Vec<Hash> {
    let mut path = Vec::new();
    for level in &levels[..levels.len() - 1] {
        path.push(level[i ^ 1]);
        i /= 2;
    }
    path
}

fn merkle_verify(root: &Hash, leaf: Hash, mut i: usize, path: &[Hash]) -> bool {
    let mut acc = leaf;
    for sib in path {
        let mut h = blake3::Hasher::new();
        h.update(b"zoda/node");
        if i.is_multiple_of(2) {
            h.update(&acc);
            h.update(sib);
        } else {
            h.update(sib);
            h.update(&acc);
        }
        acc = *h.finalize().as_bytes();
        i /= 2;
    }
    acc == *root
}

/// Full codeword (length 2k) of `source` (length k), source and parity interleaved.
fn encode(ec: &ErasureCoding, source: &[Scalar]) -> Vec<Scalar> {
    let parity = ec
        .extend(source)
        .expect("power of two within the FFT settings");
    source
        .iter()
        .zip(&parity)
        .flat_map(|(s, p)| [*s, *p])
        .collect()
}

fn mul(a: &Scalar, b: &Scalar) -> Scalar {
    let r = Scalar::slice_to_repr(std::slice::from_ref(a))[0]
        .mul(&Scalar::slice_to_repr(std::slice::from_ref(b))[0]);
    Scalar::slice_from_repr(std::slice::from_ref(&r))[0]
}

fn eq(a: &Scalar, b: &Scalar) -> bool {
    a.to_bytes() == b.to_bytes()
}

/// `count` field elements from a hash (Fiat–Shamir), 31 bytes each so they are always valid.
fn derive_scalars(seed: &Hash, count: usize) -> Vec<Scalar> {
    let mut reader = blake3::Hasher::new_derive_key("zoda/r")
        .update(seed)
        .finalize_xof();
    (0..count)
        .map(|_| {
            let mut b = [0u8; ScalarBytes::SAFE_BYTES];
            reader.fill(&mut b);
            Scalar::from(&b)
        })
        .collect()
}

struct Encoding {
    n: usize,
    np: usize,
    /// rows of X, each of length n' (m = 2n rows)
    x_rows: Vec<Vec<Scalar>>,
    /// columns of Y, each of length n (m' = 2n' columns)
    y_cols: Vec<Vec<Scalar>>,
    #[allow(dead_code)]
    r: Vec<Scalar>,
    x_levels: Vec<Vec<Hash>>,
    y_levels: Vec<Vec<Hash>>,
    z_root: Hash,
}

struct EncodeTimes {
    x: Duration,
    x_commit: Duration,
    y: Duration,
    y_commit: Duration,
    z: Duration,
    z_commit: Duration,
}

/// Encode `data` (rows of `X̃`, each of length n'). `tamper` replaces one row of `X` after the
/// fact, as a dishonest encoder whose committed `X` is not `G X̃` would.
fn zoda_encode(
    ec: &ErasureCoding,
    data: &[Vec<Scalar>],
    tamper: Option<usize>,
) -> (Encoding, EncodeTimes) {
    let n = data.len();
    let np = data[0].len();
    // 1. X = G X̃: encode each column of X̃
    let t = Instant::now();
    let x_cols: Vec<Vec<Scalar>> = (0..np)
        .into_par_iter()
        .map(|j| {
            let col: Vec<Scalar> = data.iter().map(|row| row[j]).collect();
            encode(ec, &col)
        })
        .collect();
    let mut x_rows: Vec<Vec<Scalar>> = (0..2 * n)
        .into_par_iter()
        .map(|i| x_cols.iter().map(|c| c[i]).collect())
        .collect();
    drop(x_cols);
    if let Some(i) = tamper {
        let mut rng = rand::rng();
        for v in x_rows[i].iter_mut() {
            let mut b = [0u8; ScalarBytes::SAFE_BYTES];
            rng.fill(&mut b);
            *v = Scalar::from(&b);
        }
    }
    let x_time = t.elapsed();
    let t = Instant::now();
    let x_levels = merkle_levels(
        x_rows
            .par_iter()
            .map(|r| h_leaf(b"zoda/x-row", r))
            .collect(),
    );
    let x_commit = t.elapsed();
    let x_root = x_levels.last().unwrap()[0];
    // 2. r̄ from the commitment
    let r = derive_scalars(&x_root, np);
    // 3. Y = X̃ D G'^T: scale columns, encode each row
    let t = Instant::now();
    let y_rows: Vec<Vec<Scalar>> = data
        .par_iter()
        .map(|row| {
            let scaled: Vec<Scalar> = row.iter().zip(&r).map(|(a, b)| mul(a, b)).collect();
            encode(ec, &scaled)
        })
        .collect();
    let y_cols: Vec<Vec<Scalar>> = (0..2 * np)
        .into_par_iter()
        .map(|j| y_rows.iter().map(|row| row[j]).collect())
        .collect();
    drop(y_rows);
    let y_time = t.elapsed();
    let t = Instant::now();
    let y_levels = merkle_levels(
        y_cols
            .par_iter()
            .map(|c| h_leaf(b"zoda/y-col", c))
            .collect(),
    );
    let y_commit = t.elapsed();
    // 4. Z = G Y: encode each column of Y; commit to the entries
    let t = Instant::now();
    let z_cols: Vec<Vec<Scalar>> = y_cols.par_iter().map(|c| encode(ec, c)).collect();
    let z_time = t.elapsed();
    let t = Instant::now();
    // entries in row-major order: leaf index i * m' + j
    let mp = 2 * np;
    let z_leaves: Vec<Hash> = (0..2 * n * mp)
        .into_par_iter()
        .map(|k| h_leaf(b"zoda/z", std::slice::from_ref(&z_cols[k % mp][k / mp])))
        .collect();
    let z_root = merkle_levels(z_leaves).last().unwrap()[0];
    let z_commit = t.elapsed();
    (
        Encoding {
            n,
            np,
            x_rows,
            y_cols,
            r,
            x_levels,
            y_levels,
            z_root,
        },
        EncodeTimes {
            x: x_time,
            x_commit,
            y: y_time,
            y_commit,
            z: z_time,
            z_commit,
        },
    )
}

struct SampleResult {
    accepted: bool,
    bytes: usize,
    time: Duration,
}

/// Sample `s` rows of X and `sp` columns of Y and run the checks. Entries of Z are not opened
/// (the paper's last step); their cost is reported separately.
fn zoda_sample(
    ec: &ErasureCoding,
    enc: &Encoding,
    s: usize,
    sp: usize,
    force_row: Option<usize>,
) -> SampleResult {
    let mut rng = rand::rng();
    let m = 2 * enc.n;
    let mp = 2 * enc.np;
    let mut rows: Vec<usize> = (0..s).map(|_| rng.random_range(0..m)).collect();
    if let Some(i) = force_row {
        rows[0] = i;
    }
    // columns: at least one in the non-systematic part (odd index = parity in interleaved order)
    let cols: Vec<usize> = (0..sp)
        .map(|_| 2 * rng.random_range(0..enc.np) + 1)
        .collect();
    let x_root = enc.x_levels.last().unwrap()[0];
    let y_root = enc.y_levels.last().unwrap()[0];
    let t = Instant::now();
    let mut ok = true;
    let mut bytes = 3 * 32; // three roots
    let r = derive_scalars(&x_root, enc.np);
    // Merkle checks
    for &i in &rows {
        let path = merkle_path(&enc.x_levels, i);
        bytes += enc.np * FIELD_BYTES + path.len() * 32;
        ok &= merkle_verify(&x_root, h_leaf(b"zoda/x-row", &enc.x_rows[i]), i, &path);
    }
    for &j in &cols {
        let path = merkle_path(&enc.y_levels, j);
        bytes += enc.n * FIELD_BYTES + path.len() * 32;
        ok &= merkle_verify(&y_root, h_leaf(b"zoda/y-col", &enc.y_cols[j]), j, &path);
    }
    // Encoding check: (X_i ∘ r̄) encoded by G', entry j, equals (G y_j)_i
    let gy: Vec<Vec<Scalar>> = cols.iter().map(|&j| encode(ec, &enc.y_cols[j])).collect();
    for &i in &rows {
        let scaled: Vec<Scalar> = enc.x_rows[i]
            .iter()
            .zip(&r)
            .map(|(a, b)| mul(a, b))
            .collect();
        let lhs = encode(ec, &scaled);
        for (k, &j) in cols.iter().enumerate() {
            ok &= eq(&lhs[j], &gy[k][i]);
        }
    }
    let _ = mp;
    SampleResult {
        accepted: ok,
        bytes,
        time: t.elapsed(),
    }
}

/// Recover X̃ from half the rows of X (rows chosen at random), as a reconstructor would.
fn zoda_reconstruct(ec: &ErasureCoding, enc: &Encoding) -> (Duration, bool, Vec<Vec<Scalar>>) {
    let m = 2 * enc.n;
    let mut rng = rand::rng();
    let mut have = vec![false; m];
    let mut count = 0;
    while count < enc.n {
        let i = rng.random_range(0..m);
        if !have[i] {
            have[i] = true;
            count += 1;
        }
    }
    let t = Instant::now();
    let cols: Vec<Vec<Scalar>> = (0..enc.np)
        .into_par_iter()
        .map(|j| {
            let shards: Vec<Option<Scalar>> =
                (0..m).map(|i| have[i].then(|| enc.x_rows[i][j])).collect();
            ec.recover_source(&shards).expect("half the rows").collect()
        })
        .collect();
    let rows: Vec<Vec<Scalar>> = (0..enc.n)
        .into_par_iter()
        .map(|i| cols.iter().map(|c| c[i]).collect())
        .collect();
    (t.elapsed(), true, rows)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn main() {
    let threads = rayon::current_num_threads();
    let ec = ErasureCoding::new(NonZeroUsize::new(16).unwrap()).unwrap();
    let mut rng = rand::rng();
    println!(
        "# ZODA on one data segment (2^{LOG_ELEMENTS} BLS12-381 scalars = 128 records of 2^15)\n"
    );
    println!("{threads} threads. Sizes: KiB = 1024 bytes.\n");
    println!(
        "| shape n × n' | encode X | commit X rows | Y | commit Y cols | Z | commit Z entries | encoder total | reconstruct from half the rows of X | per-node download, |S| = 75 (p ≤ 2^-31) | sampler CPU, |S| = 75 | download, |S| = 193 (p ≤ 2^-80) | honest accepted | tampered row caught |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for log_np in [8u32, 9, 10, 11] {
        let np = 1usize << log_np;
        let n = 1usize << (LOG_ELEMENTS - log_np);
        let data: Vec<Vec<Scalar>> = (0..n)
            .map(|_| {
                (0..np)
                    .map(|_| {
                        let mut b = [0u8; ScalarBytes::SAFE_BYTES];
                        rng.fill(&mut b);
                        Scalar::from(&b)
                    })
                    .collect()
            })
            .collect();
        let (enc, t) = zoda_encode(&ec, &data, None);
        let total = t.x + t.x_commit + t.y + t.y_commit + t.z + t.z_commit;
        let (rec_time, _, rec) = zoda_reconstruct(&ec, &enc);
        let rec_ok = rec
            .iter()
            .zip(&data)
            .all(|(a, b)| a.iter().zip(b).all(|(x, y)| eq(x, y)));
        let s75 = zoda_sample(&ec, &enc, 75, 1, None);
        let s193 = zoda_sample(&ec, &enc, 193, 1, None);
        // Tamper: one parity row of X replaced; a sampler that draws that row must reject
        let bad_row = 2 * rng.random_range(0..n) + 1;
        let (bad, _) = zoda_encode(&ec, &data, Some(bad_row));
        let caught = !zoda_sample(&ec, &bad, 75, 1, Some(bad_row)).accepted;
        println!(
            "| {n} × {np} | {:.0} ms | {:.0} ms | {:.0} ms | {:.0} ms | {:.0} ms | {:.0} ms | {:.1} s | {:.0} ms ({}) | {:.0} KiB | {:.0} ms | {:.0} KiB | {} | {} |",
            ms(t.x),
            ms(t.x_commit),
            ms(t.y),
            ms(t.y_commit),
            ms(t.z),
            ms(t.z_commit),
            total.as_secs_f64(),
            ms(rec_time),
            if rec_ok { "matches" } else { "MISMATCH" },
            s75.bytes as f64 / 1024.0,
            ms(s75.time),
            s193.bytes as f64 / 1024.0,
            s75.accepted && s193.accepted,
            caught,
        );
        let _ = enc.z_root;
    }
    println!(
        "\nKZG today (AIP-7, PoC-4, same machine class): writer FK20 0.57 core-hours per segment (2,052 core-s); per-node download 75 × 568 B = 41.6 KiB; sampler CPU about 0.21 s per segment; a reconstructor recomputes proof sets by FK20 (about 0.31 core-hours for half a segment)."
    );
}
