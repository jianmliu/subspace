//! PoC-1 M1: data segments from commitments (Q1) and the data segment header chain (Q2).

use parity_scale_codec::{Decode, Encode};
use std::num::NonZeroUsize;
use subspace_core_primitives::hashes::{Blake3Hash, blake3_254_hash_to_scalar};
use subspace_core_primitives::pieces::{Record, RecordCommitment, RecordWitness};
use subspace_data_segments::builder::{
    PIECES, SEGMENT_SOURCE_BYTES, build_from_bytes, build_from_commitments, record_commitment,
    split_blob,
};
use subspace_data_segments::header::{
    DataSegmentHeader, DataSegmentIndex, DataSegmentMeta, RetentionPredicate,
};
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::{Kzg, Scalar};
use subspace_verification::is_record_commitment_hash_valid;

fn erasure_coding() -> ErasureCoding {
    ErasureCoding::new(
        NonZeroUsize::new(Record::NUM_S_BUCKETS.next_power_of_two().ilog2() as usize).unwrap(),
    )
    .unwrap()
}

/// Deterministic pseudo-random bytes (xorshift64*), fast enough for 124 MiB.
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

fn meta(index: u64, prev: Blake3Hash) -> DataSegmentMeta {
    DataSegmentMeta {
        segment_index: DataSegmentIndex(index),
        prev_segment_header_hash: prev,
        retention: RetentionPredicate::OnRelease {
            source: 0,
            object: [7; 32],
        },
        object: [7; 32],
        owner_refund: [9; 32],
    }
}

fn piece_verifies(
    kzg: &Kzg,
    header: &DataSegmentHeader,
    commitment: &RecordCommitment,
    witness: &RecordWitness,
    position: u32,
) -> bool {
    is_record_commitment_hash_valid(
        kzg,
        &Scalar::try_from(blake3_254_hash_to_scalar(commitment.as_ref())).unwrap(),
        &header.segment_commitment(),
        witness,
        position,
    )
}

#[test]
fn header_codec_and_chain() {
    let mut prev = Blake3Hash::default();
    let mut headers = Vec::new();
    for i in 0..3 {
        let h = DataSegmentHeader::new(meta(i, prev), Default::default());
        prev = h.hash();
        headers.push(h);
    }
    for w in headers.windows(2) {
        assert_eq!(w[1].prev_segment_header_hash(), w[0].hash());
    }
    for h in &headers {
        let decoded = DataSegmentHeader::decode(&mut h.encode().as_slice()).unwrap();
        assert_eq!(&decoded, h);
    }
    // Each retention predicate round-trips with its codec index
    for r in [
        RetentionPredicate::Never,
        RetentionPredicate::OnRelease {
            source: 3,
            object: [1; 32],
        },
        RetentionPredicate::AtHeight { height: 42 },
    ] {
        let e = r.encode();
        assert_eq!(RetentionPredicate::decode(&mut e.as_slice()).unwrap(), r);
    }
    assert_eq!(RetentionPredicate::Never.encode(), vec![0]);
}

#[test]
fn commitments_only_equals_bytes() {
    let kzg = Kzg::new();
    let ec = erasure_coding();
    let bytes = random_bytes(SEGMENT_SOURCE_BYTES, 1);
    let m = meta(0, Blake3Hash::default());

    // Writer side: from bytes
    let (from_bytes, pieces) = build_from_bytes(&kzg, &ec, &bytes, m).unwrap();
    // Every node: from the source commitments alone (even positions)
    let source: Vec<RecordCommitment> = from_bytes
        .record_commitments
        .iter()
        .step_by(2)
        .copied()
        .collect();
    let from_commitments = build_from_commitments(&kzg, &ec, &source, m).unwrap();

    assert_eq!(from_commitments.header, from_bytes.header);
    assert_eq!(
        from_commitments.record_commitments,
        from_bytes.record_commitments
    );
    assert_eq!(
        from_commitments.record_witnesses,
        from_bytes.record_witnesses
    );

    // Every piece verifies against the header built from commitments
    for (position, piece) in pieces.iter().enumerate() {
        assert!(
            piece_verifies(
                &kzg,
                &from_commitments.header,
                piece.commitment(),
                piece.witness(),
                position as u32
            ),
            "piece {position}"
        );
    }
    // Parity records' commitments, derived homomorphically, equal commitments to their bytes
    for position in [1usize, 3, 127, PIECES - 1] {
        let direct = RecordCommitment::from(
            record_commitment(&kzg, pieces[position].record().as_slice()).unwrap(),
        );
        assert_eq!(
            direct, from_commitments.record_commitments[position],
            "parity piece {position}"
        );
    }
    // A piece does not verify at another position or against another segment
    assert!(!piece_verifies(
        &kzg,
        &from_commitments.header,
        pieces[0].commitment(),
        pieces[0].witness(),
        1
    ));
    let other = build_from_commitments(&kzg, &ec, &source, meta(1, Blake3Hash::default())).unwrap();
    assert_eq!(
        other.header.segment_commitment(),
        from_commitments.header.segment_commitment()
    );
    let mut tampered = source.clone();
    tampered.swap(0, 1);
    let other = build_from_commitments(&kzg, &ec, &tampered, m).unwrap();
    assert!(!piece_verifies(
        &kzg,
        &other.header,
        pieces[0].commitment(),
        pieces[0].witness(),
        0
    ));
}

#[test]
fn padded_two_segment_blob() {
    let kzg = Kzg::new();
    let ec = erasure_coding();
    let blob = random_bytes(SEGMENT_SOURCE_BYTES + SEGMENT_SOURCE_BYTES / 2, 2);
    let parts = split_blob(&blob);
    assert_eq!(parts.len(), 2);
    assert!(parts[1][SEGMENT_SOURCE_BYTES / 2..].iter().all(|b| *b == 0));
    let mut prev = Blake3Hash::default();
    for (i, part) in parts.iter().enumerate() {
        let (segment, pieces) = build_from_bytes(&kzg, &ec, part, meta(i as u64, prev)).unwrap();
        assert_eq!(segment.header.prev_segment_header_hash(), prev);
        for position in [0usize, PIECES - 1] {
            assert!(piece_verifies(
                &kzg,
                &segment.header,
                pieces[position].commitment(),
                pieces[position].witness(),
                position as u32
            ));
        }
        prev = segment.header.hash();
    }
}
