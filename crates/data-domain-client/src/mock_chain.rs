//! `MockChain`: `pallet-data-domain` in an in-memory runtime (frame-system, balances, the
//! pallet), behind the [`Chain`] trait.
//!
//! Faithful where it matters to operators and clients: every call is dispatched through the
//! pallet as a signed extrinsic (transactional, with the pallet's own errors and events); blocks
//! are sealed with `frame_system`'s `finalize`/`initialize`, so the beacon of a block is derived
//! from its real header hash and is unknown until the block is sealed; the commitment list of
//! `create`/`update` and the record of `publish_answer` are kept as block-body data, which is
//! where operators and readers read them from. Not modelled: signatures (the origin is the
//! signer's account), fees and weights, block length, and transaction pools (a call is
//! included in the current block at once).
//!
//! Configuration: the pallet's mock values (`r` = 3, eras of 100 blocks, `MaxStrikes` 2,
//! `Δ_beacon` 2, `W_publish` and `T_answer` 10, `T_pub` 10, exit delay 20), with ingestion
//! challenges on.

use crate::chain::{Chain, ChainError, account_of};
use crate::frame as conv;
use crate::types::{self, *};
use frame_support::traits::{ConstBool, ConstU8, ConstU32, ConstU64, ConstU128, Randomness};
use frame_support::{PalletId, derive_impl};
use parking_lot::Mutex;
use sp_core::sr25519;
use sp_runtime::BuildStorage;
use sp_runtime::traits::{Dispatchable, IdentityLookup};
use std::collections::HashMap;
use subspace_runtime_primitives::ConsensusEventSegmentSize;

type Block = frame_system::mocking::MockBlock<Runtime>;

frame_support::construct_runtime!(
    pub struct Runtime {
        System: frame_system,
        Balances: pallet_balances,
        DataDomain: pallet_data_domain,
    }
);

#[derive_impl(frame_system::config_preludes::TestDefaultConfig)]
impl frame_system::Config for Runtime {
    type Block = Block;
    type AccountId = AccountId;
    type Lookup = IdentityLookup<AccountId>;
    type AccountData = pallet_balances::AccountData<Balance>;
    type EventSegmentSize = ConsensusEventSegmentSize;
}

#[derive_impl(pallet_balances::config_preludes::TestDefaultConfig as pallet_balances::DefaultConfig)]
impl pallet_balances::Config for Runtime {
    type Balance = Balance;
    type ExistentialDeposit = ConstU128<1>;
    type AccountStore = System;
    type RuntimeHoldReason = ();
    type DustRemoval = ();
}

/// Randomness from the subject and the block number, as in the pallet's mock.
pub struct BlockRandomness;
impl Randomness<H256, u64> for BlockRandomness {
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

impl pallet_data_domain::Config for Runtime {
    type Currency = Balances;
    type Randomness = BlockRandomness;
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
    type IngestionChallenges = ConstBool<true>;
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
    // 3 · T_pub / 2 (AIP-4 Section 5a)
    type MaxOpenPublishChallenges = ConstU32<15>;
    type ExitDelay = ConstU64<20>;
    type WeightInfo = ();
    type BenchmarkHelper = ();
}

struct Inner {
    ext: sp_io::TestExternalities,
    log: Vec<BlockEvent>,
    /// Events of the current block already moved to `log`.
    seen: usize,
    /// Block-body data: the commitment list of each object's `create`/`update`.
    commitments: HashMap<ObjectId, Vec<Commitment>>,
    /// Block-body data: each answered publish challenge's answer.
    published: HashMap<PublishId, types::PublishAnswer>,
    extrinsics: u64,
}

impl Inner {
    fn harvest(&mut self) -> Vec<Event> {
        let seen = self.seen;
        let (block, new, total) = self.ext.execute_with(|| {
            let all = System::events();
            let new: Vec<Event> = all
                .iter()
                .skip(seen)
                .filter_map(|r| match &r.event {
                    RuntimeEvent::DataDomain(e) => conv::event::<Runtime>(e.clone()),
                    _ => None,
                })
                .collect();
            (System::block_number(), new, all.len())
        });
        self.seen = total;
        self.log.extend(new.iter().map(|e| BlockEvent {
            block,
            event: e.clone(),
        }));
        new
    }
}

/// The pallet in process. Cheap to share (`Arc<MockChain>`); every access takes a lock.
pub struct MockChain {
    inner: Mutex<Inner>,
}

impl MockChain {
    /// A chain at block 1 with `endowed` balances.
    pub fn new(endowed: &[(AccountId, Balance)]) -> Self {
        let mut t = frame_system::GenesisConfig::<Runtime>::default()
            .build_storage()
            .expect("genesis builds");
        pallet_balances::GenesisConfig::<Runtime> {
            balances: endowed.to_vec(),
            ..Default::default()
        }
        .assimilate_storage(&mut t)
        .expect("genesis builds");
        let mut ext = sp_io::TestExternalities::new(t);
        ext.execute_with(|| {
            System::initialize(&1, &H256::repeat_byte(0x45), &Default::default());
        });
        Self {
            inner: Mutex::new(Inner {
                ext,
                log: Vec::new(),
                seen: 0,
                commitments: HashMap::new(),
                published: HashMap::new(),
                extrinsics: 0,
            }),
        }
    }

