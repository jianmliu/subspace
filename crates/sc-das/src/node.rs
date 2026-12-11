//! One node's DAS state, its request handlers, and custody intake.

use crate::availability::{Evidence, ResampleBudget, SegmentStatus};
use crate::custody::{CustodyManager, LookupMode};
use crate::discovery::{DiscoveryPolicy, DiscoveryState};
use crate::metrics::NodeMetrics;
use crate::segments::{ManifestCache, PendingFeed};
use crate::store::{CustodyStore, RowKey, StoredRow};
use futures::StreamExt;
use parity_scale_codec::Encode;
use parking_lot::{Mutex, RwLock};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use subspace_core_primitives::pieces::Record;
use subspace_das::grid::{CELL_BYTES, RECORD_SCALARS};
use subspace_das::{
    CheckedManifest, DasSetup, DataIndex, GroupIndex, RecordCheckError, RecordTree, RowIndex,
    check_record,
};
use subspace_networking::Node;
use subspace_networking::libp2p::identity::Keypair;
use subspace_networking::libp2p::{Multiaddr, PeerId};
use subspace_networking::protocols::request_response::handlers::das::{
    DasFraudProofRequest, DasFraudProofRequestHandler, DasGroupCells, DasReconstructionAck,
    DasReconstructionNotice, DasReconstructionNoticeHandler, DasReconstructorsRequest,
    DasReconstructorsRequestHandler, DasRowOfferRequest, DasRowOfferRequestHandler,
    DasRowOfferResponse, DasRowRequest, DasRowRequestHandler, DasRowResponse, DasSampleRequest,
    DasSampleRequestHandler, DasSampleResponse,
};
use subspace_networking::protocols::request_response::request_response_factory::RequestHandler;
use tokio::sync::Semaphore;
use tracing::{debug, warn};

/// Bytes of a record.
pub const RECORD_BYTES: usize = RECORD_SCALARS * CELL_BYTES;

/// Parameters of a node's DAS components.
#[derive(Debug, Clone)]
pub struct DasConfig {
    /// `r_c`: custodians per row and stratum (4)
    pub custodians_per_row: usize,
    /// `k`: groups sampled per segment (75)
    pub samples_per_segment: usize,
    /// `T_s`: retry window of a sampler (30 s from the start of the segment's sampling);
    /// custodians are retried in rounds with doubling per-attempt timeouts until it ends
    pub sample_window: Duration,
    /// How long a sampler waits for one custodian before asking the next (including the wait
    /// for one of the node's outgoing request permits)
    pub attempt_timeout: Duration,
    /// Rows a sampler requests in parallel (below the networking crate's per-node request
    /// permits, 13 with the default connection limits)
    pub parallel_rows: usize,
    /// How long a writer or custodian waits for a peer to answer a row offer
    pub offer_timeout: Duration,
    /// How long a custodian waits for the row it accepted, from the peer that offered it
    pub fetch_timeout: Duration,
    /// Record trees a server keeps cached (6 MiB each: the extended record and its Merkle tree);
    /// a custodian keeps the tree computed by its check of a row
    pub extended_cache_rows: u32,
    /// How a node finds custodians
    pub lookup: LookupMode,
    /// The handover overlap after an era change: custodians of the previous era keep its rows
    /// and serve them for this long, while new custodians pull them (PoC-4 step 3; AIP-7 does
    /// not define it yet)
    pub handover_overlap: Duration,
    /// Whether a sampler, during the overlap, asks the previous era's custodians of a row after
    /// the current ones and before reconstructors
    pub sample_previous_custodians: bool,
    /// Custody rows a node pulls in parallel (handover, joining, repair)
    pub pull_parallel: usize,
    /// Bulk custodian lookups (all topics at an era change, refreshes under churn) a node runs
    /// at a time, over all callers. Each lookup holds one of the networking crate's outgoing
    /// request permits (13 with the default connection limits) for its whole query, and sample
    /// requests take theirs from the same pool, so this keeps most permits free for sampling
    pub background_lookups: usize,
    /// Whether sample requests carry the addresses a lookup returned for the custodian, so that
    /// a custodian outside the node's routing table can be dialled (on by default; off only to
    /// measure the difference)
    pub dial_lookup_addresses: bool,
    /// Limits concurrent CPU-heavy jobs (row checks, sample verification, extensions). In a
    /// test network all nodes share one machine, so the harness shares one semaphore.
    pub cpu: Arc<Semaphore>,
    /// If set, sample verification takes its permits here instead of from `cpu`, so that a
    /// node's custody intake (row checks during a handover) does not delay its samples' checks.
    /// In a test network it stands for the cores a node would use for sampling.
    pub verify_cpu: Option<Arc<Semaphore>>,
    /// Re-sampling a segment found unavailable ([`DasNode::start_driver`]): the wait after the
    /// first failed verdict; it doubles with each further failed round, up to
    /// `resample_backoff_max`, with ±20% jitter. Each round draws fresh samples.
    pub resample_backoff: Duration,
    /// Longest wait between sampling rounds of a segment found unavailable
    pub resample_backoff_max: Duration,
    /// How often the driver looks at the chain feed
    pub driver_tick: Duration,
    /// The automatic reconstruction trigger of a reconstructor
    pub reconstruct: ReconstructPolicy,
    /// A node's budget for re-sampling segments it found unavailable (PoC-4 step 5)
    pub resample_budget: ResampleBudget,
    /// How reconstructors announce themselves and samplers find them (PoC-4 step 5)
    pub discovery: DiscoveryPolicy,
    /// Whether a peer that a request could not dial (`DialFailure`, as after it left) is
    /// removed from every cached custodian set at once; the sets it was in are looked up again
    /// when next used (PoC-4 step 5)
    pub evict_on_dial_failure: bool,
}

