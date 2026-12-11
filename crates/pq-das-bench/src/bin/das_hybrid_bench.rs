//! Research benchmark: a hybrid hash-based data availability scheme for a data segment
//! (`aip/pq-analysis/hash_da`, section 6).
//!
//! - Writer: 128 source records of 2^15 scalars, extended across records (column code, rate
//!   1/2: 256 records) and within each record (row code: 2^16 s-bucket chunks), as the archiver
//!   and plotting do. Commitment: AIP-8's record roots and segment root
//!   (`subspace_archiving::hash_commitments`). Then `ρ_1, ρ_2` from the segment root
//!   (Fiat–Shamir) and `y_l = X̃ ρ_l`, one scalar per source record each, published with the
//!   commitment.
//! - Custodian of record `i`: (a) its chunks hash to its record root under the segment root;
//!   (b) the record is a row codeword; (c) `<source_i, ρ_l> = (G y_l)_i` for both `l`.
//! - Sampler: a 16-chunk group with its path inside the record tree and the record's path to the
//!   segment root; membership only.
//! - Fraud proof: the record (source half), its path and `y`; verified by re-running the
//!   custodian check.
//!
//! `cargo run --release -p pq-das-bench --bin das-hybrid-bench`

use kzg::Fr;
use rand::RngExt;
use rayon::prelude::*;
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};
use subspace_archiving::hash_commitments::{
    chunk_leaf, path, record_leaf, root, tree_levels, verify_path,
};
use subspace_core_primitives::ScalarBytes;
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::Scalar;

const SOURCE_RECORDS: usize = 128;
const RECORD_CHUNKS: usize = 1 << 15;
const GROUP: usize = 16;
const FIELD: usize = ScalarBytes::FULL_BYTES;
/// Independent random linear combinations (`hybrid_security.md`: one is not enough when the
/// writer can choose which records to withhold after seeing `ρ`).
const COMBINATIONS: usize = 2;

fn encode(ec: &ErasureCoding, source: &[Scalar]) -> Vec<Scalar> {
    let parity = ec.extend(source).expect("supported size");
    source
        .iter()
        .zip(&parity)
        .flat_map(|(s, p)| [*s, *p])
        .collect()
}

fn fr(s: &Scalar) -> &rust_kzg_blst::types::fr::FsFr {
    &Scalar::slice_to_repr(std::slice::from_ref(s))[0]
}

fn dot(a: &[Scalar], b: &[Scalar]) -> Scalar {
    let mut acc = rust_kzg_blst::types::fr::FsFr::zero();
    for (x, y) in a.iter().zip(b) {
        acc = acc.add(&fr(x).mul(fr(y)));
    }
    Scalar::slice_from_repr(std::slice::from_ref(&acc))[0]
}

fn random_scalar(rng: &mut impl rand::Rng) -> Scalar {
    let mut b = [0u8; ScalarBytes::SAFE_BYTES];
    rng.fill(&mut b);
    Scalar::from(&b)
}

/// `ρ_l` (AIP-6's `γ_{l+1}`), derived as the chain does.
fn derive_rho(seed: &Blake3Hash, l: usize) -> Vec<Scalar> {
    subspace_archiving::hash_da::combination(seed, l as u8 + 1)
}

fn record_levels(chunks: &[Scalar]) -> Vec<Vec<Blake3Hash>> {
    tree_levels(chunks.iter().map(|c| chunk_leaf(&c.to_bytes())).collect())
}

struct Segment {
    /// extended records, 2^16 chunks each (s-bucket order)
    records: Vec<Vec<Scalar>>,
    record_levels: Vec<Vec<Vec<Blake3Hash>>>,
    segment_levels: Vec<Vec<Blake3Hash>>,
    /// one `y = X̃ ρ_l` per combination
    y: Vec<Vec<Scalar>>,
}

struct WriterTimes {
    column: Duration,
    row: Duration,
    trees: Duration,
    rlc: Duration,
}

