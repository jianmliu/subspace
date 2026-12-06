//! PoC-2 stage A1: the data-slot piece check inside `verify_solution` (AIP-3 Section 7).
//!
//! A data-slot solution is built directly from a data segment's piece (no plot needed): its proof
//! of space uses the version- and commitment-bound seed, its chunk and chunk witness come from the
//! erasure-extended record. With the resolved chain state in `PieceCheckParams::data_slot`, the
//! full `verify_solution` accepts it, and each rejection reason fails with its own error.

use std::num::{NonZeroU64, NonZeroUsize};
use subspace_core_primitives::data_slots::{DataSegmentStatus, derive_data_slot, live_set_root};
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::pieces::{PieceOffset, Record, RecordCommitment};
use subspace_core_primitives::pos::PosSeed;
use subspace_core_primitives::pot::PotOutput;
use subspace_core_primitives::sectors::{EMPTY_DATA_SLOT_VERSION, SectorId};
use subspace_core_primitives::segments::{DataSegmentIndex, HistorySize, SegmentCommitment};
use subspace_core_primitives::solutions::{ChunkWitness, DataSlotWitness, Solution};
use subspace_core_primitives::{PublicKey, ScalarBytes};
use subspace_data_segments::builder::{
    SEGMENT_SOURCE_BYTES, SOURCE_RECORDS, build_from_bytes, build_from_commitments,
};
use subspace_data_segments::header::{DataSegmentMeta, RetentionPredicate};
use subspace_data_segments::live_set::LiveSet;
use subspace_data_segments::slots::history_slots;
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::{Kzg, Scalar};
use subspace_proof_of_space::shim::ShimTable;
use subspace_proof_of_space::{Table, TableGenerator};
use subspace_verification::{
    DataSlotPieceCheckParams, Error, PieceCheckParams, VerifySolutionParams, verify_solution,
};

const M: u16 = 1000;
const VERSION: u32 = 3;

fn hs(n: u64) -> HistorySize {
    HistorySize::from(NonZeroU64::new(n).unwrap())
}

fn meta(index: u64) -> DataSegmentMeta {
    DataSegmentMeta {
        segment_index: DataSegmentIndex(index),
        prev_segment_header_hash: Blake3Hash::default(),
        retention: RetentionPredicate::Never,
        object: [0; 32],
        owner_refund: [0; 32],
    }
}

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

struct Fixture {
    solution: Solution<()>,
    slot: u64,
    proof_of_time: PotOutput,
    params: DataSlotPieceCheckParams,
    h: u16,
    /// Commitment of another data segment in the live list
    other_commitment: SegmentCommitment,
}

