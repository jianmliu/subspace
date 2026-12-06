//! L0 tests of PoC-4 step 1 on a real data segment (synthetic data, real commitments built by
//! PoC-1's `subspace-data-segments`).
//!
//! Run in release mode: `cargo test --release -p subspace-das`. The shared fixture builds a
//! segment (128 record commitments), the FK20 precomputation and one row's proof set once per
//! test binary; that takes about a minute on one core.

use kzg::{FK20MultiSettings, Fr as _, G1};
use rust_kzg_blst::types::fr::FsFr;
use rust_kzg_blst::types::g1::FsG1;
use std::sync::OnceLock;
use subspace_core_primitives::hashes::blake3_254_hash_to_scalar;
use subspace_core_primitives::pieces::RecordCommitment;
use subspace_core_primitives::segments::{ArchivedHistorySegment, SegmentCommitment};
use subspace_das::custody::{self, custody_key, strata_count, stratum};
use subspace_das::grid::{COLUMNS, GROUPS_PER_ROW, RECORD_SCALARS};
use subspace_das::manifest::{self, CheckedManifest, ManifestError};
use subspace_das::proof_set::{self, PROOF_SET_BYTES, ProofSet, group_proof, verify_proof_set};
use subspace_das::row::{ExtendedRow, Row};
use subspace_das::sample::{SAMPLE_BYTES, Sample, SampleError};
use subspace_das::{DasSetup, DataIndex, GroupIndex, RowIndex, SampleId};
use subspace_data_segments::builder::{DataSegment, SEGMENT_SOURCE_BYTES, build_from_bytes};
use subspace_data_segments::header::{DataSegmentIndex, DataSegmentMeta, RetentionPredicate};
use subspace_kzg::Scalar;
use subspace_verification::is_record_commitment_hash_valid;

const DATA_INDEX: u64 = 7;

/// Deterministic pseudo-random bytes (xorshift64*).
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

/// Deterministic "random" group indices.
fn random_groups(n: usize, seed: u64) -> Vec<GroupIndex> {
    random_bytes(2 * n, seed)
        .chunks(2)
        .map(|b| GroupIndex::new(u16::from_le_bytes([b[0], b[1]]) % GROUPS_PER_ROW as u16).unwrap())
        .collect()
}

struct Fixture {
    segment: DataSegment,
    pieces: Box<ArchivedHistorySegment>,
    /// Row 0 (a source record)
    row0: Row,
    ext0: ExtendedRow,
    proofs0: ProofSet,
    /// The segment's checked manifest (what a sampler keeps)
    manifest: CheckedManifest,
}

fn fixture() -> &'static Fixture {
    static F: OnceLock<Fixture> = OnceLock::new();
    F.get_or_init(|| {
        let setup = DasSetup::get();
        let bytes = random_bytes(SEGMENT_SOURCE_BYTES, 42);
        let meta = DataSegmentMeta {
            segment_index: DataSegmentIndex(DATA_INDEX),
            prev_segment_header_hash: Default::default(),
            retention: RetentionPredicate::Never,
            object: [1; 32],
            owner_refund: [2; 32],
        };
        let (segment, pieces) =
            build_from_bytes(&setup.kzg, &setup.erasure_coding, &bytes, meta).unwrap();
        let row0 = Row::from_chunks(&setup, pieces[0].record().as_slice()).unwrap();
        let ext0 = row0.extend(&setup);
        let proofs0 = ProofSet::compute(&setup, &row0);
        let source: Vec<RecordCommitment> = segment
            .record_commitments
            .iter()
            .step_by(2)
            .copied()
            .collect();
        let manifest =
            CheckedManifest::check(&setup, &source, &segment.header.segment_commitment()).unwrap();
        Fixture {
            segment,
            pieces: Box::new(pieces),
            row0,
            ext0,
            proofs0,
            manifest,
        }
    })
}

fn segment_commitment() -> SegmentCommitment {
    fixture().segment.header.segment_commitment()
}

fn row_commitment(row: usize) -> [u8; 48] {
    *fixture().segment.record_commitments[row]
}