    /// Seals the current block and starts the next one.
    pub fn advance(&self) {
        let mut inner = self.inner.lock();
        inner.harvest();
        inner.ext.execute_with(|| {
            let n = System::block_number();
            let header = System::finalize();
            System::reset_events();
            System::initialize(&(n + 1), &header.hash(), &Default::default());
        });
        inner.seen = 0;
    }

    /// Seals `n` blocks.
    pub fn advance_by(&self, n: u64) {
        for _ in 0..n {
            self.advance();
        }
    }

    /// Runs `f` against the runtime's state (tests only).
    pub fn with_state<R>(&self, f: impl FnOnce() -> R) -> R {
        self.inner.lock().ext.execute_with(f)
    }

    /// Extrinsics dispatched so far.
    pub fn extrinsics(&self) -> u64 {
        self.inner.lock().extrinsics
    }

    /// All events so far.
    pub fn all_events(&self) -> Vec<BlockEvent> {
        self.inner.lock().log.clone()
    }
}

impl Chain for MockChain {
    fn submit(&self, signer: &sr25519::Pair, call: types::Call) -> Result<Vec<Event>, ChainError> {
        let who = account_of(signer);
        let mut inner = self.inner.lock();
        // Events deposited before this call (none, as every call harvests) stay attributed
        // to the block, not to the call.
        inner.harvest();
        inner.extrinsics += 1;
        let body = call.clone();
        let result = inner.ext.execute_with(|| {
            let rc = RuntimeCall::DataDomain(conv::to_pallet_call::<Runtime>(call));
            rc.dispatch(RuntimeOrigin::signed(who))
                .map(|_| ())
                .map_err(|e| ChainError::Dispatch(conv::error_name(&e.error)))
        });
        let events = inner.harvest();
        result?;
        match body {
            types::Call::Create { commitments, .. } | types::Call::Update { commitments, .. } => {
                for e in &events {
                    if let Event::ObjectCreated { object, .. } = e {
                        inner.commitments.insert(*object, commitments.clone());
                    }
                }
            }
            types::Call::PublishAnswer { id, answer } => {
                inner.published.insert(id, answer);
            }
            _ => {}
        }
        Ok(events)
    }

    fn best_number(&self) -> BlockNumber {
        self.with_state(System::block_number)
    }

    fn events_since(&self, cursor: u64) -> (Vec<BlockEvent>, u64) {
        let mut inner = self.inner.lock();
        inner.harvest();
        let from = (cursor as usize).min(inner.log.len());
        (inner.log[from..].to_vec(), inner.log.len() as u64)
    }

    fn params(&self) -> Params {
        conv::params::<Runtime>()
    }

    fn object(&self, id: ObjectId) -> Option<ObjectInfo> {
        self.with_state(|| conv::object::<Runtime>(id))
    }

    fn operator(&self, id: OperatorId) -> Option<OperatorInfo> {
        self.with_state(|| conv::operator::<Runtime>(id))
    }

    fn operator_of(&self, account: &AccountId) -> Option<OperatorId> {
        self.with_state(|| conv::operator_of::<Runtime>(account))
    }

    fn challenge(&self, id: &ChallengeId) -> Option<ChallengeInfo> {
        self.with_state(|| conv::challenge::<Runtime>(id))
    }

    fn open_challenge(&self, object: ObjectId, operator: OperatorId) -> Option<ChallengeId> {
        self.with_state(|| conv::open_challenge::<Runtime>(object, operator))
    }

    fn publish_challenge(&self, id: PublishId) -> Option<PublishChallengeInfo> {
        self.with_state(|| conv::publish_challenge::<Runtime>(id))
    }

    fn handle(&self, owner: &AccountId, key: &H256) -> Option<ObjectId> {
        self.with_state(|| conv::handle::<Runtime>(owner, key))
    }

    fn beacon_at(&self, height: BlockNumber) -> Option<[u8; 32]> {
        self.with_state(|| conv::beacon_at::<Runtime>(height))
    }

    fn free_balance(&self, account: &AccountId) -> Balance {
        self.with_state(|| Balances::free_balance(account))
    }

    fn commitments(&self, object: ObjectId) -> Option<Vec<Commitment>> {
        self.inner.lock().commitments.get(&object).cloned()
    }

    fn published_answer(&self, id: PublishId) -> Option<types::PublishAnswer> {
        self.inner.lock().published.get(&id).cloned()
    }
}
