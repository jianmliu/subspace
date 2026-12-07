use crate as pallet_data_domain;
use frame_support::traits::{ConstU8, ConstU32, ConstU64, ConstU128, Randomness};
use frame_support::{PalletId, derive_impl};
use sp_core::H256;
use sp_runtime::BuildStorage;
use subspace_runtime_primitives::ConsensusEventSegmentSize;

type Block = frame_system::mocking::MockBlock<Test>;
pub type Balance = u128;

frame_support::construct_runtime!(
    pub struct Test {
        System: frame_system,
        Balances: pallet_balances,
        DataDomain: pallet_data_domain,
    }
);

#[derive_impl(frame_system::config_preludes::TestDefaultConfig)]
impl frame_system::Config for Test {
    type Block = Block;
    type AccountData = pallet_balances::AccountData<Balance>;
    type EventSegmentSize = ConsensusEventSegmentSize;
}

#[derive_impl(pallet_balances::config_preludes::TestDefaultConfig as pallet_balances::DefaultConfig)]
impl pallet_balances::Config for Test {
    type Balance = Balance;
    type ExistentialDeposit = ConstU128<1>;
    type AccountStore = System;
    type RuntimeHoldReason = ();
    type DustRemoval = ();
}

/// Deterministic randomness from the subject and the block number.
pub struct TestRandomness;
impl Randomness<H256, u64> for TestRandomness {
    fn random(subject: &[u8]) -> (H256, u64) {
        let n = System::block_number();
        let mut h = blake3::Hasher::new();
        h.update(subject);
        h.update(&n.to_le_bytes());
        (H256(*h.finalize().as_bytes()), n)
    }
}

frame_support::parameter_types! {
    pub const DataDomainPalletId: PalletId = PalletId(*b"datadomn");
}

impl pallet_data_domain::Config for Test {
    type Currency = Balances;
    type Randomness = TestRandomness;
    type PalletId = DataDomainPalletId;
    type Replicas = ConstU32<3>;
    type MaxReplicas = ConstU32<8>;
    type MarginNumerator = ConstU32<2>;
    type MarginDenominator = ConstU32<1>;
    type MinBond = ConstU128<1_000>;
    type MaxRecords = ConstU32<4096>;
    type MaxOperators = ConstU32<4096>;
    type EraLength = ConstU64<100>;
    type IngestionWindow = ConstU64<50>;
    type MaxAssignmentAttempts = ConstU32<64>;
    type IngestionChallenges = Ingestion;
    type ChallengeBond = ConstU128<1_000>;
    type AnswerCompensation = ConstU128<100>;
    type FaultCompensation = ConstU128<300>;
    type BeaconDelay = ConstU64<2>;
    type PublishWindow = ConstU64<10>;
    type AnswerWindow = ConstU64<10>;
    type SlashPerMille = ConstU32<100>;
    type ChallengerSharePerMille = ConstU32<500>;
    type MaxStrikes = ConstU8<2>;
    type MaxWidth = ConstU32<4>;
    type AuditVolume = ConstU64<{ 1 << 30 }>;
    type PublishChallengeWindow = ConstU64<10>;
    type PublishDeposit = ConstU128<50>;
    type MaxOpenPublishChallenges = ConstU32<15>;
    type ExitDelay = ConstU64<20>;
    type WeightInfo = ();
    #[cfg(feature = "runtime-benchmarks")]
    type BenchmarkHelper = ();
}

thread_local! {
    static INGESTION: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

/// Whether replicas must pass an ingestion challenge before serving.
pub fn set_ingestion_challenges(on: bool) {
    INGESTION.with(|c| c.set(on));
}

pub struct Ingestion;
impl frame_support::traits::Get<bool> for Ingestion {
    fn get() -> bool {
        INGESTION.with(|c| c.get())
    }
}

pub fn new_test_ext(accounts: u64, balance: Balance) -> sp_io::TestExternalities {
    let mut t = frame_system::GenesisConfig::<Test>::default()
        .build_storage()
        .unwrap();
    pallet_balances::GenesisConfig::<Test> {
        balances: (1..=accounts).map(|a| (a, balance)).collect(),
        ..Default::default()
    }
    .assimilate_storage(&mut t)
    .unwrap();
    let mut ext = sp_io::TestExternalities::new(t);
    ext.execute_with(|| System::set_block_number(1));
    ext
}