/// When and how a reconstructor reconstructs a segment on its own ([`DasNode::start_driver`],
/// [`crate::availability`]).
#[derive(Debug, Clone)]
pub struct ReconstructPolicy {
    /// How long one attempt collects rows from custodians (and other reconstructors)
    pub collect_window: Duration,
    /// Wait before the next attempt after one that held fewer than 128 rows; doubles per attempt
    pub backoff: Duration,
    /// Attempts per segment before giving up (each one only pulls rows still missing)
    pub max_attempts: u32,
    /// Reconstructions a node runs at once
    pub max_concurrent: usize,
    /// Threads for decoding and re-encoding (CPU permits taken from [`DasConfig::cpu`]; must not
    /// exceed its permits)
    pub threads: usize,
    /// Distinct peers whose sample requests for rows this reconstructor lacks make it start
    /// even if its own sampling succeeded (an adversary can serve reconstructors selectively)
    pub evidence_peers: usize,
    /// Split re-seeding among reconstructors: each re-encodes, checks and re-seeds only its share of
    /// the missing rows (rendezvous hashing over the known reconstructors), and covers the rest
    /// later if they are still missing
    pub split: bool,
    /// Least wait before covering rows left to other reconstructors
    pub cover_after: Duration,
    /// Time per row and thread to re-encode and check a recovered row, which a reconstructor
    /// assumes for the others' share when it decides how long to wait before covering it (with
    /// KZG, FK20 took 8.7 s per row; with hash commitments about 25 ms)
    pub row_estimate: Duration,
    /// Collection passes of one attempt: a pass that still got rows is followed by another
    pub collect_passes: u32,
    /// What a reconstructor does before a block marks the segment `Live`
    /// ([`EarlyStart::No`] by default, as AIP-7 is written)
    pub early: EarlyStart,
    /// Trigger (b) confirmation (PoC-4 step 5): before reconstructing on other peers' requests
    /// alone, pull up to this many of the rows they asked for (rows this node lacks) from their
    /// custodians; reconstruct only if one of them cannot be obtained. Rows obtained are kept
    /// and served. 0: no confirmation (step 4's rule)
    pub confirm_rows: usize,
    /// How long a confirmation pulls before a row counts as unobtainable
    pub confirm_window: Duration,
    /// Least time between confirmations of one segment (each needs fresh requests from
    /// `evidence_peers` peers)
    pub confirm_interval: Duration,
    /// Reconstruction notices (PoC-4 step 6): a reconstructor tells the other reconstructors it
    /// knows when it starts on a segment, and splits the missing rows only among those that told
    /// it; when it has recovered rows, it tells the samplers that asked it for rows it lacked,
    /// which then sample again at once (before their back-off and ahead of the re-sampling
    /// budget's queue)
    pub notices: bool,
}

/// What a reconstructor does about a segment its own sampling found unavailable before any block
/// marks it `Live`. `mark_live` comes at least `D_s` (100 blocks, about 600 s) after the segment
/// became `Pending`; a verdict comes after at most `T_s` (30 s).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EarlyStart {
    /// Nothing: wait for `mark_live` (the trigger as AIP-7 states it)
    No,
    /// Collect rows only (no decoding or re-encoding), so that the attempt at `mark_live` only decodes
    Collect,
    /// Reconstruct at once on the trigger's conditions, without waiting for `mark_live`
    Reconstruct,
}

impl Default for ReconstructPolicy {
    fn default() -> Self {
        Self {
            collect_window: Duration::from_secs(30),
            backoff: Duration::from_secs(60),
            max_attempts: 3,
            max_concurrent: 1,
            threads: std::thread::available_parallelism().map_or(1, |n| n.get()),
            evidence_peers: 2,
            split: true,
            cover_after: Duration::from_secs(30),
            row_estimate: Duration::from_millis(100),
            collect_passes: 4,
            early: EarlyStart::No,
            confirm_rows: 8,
            confirm_window: Duration::from_secs(10),
            confirm_interval: Duration::from_secs(15),
            notices: true,
        }
    }
}

impl Default for DasConfig {
    fn default() -> Self {
        Self {
            custodians_per_row: subspace_das::custody::CUSTODIANS_PER_ROW as usize,
            samples_per_segment: 75,
            sample_window: Duration::from_secs(30),
            attempt_timeout: Duration::from_secs(2),
            parallel_rows: 8,
            offer_timeout: Duration::from_secs(20),
            fetch_timeout: Duration::from_secs(60),
            extended_cache_rows: 32,
            lookup: LookupMode::Dht,
            handover_overlap: Duration::from_secs(60),
            sample_previous_custodians: true,
            pull_parallel: 4,
            background_lookups: 4,
            dial_lookup_addresses: true,
            cpu: Arc::new(Semaphore::new(
                std::thread::available_parallelism().map_or(1, |n| n.get()),
            )),
            verify_cpu: None,
            resample_backoff: Duration::from_secs(10),
            resample_backoff_max: Duration::from_secs(60),
            driver_tick: Duration::from_millis(250),
            reconstruct: ReconstructPolicy::default(),
            resample_budget: ResampleBudget::default(),
            discovery: DiscoveryPolicy::default(),
            evict_on_dial_failure: true,
        }
    }
}

/// Why a row was rejected by a custodian.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowCheckError {
    /// Record of the wrong length
    Length,
    /// The record's root is not the committed one, or a chunk is not a scalar: the row is
    /// corrupt or not the committed one, which proves nothing about the writer
    NotCommitted,
    /// The record is committed but fails a random combination: the segment is inconsistent, and
    /// the record is a fraud proof
    Inconsistent,
}

impl From<RecordCheckError> for RowCheckError {
    fn from(error: RecordCheckError) -> Self {
        match error {
            RecordCheckError::NotCommitted | RecordCheckError::NotRowCodeword => Self::NotCommitted,
            RecordCheckError::Inconsistent { .. } => Self::Inconsistent,
        }
    }
}

/// The record of a stored row, if it has the right length.
pub(crate) fn record_of(bytes: &[u8]) -> Option<&Record> {
    let bytes: &[u8; RECORD_BYTES] = bytes.try_into().ok()?;
    Some(bytes.into())
}