fn fixture() -> Fixture {
    let kzg = Kzg::new();
    let ec = ErasureCoding::new(
        NonZeroUsize::new(Record::NUM_S_BUCKETS.next_power_of_two().ilog2() as usize).unwrap(),
    )
    .unwrap();
    let h = history_slots(M, 500);

    // Data segment 4 has real pieces; segment 9 reuses its source commitments in another order,
    // so it is a different, valid segment commitment
    let (segment, pieces) =
        build_from_bytes(&kzg, &ec, &random_bytes(SEGMENT_SOURCE_BYTES, 7), meta(4)).unwrap();
    let mut rotated = (0..SOURCE_RECORDS)
        .map(|i| segment.record_commitments[2 * i])
        .collect::<Vec<RecordCommitment>>();
    rotated.rotate_left(1);
    let other = build_from_commitments(&kzg, &ec, &rotated, meta(9)).unwrap();
    assert_ne!(
        other.header.segment_commitment(),
        segment.header.segment_commitment()
    );

    // Live list of version `VERSION`: segment 4 at index 1 of three
    let live = LiveSet::new(
        VERSION,
        vec![
            DataSegmentIndex(9),
            DataSegmentIndex(4),
            DataSegmentIndex(2),
        ],
    );
    assert_eq!(live.root(), live_set_root(&live.segments));

    // A data slot whose target is segment 4
    let public_key = PublicKey::from([1u8; 32]);
    let sector_id = SectorId::new(public_key.hash(), 0, hs(1));
    let (piece_offset, target) = (h..M)
        .map(PieceOffset::from)
        .find_map(|o| {
            let t = derive_data_slot(&sector_id, o, VERSION, live.len()).unwrap();
            (t.live_index == 1).then_some((o, t))
        })
        .unwrap();
    let piece = &pieces[usize::from(target.position)];
    let record_commitment = *piece.commitment();
    assert_eq!(
        record_commitment,
        segment.record_commitments[usize::from(target.position)]
    );

    // Erasure-extended record (source at even s-buckets) and its polynomial, as the farmer has
    let source = piece
        .record()
        .iter()
        .map(|c| Scalar::try_from(c).unwrap())
        .collect::<Vec<_>>();
    let parity = ec.extend(&source).unwrap();
    let extended = source
        .iter()
        .zip(&parity)
        .flat_map(|(s, p)| [*s, *p])
        .collect::<Vec<_>>();
    let polynomial = ec
        // Recovery needs some shards missing: give it the source half
        .recover_poly(
            &source
                .iter()
                .flat_map(|s| [Some(*s), None])
                .collect::<Vec<_>>(),
        )
        .unwrap();

    // Data-slot seed (AIP-3 Section 6) and a slot whose audited s-bucket has a proof
    let pos_seed: PosSeed =
        sector_id.derive_data_slot_evaluation_seed(piece_offset, VERSION, &record_commitment);
    let table = ShimTable::generator().generate(&pos_seed);
    let (slot, proof_of_time, s_bucket, proof_of_space) = (0..1000u64)
        .find_map(|slot| {
            let mut pot_bytes = [0u8; PotOutput::SIZE];
            pot_bytes[..8].copy_from_slice(&slot.to_le_bytes());
            let proof_of_time = PotOutput::from(pot_bytes);
            let global_challenge = proof_of_time
                .derive_global_randomness()
                .derive_global_challenge(slot);
            let s_bucket: u32 = sector_id
                .derive_sector_slot_challenge(&global_challenge)
                .s_bucket_audit_index()
                .into();
            table
                .find_proof(s_bucket)
                .map(|proof| (slot, proof_of_time, s_bucket, proof))
        })
        .unwrap();
    let chunk_witness = kzg
        .create_witness(&polynomial, Record::NUM_S_BUCKETS, s_bucket)
        .unwrap();

    let witness = DataSlotWitness {
        version: VERSION,
        live_set_len: live.len(),
        live_set_proof: live.proof(target.live_index),
        data_segment: DataSegmentIndex(4),
    };
    let solution = Solution {
        public_key,
        reward_address: (),
        sector_index: 0,
        history_size: hs(1),
        piece_offset,
        record_commitment,
        record_witness: *piece.witness(),
        chunk: ScalarBytes::from(extended[s_bucket as usize].to_bytes()),
        chunk_witness: ChunkWitness::from(chunk_witness),
        proof_of_space,
        data_slot: Some(witness),
    };
    let params = DataSlotPieceCheckParams {
        version: VERSION,
        active_version: Some(VERSION + 1),
        live_set_root: Some(live.root()),
        data_segment: DataSegmentIndex(4),
        data_segment_state: Some((segment.header.segment_commitment(), DataSegmentStatus::Live)),
    };
    Fixture {
        solution,
        slot,
        proof_of_time,
        params,
        h,
        other_commitment: other.header.segment_commitment(),
    }
}

impl Fixture {
    fn verify_with(
        &self,
        kzg: &Kzg,
        solution: &Solution<()>,
        history_slots: u16,
        data_slot: Option<DataSlotPieceCheckParams>,
    ) -> Result<u64, Error> {
        verify_solution::<ShimTable, _>(
            solution,
            self.slot,
            &VerifySolutionParams {
                proof_of_time: self.proof_of_time,
                solution_range: u64::MAX,
                piece_check_params: Some(PieceCheckParams {
                    max_pieces_in_sector: M,
                    history_slots,
                    // History segment commitment: unused for data slots
                    segment_commitment: SegmentCommitment::default(),
                    recent_segments: hs(5),
                    recent_history_fraction: (hs(1), hs(10)),
                    min_sector_lifetime: hs(4),
                    current_history_size: hs(1),
                    sector_expiration_check_segment_commitment: None,
                    data_slot,
                }),
            },
            kzg,
        )
    }

    fn verify(&self, kzg: &Kzg, params: DataSlotPieceCheckParams) -> Result<u64, Error> {
        self.verify_with(kzg, &self.solution, self.h, Some(params))
    }
}

