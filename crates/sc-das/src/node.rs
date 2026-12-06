//! One node's DAS state, its request handlers, and custody intake.

use crate::custody::{CustodyManager, LookupMode};
use crate::metrics::NodeMetrics;
use crate::segments::{ManifestCache, PendingFeed};
use crate::store::{CustodyStore, RowKey, StoredRow};
use parity_scale_codec::Encode;
use parking_lot::{Mutex, RwLock};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use subspace_das::grid::{CELL_BYTES, RECORD_SCALARS};
use subspace_das::proof_set::{PROOF_BYTES, PROOF_SET_BYTES, ProofSet, verify_proof_set};
use subspace_das::row::{ExtendedRow, Row};
use subspace_das::{CheckedManifest, DasSetup, DataIndex, GroupIndex, RowIndex};
use subspace_networking::Node;
use subspace_networking::libp2p::PeerId;
use subspace_networking::protocols::request_response::handlers::das::{
    DasGroupCells, DasRowOfferRequest, DasRowOfferRequestHandler, DasRowOfferResponse,
    DasRowRequest, DasRowRequestHandler, DasRowResponse, DasSampleRequest, DasSampleRequestHandler,
    DasSampleResponse,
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
    /// Whether a custodian also recomputes the record commitment (a 2^15-point MSM) and
    /// compares it with `C_row`. Redundant with the batched proof-set check, which already
    /// shows that `C_row` opens to the record's extension on every coset; off by default.
    pub check_record_commitment: bool,
    /// Extended rows a server keeps cached (2 MiB each); a custodian keeps the extension
    /// computed by its check of a row
    pub extended_cache_rows: u32,
    /// How a node finds custodians
    pub lookup: LookupMode,
    /// Limits concurrent CPU-heavy jobs (row checks, sample verification, extensions). In a
    /// test network all nodes share one machine, so the harness shares one semaphore.
    pub cpu: Arc<Semaphore>,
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
            check_record_commitment: false,
            extended_cache_rows: 32,
            lookup: LookupMode::Dht,
            cpu: Arc::new(Semaphore::new(
                std::thread::available_parallelism().map_or(1, |n| n.get()),
            )),
        }
    }
}

/// Why a row was rejected by a custodian.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowCheckError {
    /// Record or proof set of the wrong length
    Length,
    /// A chunk is not a canonical scalar, or a proof not a valid point
    Encoding(String),
    /// The record's commitment is not `C_row`
    Commitment,
    /// The batched proof-set check failed
    ProofSet,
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
}

impl DasNode {
    /// A node's DAS state; attach the network node with [`DasNode::set_node`] after
    /// constructing it with [`DasNode::request_handlers`].
    pub fn new(setup: Arc<DasSetup>, config: DasConfig, feed: Arc<PendingFeed>) -> Arc<Self> {
        let metrics = Arc::new(NodeMetrics::default());
        Arc::new(Self {
            store: CustodyStore::new(config.extended_cache_rows),
            manifests: ManifestCache::new(Arc::clone(&setup)),
            custody: CustodyManager::new(
                config.custodians_per_row,
                config.lookup.clone(),
                Arc::clone(&metrics),
            ),
            setup,
            config,
            feed,
            metrics,
            node: OnceLock::new(),
            silent: AtomicBool::new(false),
            in_flight: Mutex::default(),
            reconstructors: RwLock::default(),
        })
    }

