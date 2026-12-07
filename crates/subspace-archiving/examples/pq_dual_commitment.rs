//! Post-quantum analysis: costs of hash-based "dual commitments" to archived history next to the
//! KZG ones (`aip/pq-analysis`). Archives one segment of random data, then measures:
//!
//! - archiving the segment as today (KZG record and segment commitments, witnesses);
//! - computing the record roots, segment root and per-piece paths;
//! - proving one audited chunk: KZG (recover the polynomial, create a witness) against Merkle
//!   (recover the chunks, rebuild the record tree, take the path);
//! - verifying: two KZG openings against two Merkle paths;
//! - sizes.
//!
//! `cargo run --release -p subspace-archiving --features parallel --example pq_dual_commitment`

use rand::RngExt;
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};
use subspace_archiving::archiver::Archiver;
use subspace_archiving::hash_commitments::{
    HashChunkProof, PieceHashCommitment, chunk_leaf, path, record_tree, root,
    segment_hash_commitments, tree_levels,
};
use subspace_core_primitives::ScalarBytes;
use subspace_core_primitives::hashes::blake3_254_hash_to_scalar;
use subspace_core_primitives::pieces::{Piece, Record, RecordCommitment, RecordWitness};
use subspace_core_primitives::segments::{ArchivedHistorySegment, SegmentHeader};
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::{Commitment, Kzg, Scalar, Witness};

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn main() {
    let threads = rayon::current_num_threads();
    let kzg = Kzg::new();
    let erasure_coding = ErasureCoding::new(
        NonZeroUsize::new(Record::NUM_S_BUCKETS.next_power_of_two().ilog2() as usize)
            .expect("not zero"),
    )
    .expect("erasure coding");

    // 1. Archive one segment of random data (as the archiver does today).
    let mut input = vec![0u8; 140 * 1024 * 1024];
    rand::rng().fill(input.as_mut_slice());
    let mut archiver = Archiver::new(kzg.clone(), erasure_coding.clone());
    let t = Instant::now();
    let outcome = archiver.add_block(input, Default::default(), true);
    let archive_time = t.elapsed();
    let segment = outcome
        .archived_segments
        .first()
        .expect("140 MiB fills at least one segment");
    let archived_segments = outcome.archived_segments.len();
    let SegmentHeader::V0 {
        segment_commitment, ..
    } = segment.segment_header;
    let pieces: &ArchivedHistorySegment = &segment.pieces;

    // 2. Hash commitments for the segment.
    let mut dual_times = Vec::new();
    let mut result = None;
    for _ in 0..3 {
        let t = Instant::now();
        result = Some(segment_hash_commitments(pieces, &erasure_coding));
        dual_times.push(t.elapsed());
    }
    let (segment_root, piece_commitments) = result.expect("ran");
    let dual_time = median(dual_times);

    // One record tree on one thread.
    let mut one_record = Vec::new();
    for i in 0..5 {
        let piece: Piece = pieces.pieces().nth(i).expect("piece");
        let t = Instant::now();
        let _ = root(&record_tree(piece.record(), &erasure_coding));
        one_record.push(t.elapsed());
    }
    let one_record = median(one_record);

    // 3. Proving one audited chunk, as a farmer does when it wins.
    let position = 37usize;
    let s_bucket = 12_345usize;
    let piece = pieces.pieces().nth(position).expect("piece");
    let (record, record_commitment, record_witness) = piece.split();
    let record_commitment: RecordCommitment = *record_commitment;
    let record_witness: RecordWitness = *record_witness;

    // The farmer holds the s-bucket chunks that had proofs of space (about half); recovery starts
    // from them. Here: every other chunk missing, the worst case recovery handles.
    let all_chunks = subspace_archiving::hash_commitments::s_bucket_chunks(record, &erasure_coding);
    let held: Vec<Option<Scalar>> = all_chunks
        .iter()
        .enumerate()
        .map(|(i, c)| (i % 2 == 0).then(|| Scalar::try_from(c).expect("valid")))
        .collect();

    let mut kzg_prove = Vec::new();
    let mut witness = None;
    for _ in 0..3 {
        let t = Instant::now();
        let poly = erasure_coding.recover_poly(&held).expect("recover");
        witness = Some(
            kzg.create_witness(&poly, Record::NUM_S_BUCKETS, s_bucket as u32)
                .expect("witness"),
        );
        kzg_prove.push(t.elapsed());
    }
    let chunk_witness: Witness = witness.expect("ran");

    let mut merkle_prove = Vec::new();
    let mut proof = None;
    for _ in 0..3 {
        let t = Instant::now();
        let chunks = erasure_coding.recover(&held).expect("recover");
        let levels = tree_levels(chunks.iter().map(|c| chunk_leaf(&c.to_bytes())).collect());
        proof = Some(HashChunkProof {
            chunk: chunks[s_bucket].to_bytes(),
            chunk_path: path(&levels, s_bucket),
            piece: piece_commitments[position].clone(),
        });
        merkle_prove.push(t.elapsed());
    }
    let proof = proof.expect("ran");
    assert_eq!(proof.chunk, all_chunks[s_bucket], "recovered chunk");
    assert_eq!(
        root(&tree_levels(all_chunks.iter().map(chunk_leaf).collect())),
        piece_commitments[position].record_root,
        "recovered tree matches the archived root"
    );

    // 4. Verification, repeated.
    let n = 2_000;
    let chunk_scalar = Scalar::try_from(&all_chunks[s_bucket]).expect("valid");
    let record_commitment_kzg = Commitment::try_from(&record_commitment).expect("valid");
    let segment_commitment_kzg = Commitment::try_from(&segment_commitment).expect("valid");
    let record_witness_kzg = Witness::try_from(&record_witness).expect("valid");
    let commitment_hash =
        Scalar::try_from(blake3_254_hash_to_scalar(record_commitment.as_ref())).expect("valid");
    let t = Instant::now();
    for _ in 0..n {
        assert!(kzg.verify(
            &record_commitment_kzg,
            Record::NUM_S_BUCKETS,
            s_bucket as u32,
            &chunk_scalar,
            &chunk_witness,
        ));
        assert!(kzg.verify(
            &segment_commitment_kzg,
            ArchivedHistorySegment::NUM_PIECES,
            position as u32,
            &commitment_hash,
            &record_witness_kzg,
        ));
    }
    let kzg_verify = t.elapsed() / n;
    let t = Instant::now();
    for _ in 0..n {
        assert!(proof.verify(&segment_root, position, s_bucket));
    }
    let merkle_verify = t.elapsed() / n;
    assert!(!proof.verify(&segment_root, position, s_bucket + 1));
    assert!(!proof.verify(&segment_root, position + 1, s_bucket));

    // Checking an archived piece against the segment commitment, as a recomputation of the
    // roots of existing history would (one thread per piece).
    let mut piece_checks = Vec::new();
    for i in 0..6 {
        let piece = pieces.pieces().nth(i).expect("piece");
        let t = Instant::now();
        assert!(subspace_verification::is_piece_valid(
            &kzg,
            &piece,
            &segment_commitment,
            i as u32,
        ));
        piece_checks.push(t.elapsed());
    }
    let piece_check = median(piece_checks);

    // 5. Sizes.
    let kzg_proof_bytes =
        RecordCommitment::SIZE + RecordWitness::SIZE + 48 + ScalarBytes::FULL_BYTES;
    println!("# Dual commitments: measurements\n");
    println!(
        "Machine: {threads} rayon threads; one segment archived from 140 MiB of random data ({archived_segments} segments produced).\n"
    );
    println!("| Item | KZG (today) | Hash (dual) |");
    println!("|---|---|---|");
    println!(
        "| Archiving one segment | {:.0} ms (whole add_block, {archived_segments} segments: {:.0} ms each) | + {:.0} ms for record roots, segment root and paths ({:.1}% more) |",
        ms(archive_time),
        ms(archive_time) / archived_segments as f64,
        ms(dual_time),
        100.0 * ms(dual_time) / (ms(archive_time) / archived_segments as f64)
    );
    println!(
        "| One record tree, one thread | – | {:.1} ms (erasure extension and 2^17 BLAKE3 calls) |",
        ms(one_record)
    );
    println!(
        "| Per-piece commitment data | {} B (record commitment + witness) | + {} B (record root + 8-level path); piece {} B → {} B (+{:.3}%) |",
        RecordCommitment::SIZE + RecordWitness::SIZE,
        PieceHashCommitment::SIZE,
        Piece::SIZE,
        Piece::SIZE + PieceHashCommitment::SIZE,
        100.0 * PieceHashCommitment::SIZE as f64 / Piece::SIZE as f64
    );
    println!("| Per-segment header | 48 B segment commitment | + 32 B segment root |");
    println!(
        "| Proving one audited chunk | {:.1} ms (recover polynomial + witness) | {:.1} ms (recover chunks + record tree + path) |",
        ms(median(kzg_prove)),
        ms(median(merkle_prove))
    );
    println!(
        "| Proof in a solution | {kzg_proof_bytes} B (chunk, record commitment, two witnesses) | {} B (chunk, 16-level path, record root, 8-level path) |",
        HashChunkProof::SIZE
    );
    println!(
        "| Verifying one solution's storage proof | {:.3} ms (two openings) | {:.4} ms (two paths, 26 BLAKE3 calls) |",
        ms(kzg_verify),
        ms(merkle_verify)
    );
    println!(
        "| Checking one archived piece (`is_piece_valid`, one thread) | {:.0} ms (record commitment recomputed, one opening) | – |",
        ms(piece_check)
    );
    println!("\nsegment root: {}", hex::encode(segment_root));
}
