//! Weights of the pallet's calls and its era-end hook. A runtime uses the weights benchmarked for
//! it (`benchmarking.rs`); the implementation for `()` is a rough, conservative stand-in for
//! tests.

use frame_support::weights::Weight;
use frame_support::weights::constants::RocksDbWeight;

/// Weight functions of `pallet_bitcoin_timestamps`.
pub trait WeightInfo {
    /// `initialize` with `h` checkpoint headers.
    fn initialize(h: u32) -> Weight;
    /// `submit_headers` with `n` headers extending the canonical tip.
    fn submit_headers(n: u32) -> Weight;
    /// `submit_headers` with one header that replaces `r` canonical blocks, each with the most
    /// timestamps a block can have.
    fn reorganize(r: u32) -> Weight;
    /// `submit_headers` with one header that prunes `p` heights, each with two headers.
    fn prune(p: u32) -> Weight;
    /// `submit_timestamp` with an `l`-byte transaction and a Merkle branch of `b` hashes,
    /// replacing an existing record and paying the reward.
    fn submit_timestamp(l: u32, b: u32) -> Weight;
    /// `on_initialize` at the start of an era: recording the end of the previous one.
    fn record_era_end() -> Weight;
}

impl WeightInfo for () {
    fn initialize(h: u32) -> Weight {
        Weight::from_parts(10_000_000 + 1_000_000 * u64::from(h), 0)
            .saturating_add(RocksDbWeight::get().reads_writes(1, 6))
    }

    fn submit_headers(n: u32) -> Weight {
        Weight::from_parts(20_000_000 * u64::from(n), 0).saturating_add(
            RocksDbWeight::get().reads_writes(3 + u64::from(n), 1 + 3 * u64::from(n)),
        )
    }

    fn reorganize(r: u32) -> Weight {
        Weight::from_parts(25_000_000 * u64::from(r), 0).saturating_add(
            RocksDbWeight::get().reads_writes(5 + 4 * u64::from(r), 4 + 20 * u64::from(r)),
        )
    }

    fn prune(p: u32) -> Weight {
        Weight::from_parts(5_000_000 * u64::from(p), 0).saturating_add(
            RocksDbWeight::get().reads_writes(5 + 3 * u64::from(p), 4 + 5 * u64::from(p)),
        )
    }

    fn submit_timestamp(l: u32, b: u32) -> Weight {
        Weight::from_parts(
            100_000_000 + 10_000 * u64::from(l) + 1_000_000 * u64::from(b),
            0,
        )
        .saturating_add(RocksDbWeight::get().reads_writes(10, 5))
    }

    fn record_era_end() -> Weight {
        Weight::from_parts(5_000_000, 0).saturating_add(RocksDbWeight::get().reads_writes(2, 2))
    }
}