    /// The handlers of `/subspace/das-sample/0.1.0`, `/subspace/das-row/0.1.0` and
    /// `/subspace/das-row-offer/0.1.0`, to put in `subspace_networking::Config`'s
    /// `request_response_protocols`, as other protocols are registered.
    pub fn request_handlers(self: &Arc<Self>) -> Vec<Box<dyn RequestHandler>> {
        let sample = Arc::downgrade(self);
        let row = Arc::downgrade(self);
        let offer = Arc::downgrade(self);
        vec![
            DasSampleRequestHandler::create(move |_peer, request: DasSampleRequest| {
                let das = sample.upgrade();
                async move { das?.handle_sample(request).await }
            }),
            DasRowRequestHandler::create(move |_peer, request: DasRowRequest| {
                let das = row.upgrade();
                async move { das?.handle_row(request).await }
            }),
            DasRowOfferRequestHandler::create(move |peer, request: DasRowOfferRequest| {
                let das = offer.upgrade();
                async move { das?.handle_offer(peer, request).await }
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

    /// Nodes asked for samples when all custodians of a row fail.
    pub fn set_reconstructors(&self, peers: Vec<PeerId>) {
        *self.reconstructors.write() = peers;
    }

    pub(crate) fn reconstructors(&self) -> Vec<PeerId> {
        self.reconstructors.read().clone()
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

    /// The extended row, from the cache or by FFT.
    pub(crate) async fn extended_row(&self, key: RowKey) -> Option<Arc<ExtendedRow>> {
        if let Some(ext) = self.store.extended(&key) {
            return Some(ext);
        }
        let stored = self.store.get(&key)?;
        let setup = Arc::clone(&self.setup);
        let _permit = self.config.cpu.acquire().await.ok()?;
        let start = Instant::now();
        let ext = tokio::task::spawn_blocking(move || {
            let chunks = stored.record.as_chunks::<CELL_BYTES>().0;
            Row::from_chunks(&setup, chunks).map(|row| Arc::new(row.extend(&setup)))
        })
        .await
        .ok()?
        .ok()?;
        self.metrics.row_extensions.fetch_add(1, Ordering::Relaxed);
        self.metrics
            .row_extension_micros
            .fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
        self.store.put_extended(key, Arc::clone(&ext));
        Some(ext)
    }

    async fn handle_sample(&self, request: DasSampleRequest) -> Option<DasSampleResponse> {
        if self.is_silent() {
            while self.is_silent() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            return None;
        }
        if request.groups.len() > DasSampleRequest::MAX_GROUPS {
            return None;
        }
        let key = (DataIndex(request.data_index), RowIndex(request.row));
        let stored = self.store.get(&key);
        let ext = match stored {
            Some(_) => self.extended_row(key).await,
            None => None,
        };
        let groups = request
            .groups
            .iter()
            .map(|&g| {
                let group = GroupIndex::new(g)?;
                let (stored, ext) = (stored.as_ref()?, ext.as_ref()?);
                if self.store.is_withheld(&key, group) {
                    return None;
                }
                let at = usize::from(g) * PROOF_BYTES;
                Some(DasGroupCells {
                    cells: ext.group_cell_bytes(group),
                    proof: stored.proof_set[at..at + PROOF_BYTES]
                        .try_into()
                        .expect("proof set has the right length"),
                })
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

    async fn handle_row(&self, request: DasRowRequest) -> Option<DasRowResponse> {
        let key = (DataIndex(request.data_index), RowIndex(request.row));
        let response = match self.store.get(&key) {
            Some(stored) => DasRowResponse {
                record: Some(stored.record.as_ref().clone()),
                proof_set: Some(stored.proof_set.as_ref().clone()),
            },
            None => DasRowResponse {
                record: None,
                proof_set: None,
            },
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
            let wanted = self.custody.is_custodian(data_index, RowIndex(r))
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
                if das.fetch_row(peer, key).await {
                    das.replicate(key, peer).await;
                }
                das.in_flight.lock().remove(&key);
            });
        }
        Some(DasRowOfferResponse { accepted })
    }

    /// Fetch a row from a peer, check it, and store it. Returns whether it was stored.
    async fn fetch_row(&self, from: PeerId, key: RowKey) -> bool {
        let Some(segment) = self.feed.get(key.0) else {
            return false;
        };
        let manifest = match self.manifests.get(&segment).await {
            Ok((m, _)) => m,
            Err(error) => {
                warn!(?error, data_index = %key.0, "manifest check failed");
                return false;
            }
        };
        self.metrics.row_fetches.fetch_add(1, Ordering::Relaxed);
        let request = DasRowRequest {
            data_index: key.0.0,
            row: key.1.0,
        };
        let response = match tokio::time::timeout(
            self.config.fetch_timeout,
            self.node().send_generic_request(from, Vec::new(), request),
        )
        .await
        {
            Ok(Ok(response)) => response,
            Ok(Err(error)) => {
                debug!(%error, %from, "row fetch failed");
                self.metrics
                    .row_fetches_failed
                    .fetch_add(1, Ordering::Relaxed);
                return false;
            }
            Err(_) => {
                debug!(%from, "row fetch timed out");
                self.metrics
                    .row_fetches_failed
                    .fetch_add(1, Ordering::Relaxed);
                return false;
            }
        };
        self.metrics
            .row_bytes_received
            .fetch_add(response.encoded_size() as u64, Ordering::Relaxed);
        let (Some(record), Some(proof_set)) = (response.record, response.proof_set) else {
            self.metrics
                .row_fetches_failed
                .fetch_add(1, Ordering::Relaxed);
            return false;
        };
        let stored = StoredRow {
            record: Arc::new(record),
            proof_set: Arc::new(proof_set),
        };
        match self.check_row(&manifest, key.1, &stored).await {
            Ok(ext) => {
                // Keep the extension computed by the check for serving samples.
                self.store.put_extended(key, ext);
                self.store.insert(key, stored);
                self.metrics.rows_stored.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(error) => {
                warn!(?error, data_index = %key.0, row = key.1.0, "row rejected");
                self.metrics.rows_rejected.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }

    /// A custodian's check of a row (AIP-7 Section 5): the record extended by FFT, the proof
    /// set decoded strictly, and all 4,096 multi-proofs checked against `C_row` from the checked
    /// manifest with one random linear combination. The batched check also binds the record to
    /// `C_row`: it shows that `C_row` opens to the record's extension on all 2^16 points, and
    /// `C_row` has degree < 2^15, so the record is the committed polynomial. Optionally the
    /// record commitment is recomputed as well ([`DasConfig::check_record_commitment`]).
    pub async fn check_row(
        &self,
        manifest: &Arc<CheckedManifest>,
        row: RowIndex,
        stored: &StoredRow,
    ) -> Result<Arc<ExtendedRow>, RowCheckError> {
        if stored.record.len() != RECORD_BYTES || stored.proof_set.len() != PROOF_SET_BYTES {
            return Err(RowCheckError::Length);
        }
        let setup = Arc::clone(&self.setup);
        let manifest = Arc::clone(manifest);
        let stored = stored.clone();
        let full = self.config.check_record_commitment;
        let _permit = self.config.cpu.acquire().await.expect("never closed");
        let start = Instant::now();
        let result = tokio::task::spawn_blocking(move || {
            let chunks = stored.record.as_chunks::<CELL_BYTES>().0;
            let poly = Row::from_chunks(&setup, chunks).map_err(RowCheckError::Encoding)?;
            let commitment = manifest.row_commitment(row);
            if full && !poly.has_commitment(&setup, commitment) {
                return Err(RowCheckError::Commitment);
            }
            let ext = poly.extend(&setup);
            let proofs =
                ProofSet::from_bytes(&stored.proof_set).map_err(RowCheckError::Encoding)?;
            if !verify_proof_set(&setup, commitment, &ext, &proofs) {
                return Err(RowCheckError::ProofSet);
            }
            Ok(Arc::new(ext))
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
            self.node().send_generic_request(to, Vec::new(), request),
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
            self.offer_rows(peer, key.0, vec![key.1.0]).await;
        }
    }
}