/// The outcome of pulling a node's missing custody rows of a segment
/// ([`DasNode::ensure_custody`]).
#[derive(Debug, Clone, Default)]
pub struct PullReport {
    /// Rows the node custodies of the segment
    pub custodied: usize,
    /// Of those, rows it did not hold at the start
    pub missing: usize,
    /// Rows pulled and stored
    pub pulled: usize,
    /// Of those, rows pulled from a custodian of the previous era
    pub from_previous_era: usize,
    /// Rows that arrived otherwise meanwhile (an offer)
    pub arrived: usize,
    /// Rows still missing at the deadline
    pub failed: usize,
    /// Time until the last row was held (or the deadline)
    pub elapsed: Duration,
    /// Per pulled row, the time it was stored after the start
    pub row_times: Vec<Duration>,
}

/// Which peers a node answers (adversary model: selective custodians).
#[derive(Debug, Clone, Default)]
pub struct ServePolicy {
    /// Answer sample requests only from these peers (others get no groups); `None`: everyone
    pub samples_to: Option<Arc<HashSet<PeerId>>>,
    /// Answer row requests only from these peers; `None`: everyone
    pub rows_to: Option<Arc<HashSet<PeerId>>>,
    /// As a registry node of reconstructors, drop announcements and answer queries with an
    /// empty list ([`crate::discovery`])
    pub hide_reconstructors: bool,
}

/// One node's data availability sampling: custody store and manager, server, sampler.
pub struct DasNode {
    /// Shared reference string and domains
    pub setup: Arc<DasSetup>,
    /// Parameters
    pub config: DasConfig,
    /// The chain feed
    pub feed: Arc<PendingFeed>,
    /// Custody store
    pub store: CustodyStore,
    /// Checked manifests
    pub manifests: ManifestCache,
    /// Custody manager
    pub custody: CustodyManager,
    /// Counters
    pub metrics: Arc<NodeMetrics>,
    node: OnceLock<Node>,
    silent: AtomicBool,
    in_flight: Mutex<HashSet<RowKey>>,
    reconstructors: RwLock<Vec<PeerId>>,
    reconstructor: AtomicBool,
    pub(crate) policy: RwLock<ServePolicy>,
    sample_previous: AtomicBool,
    pub(crate) request_log: Mutex<Option<Vec<crate::sampler::RequestRecord>>>,
    /// Per pending segment: sampling rounds, verdicts, reconstruction ([`crate::availability`])
    pub(crate) status: Mutex<HashMap<DataIndex, SegmentStatus>>,
    /// At a reconstructor: peers that asked it for samples of rows it does not hold, by segment
    pub(crate) evidence: Mutex<HashMap<DataIndex, Evidence>>,
    pub(crate) reconstructions: Arc<Semaphore>,
    pub(crate) early: Mutex<EarlyStart>,
    /// Reconstructor registry, found reconstructors, announcements ([`crate::discovery`])
    pub(crate) discovery: Mutex<DiscoveryState>,
    /// Re-sampling budget: request tokens and when they were last refilled
    pub(crate) budget: Mutex<(f64, Instant)>,
    /// Custodian sets being looked up again after an eviction
    pub(crate) relooking: Mutex<HashSet<crate::custody::CustodyKey>>,
    pub(crate) confirm_rows: std::sync::atomic::AtomicUsize,
    pub(crate) resample_budget: RwLock<ResampleBudget>,
    /// Farmer key that signs this node's reconstructor announcements ([`crate::discovery`])
    pub(crate) farmer_key: RwLock<Option<Keypair>>,
    /// Farmer keys eligible to announce reconstructors (encoded public keys); `None`: anyone
    pub(crate) eligible: RwLock<Option<Arc<HashSet<Vec<u8>>>>>,
    /// At a reconstructor: the other reconstructors that said they started on a segment
    pub(crate) started_by: Mutex<HashMap<DataIndex, HashSet<PeerId>>>,
    /// At a reconstructor: peers that asked it for samples of rows it lacked, by segment (to
    /// tell them when it has recovered rows)
    pub(crate) askers: Mutex<HashMap<DataIndex, HashSet<PeerId>>>,
    /// Per reconstructor: sample requests to it that returned verified groups, and that did not
    pub(crate) fallback_score: Mutex<HashMap<PeerId, (u32, u32)>>,
    pub(crate) notices: AtomicBool,
    /// Whether this reconstructor reconstructs on the trigger (off: an announced reconstructor
    /// that never starts, for tests)
    pub(crate) trigger_enabled: AtomicBool,
    /// Fraud proofs known to this node ([`crate::fraud`])
    pub(crate) fraud: Mutex<crate::fraud::FraudState>,
}

impl DasNode {
    /// A node's DAS state; attach the network node with [`DasNode::set_node`] after
    /// constructing it with [`DasNode::request_handlers`].
    pub fn new(setup: Arc<DasSetup>, config: DasConfig, feed: Arc<PendingFeed>) -> Arc<Self> {
        let metrics = Arc::new(NodeMetrics::default());
        let custody = CustodyManager::new(
            config.custodians_per_row,
            config.lookup.clone(),
            Arc::clone(&metrics),
            config.background_lookups,
        );
        custody.set_overlap(config.handover_overlap);
        Arc::new(Self {
            store: CustodyStore::new(config.extended_cache_rows),
            manifests: ManifestCache::new(Arc::clone(&setup)),
            custody,
            node: OnceLock::new(),
            silent: AtomicBool::new(false),
            in_flight: Mutex::default(),
            reconstructors: RwLock::default(),
            reconstructor: AtomicBool::new(false),
            policy: RwLock::default(),
            sample_previous: AtomicBool::new(config.sample_previous_custodians),
            request_log: Mutex::default(),
            status: Mutex::default(),
            evidence: Mutex::default(),
            reconstructions: Arc::new(Semaphore::new(config.reconstruct.max_concurrent.max(1))),
            early: Mutex::new(config.reconstruct.early),
            discovery: Mutex::default(),
            budget: Mutex::new((
                config.resample_budget.requests_per_minute as f64,
                Instant::now(),
            )),
            relooking: Mutex::default(),
            confirm_rows: std::sync::atomic::AtomicUsize::new(config.reconstruct.confirm_rows),
            resample_budget: RwLock::new(config.resample_budget.clone()),
            farmer_key: RwLock::default(),
            eligible: RwLock::default(),
            started_by: Mutex::default(),
            askers: Mutex::default(),
            fallback_score: Mutex::default(),
            notices: AtomicBool::new(config.reconstruct.notices),
            trigger_enabled: AtomicBool::new(true),
            fraud: Mutex::default(),
            setup,
            config,
            feed,
            metrics,
        })
    }

