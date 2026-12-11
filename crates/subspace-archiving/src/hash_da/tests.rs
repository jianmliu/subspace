use super::*;
use std::num::NonZeroUsize;
use std::sync::OnceLock;

fn ec() -> &'static ErasureCoding {
    static EC: OnceLock<ErasureCoding> = OnceLock::new();
    EC.get_or_init(|| ErasureCoding::new(NonZeroUsize::new(16).unwrap()).unwrap())
}

/// Pseudo-random records of valid scalars.
fn random_records(seed: u8, n: usize) -> Vec<Record> {
    let mut reader = blake3::Hasher::new().update(&[seed]).finalize_xof();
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

fn honest() -> &'static WrittenSegment {
    static SEGMENT: OnceLock<WrittenSegment> = OnceLock::new();
    SEGMENT.get_or_init(|| write_segment(ec(), &random_records(1, SOURCE_RECORDS)))
}

fn checked(segment: &WrittenSegment) -> CheckedManifest {
    segment
        .manifest
        .check(ec(), &segment.segment_root, &segment.y_digest)
        .unwrap()
}

fn source_chunks(record: &Record) -> Vec<Chunk> {
    record.to_vec()
}

#[test]
fn honest_records_pass_and_serve_samples() {
    let segment = honest();
    let manifest = checked(segment);
    assert_eq!(segment.manifest.encode().len(), SegmentManifest::SIZE + 6);
    for index in [0, 1, 2, 77, 200, 255] {
        let tree = check_record(ec(), &manifest, index, &segment.records[index]).unwrap();
        assert_eq!(
            check_extended_record(ec(), &manifest, index, tree.chunks()),
            Ok(())
        );
        for group in [0, 1, 2047, GROUPS - 1] {
            let sample = GroupSample::new(&tree, &manifest, index, group);
            assert_eq!(sample.encode().len(), GroupSample::SIZE);
            assert_eq!(GroupSample::SIZE, 1184);
            assert!(sample.verify(&segment.segment_root, index, group));
            assert!(!sample.verify(&segment.segment_root, index, group ^ 1));
            assert!(!sample.verify(&segment.segment_root, index ^ 1, group));
            let mut bad = sample.clone();
            bad.chunks[3][0] ^= 1;
            assert!(!bad.verify(&segment.segment_root, index, group));
            let mut bad = sample.clone();
            bad.group_path[5] = Blake3Hash::default();
            assert!(!bad.verify(&segment.segment_root, index, group));
        }
    }
    // A record checked at the wrong position fails (a).
    assert_eq!(
        check_record(ec(), &manifest, 3, &segment.records[2]).err(),
        Some(RecordCheckError::NotCommitted)
    );
}

#[test]
fn manifests_must_match_both_commitments() {
    let segment = honest();
    let mut swapped = segment.manifest.clone();
    swapped.record_roots.swap(0, 1);
    assert_eq!(
        swapped
            .check(ec(), &segment.segment_root, &segment.y_digest)
            .err(),
        Some(ManifestError::SegmentRoot)
    );
    let mut other_y = segment.manifest.clone();
    other_y.y[1][7] = Scalar::from(&[9u8; ScalarBytes::SAFE_BYTES]).to_bytes();
    assert_eq!(
        other_y
            .check(ec(), &segment.segment_root, &segment.y_digest)
            .err(),
        Some(ManifestError::YDigest)
    );
    let mut short = segment.manifest.clone();
    short.y[0].pop();
    assert_eq!(
        short
            .check(ec(), &segment.segment_root, &segment.y_digest)
            .err(),
        Some(ManifestError::Shape)
    );
}

