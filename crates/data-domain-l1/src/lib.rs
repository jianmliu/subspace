//! PoC-5 for AIP-4, step 5: `pallet-data-domain` in `subspace-test-runtime` on the farmerless
//! development chain, behind the [`Chain`] trait of `data-domain-client`.
//!
//! [`DevChain`] runs a [`MockConsensusNode`] (the node of `subspace-farmerless-dev-node`: a full
//! client with the test runtime in Wasm, blocks produced on demand without a farmer) in process.
//! Operators and clients talk to it exactly as they talk to `MockChain` in step 4:
//!
//! - **`submit`** signs the call as an `UncheckedExtrinsic` of the test runtime (sr25519, the
//!   runtime's transaction extensions, fees), puts it in the node's transaction pool, and applies
//!   it to the block being built: the block is built on the best block with every extrinsic
//!   submitted since, by the node's block builder, in the node's Wasm executor. The call's events
//!   and dispatch result are read from that block's state. The block is not imported until
//!   [`DevChain::advance`], which imports exactly that block (same slot, parent and extrinsics,
//!   checked by its hash), so several calls share a block as in `MockChain`.
//! - **State reads** decode the pallet's storage (and `frame_system`'s block hashes and accounts)
//!   at the best block with the pending block's changes on top, through `data_domain_client::
//!   frame` unchanged.
//! - **Block-body reads** (`commitments`, `published_answer`) decode the extrinsics of each
//!   block (the pending one, then the imported one) and pair them with their events.
//!
//! Every submission is measured: encoded length, Wasm time of its application (the block
//! builder's `apply_extrinsic`), declared weight, fee paid, and outcome ([`CallStat`]). Each
//! imported block's length and weight is kept as a [`BlockStat`].

use data_domain_client::chain::{Chain, ChainError, account_of};
use data_domain_client::frame as conv;
use data_domain_client::types::{self, *};
use frame_support::dispatch::GetDispatchInfo;
use frame_support::traits::GetCallMetadata;
use parity_scale_codec::{Decode, Encode};
use parking_lot::Mutex;
use sc_block_builder::BlockBuilderBuilder;
use sc_client_api::{BlockBackend, StorageProvider};
use sc_service::BasePath;
use sp_blockchain::HeaderBackend;
use sp_consensus_slots::Slot;
use sp_consensus_subspace::digests::{CompatibleDigestItem, PreDigest, PreDigestPotInfo};
use sp_core::storage::{Storage, StorageKey};
use sp_core::{Pair, sr25519};
use sp_inherents::InherentDataProvider;
use sp_keyring::Sr25519Keyring;
use sp_runtime::generic::{Digest, Era, SignedPayload};
use sp_runtime::traits::Block as BlockT;
use sp_runtime::{DigestItem, DispatchError, MultiAddress, MultiSignature, OpaqueExtrinsic};
use sp_state_machine::BasicExternalities;
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};
use subspace_core_primitives::PublicKey;
use subspace_core_primitives::solutions::Solution;
use subspace_runtime_primitives::opaque::Block;
use subspace_test_runtime::{
    Runtime, RuntimeCall, RuntimeEvent, SLOT_DURATION, SignedExtra, UncheckedExtrinsic,
};
use subspace_test_service::MockConsensusNode;

/// `construct_runtime!` index of the pallet in `subspace-test-runtime`.
pub const PALLET_INDEX: u8 = 95;

type EventRecord = frame_system::EventRecord<RuntimeEvent, H256>;

/// One submitted extrinsic, measured.
#[derive(Debug, Clone)]
pub struct CallStat {
    /// The signer.
    pub who: AccountId,
    /// Pallet and call name (`DataDomain::publish_answer`).
    pub name: String,
    /// Block it was included in.
    pub block: BlockNumber,
    /// Encoded length of the signed extrinsic.
    pub len: usize,
    /// Wall time of its application in the block builder (the runtime in Wasm: checks, fee,
    /// dispatch, events).
    pub apply: Duration,
    /// Wall time of the pool's validation (`validate_transaction` in Wasm).
    pub validate: Duration,
    /// The call's declared weight (ref time, picoseconds).
    pub weight: u64,
    /// Fee paid (`TransactionFeePaid`).
    pub fee: Balance,
    /// `None` when dispatched successfully, else the error's name.
    pub error: Option<String>,
}