    /// The handlers of the DAS protocols (samples, rows, row offers, the reconstructor registry,
    /// reconstruction notices and fraud proofs), to put in `subspace_networking::Config`'s
    /// `request_response_protocols`, as other protocols are registered.
    pub fn request_handlers(self: &Arc<Self>) -> Vec<Box<dyn RequestHandler>> {
        let sample = Arc::downgrade(self);
        let row = Arc::downgrade(self);
        let offer = Arc::downgrade(self);
        let registry = Arc::downgrade(self);
        let notice = Arc::downgrade(self);
        let fraud = Arc::downgrade(self);
        vec![
            DasSampleRequestHandler::create(move |peer, request: DasSampleRequest| {
                let das = sample.upgrade();
                async move { das?.handle_sample(peer, request).await }
            }),
            DasRowRequestHandler::create(move |peer, request: DasRowRequest| {
                let das = row.upgrade();
                async move { das?.handle_row(peer, request).await }
            }),
            DasRowOfferRequestHandler::create(move |peer, request: DasRowOfferRequest| {
                let das = offer.upgrade();
                async move { das?.handle_offer(peer, request).await }
            }),
            DasReconstructorsRequestHandler::create(
                move |peer, request: DasReconstructorsRequest| {
                    let response = registry
                        .upgrade()
                        .and_then(|das| das.handle_reconstructors(peer, request));
                    async move { response }
                },
            ),
            DasReconstructionNoticeHandler::create(
                move |peer, request: DasReconstructionNotice| {
                    if let Some(das) = notice.upgrade() {
                        das.handle_notice(peer, request);
                    }
                    async move { Some(DasReconstructionAck) }
                },
            ),
            DasFraudProofRequestHandler::create(move |peer, request: DasFraudProofRequest| {
                let das = fraud.upgrade();
                async move { das?.handle_fraud_proof(peer, request).await }
            }),
        ]
    }

    /// Attach the network node.
    pub fn set_node(&self, node: Node) {
        self.custody.set_node(node.clone());
        let _ = self.node.set(node);
    }

    /// The network node.
    pub fn node(&self) -> &Node {
        self.node.get().expect("node is set after construction")
    }

    /// The node's peer ID.
    pub fn id(&self) -> PeerId {
        self.node().id()
    }

    /// Adversary model: a silent node answers no sample request (they wait until it is no
    /// longer silent, and then get no response).
    pub fn set_silent(&self, silent: bool) {
        self.silent.store(silent, Ordering::Relaxed);
    }

    /// Whether the node is silent.
    pub fn is_silent(&self) -> bool {
        self.silent.load(Ordering::Relaxed)
    }

    /// Adversary model: answer only some peers ([`ServePolicy`]).
    pub fn set_policy(&self, policy: ServePolicy) {
        *self.policy.write() = policy;
    }

    /// Make this node a reconstructor (AIP-7 Section 5): it custodies whole strata, so it
    /// accepts every row offered of a pending segment, and keeps rows across eras.
    pub fn set_reconstructor(&self, on: bool) {
        self.reconstructor.store(on, Ordering::Relaxed);
    }

    /// Set [`ReconstructPolicy::early`] (initially from the configuration).
    pub fn set_early_start(&self, early: EarlyStart) {
        *self.early.lock() = early;
    }

    /// Set [`ReconstructPolicy::confirm_rows`] (initially from the configuration).
    pub fn set_confirm_rows(&self, rows: usize) {
        self.confirm_rows.store(rows, Ordering::Relaxed);
    }

    /// Set the re-sampling budget (initially [`DasConfig::resample_budget`]).
    pub fn set_resample_budget(&self, budget: ResampleBudget) {
        let mut tokens = self.budget.lock();
        *tokens = (budget.requests_per_minute as f64, Instant::now());
        *self.resample_budget.write() = budget;
    }

    /// Set the farmer key that signs this node's reconstructor announcements.
    pub fn set_farmer_key(&self, key: Option<Keypair>) {
        *self.farmer_key.write() = key;
    }

    /// Set the farmer keys eligible to announce reconstructors (encoded public keys, as
    /// `PublicKey::encode_protobuf` gives them); `None` admits anyone (step 5's registry).
    pub fn set_eligible_farmers(&self, keys: Option<Arc<HashSet<Vec<u8>>>>) {
        *self.eligible.write() = keys;
    }

    /// Set [`ReconstructPolicy::notices`] (initially from the configuration).
    pub fn set_notices(&self, on: bool) {
        self.notices.store(on, Ordering::Relaxed);
    }

    /// Whether this reconstructor reconstructs when triggered (default on). Off: it announces
    /// itself and serves what it holds but never starts (tests).
    pub fn set_trigger_enabled(&self, on: bool) {
        self.trigger_enabled.store(on, Ordering::Relaxed);
    }

    /// Forget notices, askers and fallback scores (between measurements).
    pub fn clear_notices(&self) {
        self.started_by.lock().clear();
        self.askers.lock().clear();
        self.fallback_score.lock().clear();
    }

    /// Whether this node is a reconstructor.
    pub fn is_reconstructor(&self) -> bool {
        self.reconstructor.load(Ordering::Relaxed)
    }