#[test]
fn data_slot_solution_full_verification() {
    let kzg = Kzg::new();
    let f = fixture();
    let ok = f.params.clone();

    // Positive: the full check passes, for every status that counts for solutions, and for any
    // active version at or after the slot's
    f.verify(&kzg, ok.clone()).unwrap();
    for status in [DataSegmentStatus::Plotted, DataSegmentStatus::SoftExpired] {
        let mut p = ok.clone();
        p.data_segment_state = Some((p.data_segment_state.unwrap().0, status));
        f.verify(&kzg, p).unwrap();
    }
    let mut p = ok.clone();
    p.active_version = Some(VERSION);
    f.verify(&kzg, p).unwrap();
    // `H = M` is allowed (no data slots): the offset is then a history slot, and a witness there
    // is rejected
    assert_eq!(
        f.verify_with(&kzg, &f.solution, M, Some(ok.clone())),
        Err(Error::DataSlotWitnessAtHistoryOffset {
            piece_offset: u16::from(f.solution.piece_offset),
            history_slots: M,
        })
    );

    // `H > M`
    assert_eq!(
        f.verify_with(&kzg, &f.solution, M + 1, Some(ok.clone())),
        Err(Error::InvalidHistorySlots {
            history_slots: M + 1,
            max_pieces_in_sector: M,
        })
    );
    // No resolved data-slot state: fails closed
    assert_eq!(
        f.verify_with(&kzg, &f.solution, f.h, None),
        Err(Error::DataSlotPieceCheckUnavailable)
    );
    // Dropping the witness switches to the history seed, so the proof of space fails (m3 shows
    // `HistoryPieceAtDataOffset` with a history proof of space at a data offset)
    let mut no_witness = f.solution.clone();
    no_witness.data_slot = None;
    assert_eq!(
        f.verify_with(&kzg, &no_witness, f.h, Some(ok.clone())),
        Err(Error::InvalidProofOfSpace)
    );
    // State resolved for another version or another data segment
    let mut p = ok.clone();
    p.version = VERSION - 1;
    assert_eq!(f.verify(&kzg, p), Err(Error::DataSlotParamsMismatch));
    let mut p = ok.clone();
    p.data_segment = DataSegmentIndex(9);
    assert_eq!(f.verify(&kzg, p), Err(Error::DataSlotParamsMismatch));
    // Version newer than the active one, and no active version at all
    let mut p = ok.clone();
    p.active_version = Some(VERSION - 1);
    assert_eq!(
        f.verify(&kzg, p),
        Err(Error::DataSlotVersionNotActive {
            version: VERSION,
            active_version: Some(VERSION - 1),
        })
    );
    let mut p = ok.clone();
    p.active_version = None;
    assert_eq!(
        f.verify(&kzg, p),
        Err(Error::DataSlotVersionNotActive {
            version: VERSION,
            active_version: None,
        })
    );
    // Version root unknown
    let mut p = ok.clone();
    p.live_set_root = None;
    assert_eq!(
        f.verify(&kzg, p),
        Err(Error::UnknownLiveSetVersion(VERSION))
    );
    // Root of another live list
    let mut p = ok.clone();
    p.live_set_root = Some(live_set_root(&[DataSegmentIndex(4)]));
    assert_eq!(f.verify(&kzg, p), Err(Error::NotInLiveSet));
    // Witness claiming an empty live list (the seed does not depend on it, so the proof of space
    // still passes and the piece check is what rejects)
    let mut s = f.solution.clone();
    s.data_slot.as_mut().unwrap().live_set_len = 0;
    assert_eq!(
        f.verify_with(&kzg, &s, f.h, Some(ok.clone())),
        Err(Error::EmptyLiveSet)
    );
    // Wrong live-list length, tampered path, wrong segment at the derived index
    let mut s = f.solution.clone();
    s.data_slot.as_mut().unwrap().live_set_len = 4;
    assert_eq!(
        f.verify_with(&kzg, &s, f.h, Some(ok.clone())),
        Err(Error::NotInLiveSet)
    );
    let mut s = f.solution.clone();
    s.data_slot.as_mut().unwrap().live_set_proof.siblings[0].count += 1;
    assert_eq!(
        f.verify_with(&kzg, &s, f.h, Some(ok.clone())),
        Err(Error::NotInLiveSet)
    );
    let mut s = f.solution.clone();
    s.data_slot.as_mut().unwrap().data_segment = DataSegmentIndex(9);
    let mut p = ok.clone();
    p.data_segment = DataSegmentIndex(9);
    p.data_segment_state = Some((f.other_commitment, DataSegmentStatus::Live));
    assert_eq!(
        f.verify_with(&kzg, &s, f.h, Some(p)),
        Err(Error::NotInLiveSet)
    );
    // A shorter path is rejected too
    let mut s = f.solution.clone();
    s.data_slot.as_mut().unwrap().live_set_proof.siblings.pop();
    assert_eq!(
        f.verify_with(&kzg, &s, f.h, Some(ok.clone())),
        Err(Error::NotInLiveSet)
    );
    // Data segment unknown
    let mut p = ok.clone();
    p.data_segment_state = None;
    assert_eq!(
        f.verify(&kzg, p),
        Err(Error::UnknownDataSegment(DataSegmentIndex(4)))
    );
    // Status that does not count
    for status in [
        DataSegmentStatus::Pending,
        DataSegmentStatus::HardExpired,
        DataSegmentStatus::Demoted,
        DataSegmentStatus::Dropped,
    ] {
        let mut p = ok.clone();
        p.data_segment_state = Some((p.data_segment_state.unwrap().0, status));
        assert_eq!(
            f.verify(&kzg, p),
            Err(Error::DataSegmentNotCounting(status))
        );
    }
    // Record commitment not in the segment's commitment at the derived position
    let mut p = ok.clone();
    p.data_segment_state = Some((f.other_commitment, DataSegmentStatus::Live));
    assert_eq!(f.verify(&kzg, p), Err(Error::InvalidPiece));
    // A different version changes the seed, so the proof of space fails first
    let mut s = f.solution.clone();
    s.data_slot.as_mut().unwrap().version = VERSION - 1;
    let mut p = ok.clone();
    p.version = VERSION - 1;
    assert_eq!(
        f.verify_with(&kzg, &s, f.h, Some(p)),
        Err(Error::InvalidProofOfSpace)
    );
}