/// One imported block.
#[derive(Debug, Clone)]
pub struct BlockStat {
    pub number: BlockNumber,
    /// Signed extrinsics (inherents excluded).
    pub extrinsics: usize,
    /// Encoded length of all extrinsics.
    pub length: usize,
    /// `System::BlockWeight`, ref time of all classes (picoseconds).
    pub weight: u64,
    /// Wall time to build and import the block (the node re-executes it).
    pub import: Duration,
}

/// Storage prefixes the reads need: the pallet, `frame_system` (accounts, block hashes,
/// events), and the fee parameters.
fn prefixes() -> [[u8; 16]; 4] {
    [
        <frame_support::Twox128 as frame_support::StorageHasher>::hash(b"DataDomain"),
        <frame_support::Twox128 as frame_support::StorageHasher>::hash(b"System"),
        <frame_support::Twox128 as frame_support::StorageHasher>::hash(b"TransactionPayment"),
        <frame_support::Twox128 as frame_support::StorageHasher>::hash(b"TransactionFees"),
    ]
}

struct Inner {
    node: MockConsensusNode,
    genesis: H256,
    spec_version: u32,
    transaction_version: u32,
    /// Extrinsics of the block being built, in order.
    pending: Vec<UncheckedExtrinsic>,
    /// The pending block as last built (with every pending extrinsic), and its hash.
    pending_hash: Option<H256>,
    /// Best-block state under [`prefixes`].
    base: BTreeMap<Vec<u8>, Vec<u8>>,
    base_hash: H256,
    /// Changes of the pending block.
    overlay: Vec<(Vec<u8>, Option<Vec<u8>>)>,
    /// State for reads: `base` with `overlay`, built on demand.
    snapshot: Option<BasicExternalities>,
    log: Vec<BlockEvent>,
    commitments: HashMap<ObjectId, Vec<Commitment>>,
    published: HashMap<PublishId, types::PublishAnswer>,
    calls: Vec<CallStat>,
    blocks: Vec<BlockStat>,
    mock_solution: Solution<subspace_runtime_primitives::AccountId>,
}

/// The farmerless development chain in process, as a [`Chain`].
pub struct DevChain {
    inner: Mutex<Option<Inner>>,
    rt: Option<tokio::runtime::Runtime>,
    _dir: tempfile::TempDir,
}

/// A built (not imported) block: the block, the time to apply each of the given extrinsics,
/// its events, its changes under [`prefixes`], and the number of inherents.
struct Built {
    block: Block,
    apply: Vec<Duration>,
    changes: Vec<(Vec<u8>, Option<Vec<u8>>)>,
    inherents: usize,
}

fn module_error_name(e: &DispatchError) -> String {
    if let DispatchError::Module(m) = e
        && m.index == PALLET_INDEX
        && let Ok(err) = pallet_data_domain::Error::<Runtime>::decode(&mut &m.error[..])
    {
        let s: &'static str = err.into();
        return s.to_string();
    }
    if let Some(r) = subspace_test_runtime::RuntimeError::from_dispatch_error(*e) {
        return format!("{r:?}");
    }
    format!("{e:?}")
}

fn call_name(call: &RuntimeCall) -> String {
    let m = call.get_call_metadata();
    format!("{}::{}", m.pallet_name, m.function_name)
}

impl Inner {
    fn client(&self) -> &subspace_test_client::Client {
        &self.node.client
    }

    fn best_hash(&self) -> H256 {
        self.client().info().best_hash
    }

    fn best_number(&self) -> BlockNumber {
        self.client().info().best_number.into()
    }

    /// The state under [`prefixes`] at `hash`.
    fn state_at(&self, hash: H256) -> BTreeMap<Vec<u8>, Vec<u8>> {
        let mut map = BTreeMap::new();
        for p in prefixes() {
            let pairs = self
                .client()
                .storage_pairs(hash, Some(&StorageKey(p.to_vec())), None)
                .expect("state of an imported block");
            for (k, v) in pairs {
                map.insert(k.0, v.0);
            }
        }
        map
    }

    fn refresh_base(&mut self) {
        let best = self.best_hash();
        if best != self.base_hash {
            self.base = self.state_at(best);
            self.base_hash = best;
            self.snapshot = None;
        }
    }

