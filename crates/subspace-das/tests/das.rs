//! L0 tests of PoC-4 on a real data segment written with hash commitments (synthetic data).
//!
//! Run in release mode: `cargo test --release -p subspace-das`. The fixture writes one segment
//! (column and row extensions, 256 record trees) once per test binary.

use std::sync::OnceLock;
use subspace_core_primitives::ScalarBytes;
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::pieces::Record;
use subspace_das::custody::{self, custody_key, strata_count, stratum};
use subspace_das::grid::{CELLS_PER_GROUP, GROUPS_PER_ROW, SOURCE_ROWS};
use subspace_das::sample::{SAMPLE_BYTES, Sample, SampleError};
use subspace_das::{
    CheckedManifest, DasSetup, DataIndex, GroupIndex, RecordTree, RowIndex, SampleId,
    WrittenSegment, check_record, write_segment,
};
use subspace_kzg::Scalar;

const DATA_INDEX: u64 = 7;

struct Fixture {
    segment: WrittenSegment,
    manifest: CheckedManifest,
}

fn fixture() -> &'static Fixture {
    static FIXTURE: OnceLock<Fixture> = OnceLock::new();
    FIXTURE.get_or_init(|| {
        let setup = DasSetup::get();
        let mut reader = blake3::Hasher::new().update(b"das-test").finalize_xof();
        let mut source = Record::new_zero_vec(SOURCE_ROWS);
        for record in &mut source {
            for chunk in record.iter_mut() {
                let mut safe = [0u8; ScalarBytes::SAFE_BYTES];
                reader.fill(&mut safe);
                *chunk = Scalar::from(&safe).to_bytes();
            }
        }
        let segment = write_segment(&setup.erasure_coding, &source);
        let manifest = segment
            .manifest
            .check(
                &setup.erasure_coding,
                &segment.segment_root,
                &segment.y_digest,
            )
            .unwrap();
        Fixture { segment, manifest }
    })
}

fn tree(row: u8) -> RecordTree {
    let f = fixture();
    check_record(
        &DasSetup::get().erasure_coding,
        &f.manifest,
        usize::from(row),
        &f.segment.records[usize::from(row)],
    )
    .unwrap()
}

fn sample_of(row: u8, group: u16) -> (SampleId, Sample) {
    let id = SampleId {
        data_index: DataIndex(DATA_INDEX),
        row: RowIndex(row),
        group: GroupIndex::new(group).unwrap(),
    };
    (id, Sample::new(id, &tree(row), &fixture().manifest))
}

#[test]
fn source_rows_are_the_written_records_and_groups_are_consecutive_cells() {
    let f = fixture();
    let t = tree(4);
    // Source cells at even columns are the record's chunks.
    for (i, chunk) in f.segment.records[4].iter().enumerate().take(64) {
        assert_eq!(&t.chunks()[2 * i], chunk);
    }
    let group = GroupIndex::new(9).unwrap();
    let (cells, _) = t.group(usize::from(group.get()));
    for (j, column) in group.columns().enumerate() {
        assert_eq!(cells[j], t.chunks()[column]);
    }
    assert_eq!(CELLS_PER_GROUP * GROUPS_PER_ROW, t.chunks().len());
}

#[test]
fn sample_verifies_and_every_corrupted_field_fails() {
    let root = fixture().segment.segment_root;
    for (row, group) in [(0u8, 0u16), (1, 4095), (128, 77), (255, 2048)] {
        let (id, sample) = sample_of(row, group);
        let bytes = sample.encode().unwrap();
        assert_eq!(bytes.len(), SAMPLE_BYTES);
        assert_eq!(SAMPLE_BYTES, 1192);
        let decoded = Sample::decode(&bytes).unwrap();
        assert_eq!(decoded, sample);
        assert_eq!(decoded.verify(&id, &root), Ok(()));

        // Every byte after the index fields matters.
        for at in [8, 8 + 511, 8 + 512, 8 + 900, 8 + 1183] {
            let mut bad = bytes.clone();
            bad[at] ^= 1;
            let bad = Sample::decode(&bad).unwrap();
            assert_eq!(
                bad.verify(&id, &root),
                Err(SampleError::Membership),
                "byte {at}"
            );
        }
        // The id must match the request, and the cells their place.
        let other = SampleId {
            group: GroupIndex::new(group ^ 1).unwrap(),
            ..id
        };
        assert_eq!(sample.verify(&other, &root), Err(SampleError::WrongId));
        let mut moved = sample.clone();
        moved.id = other;
        assert_eq!(moved.verify(&other, &root), Err(SampleError::Membership));
        assert_eq!(
            sample.verify(&id, &Blake3Hash::default()),
            Err(SampleError::Membership)
        );
    }
    assert_eq!(Sample::decode(&[0; 10]), Err(SampleError::Length));
    let (_, mut sample) = sample_of(0, 0);
    sample.id.data_index = DataIndex(1 << 40);
    assert_eq!(sample.encode(), Err(SampleError::IndexOutOfRange));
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
