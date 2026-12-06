//! PoC-1 M2: the φ split (Q3), live-set commitments (Q6), and data-slot verification (Q4).

use std::cell::Cell;
use std::num::{NonZeroU64, NonZeroUsize};
use subspace_core_primitives::hashes::{Blake3Hash, blake3_hash};
use subspace_core_primitives::pieces::{PieceOffset, Record, RecordCommitment};
use subspace_core_primitives::sectors::SectorId;
use subspace_core_primitives::segments::HistorySize;
use subspace_data_segments::builder::{DataSegment, build_from_commitments};
use subspace_data_segments::header::{DataSegmentIndex, DataSegmentMeta, RetentionPredicate};
use subspace_data_segments::live_set::{LiveSet, verify_membership};
use subspace_data_segments::slots::{
    EMPTY_SLOT, SlotKind, derive_data_slot, derive_history_piece, history_slots, pos_seed_data,
    slot_kind,
};
use subspace_data_segments::verify::{
    DataSlotCheckParams, DataSlotError, DataSlotWitness, SegmentStatus, verify_data_slot_piece,
};
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::{Kzg, Scalar};

const M: u16 = 1000;

fn hs(n: u64) -> HistorySize {
    HistorySize::from(NonZeroU64::new(n).unwrap())
}

fn sector(i: u64) -> SectorId {
    SectorId::new(blake3_hash(&i.to_le_bytes()), (i % 1000) as u16, hs(1508))
}

#[test]
fn phi_split_and_recent_history() {
    let h = history_slots(M, 500);
    assert_eq!(h, 500);
    assert_eq!(history_slots(M, 250), 250);
    assert_eq!(history_slots(M, 1000), 1000);
    // Rounded down, as AIP-3 specifies
    assert_eq!(history_slots(20, 330), 6);
    assert_eq!(history_slots(7, 500), 3);
    assert_eq!(slot_kind(PieceOffset::from(499), h), SlotKind::History);
    assert_eq!(slot_kind(PieceOffset::from(500), h), SlotKind::Data);

    // Recent-history interleaving keeps its fraction within the history slots: with H = 500,
    // odd offsets below 2 * H / 10 = 100 draw from the last 5 segments only.
    let history_size = hs(1508);
    let recent = hs(5);
    let fraction = (hs(1), hs(10));
    let recent_start = (1508 - 5) * 256;
    let mut forced = 0;
    for s in 0..200 {
        let id = sector(s);
        for o in 0..h {
            let p =
                derive_history_piece(&id, PieceOffset::from(o), history_size, h, recent, fraction);
            assert!(u64::from(p) < 1508 * 256);
            if o < 100 && o % 2 == 1 {
                assert!(u64::from(p) >= recent_start, "offset {o} must be recent");
                forced += 1;
            }
        }
    }
    // 50 of 500 history slots per sector, the same 10% as 100 of 1000 today
    assert_eq!(forced, 200 * 50);
}

#[test]
fn data_slots_are_uniform() {
    let live_len = 1000u64;
    let mut seg = vec![0u64; live_len as usize];
    let mut pos = [0u64; 256];
    let h = history_slots(M, 500);
    let sectors = 2000u64;
    for s in 0..sectors {
        let id = sector(s);
        for o in h..M {
            let t = derive_data_slot(&id, PieceOffset::from(o), 3, live_len).unwrap();
            seg[t.live_index as usize] += 1;
            pos[t.position as usize] += 1;
        }
    }
    let n = sectors * u64::from(M - h);
    let chi2 = |counts: &[u64]| {
        let e = n as f64 / counts.len() as f64;
        counts
            .iter()
            .map(|c| (*c as f64 - e).powi(2) / e)
            .sum::<f64>()
    };
    // 1% critical values: df 999 ≈ 1106.7, df 255 ≈ 310.5
    let (c1, c2) = (chi2(&seg), chi2(&pos));
    println!("chi2 over segments {c1:.1} (df 999), over positions {c2:.1} (df 255)");
    assert!(c1 < 1106.7 && c2 < 310.5);
    // Empty slot and empty live set yield no target
    assert!(derive_data_slot(&sector(0), PieceOffset::from(600), EMPTY_SLOT, live_len).is_none());
    assert!(derive_data_slot(&sector(0), PieceOffset::from(600), 3, 0).is_none());
}

