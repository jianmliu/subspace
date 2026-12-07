//! PoC-1 measurements M2, M3, M5: slot derivation, data-slot piece verification, live-set proofs.
use std::num::{NonZeroU64, NonZeroUsize};
use std::time::Instant;
use subspace_core_primitives::hashes::{Blake3Hash, blake3_hash};
use subspace_core_primitives::pieces::{PieceOffset, Record, RecordCommitment};
use subspace_core_primitives::sectors::SectorId;
use subspace_core_primitives::segments::HistorySize;
use subspace_data_segments::builder::build_from_commitments;
use subspace_data_segments::header::{DataSegmentIndex, DataSegmentMeta, RetentionPredicate};
use subspace_data_segments::live_set::{LiveSet, verify_membership};
use subspace_data_segments::slots::{derive_data_slot, derive_history_piece};
use subspace_data_segments::verify::{
    DataSlotCheckParams, DataSlotWitness, SegmentStatus, verify_data_slot_piece,
};
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::{Kzg, Scalar};
use subspace_verification::is_record_commitment_hash_valid;

fn per<F: FnMut(u64)>(n: u64, mut f: F) -> f64 {
    let t = Instant::now();
    for i in 0..n {
        f(i);
    }
    t.elapsed().as_secs_f64() / n as f64
}

fn main() {
    let hs = |n| HistorySize::from(NonZeroU64::new(n).unwrap());
    let sid = |i: u64| SectorId::new(blake3_hash(&i.to_le_bytes()), 0, hs(1508));
    // M2: slot derivation
    let id = sid(1);
    let h = per(200_000, |i| {
        std::hint::black_box(derive_history_piece(
            &id,
            PieceOffset::from((i % 500) as u16),
            hs(1508),
            500,
            hs(5),
            (hs(1), hs(10)),
        ));
    });
    let d = per(200_000, |i| {
        std::hint::black_box(derive_data_slot(
            &id,
            PieceOffset::from((500 + i % 500) as u16),
            7,
            541_000,
        ));
    });
    println!(
        "M2 derive: history slot {:.0} ns, data slot {:.0} ns",
        h * 1e9,
        d * 1e9
    );

    // M3: piece check of a data slot vs a history slot (the KZG record check is the same)
    let kzg = Kzg::new();
    let ec = ErasureCoding::new(
        NonZeroUsize::new(Record::NUM_S_BUCKETS.next_power_of_two().ilog2() as usize).unwrap(),
    )
    .unwrap();
    let source: Vec<RecordCommitment> = (0..128u64)
        .map(|i| {
            let mut b = [0u8; 31];
            b[..8].copy_from_slice(&(i + 1).to_le_bytes());
            RecordCommitment::from(
                kzg.commit(&kzg.poly(&[Scalar::from(&b), Scalar::from(&b)]).unwrap())
                    .unwrap(),
            )
        })
        .collect();
    let meta = DataSegmentMeta {
        segment_index: DataSegmentIndex(0),
        prev_segment_header_hash: Blake3Hash::default(),
        retention: RetentionPredicate::Never,
        object: [0; 32],
        owner_refund: [0; 32],
    };
    let seg = build_from_commitments(&kzg, &ec, &source, meta).unwrap();
    for &n in &[10_000u64, 100_000, 541_000] {
        let t = Instant::now();
        let mut list: Vec<DataSegmentIndex> = (0..n).map(|i| DataSegmentIndex(i + 1)).collect();
        list[0] = DataSegmentIndex(0);
        let live = LiveSet::new(1, list);
        let build = t.elapsed();
        let root = live.root();
        let proof = live.proof(n / 3);
        let seg_at = live.segments[(n / 3) as usize];
        let v = per(20_000, |_| {
            std::hint::black_box(verify_membership(&root, n, n / 3, seg_at, &proof));
        });
        println!(
            "M5 live set of {n}: build {build:.2?}, proof {} siblings = {} bytes, verify {:.1} us",
            proof.siblings.len(),
            32 + proof.siblings.len() * 40,
            v * 1e6
        );
        if n == 541_000 {
            // A sector/offset whose slot points at index 0 (segment 0) for the M3 timing
            let (s, o) = (0u64..)
                .flat_map(|s| (500u16..1000).map(move |o| (s, o)))
                .find(|(s, o)| {
                    derive_data_slot(&sid(*s), PieceOffset::from(*o), 1, n)
                        .unwrap()
                        .live_index
                        == 0
                })
                .unwrap_or((0, 500));
            let _ = (s, o);
        }
    }
    // M3 with a small live set where the target is known
    let live = LiveSet::new(1, vec![DataSegmentIndex(0)]);
    let root = live.root();
    let commitment = seg.header.segment_commitment();
    let live_root = |v: u32| (v == 1).then_some(root);
    let lookup = |i: DataSegmentIndex| {
        (i == DataSegmentIndex(0)).then_some((commitment, SegmentStatus::Live))
    };
    let params = DataSlotCheckParams {
        history_slots: 500,
        max_pieces_in_sector: 1000,
        current_version: 1,
        live_root: &live_root,
        data_segment: &lookup,
    };
    let w = DataSlotWitness {
        version: 1,
        live_set_len: 1,
        live_set_proof: live.proof(0),
        data_segment: DataSegmentIndex(0),
    };
    let off = PieceOffset::from(600);
    let pos = derive_data_slot(&id, off, 1, 1).unwrap().position as usize;
    let data = per(200, |_| {
        verify_data_slot_piece(
            &kzg,
            &id,
            off,
            &seg.record_commitments[pos],
            &seg.record_witnesses[pos],
            &w,
            &params,
        )
        .unwrap();
    });
    let hist = per(200, |_| {
        let hash = Scalar::try_from(subspace_core_primitives::hashes::blake3_254_hash_to_scalar(
            seg.record_commitments[pos].as_ref(),
        ))
        .unwrap();
        assert!(is_record_commitment_hash_valid(
            &kzg,
            &hash,
            &commitment,
            &seg.record_witnesses[pos],
            pos as u32
        ));
    });
    println!(
        "M3 piece check: data slot {:.2} ms (incl. live-set proof of a 1-segment list), history-slot KZG check alone {:.2} ms",
        data * 1e3,
        hist * 1e3
    );
}
