use crate::hashes::{Blake3Hash, blake3_hash};
use crate::pieces::{PieceOffset, Record, RecordCommitment};
use crate::pos::PosSeed;
use crate::sectors::{DATA_SLOT_SEED_DOMAIN, SBucket, SectorId};

// Statically validate that we can store all possible s-buckets in SBucket data structure
#[test]
fn s_buckets_fit_into_data_structure() {
    assert!((SBucket::ZERO..=SBucket(u16::MAX)).count() <= Record::NUM_S_BUCKETS);
}

fn sector_id(byte: u8) -> SectorId {
    SectorId(Blake3Hash::from([byte; Blake3Hash::SIZE]))
}

fn commitment(byte: u8) -> RecordCommitment {
    RecordCommitment::try_from(&[byte; RecordCommitment::SIZE][..])
        .expect("Correct length; qed")
}

/// PoC-2: the data-slot seed is the hash of the fields concatenated in the order AIP-3 Section 6
/// gives, computed here independently of `blake3_hash_list`.
#[test]
fn data_slot_seed_matches_spec_layout() {
    let id = sector_id(7);
    let offset = PieceOffset::from(513);
    let version = 0x0102_0304_u32;
    let record_commitment = commitment(9);

    let mut input = Vec::new();
    input.extend_from_slice(b"autonomys-data-slot-v1");
    input.extend_from_slice(id.as_ref());
    input.extend_from_slice(&513_u16.to_le_bytes());
    input.extend_from_slice(&[0x04, 0x03, 0x02, 0x01]);
    input.extend_from_slice(record_commitment.as_ref());

    assert_eq!(DATA_SLOT_SEED_DOMAIN, b"autonomys-data-slot-v1");
    assert_eq!(
        id.derive_data_slot_evaluation_seed(offset, version, &record_commitment),
        PosSeed::from(*blake3_hash(&input)),
    );
}

/// PoC-2: every input changes the seed, and a data slot never shares its seed with the history
/// slot at the same offset.
#[test]
fn data_slot_seed_binds_every_input() {
    let id = sector_id(1);
    let offset = PieceOffset::from(600);
    let record_commitment = commitment(2);
    let seed = id.derive_data_slot_evaluation_seed(offset, 5, &record_commitment);

    assert_ne!(seed, id.derive_evaluation_seed(offset), "history seed");
    assert_ne!(
        seed,
        id.derive_data_slot_evaluation_seed(offset, 6, &record_commitment),
        "version",
    );
    assert_ne!(
        seed,
        id.derive_data_slot_evaluation_seed(offset, 5, &commitment(3)),
        "record commitment",
    );
    assert_ne!(
        seed,
        id.derive_data_slot_evaluation_seed(PieceOffset::from(601), 5, &record_commitment),
        "piece offset",
    );
    assert_ne!(
        seed,
        sector_id(4).derive_data_slot_evaluation_seed(offset, 5, &record_commitment),
        "sector",
    );
    assert_eq!(
        seed,
        id.derive_data_slot_evaluation_seed(offset, 5, &record_commitment),
        "deterministic",
    );
}