#[test]
fn row_extension_matches_archiver_farmer_and_solutions() {
    let setup = DasSetup::get();
    let f = fixture();

    // Commitment: equal to the archiver's record commitment in the piece.
    assert_eq!(f.row0.commit(&setup).to_bytes(), row_commitment(0));
    assert_eq!(*f.pieces[0].commitment(), f.segment.record_commitments[0]);

    // Even columns are the record's chunks.
    assert_eq!(f.ext0.cells.len(), COLUMNS);
    for i in 0..RECORD_SCALARS {
        assert!(f.ext0.cells[2 * i].equals(&f.row0.values[i]));
    }

    // The farmer's extension: source chunks interleaved with `ErasureCoding::extend`'s parity.
    let source = Scalar::vec_from_repr(f.row0.values.clone());
    let parity = setup.erasure_coding.extend(&source).unwrap();
    for i in 0..RECORD_SCALARS {
        assert!(
            f.ext0.cells[2 * i + 1].equals(&parity[i]),
            "odd column {}",
            2 * i + 1
        );
    }

    // Solutions: `Kzg::create_witness(poly, 2^16, s)` opens the record commitment at column s.
    let ss: Vec<Scalar> = Scalar::vec_from_repr(f.row0.values.clone());
    let poly = setup.kzg.poly(&ss).unwrap();
    let commitment = setup.kzg.commit(&poly).unwrap();
    assert_eq!(commitment.to_bytes(), row_commitment(0));
    for s in [0u32, 1, 4097, 65_535] {
        let w = setup.kzg.create_witness(&poly, COLUMNS, s).unwrap();
        let value = Scalar::vec_from_repr(vec![f.ext0.cells[s as usize]])[0];
        assert!(
            setup.kzg.verify(&commitment, COLUMNS, s, &value, &w),
            "column {s}"
        );
    }

    // A parity row: its record (from the piece) commits to the extended commitment.
    let row1 = Row::from_chunks(&setup, f.pieces[1].record().as_slice()).unwrap();
    assert_eq!(row1.commit(&setup).to_bytes(), row_commitment(1));

    // `ExtendedRow::from_values` (what a server does) gives the same row.
    assert_eq!(
        ExtendedRow::from_values(&setup, f.row0.values.clone()),
        f.ext0
    );
}

#[test]
fn fk20_proofs_match_on_demand_multi_proofs() {
    let setup = DasSetup::get();
    let f = fixture();
    let commitment = f.row0.commit(&setup);
    let mut groups = vec![
        GroupIndex::new(0).unwrap(),
        GroupIndex::new(1).unwrap(),
        GroupIndex::new(4095).unwrap(),
    ];
    groups.extend(random_groups(5, 1234));
    for g in groups {
        let on_demand = group_proof(&setup, &f.row0, g);
        assert!(on_demand.equals(f.proofs0.proof(g)), "group {}", g.get());
        assert!(proof_set::verify_group(
            &setup,
            &commitment,
            g,
            &f.ext0.group_cells(g),
            f.proofs0.proof(g)
        ));
    }
    // A proof of another group does not verify.
    let g = GroupIndex::new(5).unwrap();
    let h = GroupIndex::new(6).unwrap();
    assert!(!proof_set::verify_group(
        &setup,
        &commitment,
        g,
        &f.ext0.group_cells(g),
        f.proofs0.proof(h)
    ));

    // Encoding: 192 KiB, round trip.
    assert_eq!(f.proofs0.as_bytes().len(), PROOF_SET_BYTES);
    assert_eq!(PROOF_SET_BYTES, 192 * 1024);
    let decoded = ProofSet::from_bytes(f.proofs0.as_bytes()).unwrap();
    assert_eq!(&decoded, &f.proofs0);
    assert!(ProofSet::from_bytes(&f.proofs0.as_bytes()[1..]).is_err());
}

#[test]
#[ignore = "runs FK20 a second time (about 10 s): rust-kzg's bit-reversed output order"]
fn fk20_bit_reversed_output_order() {
    let setup = DasSetup::get();
    let f = fixture();
    let bitrev = setup.fk20().data_availability(&f.row0.poly).unwrap();
    for g in 0..GROUPS_PER_ROW as u16 {
        let g = GroupIndex::new(g).unwrap();
        assert!(bitrev[g.bit_reversed()].equals(f.proofs0.proof(g)));
    }
}