    fn ext_of(
        base: &BTreeMap<Vec<u8>, Vec<u8>>,
        overlay: &[(Vec<u8>, Option<Vec<u8>>)],
    ) -> BasicExternalities {
        let mut top = base.clone();
        for (k, v) in overlay {
            match v {
                Some(v) => top.insert(k.clone(), v.clone()),
                None => top.remove(k),
            };
        }
        BasicExternalities::new(Storage {
            top,
            children_default: Default::default(),
        })
    }

    /// Runs `f` against the best state with the pending block on top.
    fn read<R>(&mut self, f: impl FnOnce() -> R) -> R {
        self.refresh_base();
        if self.snapshot.is_none() {
            self.snapshot = Some(Self::ext_of(&self.base, &self.overlay));
        }
        self.snapshot.as_mut().expect("built above").execute_with(f)
    }

    fn digest(&self, slot: Slot) -> Digest {
        let pre_digest: PreDigest<subspace_runtime_primitives::AccountId> = PreDigest::V0 {
            slot,
            solution: self.mock_solution.clone(),
            pot_info: PreDigestPotInfo::V0 {
                proof_of_time: Default::default(),
                future_proof_of_time: Default::default(),
            },
        };
        let mut digest = Digest::default();
        digest.push(DigestItem::subspace_pre_digest(&pre_digest));
        digest
    }

    /// Builds (without importing) the next block with `extrinsics`, as the node does.
    fn build(&self, rt: &tokio::runtime::Runtime, extrinsics: &[UncheckedExtrinsic]) -> Built {
        let slot = Slot::from(self.node.next_slot());
        let parent = self.best_hash();
        let inherent_data = rt
            .block_on(async {
                let timestamp = sp_timestamp::InherentDataProvider::new(
                    sp_timestamp::Timestamp::new(<Slot as Into<u64>>::into(slot) * SLOT_DURATION),
                );
                let subspace = sp_consensus_subspace::inherents::InherentDataProvider::new(vec![]);
                (subspace, timestamp).create_inherent_data().await
            })
            .expect("inherent data");
        let mut bb = BlockBuilderBuilder::new(self.client())
            .on_parent_block(parent)
            .fetch_parent_block_number(self.client())
            .expect("parent known")
            .with_inherent_digests(self.digest(slot))
            .build()
            .expect("block builder");
        let inherents = bb.create_inherents(inherent_data).expect("inherents");
        let n_inherents = inherents.len();
        for xt in inherents {
            bb.push(xt).expect("inherent applies");
        }
        let mut apply = Vec::with_capacity(extrinsics.len());
        for xt in extrinsics {
            let opaque: OpaqueExtrinsic = xt.clone().into();
            let start = Instant::now();
            let r = bb.push(opaque);
            apply.push(start.elapsed());
            if let Err(e) = r {
                // Callers only build lists whose prefix applied; the last one may not.
                apply.pop();
                apply.push(Duration::MAX);
                tracing_log(&format!("extrinsic does not apply: {e}"));
                break;
            }
        }
        let (block, changes) = bb.build().expect("block builds").into_inner();
        let changes = changes
            .main_storage_changes
            .into_iter()
            .filter(|(k, _)| prefixes().iter().any(|p| k.starts_with(p)))
            .collect();
        Built {
            block,
            apply,
            changes,
            inherents: n_inherents,
        }
    }

    fn sign(
        &self,
        signer: &sr25519::Pair,
        call: RuntimeCall,
        nonce: <Runtime as frame_system::Config>::Nonce,
    ) -> UncheckedExtrinsic {
        let extra: SignedExtra =
            (
                (
                    frame_system::CheckNonZeroSender::<Runtime>::new(),
                    subspace_runtime_primitives::extension::SmallOrderEd25519CheckExtension::<
                        Runtime,
                    >::new(),
                ),
                frame_system::CheckSpecVersion::<Runtime>::new(),
                frame_system::CheckTxVersion::<Runtime>::new(),
                frame_system::CheckGenesis::<Runtime>::new(),
                frame_system::CheckMortality::<Runtime>::from(Era::Immortal),
                frame_system::CheckNonce::<Runtime>::from(nonce),
                frame_system::CheckWeight::<Runtime>::new(),
                pallet_transaction_payment::ChargeTransactionPayment::<Runtime>::from(0),
                subspace_test_runtime::BalanceTransferCheckExtension::<Runtime>::default(),
                pallet_subspace::extensions::SubspaceExtension::<Runtime>::new(),
                pallet_domains::extensions::DomainsExtension::<Runtime>::new(),
                pallet_messenger::extensions::MessengerExtension::<Runtime>::new(),
            );
        let implicit = (
            ((), ()),
            self.spec_version,
            self.transaction_version,
            self.genesis,
            self.genesis,
            (),
            (),
            (),
            (),
            (),
            (),
            (),
        );
        let payload = SignedPayload::<RuntimeCall, SignedExtra>::from_raw(call, extra, implicit);
        let signature = payload.using_encoded(|e| signer.sign(e));
        let (call, extra, _) = payload.deconstruct();
        UncheckedExtrinsic::new_signed(
            call,
            MultiAddress::Id(account_of(signer)),
            MultiSignature::Sr25519(signature),
            extra,
        )
    }

