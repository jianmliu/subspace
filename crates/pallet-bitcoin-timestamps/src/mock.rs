use crate::{self as pallet_bitcoin_timestamps, ArchivedHistory, Checkpoint};
use core::cell::Cell;
use core::time::Duration;
use frame_support::derive_impl;
use frame_support::traits::{ConstU32, ConstU64, UnixTime};
use sp_io::TestExternalities;
use sp_runtime::BuildStorage;

type Block = frame_system::mocking::MockBlock<Test>;

frame_support::construct_runtime!(
    pub struct Test {
        System: frame_system,
        BitcoinTimestamps: pallet_bitcoin_timestamps,
    }
);

#[derive_impl(frame_system::config_preludes::TestDefaultConfig)]
impl frame_system::Config for Test {
    type Block = Block;
}

thread_local! {
    static NOW: Cell<u64> = const { Cell::new(0) };
    static SEGMENT_HEADER: Cell<Option<[u8; 32]>> = const { Cell::new(None) };
}

/// Set the chain's clock, in seconds.
pub fn set_now(secs: u64) {
    NOW.with(|now| now.set(secs));
}

/// Set the latest archived segment header hash.
pub fn set_segment_header(hash: Option<[u8; 32]>) {
    SEGMENT_HEADER.with(|h| h.set(hash));
}

pub struct MockTime;

impl UnixTime for MockTime {
    fn now() -> Duration {
        Duration::from_secs(NOW.with(Cell::get))
    }
}

pub struct MockArchive;

impl ArchivedHistory for MockArchive {
    fn latest_segment_header_hash() -> Option<[u8; 32]> {
        SEGMENT_HEADER.with(Cell::get)
    }
}

/// Blocks per era in the tests.
pub const PERIOD: u64 = 10;
/// Timeliness slack: 6 h.
pub const SLACK: u32 = 6 * 60 * 60;
/// Confirmations for timestamps.
pub const DEPTH: u32 = 6;

impl crate::Config for Test {
    type UnixTime = MockTime;
    type TimestampPeriod = ConstU64<PERIOD>;
    type TimelinessSlack = ConstU32<SLACK>;
    type ConfirmationDepth = ConstU32<DEPTH>;
    type MaxHeadersPerSubmission = ConstU32<2_100>;
    type MaxTransactionSize = ConstU32<100_000>;
    type ArchivedHistory = MockArchive;
}

pub fn new_test_ext(checkpoint: Option<Checkpoint>) -> TestExternalities {
    let mut storage = frame_system::GenesisConfig::<Test>::default()
        .build_storage()
        .unwrap();
    crate::GenesisConfig::<Test> {
        checkpoint,
        _phantom: Default::default(),
    }
    .assimilate_storage(&mut storage)
    .unwrap();
    let mut ext = TestExternalities::new(storage);
    ext.execute_with(|| frame_system::Pallet::<Test>::set_block_number(1));
    ext
}