#[test]
fn batched_proof_set_check() {
    let setup = DasSetup::get();
    let f = fixture();
    let commitment = f.row0.commit(&setup);
    assert!(verify_proof_set(&setup, &commitment, &f.ext0, &f.proofs0));

    // One wrong proof, at a few places: another group's proof, and the right one plus G.
    for (g, wrong) in [
        (0u16, *f.proofs0.proof(GroupIndex::new(1).unwrap())),
        (
            1234,
            f.proofs0
                .proof(GroupIndex::new(1234).unwrap())
                .add_or_dbl(&FsG1::generator()),
        ),
        (4095, FsG1::identity()),
    ] {
        let bad = f
            .proofs0
            .clone()
            .with_proof(GroupIndex::new(g).unwrap(), wrong);
        assert!(
            !verify_proof_set(&setup, &commitment, &f.ext0, &bad),
            "group {g}"
        );
    }

    // Two proofs swapped.
    let a = GroupIndex::new(10).unwrap();
    let b = GroupIndex::new(20).unwrap();
    let swapped = f
        .proofs0
        .clone()
        .with_proof(a, *f.proofs0.proof(b))
        .with_proof(b, *f.proofs0.proof(a));
    assert!(!verify_proof_set(&setup, &commitment, &f.ext0, &swapped));

    // One wrong cell, or another row's commitment.
    let mut ext = f.ext0.clone();
    ext.cells[77] = ext.cells[77].add(&FsFr::one());
    assert!(!verify_proof_set(&setup, &commitment, &ext, &f.proofs0));
    let other = FsG1::from_bytes(&row_commitment(2)).unwrap();
    assert!(!verify_proof_set(&setup, &other, &f.ext0, &f.proofs0));
}

fn sample_of(group: u16) -> (SampleId, Sample) {
    let f = fixture();
    let id = SampleId {
        data_index: DataIndex(DATA_INDEX),
        row: RowIndex(0),
        group: GroupIndex::new(group).unwrap(),
    };
    let sample = Sample::new(id, &f.ext0, &f.proofs0);
    (id, sample)
}

#[test]
fn sample_verifies_and_every_corrupted_field_fails() {
    let setup = DasSetup::get();
    let f = fixture();
    let m = &f.manifest;
    let (id, sample) = sample_of(3000);

    assert_eq!(SAMPLE_BYTES, 568);
    let encoded = sample.encode().unwrap();
    assert_eq!(encoded.len(), 568);
    assert_eq!(Sample::decode(&encoded).unwrap(), sample);
    assert_eq!(sample.verify(&setup, &id, m), Ok(()));

    // Index fields.
    let mut s = sample.clone();
    s.id.data_index = DataIndex(DATA_INDEX + 1);
    assert_eq!(s.verify(&setup, &id, m), Err(SampleError::WrongId));
    let mut s = sample.clone();
    s.id.row = RowIndex(2);
    assert_eq!(s.verify(&setup, &id, m), Err(SampleError::WrongId));
    // ... and if the sampler had asked for row 2, row 2's commitment from the manifest fails
    // the multi-proof.
    assert_eq!(
        s.verify(&setup, &s.id.clone(), m),
        Err(SampleError::MultiProof)
    );
    let mut s = sample.clone();
    s.id.group = GroupIndex::new(3001).unwrap();
    assert_eq!(s.verify(&setup, &id, m), Err(SampleError::WrongId));
    assert_eq!(
        s.verify(&setup, &s.id.clone(), m),
        Err(SampleError::MultiProof)
    );

    // Every cell.
    for j in 0..16 {
        let mut s = sample.clone();
        let v = FsFr::from_bytes(&s.cells[j]).unwrap().add(&FsFr::one());
        s.cells[j] = v.to_bytes();
        assert_eq!(
            s.verify(&setup, &id, m),
            Err(SampleError::MultiProof),
            "cell {j}"
        );
    }
    let mut s = sample.clone();
    s.cells[0] = [0xff; 32];
    assert_eq!(s.verify(&setup, &id, m), Err(SampleError::InvalidCell(0)));

    // The multi-proof: another group's proof, and garbage.
    let mut s = sample.clone();
    s.proof = f.proofs0.proof_bytes(GroupIndex::new(2999).unwrap());
    assert_eq!(s.verify(&setup, &id, m), Err(SampleError::MultiProof));
    let mut s = sample.clone();
    s.proof = [0x11; 48];
    assert_eq!(
        s.verify(&setup, &id, m),
        Err(SampleError::InvalidProofEncoding)
    );

    // Another row's commitment (as a sampler with a wrong manifest would use).
    let other = FsG1::from_bytes(&row_commitment(2)).unwrap();
    assert_eq!(
        sample.verify_against(&setup, &other),
        Err(SampleError::MultiProof)
    );

    // Every single-bit flip of the encoding (one bit per byte) is rejected.
    for i in 0..SAMPLE_BYTES {
        let mut bytes = encoded;
        bytes[i] ^= 1 << (i % 8);
        let result = Sample::decode(&bytes).and_then(|s| s.verify(&setup, &id, m));
        assert!(result.is_err(), "byte {i}");
    }
    assert_eq!(Sample::decode(&encoded[1..]), Err(SampleError::Length));
}