#[test]
fn no_fraud_proof_holds_against_an_honest_segment() {
    let segment = honest();
    let manifest = checked(segment);
    for index in [0, 5] {
        let source = source_chunks(&segment.records[index]);
        let proof = manifest.fraud_proof(index, FraudEvidence::Inconsistent(source));
        assert!(!proof.verify(ec(), &segment.segment_root, &segment.y_digest));
        let full = RecordTree::from_record(ec(), &segment.records[index]).unwrap();
        let proof =
            manifest.fraud_proof(index, FraudEvidence::NotRowCodeword(full.chunks().to_vec()));
        assert!(!proof.verify(ec(), &segment.segment_root, &segment.y_digest));
    }
    // A record that is not committed does not make a proof, whatever it holds.
    let stranger = random_records(7, 1);
    let proof = manifest.fraud_proof(4, FraudEvidence::Inconsistent(source_chunks(&stranger[0])));
    assert!(!proof.verify(ec(), &segment.segment_root, &segment.y_digest));
}

#[test]
fn a_parity_record_of_other_data_is_caught_and_proven() {
    // A dishonest writer replaces parity record 3 by unrelated data: still a row codeword, so (a)
    // holds, but the column code no longer does.
    let mut records = honest().records.clone();
    records[3] = random_records(2, 1).remove(0);
    let segment = commit_records(ec(), records);
    let manifest = checked(&segment);
    assert!(matches!(
        check_record(ec(), &manifest, 3, &segment.records[3]),
        Err(RecordCheckError::Inconsistent { .. })
    ));
    // The other records still pass: only holders of record 3 can tell.
    for index in [1, 2, 4] {
        assert!(check_record(ec(), &manifest, index, &segment.records[index]).is_ok());
    }
    let proof = manifest.fraud_proof(
        3,
        FraudEvidence::Inconsistent(source_chunks(&segment.records[3])),
    );
    assert!(proof.verify(ec(), &segment.segment_root, &segment.y_digest));
    let decoded = FraudProof::decode(&mut proof.encode().as_slice()).unwrap();
    assert!(decoded.verify(ec(), &segment.segment_root, &segment.y_digest));
    // Bound to its segment, its position and its `y`.
    assert!(!proof.verify(ec(), &honest().segment_root, &segment.y_digest));
    assert!(!proof.verify(ec(), &segment.segment_root, &honest().y_digest));
    let mut moved = proof.clone();
    moved.record_index = 5;
    assert!(!moved.verify(ec(), &segment.segment_root, &segment.y_digest));
}

#[test]
fn a_record_that_is_not_a_row_codeword_needs_the_full_record() {
    // A dishonest writer commits record 6 with one parity chunk changed.
    let base = honest();
    let mut chunks = RecordTree::from_record(ec(), &base.records[6])
        .unwrap()
        .chunks()
        .to_vec();
    chunks[13] = Scalar::from(&[5u8; ScalarBytes::SAFE_BYTES]).to_bytes();
    let mut record_roots = base.manifest.record_roots.clone();
    record_roots[6] = root(&tree_levels(chunks.iter().map(chunk_leaf).collect()));
    let source: Vec<Vec<Scalar>> = base
        .records
        .iter()
        .step_by(2)
        .map(|r| scalars(r.as_slice()).unwrap())
        .collect();
    let (manifest, segment_root, digest) = commit_roots(record_roots, &source);
    let checked = manifest.check(ec(), &segment_root, &digest).unwrap();

    // From the source half the record looks uncommitted: not provable that way.
    assert_eq!(
        check_record(ec(), &checked, 6, &base.records[6]).err(),
        Some(RecordCheckError::NotCommitted)
    );
    let half = checked.fraud_proof(
        6,
        FraudEvidence::Inconsistent(source_chunks(&base.records[6])),
    );
    assert!(!half.verify(ec(), &segment_root, &digest));
    // With the committed chunks it is.
    assert_eq!(
        check_extended_record(ec(), &checked, 6, &chunks),
        Err(RecordCheckError::NotRowCodeword)
    );
    let full = checked.fraud_proof(6, FraudEvidence::NotRowCodeword(chunks.clone()));
    assert!(full.verify(ec(), &segment_root, &digest));
    // Samples of the committed chunks still verify: sampling alone cannot see it.
    let tree = RecordTree::new(chunks);
    let sample = GroupSample::new(&tree, &checked, 6, 0);
    assert!(sample.verify(&segment_root, 6, 0));
}