    /// Events of a block's state (its changes on top of its parent's state).
    fn events_of(state: &mut BasicExternalities) -> Vec<EventRecord> {
        state.execute_with(|| {
            frame_system::Pallet::<Runtime>::read_events_no_consensus()
                .map(|e| *e)
                .collect()
        })
    }

    /// Commitment lists and publish answers in a block body, paired with its events.
    fn index_body(&mut self, extrinsics: &[OpaqueExtrinsic], events: &[EventRecord]) {
        for (i, xt) in extrinsics.iter().enumerate() {
            let Ok(xt) = UncheckedExtrinsic::decode(&mut &xt.encode()[..]) else {
                continue;
            };
            let RuntimeCall::DataDomain(call) = &xt.function else {
                continue;
            };
            let of_xt = events
                .iter()
                .filter(|e| e.phase == frame_system::Phase::ApplyExtrinsic(i as u32));
            for e in of_xt {
                match (&e.event, call) {
                    (
                        RuntimeEvent::DataDomain(pallet_data_domain::Event::ObjectCreated {
                            object,
                            ..
                        }),
                        pallet_data_domain::Call::create { commitments, .. }
                        | pallet_data_domain::Call::update { commitments, .. },
                    ) => {
                        self.commitments.insert(*object, commitments.to_vec());
                    }
                    (
                        RuntimeEvent::DataDomain(
                            pallet_data_domain::Event::PublishChallengeAnswered { id },
                        ),
                        pallet_data_domain::Call::publish_answer { answer, .. },
                    ) => {
                        self.published.insert(*id, answer.clone());
                    }
                    _ => {}
                }
            }
        }
    }
}

fn tracing_log(msg: &str) {
    if std::env::var_os("DEVCHAIN_LOG").is_some() {
        eprintln!("[devchain] {msg}");
    }
}

impl DevChain {
    /// A fresh development chain (test chain spec, Ferdie as the block author), with each of
    /// `endowed` funded by a transfer from Alice, in block 1.
    pub fn new(endowed: &[(AccountId, Balance)]) -> Self {
        let dir = tempfile::tempdir().expect("temporary directory");
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime");
        let node = {
            let _guard = rt.enter();
            MockConsensusNode::run(
                rt.handle().clone(),
                Sr25519Keyring::Ferdie,
                BasePath::new(dir.path().join("ferdie")),
            )
        };
        let client = node.client.clone();
        let genesis = client.hash(0).expect("db").expect("genesis");
        let version =
            sp_api::Core::version(&*sp_api::ProvideRuntimeApi::runtime_api(&*client), genesis)
                .expect("runtime version");
        let key = node.key;
        let inner = Inner {
            genesis,
            spec_version: version.spec_version,
            transaction_version: version.transaction_version,
            pending: Vec::new(),
            pending_hash: None,
            base: BTreeMap::new(),
            base_hash: H256::zero(),
            overlay: Vec::new(),
            snapshot: None,
            log: Vec::new(),
            commitments: HashMap::new(),
            published: HashMap::new(),
            calls: Vec::new(),
            blocks: Vec::new(),
            mock_solution: Solution::genesis_solution(
                PublicKey::from(key.public().0),
                key.to_account_id(),
            ),
            node,
        };
        let chain = Self {
            inner: Mutex::new(Some(inner)),
            rt: Some(rt),
            _dir: dir,
        };
        let alice = Sr25519Keyring::Alice.pair();
        for (who, amount) in endowed {
            chain
                .submit_runtime_call(
                    &alice,
                    RuntimeCall::Balances(pallet_balances::Call::transfer_keep_alive {
                        dest: MultiAddress::Id(who.clone()),
                        value: *amount,
                    }),
                )
                .expect("Alice funds");
        }
        chain.advance();
        chain
    }