#[test]
fn samples_at_random_groups_and_a_parity_row() {
    let setup = DasSetup::get();
    let f = fixture();
    let m = &f.manifest;
    for g in random_groups(8, 99) {
        let (id, sample) = sample_of(g.get());
        let decoded = Sample::decode(&sample.encode().unwrap()).unwrap();
        assert_eq!(decoded.verify(&setup, &id, m), Ok(()), "group {}", g.get());
    }

    // Parity row 1: proof on demand (no FK20 run for it), checked against the parity
    // commitment the manifest implies.
    let row1 = Row::from_chunks(&setup, f.pieces[1].record().as_slice()).unwrap();
    let ext1 = row1.extend(&setup);
    let g = GroupIndex::new(77).unwrap();
    let id = SampleId {
        data_index: DataIndex(DATA_INDEX),
        row: RowIndex(1),
        group: g,
    };
    let sample = Sample {
        id,
        cells: ext1.group_cell_bytes(g),
        proof: group_proof(&setup, &row1, g).to_bytes(),
    };
    assert_eq!(sample.verify(&setup, &id, m), Ok(()));
    // Row 1's cells as row 0 fail.
    let mut s = sample.clone();
    s.id.row = RowIndex(0);
    assert_eq!(
        s.verify(&setup, &s.id.clone(), m),
        Err(SampleError::MultiProof)
    );

    // Data index out of the 40-bit range cannot be encoded.
    let mut s = sample.clone();
    s.id.data_index = DataIndex(1 << 40);
    assert_eq!(s.encode(), Err(SampleError::IndexOutOfRange));
}

#[test]
fn manifest_check() {
    let setup = DasSetup::get();
    let f = fixture();
    let all = &f.segment.record_commitments;
    let source: Vec<RecordCommitment> = all.iter().step_by(2).copied().collect();
    let sc = segment_commitment();

    assert_eq!(manifest::check_extended(&setup, &source, all), Ok(()));
    assert_eq!(manifest::check_manifest(&setup, &source, &sc), Ok(()));
    assert_eq!(manifest::segment_commitment(&setup, all), Ok(sc));

    // The checked manifest gives the segment's 256 record commitments: the pieces'
    // commitments, each with a valid witness against the segment commitment (so `C_row` from
    // the manifest is what the row witness would have proven).
    let checked = CheckedManifest::check(&setup, &source, &sc).unwrap();
    assert_eq!(checked.record_commitments(), &all[..]);
    for row in [0usize, 1, 128, 255] {
        assert_eq!(*f.pieces[row].commitment(), all[row]);
        assert_eq!(
            checked.row_commitment(RowIndex(row as u8)).to_bytes(),
            *all[row]
        );
        assert_eq!(checked.row_commitment_bytes(RowIndex(row as u8)), &all[row]);
        let hash = Scalar::try_from(blake3_254_hash_to_scalar(all[row].as_ref())).unwrap();
        assert!(is_record_commitment_hash_valid(
            &setup.kzg,
            &hash,
            &sc,
            f.pieces[row].witness(),
            row as u32
        ));
    }
    assert_eq!(
        CheckedManifest::check(&setup, &source, &SegmentCommitment::from(*all[3])).err(),
        Some(ManifestError::SegmentCommitment)
    );

    // A writer that commits to a parity row that is not the extension.
    let mut bad = all.clone();
    bad[5] = all[7];
    assert_eq!(
        manifest::check_extended(&setup, &source, &bad),
        Err(ManifestError::Mismatch(5))
    );
    let bad_commitment = manifest::segment_commitment(&setup, &bad).unwrap();
    assert_eq!(
        manifest::check_manifest(&setup, &source, &bad_commitment),
        Err(ManifestError::SegmentCommitment)
    );

    // A modified source commitment changes every parity commitment.
    let mut bad_source = source.clone();
    bad_source[3] = source[4];
    assert!(matches!(
        manifest::check_extended(&setup, &bad_source, all),
        Err(ManifestError::Mismatch(_))
    ));
    assert_eq!(
        manifest::check_manifest(&setup, &bad_source, &sc),
        Err(ManifestError::SegmentCommitment)
    );
    assert_eq!(
        manifest::check_extended(&setup, &source[1..], all),
        Err(ManifestError::Length)
    );
}