    /// Whether this node wants a row of a pending segment: it custodies it this era, or it is a
    /// reconstructor.
    pub fn wants_row(&self, data_index: DataIndex, row: RowIndex) -> bool {
        self.is_reconstructor() || self.custody.is_custodian(data_index, row)
    }

    /// Whether the sampler asks the previous era's custodians during the handover overlap
    /// (initially [`DasConfig::sample_previous_custodians`]).
    pub fn set_sample_previous_custodians(&self, on: bool) {
        self.sample_previous.store(on, Ordering::Relaxed);
    }

    pub(crate) fn samples_previous_custodians(&self) -> bool {
        self.sample_previous.load(Ordering::Relaxed)
    }

    /// Record every sample request this node sends ([`crate::sampler::RequestRecord`]), for
    /// diagnosing failed requests in the test network; `false` stops recording and drops the
    /// log.
    pub fn set_request_log(&self, on: bool) {
        *self.request_log.lock() = on.then(Vec::new);
    }

    /// Take the sample requests recorded since the last call.
    pub fn take_request_log(&self) -> Vec<crate::sampler::RequestRecord> {
        self.request_log
            .lock()
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// Nodes asked for samples when all custodians of a row fail.
    pub fn set_reconstructors(&self, peers: Vec<PeerId>) {
        *self.reconstructors.write() = peers;
    }

    /// As [`DasNode::set_reconstructors`], with the reconstructors' addresses: reconstructors are
    /// Kademlia clients, which lookups do not return, so a node needs their addresses (as they
    /// would advertise them) to dial them when no connection is open.
    pub fn set_reconstructors_with_addresses(&self, peers: Vec<(PeerId, Multiaddr)>) {
        for (peer, address) in &peers {
            self.custody
                .remember_addresses(*peer, vec![address.clone()]);
        }
        self.set_reconstructors(peers.into_iter().map(|(p, _)| p).collect());
    }

    pub(crate) fn reconstructors(&self) -> Vec<PeerId> {
        self.reconstructors.read().clone()
    }

    /// After a failed request: a peer that could not be dialled (it left) is evicted from
    /// cached custodian sets ([`DasConfig::evict_on_dial_failure`]).
    pub(crate) fn note_request_error(
        &self,
        peer: PeerId,
        error: &subspace_networking::SendRequestError,
    ) {
        use subspace_networking::SendRequestError;
        use subspace_networking::protocols::request_response::request_response_factory::{
            OutboundFailure, RequestFailure,
        };
        if self.config.evict_on_dial_failure
            && matches!(
                error,
                SendRequestError::ProtocolFailure(RequestFailure::Network(
                    OutboundFailure::DialFailure
                ))
            )
        {
            self.custody.evict(&peer);
        }
    }

    /// Look a custodian set up again in the background if a peer was evicted from it.
    pub(crate) fn relookup_if_stale(self: &Arc<Self>, key: crate::custody::CustodyKey) {
        if self.custody.take_stale(&key) && self.relooking.lock().insert(key) {
            let das = Arc::clone(self);
            tokio::spawn(async move {
                das.custody.relookup(key).await;
                das.relooking.lock().remove(&key);
            });
        }
    }

    /// Rows being fetched or checked.
    pub fn in_flight(&self) -> usize {
        self.in_flight.lock().len()
    }

    /// Whether this node holds every row it custodies of a segment (part of "available to the
    /// node", AIP-7 Section 3).
    pub fn holds_custody_rows(&self, data_index: DataIndex) -> (bool, usize) {
        let mut custodied = 0;
        let mut held = true;
        for r in 0..=u8::MAX {
            let row = RowIndex(r);
            if self.custody.is_custodian(data_index, row) {
                custodied += 1;
                held &= self.store.contains(&(data_index, row));
            }
        }
        (held, custodied)
    }

    /// The row's record tree, from the cache or built from the stored record.
    pub(crate) async fn extended_row(&self, key: RowKey) -> Option<Arc<RecordTree>> {
        if let Some(tree) = self.store.extended(&key) {
            return Some(tree);
        }
        let stored = self.store.get(&key)?;
        let setup = Arc::clone(&self.setup);
        let _permit = self.config.cpu.acquire().await.ok()?;
        let start = Instant::now();
        let tree = tokio::task::spawn_blocking(move || {
            RecordTree::from_record(&setup.erasure_coding, record_of(&stored.record)?).map(Arc::new)
        })
        .await
        .ok()??;
        self.metrics.row_extensions.fetch_add(1, Ordering::Relaxed);
        self.metrics
            .row_extension_micros
            .fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
        self.store.put_extended(key, Arc::clone(&tree));
        Some(tree)
    }

    /// A group's cells and paths, from a row's tree and the segment's manifest.
    pub(crate) fn group_cells(
        tree: &RecordTree,
        manifest: &CheckedManifest,
        row: RowIndex,
        group: GroupIndex,
    ) -> DasGroupCells {
        let sample = subspace_das::hash_da::GroupSample::new(
            tree,
            manifest,
            usize::from(row.0),
            usize::from(group.get()),
        );
        DasGroupCells {
            cells: sample.chunks,
            group_path: sample.group_path.map(Into::into),
            record_root: sample.record_root.into(),
            record_path: sample.record_path.map(Into::into),
        }
    }

    async fn handle_sample(
        &self,
        peer: PeerId,
        request: DasSampleRequest,
    ) -> Option<DasSampleResponse> {
        if self.is_silent() {
            while self.is_silent() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            return None;
        }
        if request.groups.len() > DasSampleRequest::MAX_GROUPS {
            return None;
        }
        let refused = self
            .policy
            .read()
            .samples_to
            .as_ref()
            .is_some_and(|allowed| !allowed.contains(&peer));
        if refused {
            self.metrics.samples_refused.fetch_add(1, Ordering::Relaxed);
            return Some(DasSampleResponse {
                groups: vec![None; request.groups.len()],
            });
        }
        let key = (DataIndex(request.data_index), RowIndex(request.row));
        let stored = self.store.get(&key);
        if stored.is_none() && self.is_reconstructor() {
            self.note_fallback_miss(key.0, key.1, peer);
        }
        let ext = match stored {
            Some(_) => self.extended_row(key).await,
            None => None,
        };
        let manifest = match (&ext, self.feed.get(key.0)) {
            (Some(_), Some(segment)) => self.manifests.get(&segment).await.ok().map(|(m, _)| m),
            _ => None,
        };
        let groups = request
            .groups
            .iter()
            .map(|&g| {
                let group = GroupIndex::new(g)?;
                let (ext, manifest) = (ext.as_ref()?, manifest.as_ref()?);
                if self.store.is_withheld(&key, group) {
                    return None;
                }
                Some(Self::group_cells(ext, manifest, key.1, group))
            })
            .collect::<Vec<_>>();
        let served = groups.iter().filter(|g| g.is_some()).count() as u64;
        let response = DasSampleResponse { groups };
        self.metrics
            .sample_requests_served
            .fetch_add(1, Ordering::Relaxed);
        self.metrics
            .sample_groups_served
            .fetch_add(served, Ordering::Relaxed);
        self.metrics.sample_bytes_served.fetch_add(
            (request.encoded_size() + response.encoded_size()) as u64,
            Ordering::Relaxed,
        );
        Some(response)
    }

    async fn handle_row(&self, peer: PeerId, request: DasRowRequest) -> Option<DasRowResponse> {
        let key = (DataIndex(request.data_index), RowIndex(request.row));
        let refused = self
            .policy
            .read()
            .rows_to
            .as_ref()
            .is_some_and(|allowed| !allowed.contains(&peer));
        if refused {
            self.metrics.rows_refused.fetch_add(1, Ordering::Relaxed);
        }
        let response = match self.store.get(&key).filter(|_| !refused) {
            Some(stored) => DasRowResponse {
                record: Some(stored.record.as_ref().clone()),
            },
            None => DasRowResponse { record: None },
        };
        if response.record.is_some() {
            self.metrics.rows_served.fetch_add(1, Ordering::Relaxed);
            self.metrics
                .row_bytes_served
                .fetch_add(response.encoded_size() as u64, Ordering::Relaxed);
        }
        Some(response)
    }

    async fn handle_offer(
        self: Arc<Self>,
        peer: PeerId,
        request: DasRowOfferRequest,
    ) -> Option<DasRowOfferResponse> {
        let data_index = DataIndex(request.data_index);
        self.feed.get(data_index)?;
        let mut accepted = Vec::new();
        for &r in &request.rows {
            let key = (data_index, RowIndex(r));
            let wanted = self.wants_row(data_index, RowIndex(r))
                && !self.store.contains(&key)
                && self.in_flight.lock().insert(key);
            if wanted {
                accepted.push(r);
            } else {
                self.metrics
                    .row_offers_declined
                    .fetch_add(1, Ordering::Relaxed);
            }
        }
        self.metrics
            .row_offers_accepted
            .fetch_add(accepted.len() as u64, Ordering::Relaxed);
        for &r in &accepted {
            let das = Arc::clone(&self);
            tokio::spawn(async move {
                let key = (data_index, RowIndex(r));
                if das.fetch_offered_row(peer, key).await {
                    das.replicate(key, peer).await;
                }
                das.in_flight.lock().remove(&key);
            });
        }
        Some(DasRowOfferResponse { accepted })
    }

    /// Fetch a row from a peer, check it, and store it.
    pub(crate) async fn fetch_row(&self, from: PeerId, key: RowKey) -> FetchOutcome {
        let Some(segment) = self.feed.get(key.0) else {
            return FetchOutcome::Unavailable;
        };
        let manifest = match self.manifests.get(&segment).await {
            Ok((m, _)) => m,
            Err(error) => {
                warn!(?error, data_index = %key.0, "manifest check failed");
                return FetchOutcome::Unavailable;
            }
        };
        self.metrics.row_fetches.fetch_add(1, Ordering::Relaxed);
        let request = DasRowRequest {
            data_index: key.0.0,
            row: key.1.0,
        };
        let response = match tokio::time::timeout(
            self.config.fetch_timeout,
            self.node()
                .send_generic_request(from, self.custody.addresses(&from), request),
        )
        .await
        {
            Ok(Ok(response)) => response,
            Ok(Err(error)) => {
                debug!(%error, %from, "row fetch failed");
                self.note_request_error(from, &error);
                self.metrics
                    .row_fetches_failed
                    .fetch_add(1, Ordering::Relaxed);
                return FetchOutcome::NetworkError;
            }
            Err(_) => {
                debug!(%from, "row fetch timed out");
                self.metrics
                    .row_fetches_failed
                    .fetch_add(1, Ordering::Relaxed);
                return FetchOutcome::NetworkError;
            }
        };
        self.metrics
            .row_bytes_received
            .fetch_add(response.encoded_size() as u64, Ordering::Relaxed);
        let Some(record) = response.record else {
            self.metrics
                .row_fetches_failed
                .fetch_add(1, Ordering::Relaxed);
            return FetchOutcome::Unavailable;
        };
        let stored = StoredRow {
            record: Arc::new(record),
        };
        match self.check_row(&manifest, key.1, &stored).await {
            Ok(ext) => {
                // Keep the extension computed by the check for serving samples.
                self.store.put_extended(key, ext);
                self.store.insert(key, stored);
                self.metrics.rows_stored.fetch_add(1, Ordering::Relaxed);
                FetchOutcome::Stored
            }
            Err(error) => {
                warn!(?error, data_index = %key.0, row = key.1.0, "row rejected");
                self.metrics.rows_rejected.fetch_add(1, Ordering::Relaxed);
                if error == RowCheckError::Inconsistent {
                    self.prove_inconsistent(&manifest, key, &stored.record)
                        .await;
                }
                FetchOutcome::Rejected
            }
        }
    }

    /// Fetch a row this node accepted from the peer that offered it (push or replication),
    /// trying again with back-off after a request that failed on the network: an offerer
    /// serving the row to several custodians at once drops requests beyond its queue (the
    /// networking crate's request handler queues 50), and this node declines other offers of
    /// the row while it holds it in flight, so giving up after one failed request would leave
    /// the row short of a custodian. Returns whether the row was stored.
    async fn fetch_offered_row(&self, from: PeerId, key: RowKey) -> bool {
        for attempt in 0..OFFER_ATTEMPTS {
            if attempt > 0 {
                tokio::time::sleep(retry_backoff(attempt)).await;
            }
            match self.fetch_row(from, key).await {
                FetchOutcome::Stored => return true,
                FetchOutcome::NetworkError => {}
                FetchOutcome::Unavailable | FetchOutcome::Rejected => return false,
            }
        }
        false
    }

    /// A custodian's check of a row (AIP-7 Section 5, AIP-6 Section 5.1a): the record extended
    /// by the row code, its tree's root compared with the manifest's root for the row, and both
    /// random combinations. Returns the record's tree, kept for serving samples.
    pub async fn check_row(
        &self,
        manifest: &Arc<CheckedManifest>,
        row: RowIndex,
        stored: &StoredRow,
    ) -> Result<Arc<RecordTree>, RowCheckError> {
        if stored.record.len() != RECORD_BYTES {
            return Err(RowCheckError::Length);
        }
        let setup = Arc::clone(&self.setup);
        let manifest = Arc::clone(manifest);
        let stored = stored.clone();
        let _permit = self.config.cpu.acquire().await.expect("never closed");
        let start = Instant::now();
        let result = tokio::task::spawn_blocking(move || {
            let record = record_of(&stored.record).ok_or(RowCheckError::Length)?;
            check_record(&setup.erasure_coding, &manifest, usize::from(row.0), record)
                .map(Arc::new)
                .map_err(RowCheckError::from)
        })
        .await
        .expect("row check does not panic");
        self.metrics
            .row_check_micros
            .fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
        result
    }

    /// Offer rows of a segment to a peer; returns the rows it accepted.
    pub async fn offer_rows(
        &self,
        to: PeerId,
        data_index: DataIndex,
        rows: Vec<u8>,
    ) -> Option<Vec<u8>> {
        self.metrics.row_offers_sent.fetch_add(1, Ordering::Relaxed);
        let request = DasRowOfferRequest {
            data_index: data_index.0,
            rows,
        };
        match tokio::time::timeout(
            self.config.offer_timeout,
            self.node()
                .send_generic_request(to, self.custody.addresses(&to), request),
        )
        .await
        {
            Ok(Ok(response)) => Some(response.accepted),
            Ok(Err(error)) => {
                debug!(%error, %to, "row offer failed");
                None
            }
            Err(_) => None,
        }
    }

    /// Rows of a segment this node custodies this era but does not hold.
    pub fn missing_custody_rows(&self, data_index: DataIndex) -> Vec<RowIndex> {
        (0..=u8::MAX)
            .map(RowIndex)
            .filter(|&row| {
                self.custody.is_custodian(data_index, row)
                    && !self.store.contains(&(data_index, row))
            })
            .collect()
    }

    /// Pull the rows of a pending segment that this node custodies this era but does not hold
    /// (PoC-4 step 3: handover at an era change, a node that joined or moved into the `r_c`
    /// closest, repair). Sources, in order: the row's custodians of the previous era during the
    /// handover overlap (they hold it), its other custodians this era, then reconstructors. The
    /// writer is not asked. Each row is checked as on the push. Retries in rounds with back-off
    /// until `deadline`, with one re-lookup of the custodians after the first failed round.
    pub async fn ensure_custody(
        self: &Arc<Self>,
        data_index: DataIndex,
        deadline: Instant,
    ) -> PullReport {
        let custodied = (0..=u8::MAX)
            .filter(|&r| self.custody.is_custodian(data_index, RowIndex(r)))
            .count();
        let missing = self.missing_custody_rows(data_index);
        let mut report = self
            .pull_rows(data_index, missing, deadline, self.config.pull_parallel)
            .await;
        report.custodied = custodied;
        report
    }

    /// Pull rows of a pending segment from their custodians (previous era first during the
    /// overlap), then reconstructors, `parallel` rows at a time, until `deadline`; see
    /// [`DasNode::ensure_custody`]. Rows are tried in passes: a pass tries each row still missing
    /// once at each of its sources, and the rows it did not get wait for the next pass (back-off
    /// between passes, the custodians looked up again before the second). A row that no source
    /// serves (as a row the writer withheld) thus holds one of the `parallel` slots for one
    /// pass, not until `deadline`. No pass, lookup or fetch starts after `deadline`, and lookups
    /// in progress are cut off at it; a fetch in progress finishes (it has its own timeout).
    pub async fn pull_rows(
        self: &Arc<Self>,
        data_index: DataIndex,
        missing: Vec<RowIndex>,
        deadline: Instant,
        parallel: usize,
    ) -> PullReport {
        let start = Instant::now();
        let mut report = PullReport {
            missing: missing.len(),
            ..PullReport::default()
        };
        if missing.is_empty() || self.feed.get(data_index).is_none() {
            report.failed = missing.len();
            return report;
        }
        let mut left = missing;
        let mut round = 0u32;
        while !left.is_empty() && Instant::now() < deadline {
            if round > 0 {
                let backoff = Duration::from_secs(1) * 2u32.pow((round - 1).min(4));
                tokio::time::sleep(backoff.min(deadline.saturating_duration_since(Instant::now())))
                    .await;
                if Instant::now() >= deadline {
                    break;
                }
            }
            let outcomes: Vec<(RowIndex, PullOutcome)> = futures::stream::iter(left)
                .map(|row| {
                    let das = Arc::clone(self);
                    async move {
                        let outcome = das
                            .pull_row((data_index, row), round, deadline, start)
                            .await;
                        (row, outcome)
                    }
                })
                .buffer_unordered(parallel.max(1))
                .collect()
                .await;
            left = Vec::new();
            for (row, outcome) in outcomes {
                match outcome {
                    PullOutcome::Pulled { previous_era, at } => {
                        report.pulled += 1;
                        report.from_previous_era += usize::from(previous_era);
                        report.row_times.push(at);
                    }
                    PullOutcome::Arrived => report.arrived += 1,
                    PullOutcome::Failed => left.push(row),
                }
            }
            round += 1;
        }
        report.failed = left.len();
        report.elapsed = start.elapsed();
        report
    }

    /// One pass of [`DasNode::pull_rows`] for one row: wait while it is being fetched after an
    /// offer, else ask its sources in turn, until one serves it or `deadline`.
    async fn pull_row(
        &self,
        key: RowKey,
        round: u32,
        deadline: Instant,
        start: Instant,
    ) -> PullOutcome {
        // A row being fetched after an offer: wait for it.
        loop {
            if self.store.contains(&key) {
                return PullOutcome::Arrived;
            }
            if Instant::now() >= deadline {
                return PullOutcome::Failed;
            }
            if self.in_flight.lock().insert(key) {
                break;
            }
            tokio::time::sleep(
                Duration::from_millis(200).min(deadline.saturating_duration_since(Instant::now())),
            )
            .await;
        }
        let outcome = self
            .pull_row_from_sources(key, round, deadline, start)
            .await;
        self.in_flight.lock().remove(&key);
        outcome
    }

    /// Lookups end at `deadline`, and no fetch starts after it; a fetch in progress is not cut
    /// off (it has its own timeout): under CPU load most of a fetch is the row check, and cutting
    /// it off would throw that work away (a pass could then end with no row at all).
    async fn pull_row_from_sources(
        &self,
        key: RowKey,
        round: u32,
        deadline: Instant,
        start: Instant,
    ) -> PullOutcome {
        let me = self.id();
        let left = || deadline.saturating_duration_since(Instant::now());
        if round == 1 {
            // Look the custodians up again once (lookups can miss custodians).
            self.custody.forget(&self.custody.key(key.0, key.1));
            if let Some(previous) = self.custody.previous_key(key.0, key.1) {
                self.custody.forget(&previous);
            }
        }
        let previous: Vec<PeerId> =
            tokio::time::timeout(left(), self.custody.previous_custodians(key.0, key.1))
                .await
                .ok()
                .flatten()
                .map(|p| p.iter().copied().filter(|&p| p != me).collect())
                .unwrap_or_default();
        let current = tokio::time::timeout(
            left(),
            self.custody.custodians(self.custody.key(key.0, key.1)),
        )
        .await
        .unwrap_or_default();
        let mut candidates: Vec<(PeerId, bool)> = previous.iter().map(|&p| (p, true)).collect();
        for &p in current.iter().chain(self.reconstructors_for(key.0).iter()) {
            if p != me && !candidates.iter().any(|(c, _)| *c == p) {
                candidates.push((p, false));
            }
        }
        for (peer, from_previous) in candidates {
            if Instant::now() >= deadline {
                break;
            }
            if self.fetch_row(peer, key).await == FetchOutcome::Stored {
                self.metrics.custody_pulled.fetch_add(1, Ordering::Relaxed);
                if from_previous {
                    self.metrics
                        .custody_pulled_prev_era
                        .fetch_add(1, Ordering::Relaxed);
                }
                return PullOutcome::Pulled {
                    previous_era: from_previous,
                    at: start.elapsed(),
                };
            }
        }
        PullOutcome::Failed
    }

    /// After the handover overlap: drop the rows this node no longer custodies (a
    /// reconstructor keeps everything). Returns the rows dropped.
    pub fn prune(&self) -> usize {
        if self.is_reconstructor() || !self.custody.overlap_ended() {
            return 0;
        }
        let mut dropped = 0;
        for key in self.store.keys() {
            let pending = self.feed.get(key.0).is_some();
            if !pending || !self.custody.is_custodian(key.0, key.1) {
                self.store.remove(&key);
                dropped += 1;
            }
        }
        self.metrics
            .rows_pruned
            .fetch_add(dropped as u64, Ordering::Relaxed);
        dropped
    }

    /// Replication among custodians: offer a newly stored row to the other custodians of its
    /// topic that this node finds by lookup.
    async fn replicate(&self, key: RowKey, source: PeerId) {
        let me = self.id();
        let custodians = self
            .custody
            .custodians(self.custody.key(key.0, key.1))
            .await;
        for &peer in custodians.iter() {
            if peer == me || peer == source {
                continue;
            }
            // An offer that got no answer (dropped by a busy peer, or timed out) is sent again;
            // a declined offer is not.
            for attempt in 0..OFFER_ATTEMPTS {
                if attempt > 0 {
                    tokio::time::sleep(retry_backoff(attempt)).await;
                }
                if self.offer_rows(peer, key.0, vec![key.1.0]).await.is_some() {
                    break;
                }
            }
        }
    }
}

/// Attempts of a custodian's fetch of a row it accepted, and of a replication offer.
const OFFER_ATTEMPTS: u32 = 4;

/// The wait before retry `attempt` (from 1) of an offer or an offered row's fetch: 1 s, 2 s,
/// 4 s, ±20% so that custodians retrying at one busy peer spread out.
fn retry_backoff(attempt: u32) -> Duration {
    use rand::RngExt;
    let base = Duration::from_secs(1) * 2u32.pow((attempt - 1).min(4));
    base.mul_f64(rand::rng().random_range(0.8..1.2))
}

/// How fetching a row from a peer ended ([`DasNode::fetch_row`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FetchOutcome {
    /// Checked and stored
    Stored,
    /// The peer does not have the row, or the segment is not pending or its manifest is bad
    Unavailable,
    /// The request failed or timed out
    NetworkError,
    /// The row failed the custodian's check
    Rejected,
}

enum PullOutcome {
    Pulled { previous_era: bool, at: Duration },
    Arrived,
    Failed,
}