/// `bad_parity`: replace that extended record (an odd index: a parity record of the column code)
/// by a valid row codeword of unrelated data, as a dishonest writer could.
fn write(
    ec: &ErasureCoding,
    source: &[Vec<Scalar>],
    bad_parity: Option<usize>,
) -> (Segment, WriterTimes) {
    let t = Instant::now();
    let columns: Vec<Vec<Scalar>> = (0..RECORD_CHUNKS)
        .into_par_iter()
        .map(|j| {
            let col: Vec<Scalar> = source.iter().map(|r| r[j]).collect();
            encode(ec, &col)
        })
        .collect();
    let mut rows: Vec<Vec<Scalar>> = (0..2 * SOURCE_RECORDS)
        .into_par_iter()
        .map(|i| columns.iter().map(|c| c[i]).collect())
        .collect();
    drop(columns);
    if let Some(i) = bad_parity {
        let mut rng = rand::rng();
        rows[i] = (0..RECORD_CHUNKS)
            .map(|_| random_scalar(&mut rng))
            .collect();
    }
    let column = t.elapsed();
    let t = Instant::now();
    let records: Vec<Vec<Scalar>> = rows.par_iter().map(|r| encode(ec, r)).collect();
    let row = t.elapsed();
    let t = Instant::now();
    let record_levels: Vec<Vec<Vec<Blake3Hash>>> =
        records.par_iter().map(|r| record_levels(r)).collect();
    let segment_levels = tree_levels(
        record_levels
            .iter()
            .map(|l| record_leaf(&root(l)))
            .collect(),
    );
    let trees = t.elapsed();
    let t = Instant::now();
    let y: Vec<Vec<Scalar>> = (0..COMBINATIONS)
        .map(|l| {
            let rho = derive_rho(&root(&segment_levels), l);
            source.par_iter().map(|r| dot(r, &rho)).collect()
        })
        .collect();
    let rlc = t.elapsed();
    (
        Segment {
            records,
            record_levels,
            segment_levels,
            y,
        },
        WriterTimes {
            column,
            row,
            trees,
            rlc,
        },
    )
}

#[derive(Debug, PartialEq)]
enum Check {
    Ok,
    BadPath,
    NotRowCodeword,
    RlcMismatch,
}