#[test]
fn custody_keys_and_strata() {
    // S_e = max(1, 2^floor(log2(n · 2 / 1024))).
    for (n, s) in [
        (0u64, 1u64),
        (1, 1),
        (511, 1),
        (512, 1),
        (1_000, 1),
        (1_023, 1),
        (1_024, 2),
        (2_047, 2),
        (2_048, 4),
        (10_000, 16),
        (100_000, 128),
        (1_000_000, 1024),
    ] {
        assert_eq!(strata_count(n), s, "n = {n}");
    }

    // Strata: deterministic, in range, consistent across powers of two (low bits), and spread.
    assert_eq!(stratum(DataIndex(5), 1), 0);
    for d in 0..64 {
        let t8 = stratum(DataIndex(d), 8);
        assert!(t8 < 8);
        assert_eq!(t8, stratum(DataIndex(d), 8));
        assert_eq!(stratum(DataIndex(d), 4), t8 % 4);
    }
    let mut counts = [0u32; 8];
    for d in 0..8_000 {
        counts[stratum(DataIndex(d), 8) as usize] += 1;
    }
    assert!(counts.iter().all(|c| (800..1200).contains(c)), "{counts:?}");

    // Keys: the pinned encoding, and they differ in every input.
    let mut pre = b"aip7-custody".to_vec();
    pre.push(5);
    pre.extend_from_slice(&3u64.to_le_bytes());
    pre.extend_from_slice(&9u64.to_le_bytes());
    assert_eq!(
        custody_key(RowIndex(5), 3, 9),
        *blake3::hash(&pre).as_bytes()
    );
    let k = custody_key(RowIndex(5), 3, 9);
    assert_ne!(k, custody_key(RowIndex(6), 3, 9));
    assert_ne!(k, custody_key(RowIndex(5), 4, 9));
    assert_ne!(k, custody_key(RowIndex(5), 3, 10));
    // Known values, computed independently (Python `blake3`).
    assert_eq!(
        hex(&custody_key(RowIndex(0), 0, 0)),
        "ed2358acb3aae80edf3c60ade3bafe618f7939985ff800e47d3dde054bae9f38"
    );
    assert_eq!(
        hex(&custody_key(RowIndex(5), 3, 9)),
        "27e722eaadbc3c3d1025e183dc187eefdefc18325de6f2238f53d24d8030d7cf"
    );
    let strata: Vec<u64> = (0..6).map(|d| stratum(DataIndex(d), 1024)).collect();
    assert_eq!(strata, [113, 282, 490, 483, 900, 118]);
    let keys = custody::era_keys(4, 2);
    assert_eq!(keys.len(), 4);
    assert_eq!(keys[3][200], custody_key(RowIndex(200), 3, 2));
    assert_eq!(
        custody::segment_row_key(DataIndex(11), RowIndex(1), 4, 2),
        custody_key(RowIndex(1), stratum(DataIndex(11), 4), 2)
    );
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
