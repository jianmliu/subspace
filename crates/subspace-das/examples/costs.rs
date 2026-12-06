//! Costs of PoC-4 step 1 on one core: row extension, FK20 proof sets, sample checks, the
//! batched proof-set check, on-demand multi-proofs, and the manifest check.
//!
//! taskset -c 0 cargo run --release -p subspace-das --example costs

use kzg::FK20MultiSettings;
use std::time::Instant;
use subspace_core_primitives::pieces::RecordCommitment;
use subspace_das::custody::{era_keys, strata_count};
use subspace_das::proof_set::{ProofSet, group_proof, verify_group, verify_proof_set};
use subspace_das::row::{ExtendedRow, Row};
use subspace_das::sample::{SAMPLE_BYTES, Sample};
use subspace_das::{
    CheckedManifest, DasSetup, DataIndex, GROUPS_PER_ROW, GroupIndex, RowIndex, SampleId, manifest,
};
use subspace_data_segments::builder::{SEGMENT_SOURCE_BYTES, build_from_bytes};
use subspace_data_segments::header::{DataSegmentIndex, DataSegmentMeta, RetentionPredicate};
use subspace_kzg::Scalar;

fn time<T>(reps: u32, mut f: impl FnMut() -> T) -> (f64, T) {
    let start = Instant::now();
    let mut out = f();
    for _ in 1..reps {
        out = f();
    }
    (start.elapsed().as_secs_f64() * 1e3 / f64::from(reps), out)
}

fn random_bytes(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        out.extend_from_slice(&x.wrapping_mul(0x2545_f491_4f6c_dd1d).to_le_bytes());
    }
    out.truncate(len);
    out
}