#[test]
fn live_set_proofs() {
    for len in [1u64, 2, 3, 5, 8, 1000, 1001] {
        let ls = LiveSet::new(1, (0..len).map(|i| DataSegmentIndex(i * 3 + 1)).collect());
        let root = ls.root();
        for i in [0, len / 2, len - 1] {
            let seg = ls.segments[i as usize];
            let p = ls.proof(i);
            assert!(
                verify_membership(&root, len, i, seg, &p),
                "len {len} index {i}"
            );
            assert!(!verify_membership(
                &root,
                len,
                i,
                DataSegmentIndex(seg.0 + 1),
                &p
            ));
            assert!(!verify_membership(&root, len + 1, i, seg, &p));
            if len > 1 {
                assert!(!verify_membership(&root, len, (i + 1) % len, seg, &p));
                let mut bad = p.clone();
                bad[0] = Blake3Hash::default();
                assert!(!verify_membership(&root, len, i, seg, &bad));
            }
        }
        assert!(!verify_membership(
            &root,
            len,
            len,
            ls.segments[0],
            &ls.proof(0)
        ));
    }
}

struct Fixture {
    kzg: Kzg,
    segment: DataSegment,
    live: Vec<LiveSet>,
}

fn fixture() -> Fixture {
    let kzg = Kzg::new();
    let ec = ErasureCoding::new(
        NonZeroUsize::new(Record::NUM_S_BUCKETS.next_power_of_two().ilog2() as usize).unwrap(),
    )
    .unwrap();
    // Valid but cheap source commitments: commitments to random degree-1 polynomials
    let source: Vec<RecordCommitment> = (0..128u64)
        .map(|i| {
            let s = |x: u64| {
                let mut b = [0u8; 31];
                b[..8].copy_from_slice(&x.to_le_bytes());
                Scalar::from(&b)
            };
            let poly = kzg.poly(&[s(i * 2 + 1), s(i * 2 + 2)]).unwrap();
            RecordCommitment::from(kzg.commit(&poly).unwrap())
        })
        .collect();
    let meta = DataSegmentMeta {
        segment_index: DataSegmentIndex(13),
        prev_segment_header_hash: Blake3Hash::default(),
        retention: RetentionPredicate::Never,
        object: [0; 32],
        owner_refund: [0; 32],
    };
    let segment = build_from_commitments(&kzg, &ec, &source, meta).unwrap();
    // Versions 0..=10 of a live list of segments 10..=19 (segment 13 at index 3)
    let live = (0..=10)
        .map(|v| LiveSet::new(v, (10..20).map(DataSegmentIndex).collect()))
        .collect();
    Fixture { kzg, segment, live }
}