/// The custodian check, also the fraud-proof verification: record `i` (all its committed
/// chunks), its path, the segment root and `y`. Membership comes first, so that no verdict is
/// given about a record that was not committed.
fn custodian_check(
    ec: &ErasureCoding,
    segment_root: &Blake3Hash,
    i: usize,
    record: &[Scalar],
    record_path: &[Blake3Hash],
    y: &[Vec<Scalar>],
) -> Check {
    // (a) record root under the segment root
    let levels = record_levels(record);
    if !verify_path(segment_root, &record_leaf(&root(&levels)), i, record_path) {
        return Check::BadPath;
    }
    // (b) row codeword: re-extend the source half and compare the parity half
    let source: Vec<Scalar> = record.iter().step_by(2).copied().collect();
    let re = encode(ec, &source);
    if re
        .iter()
        .zip(record)
        .any(|(a, b)| a.to_bytes() != b.to_bytes())
    {
        return Check::NotRowCodeword;
    }
    // (c) RLC: <source, ρ> = (G y)_i
    for (l, y_l) in y.iter().enumerate() {
        let rho = derive_rho(segment_root, l);
        let gy = encode(ec, y_l);
        if dot(&source, &rho).to_bytes() != gy[i].to_bytes() {
            return Check::RlcMismatch;
        }
    }
    Check::Ok
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn main() {
    let threads = rayon::current_num_threads();
    let ec = ErasureCoding::new(NonZeroUsize::new(16).unwrap()).unwrap();
    let mut rng = rand::rng();
    let source: Vec<Vec<Scalar>> = (0..SOURCE_RECORDS)
        .map(|_| {
            (0..RECORD_CHUNKS)
                .map(|_| random_scalar(&mut rng))
                .collect()
        })
        .collect();

    let (seg, w) = write(&ec, &source, None);
    let seg_root = root(&seg.segment_levels);
    let writer_total = w.column + w.row + w.trees + w.rlc;

    // Custodian checks on honest records (source and parity rows)
    let mut checks = Vec::new();
    let mut all_ok = true;
    for i in [0usize, 1, 77, 200, 255] {
        let p = path(&seg.segment_levels, i);
        let t = Instant::now();
        let c = custodian_check(&ec, &seg_root, i, &seg.records[i], &p, &seg.y);
        checks.push(t.elapsed());
        all_ok &= c == Check::Ok;
    }
    let custodian = median(checks);

    // Samples: a 16-chunk group of a random record
    let group_depth = GROUP.ilog2() as usize; // the group's subtree is 4 levels
    let mut sample_times = Vec::new();
    let mut sample_bytes = 0;
    let mut samples_ok = true;
    for _ in 0..75 {
        let i = rng.random_range(0..2 * SOURCE_RECORDS);
        let g = rng.random_range(0..(2 * RECORD_CHUNKS) / GROUP);
        let levels = &seg.record_levels[i];
        let chunks = &seg.records[i][g * GROUP..(g + 1) * GROUP];
        // path of the group's subtree root (level `group_depth`, index g) to the record root
        let inner: Vec<Blake3Hash> = path(&levels[group_depth..], g);
        let record_root = root(levels);
        let outer = path(&seg.segment_levels, i);
        sample_bytes = GROUP * FIELD + inner.len() * 32 + 32 + outer.len() * 32;
        let t = Instant::now();
        let sub = root(&tree_levels(
            chunks.iter().map(|c| chunk_leaf(&c.to_bytes())).collect(),
        ));
        samples_ok &= verify_path(&record_root, &sub, g, &inner)
            && verify_path(&seg_root, &record_leaf(&record_root), i, &outer);
        sample_times.push(t.elapsed());
    }
    let sample_time = median(sample_times);

    // Dishonest writer 1: a parity record that is a valid row codeword of unrelated data
    let bad_i = 2 * rng.random_range(0..SOURCE_RECORDS) + 1;
    let (bad, _) = write(&ec, &source, Some(bad_i));
    let bad_root = root(&bad.segment_levels);
    let p = path(&bad.segment_levels, bad_i);
    let t = Instant::now();
    let verdict_bad_parity =
        custodian_check(&ec, &bad_root, bad_i, &bad.records[bad_i], &p, &bad.y);
    let fraud_verify = t.elapsed();
    // honest records of the same dishonest segment still pass (only the bad one is caught)
    let other = if bad_i == 1 { 3 } else { 1 };
    let other_ok = custodian_check(
        &ec,
        &bad_root,
        other,
        &bad.records[other],
        &path(&bad.segment_levels, other),
        &bad.y,
    ) == Check::Ok;
    // Dishonest writer 2: one chunk of a record changed after extension (not a row codeword),
    // and the changed record committed: (a) holds, so only check (b) can catch it
    let mut changed = seg.records[5].clone();
    changed[1] = random_scalar(&mut rng);
    let mut leaves = seg.segment_levels[0].clone();
    leaves[5] = record_leaf(&root(&record_levels(&changed)));
    let changed_levels = tree_levels(leaves);
    let changed_root = root(&changed_levels);
    let changed_y: Vec<Vec<Scalar>> = (0..COMBINATIONS)
        .map(|l| {
            let rho = derive_rho(&changed_root, l);
            source.par_iter().map(|r| dot(r, &rho)).collect()
        })
        .collect();
    let verdict_bad_row = custodian_check(
        &ec,
        &changed_root,
        5,
        &changed,
        &path(&changed_levels, 5),
        &changed_y,
    );

    let fraud_bytes = RECORD_CHUNKS * FIELD + 8 * 32 + COMBINATIONS * SOURCE_RECORDS * FIELD;
    println!(
        "# Hybrid hash-based DA on one data segment (128 records of 2^15 scalars, rate 1/2 both ways)\n"
    );
    println!("{threads} threads.\n");
    println!("| Item | Hybrid (hash) | KZG today (AIP-7) |");
    println!("|---|---|---|");
    println!(
        "| Writer | {:.1} s on {threads} threads: column extension {:.1} s, row extension {:.1} s, record and segment trees {:.1} s, `y` {:.2} s | FK20 2,052 core-s, plus record commitments |",
        writer_total.as_secs_f64(),
        w.column.as_secs_f64(),
        w.row.as_secs_f64(),
        w.trees.as_secs_f64(),
        w.rlc.as_secs_f64()
    );
    println!(
        "| Published with the commitment | `y_1 … y_{COMBINATIONS}`: {} scalars, {} KiB | 6 KiB manifest |",
        COMBINATIONS * SOURCE_RECORDS,
        COMBINATIONS * SOURCE_RECORDS * FIELD / 1024
    );
    println!(
        "| Custodian check per record | {:.0} ms (re-extend, record tree, RLC); honest records accepted: {all_ok} | batched proof-set check 0.36 s, plus a 192 KiB proof set per record |",
        ms(custodian)
    );
    println!(
        "| Sample (16-chunk group) | {sample_bytes} bytes, verified in {:.3} ms; 75 per segment: {:.1} KiB; all accepted: {samples_ok} | 568 bytes, 1.49 ms; 41.6 KiB |",
        ms(sample_time),
        (75 * sample_bytes) as f64 / 1024.0
    );
    println!(
        "| Fraud proof (record source half, path, `y`) | {:.0} KiB, verified in {:.0} ms | – |",
        fraud_bytes as f64 / 1024.0,
        ms(fraud_verify)
    );
    println!(
        "| Parity record replaced by a valid row codeword of other data | caught by check: {:?}; other records of that segment still pass: {other_ok} | – |",
        verdict_bad_parity
    );
    println!(
        "| One chunk of a record changed (not a row codeword) | caught by check: {:?} | – |",
        verdict_bad_row
    );
}