fn main() {
    println!(
        "threads available to this process: {}",
        std::thread::available_parallelism().map_or(0, |n| n.get())
    );
    let (t, setup) = time(1, DasSetup::get);
    println!("load reference string, 2^16 domain, subspace-kzg instance: {t:.0} ms (once)");

    // A real segment: synthetic bytes, real commitments (PoC-1's builder, the archiver's path).
    let meta = DataSegmentMeta {
        segment_index: DataSegmentIndex(7),
        prev_segment_header_hash: Default::default(),
        retention: RetentionPredicate::Never,
        object: [1; 32],
        owner_refund: [2; 32],
    };
    let bytes = random_bytes(SEGMENT_SOURCE_BYTES, 42);
    let (t, (segment, pieces)) = time(1, || {
        build_from_bytes(&setup.kzg, &setup.erasure_coding, &bytes, meta).unwrap()
    });
    println!(
        "writer: build a data segment (erasure code, 128 record commitments, 256 witnesses): {:.1} s",
        t / 1e3
    );
    let sc = segment.header.segment_commitment();

    // Rows.
    let chunks = pieces[0].record().as_slice();
    let (t, row) = time(10, || Row::from_chunks(&setup, chunks).unwrap());
    println!("row polynomial from a record (decode 2^15 scalars, inverse FFT 2^15): {t:.1} ms");
    let (t, commitment) = time(3, || row.commit(&setup));
    println!("record commitment (MSM 2^15): {t:.0} ms");
    let (t, ext) = time(10, || row.extend(&setup));
    println!("row extension from coefficients (FFT 2^16): {t:.1} ms");
    let (t, _) = time(10, || ExtendedRow::from_values(&setup, row.values.clone()));
    println!("row extension from the record's values (inverse FFT 2^15 + FFT 2^16): {t:.1} ms");
    let scalars = Scalar::vec_from_repr(row.values.clone());
    let (t, _) = time(10, || setup.erasure_coding.extend(&scalars).unwrap());
    println!("for comparison, the farmer's ErasureCoding::extend (2^15 parity values): {t:.1} ms");

    // FK20.
    let (t, _) = time(1, || setup.fk20());
    println!(
        "FK20 precomputation for c = 16 (once per reference string): {:.1} s",
        t / 1e3
    );
    let (t, raw) = time(2, || {
        setup.fk20().data_availability_optimized(&row.poly).unwrap()
    });
    println!(
        "FK20: all {GROUPS_PER_ROW} group proofs of one record (data_availability_optimized): {:.2} s",
        t / 1e3
    );
    let (t, proofs) = time(3, || ProofSet::from_proofs(raw.clone()));
    assert_eq!(proofs, ProofSet::compute(&setup, &row));
    println!("encode the proof set (4,096 compressed points, 192 KiB): {t:.0} ms");
    let (t, decoded) = time(3, || ProofSet::from_bytes(proofs.as_bytes()).unwrap());
    assert_eq!(decoded, proofs);
    println!("decode a received proof set (4,096 points, subgroup checks): {t:.0} ms");

    let g = GroupIndex::new(1234).unwrap();
    let (t, p) = time(5, || group_proof(&setup, &row, g));
    assert_eq!(p, *proofs.proof(g));
    println!("single group multi-proof on demand (division + MSM ~2^15): {t:.0} ms");

    // Manifest (a sampler checks it once per segment and takes `C_row` from it).
    let source: Vec<RecordCommitment> = segment
        .record_commitments
        .iter()
        .step_by(2)
        .copied()
        .collect();
    let (t, checked) = time(10, || CheckedManifest::check(&setup, &source, &sc).unwrap());
    println!(
        "manifest: extend 128 source commitments, derive the segment commitment, keep the 256 commitments: {t:.1} ms"
    );

    // Samples.
    let id = SampleId {
        data_index: DataIndex(7),
        row: RowIndex(0),
        group: g,
    };
    let (t, sample) = time(1000, || Sample::new(id, &ext, &proofs));
    println!(
        "server: build a sample from the extended row and proof set: {:.1} us",
        t * 1e3
    );
    let encoded = sample.encode().unwrap();
    assert_eq!(encoded.len(), SAMPLE_BYTES);
    let (t, r) = time(200, || {
        Sample::decode(&encoded)
            .unwrap()
            .verify(&setup, &id, &checked)
    });
    assert_eq!(r, Ok(()));
    println!(
        "verify one sample ({SAMPLE_BYTES} bytes: decode, multi-proof against C_row from the manifest): {t:.2} ms"
    );
    let cells = ext.group_cells(g);
    let (t, ok) = time(200, || {
        verify_group(&setup, &commitment, g, &cells, proofs.proof(g))
    });
    assert!(ok);
    println!("  of which the multi-proof check (check_proof_multi): {t:.2} ms");

    // Batched check.
    let (t, ok) = time(3, || verify_proof_set(&setup, &commitment, &ext, &proofs));
    assert!(ok);
    println!(
        "batched check of one row's proof set (4,096 proofs, one random linear combination): {t:.0} ms"
    );
    let bad = proofs
        .clone()
        .with_proof(g, *proofs.proof(GroupIndex::new(1).unwrap()));
    assert!(!verify_proof_set(&setup, &commitment, &ext, &bad));
    println!("  (rejects a set with one wrong proof)");

    // Manifest, split up.
    let (t, r) = time(10, || {
        manifest::check_extended(&setup, &source, &segment.record_commitments)
    });
    assert_eq!(r, Ok(()));
    println!("manifest: extend 128 source commitments and compare 256: {t:.1} ms");
    let (t, r) = time(10, || manifest::check_manifest(&setup, &source, &sc));
    assert_eq!(r, Ok(()));
    println!(
        "manifest: extend and derive the segment commitment (as from a 6 KiB manifest): {t:.1} ms"
    );

    // Custody.
    let s_e = strata_count(100_000);
    let (t, keys) = time(10, || era_keys(s_e, 1));
    println!(
        "custody: all {} keys of an era at S_e = {s_e} (100,000 nodes): {t:.1} ms",
        keys.len() * 256
    );
}