    fn rt(&self) -> &tokio::runtime::Runtime {
        self.rt.as_ref().expect("running")
    }

    /// Signs and applies any runtime call (in the pending block); returns its events.
    pub fn submit_runtime_call(
        &self,
        signer: &sr25519::Pair,
        call: RuntimeCall,
    ) -> Result<Vec<EventRecord>, ChainError> {
        let mut guard = self.inner.lock();
        let inner = guard.as_mut().expect("running");
        let who = account_of(signer);
        let nonce = inner.read(|| frame_system::Pallet::<Runtime>::account_nonce(&who));
        let name = call_name(&call);
        let weight = call.get_dispatch_info().call_weight.ref_time();
        let xt = inner.sign(signer, call, nonce);
        let len = xt.encoded_size();

        // The pool validates against the best block (a later nonce is queued as future).
        let opaque: OpaqueExtrinsic = xt.clone().into();
        let start = Instant::now();
        let pooled = self
            .rt()
            .block_on(inner.node.submit_transaction(opaque.clone()));
        let validate = start.elapsed();
        if let Err(e) = pooled {
            return Err(ChainError::Transport(format!("pool rejected {name}: {e}")));
        }

        let mut list = inner.pending.clone();
        list.push(xt.clone());
        let built = inner.build(self.rt(), &list);
        let apply = *built.apply.last().expect("one per extrinsic");
        if built.apply.len() != list.len() || apply == Duration::MAX {
            let _ = self.rt().block_on(inner.node.prune_tx_from_pool(&opaque));
            return Err(ChainError::Transport(format!("{name} does not apply")));
        }
        inner.pending = list;
        inner.pending_hash = Some(built.block.header().hash());
        inner.overlay = built.changes;
        inner.snapshot = None;
        inner.refresh_base();
        let block_number = inner.best_number() + 1;
        let index = (built.inherents + inner.pending.len() - 1) as u32;
        let events: Vec<EventRecord> = {
            let mut state = Inner::ext_of(&inner.base, &inner.overlay);
            Inner::events_of(&mut state)
        };
        inner.index_body(built.block.extrinsics(), &events);
        let mine: Vec<EventRecord> = events
            .into_iter()
            .filter(|e| e.phase == frame_system::Phase::ApplyExtrinsic(index))
            .collect();
        let mut error = None;
        let mut fee = 0;
        for e in &mine {
            match &e.event {
                RuntimeEvent::System(frame_system::Event::ExtrinsicFailed {
                    dispatch_error,
                    ..
                }) => error = Some(module_error_name(dispatch_error)),
                RuntimeEvent::TransactionPayment(
                    pallet_transaction_payment::Event::TransactionFeePaid { actual_fee, .. },
                ) => fee = *actual_fee,
                RuntimeEvent::DataDomain(ev) => {
                    if let Some(ev) = conv::event::<Runtime>(ev.clone()) {
                        inner.log.push(BlockEvent {
                            block: block_number,
                            event: ev,
                        });
                    }
                }
                _ => {}
            }
        }
        tracing_log(&format!(
            "#{block_number} {name}: {len} bytes, apply {:?}, {}",
            apply,
            error.as_deref().unwrap_or("ok")
        ));
        inner.calls.push(CallStat {
            who,
            name,
            block: block_number,
            len,
            apply,
            validate,
            weight,
            fee,
            error: error.clone(),
        });
        match error {
            Some(e) => Err(ChainError::Dispatch(e)),
            None => Ok(mine),
        }
    }

    /// Imports the pending block (empty if nothing was submitted) and starts the next one.
    pub fn advance(&self) {
        let mut guard = self.inner.lock();
        let inner = guard.as_mut().expect("running");
        let start = Instant::now();
        let parent = inner.best_hash();
        let slot = inner.node.produce_slot();
        let extrinsics: Vec<OpaqueExtrinsic> = inner.pending.drain(..).map(Into::into).collect();
        let count = extrinsics.len();
        let hash = self
            .rt()
            .block_on(
                inner
                    .node
                    .produce_block_with_slot_at(slot, parent, Some(extrinsics)),
            )
            .expect("block imports");
        let import = start.elapsed();
        if let Some(expected) = inner.pending_hash.take() {
            assert_eq!(hash, expected, "the imported block is the one built");
        }
        inner.overlay.clear();
        inner.snapshot = None;
        inner.refresh_base();
        // Block-body index from the imported block, and its stats.
        let body = inner
            .client()
            .block_body(hash)
            .expect("db")
            .expect("imported block has a body");
        let mut state = Inner::ext_of(&inner.base, &[]);
        let events = Inner::events_of(&mut state);
        inner.index_body(&body, &events);
        let weight = state.execute_with(|| {
            frame_system::Pallet::<Runtime>::block_weight()
                .total()
                .ref_time()
        });
        let inherents = body.len() - count;
        inner.blocks.push(BlockStat {
            number: inner.best_number(),
            extrinsics: count,
            length: body[inherents..].iter().map(|x| x.encoded_size()).sum(),
            weight,
            import,
        });
    }

