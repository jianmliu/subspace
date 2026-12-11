//! Costs of PoC-4 with hash commitments: the writer, the manifest check, the record check a
//! custodian runs at intake, samples, and fraud proofs.
//!
//! One core: `RAYON_NUM_THREADS=1 cargo run --release -p subspace-das --example costs`
//! (on Linux, prefix `taskset -c 0`).

use parity_scale_codec::Encode;
use std::time::Instant;
use subspace_core_primitives::ScalarBytes;
use subspace_core_primitives::pieces::Record;
use subspace_das::grid::SOURCE_ROWS;
use subspace_das::hash_da::{GroupSample, SegmentManifest, commit_records};
use subspace_das::sample::SAMPLE_BYTES;
use subspace_das::{
    DasSetup, DataIndex, FraudEvidence, GroupIndex, RecordTree, RowIndex, Sample, SampleId,
    check_record, write_segment,
};
use subspace_kzg::Scalar;

fn time<T>(reps: u32, mut f: impl FnMut() -> T) -> (f64, T) {
    let start = Instant::now();
    let mut out = f();
    for _ in 1..reps {
        out = f();
    }
    (start.elapsed().as_secs_f64() * 1e3 / f64::from(reps), out)
}

fn random_records(seed: &[u8], n: usize) -> Vec<Record> {
    let mut reader = blake3::Hasher::new().update(seed).finalize_xof();
    let mut records = Record::new_zero_vec(n);
    for record in &mut records {
        for chunk in record.iter_mut() {
            let mut safe = [0u8; ScalarBytes::SAFE_BYTES];
            reader.fill(&mut safe);
            *chunk = Scalar::from(&safe).to_bytes();
        }
    }
    records
}

fn main() {
    let ec = &DasSetup::get().erasure_coding;
    println!(
        "rayon threads: {} (set RAYON_NUM_THREADS=1 for one core)",
        rayon_threads()
    );

    let source = random_records(b"costs", SOURCE_ROWS);
    let (t, segment) = time(1, || write_segment(ec, &source));
    println!(
        "writer, one segment (column extension, 256 row extensions and record trees, y_1, y_2): {:.1} s",
        t / 1e3
    );

    let (t, manifest) = time(5, || {
        segment
            .manifest
            .check(ec, &segment.segment_root, &segment.y_digest)
            .unwrap()
    });
    println!(
        "manifest check (256 roots to segment_root, y to y_digest, G y and gamma precomputed): {t:.1} ms; manifest {} B",
        SegmentManifest::SIZE
    );

    let (t, tree) = time(10, || {
        check_record(ec, &manifest, 3, &segment.records[3]).unwrap()
    });
    println!(
        "record check at intake (row extension, record tree, two combinations): {t:.1} ms per row"
    );
    let (t, _) = time(10, || {
        RecordTree::from_record(ec, &segment.records[3]).unwrap()
    });
    println!("  of which row extension and record tree: {t:.1} ms");

    let id = SampleId {
        data_index: DataIndex(7),
        row: RowIndex(3),
        group: GroupIndex::new(1234).unwrap(),
    };
    let (t, sample) = time(10_000, || Sample::new(id, &tree, &manifest));
    println!("sample from a kept record tree: {:.2} µs", t * 1e3);
    let (t, _) = time(10_000, || {
        sample.verify(&id, &segment.segment_root).unwrap()
    });
    println!(
        "sample check (membership): {:.2} µs; {} B on the wire ({} B without index fields)",
        t * 1e3,
        SAMPLE_BYTES,
        GroupSample::SIZE
    );

    // An inconsistent segment: parity record 3 replaced by unrelated data.
    let mut records = segment.records.clone();
    records[3] = random_records(b"other", 1).remove(0);
    let bad = commit_records(ec, records);
    let bad_manifest = bad
        .manifest
        .check(ec, &bad.segment_root, &bad.y_digest)
        .unwrap();
    assert!(check_record(ec, &bad_manifest, 3, &bad.records[3]).is_err());
    let proof = bad_manifest.fraud_proof(3, FraudEvidence::Inconsistent(bad.records[3].to_vec()));
    let (t, valid) = time(10, || proof.verify(ec, &bad.segment_root, &bad.y_digest));
    assert!(valid);
    println!(
        "fraud proof, failing combination: verify {t:.1} ms, {} B",
        proof.encoded_size()
    );
    let full = RecordTree::from_record(ec, &bad.records[3]).unwrap();
    let proof = bad_manifest.fraud_proof(3, FraudEvidence::NotRowCodeword(full.chunks().to_vec()));
    let (t, valid) = time(10, || proof.verify(ec, &bad.segment_root, &bad.y_digest));
    assert!(valid);
    println!(
        "fraud proof, full record: verify {t:.1} ms, {} B",
        proof.encoded_size()
    );
}

fn rayon_threads() -> String {
    std::env::var("RAYON_NUM_THREADS").unwrap_or_else(|_| "default".into())
}
