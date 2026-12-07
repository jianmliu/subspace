//! Offline: archive a segment of random data, then recompute its roots from the pieces as a
//! recomputing party would (`cargo test --release -p subspace-history-roots`; KZG is slow in debug
//! builds).

use rand::RngExt;
use std::num::NonZeroUsize;
use subspace_archiving::archiver::Archiver;
use subspace_archiving::hash_commitments::segment_hash_commitments;
use subspace_core_primitives::pieces::{Piece, Record};
use subspace_erasure_coding::ErasureCoding;
use subspace_history_roots::{
    Output, RecomputeError, check_output, legacy_digest, recompute_segment,
};
use subspace_kzg::Kzg;

#[test]
fn recompute_matches_archiver_and_rejects_bad_pieces() {
    let kzg = Kzg::new();
    let erasure_coding = ErasureCoding::new(
        NonZeroUsize::new(Record::NUM_S_BUCKETS.next_power_of_two().ilog2() as usize).unwrap(),
    )
    .unwrap();
    let mut input = vec![0u8; 130 * 1024 * 1024];
    rand::rng().fill(input.as_mut_slice());
    let mut archiver = Archiver::new(kzg.clone(), erasure_coding.clone());
    let segment = archiver
        .add_block(input, Default::default(), true)
        .archived_segments
        .remove(0);
    let index = segment.segment_header.segment_index();
    let commitment = segment.segment_header.segment_commitment();
    let pieces: Vec<Piece> = segment.pieces.pieces().collect();

    // Same roots as the archiver-side computation.
    let roots = recompute_segment(&kzg, &erasure_coding, index, commitment, &pieces).unwrap();
    let (segment_root, piece_commitments) =
        segment_hash_commitments(&segment.pieces, &erasure_coding);
    assert_eq!(roots.segment_root, segment_root);
    for (r, p) in roots.record_roots.iter().zip(&piece_commitments) {
        assert_eq!(*r, p.record_root);
    }

    // A piece from a wrong source is refused, not hashed.
    let mut bad = pieces.clone();
    bad[17].record_mut()[3][5] ^= 1;
    assert_eq!(
        recompute_segment(&kzg, &erasure_coding, index, commitment, &bad),
        Err(RecomputeError::InvalidPiece {
            segment_index: index,
            position: 17
        })
    );
    // Pieces out of order are refused too (their witnesses are for other positions).
    let mut swapped = pieces.clone();
    swapped.swap(3, 4);
    assert!(recompute_segment(&kzg, &erasure_coding, index, commitment, &swapped).is_err());
    assert!(matches!(
        recompute_segment(&kzg, &erasure_coding, index, commitment, &pieces[..255]),
        Err(RecomputeError::PieceCount { .. })
    ));

    // Output files round-trip and are re-checkable offline.
    let dir = std::env::temp_dir().join(format!("history-roots-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let output = Output::create(&dir).unwrap();
    output.write_segment(&roots).unwrap();
    let digest = output.write_digest(&[roots.segment_root]).unwrap();
    assert_eq!(check_output(&dir).unwrap(), (1, digest));
    // The digest binds the count and the order.
    assert_ne!(
        digest,
        legacy_digest(&[roots.segment_root, roots.segment_root])
    );
    // A tampered record-root list is caught.
    let list = dir.join("record_roots/0.bin");
    let mut bytes = std::fs::read(&list).unwrap();
    bytes[40] ^= 1;
    std::fs::write(&list, bytes).unwrap();
    assert!(check_output(&dir).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}