    /// Imports `n` blocks.
    pub fn advance_by(&self, n: u64) {
        for _ in 0..n {
            self.advance();
        }
    }

    /// All pallet events so far.
    pub fn all_events(&self) -> Vec<BlockEvent> {
        self.inner.lock().as_ref().expect("running").log.clone()
    }

    /// Measurements of every submission so far.
    pub fn call_stats(&self) -> Vec<CallStat> {
        self.inner.lock().as_ref().expect("running").calls.clone()
    }

    /// Fees paid by `who` so far.
    pub fn fees_paid(&self, who: &AccountId) -> Balance {
        self.inner
            .lock()
            .as_ref()
            .expect("running")
            .calls
            .iter()
            .filter(|c| &c.who == who)
            .map(|c| c.fee)
            .sum()
    }

    /// Measurements of every imported block so far.
    pub fn block_stats(&self) -> Vec<BlockStat> {
        self.inner.lock().as_ref().expect("running").blocks.clone()
    }

    /// Runs `f` against the runtime's state (best block and pending block), natively.
    pub fn with_state<R>(&self, f: impl FnOnce() -> R) -> R {
        self.inner.lock().as_mut().expect("running").read(f)
    }

    /// The fee the runtime would charge for `call` by `signer` (`query_info`), and the
    /// extrinsic's length.
    pub fn fee_estimate(&self, signer: &sr25519::Pair, call: RuntimeCall) -> (Balance, usize) {
        use pallet_transaction_payment_rpc_runtime_api::TransactionPaymentApi;
        let mut guard = self.inner.lock();
        let inner = guard.as_mut().expect("running");
        let xt = inner.sign(signer, call, 0u32.into());
        let len = xt.encoded_size();
        let best = inner.best_hash();
        let api = sp_api::ProvideRuntimeApi::runtime_api(inner.client());
        let info = api
            .query_info(best, xt.into(), len as u32)
            .expect("query_info");
        (info.partial_fee, len)
    }
}

impl Drop for DevChain {
    fn drop(&mut self) {
        let node = self.inner.lock().take();
        if let Some(rt) = self.rt.take() {
            {
                let _guard = rt.enter();
                drop(node);
            }
            rt.shutdown_timeout(Duration::from_secs(2));
        }
    }
}

impl Chain for DevChain {
    fn submit(&self, signer: &sr25519::Pair, call: types::Call) -> Result<Vec<Event>, ChainError> {
        let rc = RuntimeCall::DataDomain(conv::to_pallet_call::<Runtime>(call));
        self.submit_runtime_call(signer, rc).map(|records| {
            records
                .into_iter()
                .filter_map(|r| match r.event {
                    RuntimeEvent::DataDomain(e) => conv::event::<Runtime>(e),
                    _ => None,
                })
                .collect()
        })
    }

    fn best_number(&self) -> BlockNumber {
        self.inner.lock().as_ref().expect("running").best_number() + 1
    }

    fn events_since(&self, cursor: u64) -> (Vec<BlockEvent>, u64) {
        let guard = self.inner.lock();
        let log = &guard.as_ref().expect("running").log;
        let from = (cursor as usize).min(log.len());
        (log[from..].to_vec(), log.len() as u64)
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
        self.with_state(|| pallet_balances::Pallet::<Runtime>::free_balance(account))
    }

    fn commitments(&self, object: ObjectId) -> Option<Vec<Commitment>> {
        self.inner
            .lock()
            .as_ref()
            .expect("running")
            .commitments
            .get(&object)
            .cloned()
    }

    fn published_answer(&self, id: PublishId) -> Option<types::PublishAnswer> {
        self.inner
            .lock()
            .as_ref()
            .expect("running")
            .published
            .get(&id)
            .cloned()
    }
}