#[test]
fn data_slot_verification() {
    let f = fixture();
    let h = history_slots(M, 500);
    let current = 10u32;
    let status = Cell::new(SegmentStatus::Live);
    let live_root = |v: u32| f.live.get(v as usize).map(LiveSet::root);
    let commitment = f.segment.header.segment_commitment();
    let data_segment =
        |i: DataSegmentIndex| (i == DataSegmentIndex(13)).then(|| (commitment, status.get()));
    let params = DataSlotCheckParams {
        history_slots: h,
        max_pieces_in_sector: M,
        current_version: current,
        live_root: &live_root,
        data_segment: &data_segment,
    };

    // Find a (sector, offset) whose slot at version `current` points at segment 13
    let (id, offset) = (0..)
        .flat_map(|s| (h..M).map(move |o| (s, o)))
        .find(|(s, o)| {
            derive_data_slot(&sector(*s), PieceOffset::from(*o), current, 10)
                .unwrap()
                .live_index
                == 3
        })
        .map(|(s, o)| (sector(s), PieceOffset::from(o)))
        .unwrap();
    let make = |version: u32| {
        let t = derive_data_slot(&id, offset, version, 10).unwrap();
        let ls = &f.live[version as usize];
        (
            DataSlotWitness {
                version,
                live_set_len: 10,
                live_set_proof: ls.proof(t.live_index),
                data_segment: ls.segments[t.live_index as usize],
            },
            t.position as usize,
        )
    };
    let check = |w: &DataSlotWitness, pos: usize, off: PieceOffset| {
        verify_data_slot_piece(
            &f.kzg,
            &id,
            off,
            &f.segment.record_commitments[pos],
            &f.segment.record_witnesses[pos],
            w,
            &params,
        )
    };

    let (w, pos) = make(current);
    assert_eq!(check(&w, pos, offset), Ok(()));
    // The same piece status rules
    for (s, ok) in [
        (SegmentStatus::Plotted, true),
        (SegmentStatus::SoftExpired, true),
        (SegmentStatus::Pending, false),
        (SegmentStatus::HardExpired, false),
        (SegmentStatus::Demoted, false),
        (SegmentStatus::Dropped, false),
    ] {
        status.set(s);
        assert_eq!(check(&w, pos, offset).is_ok(), ok, "{s:?}");
        if !ok {
            assert_eq!(
                check(&w, pos, offset),
                Err(DataSlotError::SegmentNotLive(s))
            );
        }
    }
    status.set(SegmentStatus::Live);

    // Wrong position within the right segment
    let wrong_pos = (pos + 1) % 256;
    assert_eq!(
        check(&w, wrong_pos, offset),
        Err(DataSlotError::InvalidPiece)
    );
    // History slot presented as a data slot; offset out of range
    assert_eq!(
        check(&w, pos, PieceOffset::from(h - 1)),
        Err(DataSlotError::NotADataSlot)
    );
    assert_eq!(
        check(&w, pos, PieceOffset::from(M)),
        Err(DataSlotError::OffsetOutOfRange)
    );
    // Versions: empty and future are rejected; there is no lower bound (no forced refresh)
    let mut e = w.clone();
    e.version = EMPTY_SLOT;
    assert_eq!(check(&e, pos, offset), Err(DataSlotError::EmptySlot));
    e.version = current + 1;
    assert_eq!(
        check(&e, pos, offset),
        Err(DataSlotError::VersionFromFuture)
    );
    // A wrong live-set proof, a wrong length, or another segment claimed
    let mut e = w.clone();
    e.live_set_proof[0] = Blake3Hash::default();
    assert_eq!(check(&e, pos, offset), Err(DataSlotError::NotInLiveSet));
    let mut e = w.clone();
    e.live_set_len = 11;
    assert_eq!(check(&e, pos, offset), Err(DataSlotError::NotInLiveSet));
    let mut e = w.clone();
    e.data_segment = DataSegmentIndex(14);
    assert_eq!(check(&e, pos, offset), Err(DataSlotError::NotInLiveSet));
    // Unknown version root
    let short_root = |v: u32| (v < 5).then(|| f.live[v as usize].root());
    let p2 = DataSlotCheckParams {
        history_slots: h,
        max_pieces_in_sector: M,
        current_version: current,
        live_root: &short_root,
        data_segment: &data_segment,
    };
    assert_eq!(
        verify_data_slot_piece(
            &f.kzg,
            &id,
            offset,
            &f.segment.record_commitments[pos],
            &f.segment.record_witnesses[pos],
            &w,
            &p2
        ),
        Err(DataSlotError::UnknownVersion)
    );
    // Every version since 0 verifies when its slot points at segment 13, however old
    let mut accepted = 0;
    for v in 0..=current {
        let (wv, pv) = make(v);
        if wv.data_segment == DataSegmentIndex(13) {
            assert_eq!(check(&wv, pv, offset), Ok(()), "version {v}");
            accepted += 1;
        } else {
            assert_eq!(
                check(&wv, pv, offset),
                Err(DataSlotError::UnknownSegment),
                "version {v}"
            );
        }
    }
    assert!(accepted >= 1);
}

#[test]
fn pos_seed_data_binds_version_and_commitment() {
    let id = sector(5);
    let o = PieceOffset::from(700);
    let c1 = RecordCommitment::from([1u8; RecordCommitment::SIZE]);
    let c2 = RecordCommitment::from([2u8; RecordCommitment::SIZE]);
    let base = pos_seed_data(&id, o, 3, &c1);
    assert_eq!(base, pos_seed_data(&id, o, 3, &c1));
    assert_ne!(base, pos_seed_data(&id, o, 4, &c1), "version");
    assert_ne!(base, pos_seed_data(&id, o, 3, &c2), "record commitment");
    assert_ne!(
        base,
        pos_seed_data(&id, PieceOffset::from(701), 3, &c1),
        "offset"
    );
    assert_ne!(base, pos_seed_data(&sector(6), o, 3, &c1), "sector");
    assert_ne!(
        base,
        id.derive_evaluation_seed(o),
        "differs from the history-slot seed"
    );
}