/// Rejections ahead of the proof of space that `verify_solution` cannot reach with a valid proof:
/// the empty-slot version changes the seed.
#[test]
fn data_slot_witness_empty_slot() {
    let sector_id = SectorId::new(PublicKey::from([1u8; 32]).hash(), 0, hs(1));
    let live = LiveSet::new(VERSION, vec![DataSegmentIndex(4)]);
    let witness = DataSlotWitness {
        version: EMPTY_DATA_SLOT_VERSION,
        live_set_len: 1,
        live_set_proof: Default::default(),
        data_segment: DataSegmentIndex(4),
    };
    let params = DataSlotPieceCheckParams {
        version: EMPTY_DATA_SLOT_VERSION,
        active_version: Some(u32::MAX),
        live_set_root: Some(live.root()),
        data_segment: DataSegmentIndex(4),
        data_segment_state: Some((SegmentCommitment::default(), DataSegmentStatus::Live)),
    };
    assert_eq!(
        params.check_witness(&sector_id, PieceOffset::from(600), &witness),
        Err(Error::EmptyDataSlot)
    );
    // The same witness at a real version passes the witness checks
    let witness = DataSlotWitness {
        version: VERSION,
        live_set_proof: live.proof(0),
        ..witness
    };
    let params = DataSlotPieceCheckParams {
        version: VERSION,
        ..params
    };
    let (_, target) = params
        .check_witness(&sector_id, PieceOffset::from(600), &witness)
        .unwrap();
    assert_eq!(target.live_index, 0);
}

/// PoC-2 A6: the node's RPC builds live-set proofs with `data_slots::live_set_proof`; they equal
/// the farmer-side `LiveSet::proof`.
#[test]
fn live_set_proofs_agree_with_core_primitives() {
    use subspace_core_primitives::data_slots::live_set_proof;
    for len in 0..20u64 {
        let live = LiveSet::new(1, (0..len).map(|i| DataSegmentIndex(i * 5 + 1)).collect());
        assert_eq!(live.root(), live_set_root(&live.segments));
        for index in 0..len {
            assert_eq!(
                Some(live.proof(index)),
                live_set_proof(&live.segments, index)
            );
        }
        assert_eq!(live_set_proof(&live.segments, len), None);
    }
}
