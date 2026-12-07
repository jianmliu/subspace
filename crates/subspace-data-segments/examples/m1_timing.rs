//! PoC-1 measurement M1: building a data segment from commitments against building it from bytes.
use std::num::NonZeroUsize;
use std::time::Instant;
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::pieces::{Record, RecordCommitment};
use subspace_data_segments::builder::{
    SEGMENT_SOURCE_BYTES, build_from_bytes, build_from_commitments,
};
use subspace_data_segments::header::{DataSegmentIndex, DataSegmentMeta, RetentionPredicate};
use subspace_erasure_coding::ErasureCoding;
use subspace_kzg::Kzg;

fn main() {
    let runs: usize = std::env::args()
        .nth(1)
        .map(|s| s.parse().unwrap())
        .unwrap_or(3);
    let kzg = Kzg::new();
    let ec = ErasureCoding::new(
        NonZeroUsize::new(Record::NUM_S_BUCKETS.next_power_of_two().ilog2() as usize).unwrap(),
    )
    .unwrap();
    let meta = DataSegmentMeta {
        segment_index: DataSegmentIndex(0),
        prev_segment_header_hash: Blake3Hash::default(),
        retention: RetentionPredicate::Never,
        object: [0; 32],
        owner_refund: [0; 32],
    };
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let bytes: Vec<u8> = (0..SEGMENT_SOURCE_BYTES)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect();
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    println!("threads available: {threads}");
    let mut source: Vec<RecordCommitment> = Vec::new();
    for run in 0..runs {
        let t = Instant::now();
        let (segment, _pieces) = build_from_bytes(&kzg, &ec, &bytes, meta).unwrap();
        let from_bytes = t.elapsed();
        source = segment
            .record_commitments
            .iter()
            .step_by(2)
            .copied()
            .collect();
        let t = Instant::now();
        let _ = build_from_commitments(&kzg, &ec, &source, meta).unwrap();
        println!(
            "run {run}: writer, from 124 MiB of bytes: {from_bytes:.2?}; every node, from 128 commitments: {:.2?}",
            t.elapsed()
        );
    }
    let _ = source;
}
