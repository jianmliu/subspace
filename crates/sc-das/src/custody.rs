//! Custody topics and custodians (AIP-7 Section 5, PoC-4 design Section 5).

use crate::metrics::NodeMetrics;
use crate::segments::EraParams;
use futures::StreamExt;
use parking_lot::{Mutex, RwLock};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use subspace_das::custody::{custody_key, segment_row_key};
use subspace_das::{DataIndex, ROWS, RowIndex};
use subspace_networking::Node;
use subspace_networking::libp2p::PeerId;
use subspace_networking::libp2p::kad::{KBucketDistance, KBucketKey};
use subspace_networking::protocols::request_response::handlers::das::das_custody_multihash;
use tracing::debug;

/// A custody key (`subspace-das`'s `custody_key`).
pub type CustodyKey = [u8; 32];

/// How a node finds the custodians of a topic.
#[derive(Debug, Clone)]
pub enum LookupMode {
    /// Kademlia `get_closest_peers(key)` on the DSN, as AIP-7 specifies.
    Dht,
    /// The `r_c` closest of a known peer set: a simplification for test networks, also the
    /// ground truth against which lookups are compared.
    KnownPeers(Arc<Vec<PeerId>>),
}

/// XOR distance of a peer to a custody key, in the DSN's metric (as for piece-cache keys).
pub fn distance(key: &CustodyKey, peer: &PeerId) -> KBucketDistance {
    KBucketKey::from(das_custody_multihash(key)).distance(&KBucketKey::from(*peer))
}

/// The `r_c` closest of `peers` to `key`, closest first.
pub fn closest(
    key: &CustodyKey,
    peers: impl IntoIterator<Item = PeerId>,
    r_c: usize,
) -> Vec<PeerId> {
    let mut peers: Vec<(KBucketDistance, PeerId)> = peers
        .into_iter()
        .collect::<HashSet<_>>()
        .into_iter()
        .map(|p| (distance(key, &p), p))
        .collect();
    peers.sort();
    peers.into_iter().take(r_c).map(|(_, p)| p).collect()
}

/// A node's view of custody: which topics it custodies this era (from its own routing table),
/// and who custodies a topic (by lookup, cached per era).
pub struct CustodyManager {
    node: OnceLock<Node>,
    r_c: usize,
    mode: RwLock<LookupMode>,
    params: RwLock<EraParams>,
    my_topics: RwLock<HashSet<CustodyKey>>,
    lookups: Mutex<HashMap<CustodyKey, Arc<Vec<PeerId>>>>,
    metrics: Arc<NodeMetrics>,
}

impl CustodyManager {
    /// A manager with `r_c` custodians per topic.
    pub fn new(r_c: usize, mode: LookupMode, metrics: Arc<NodeMetrics>) -> Self {
        Self {
            node: OnceLock::new(),
            r_c,
            mode: RwLock::new(mode),
            params: RwLock::default(),
            my_topics: RwLock::default(),
            lookups: Mutex::default(),
            metrics,
        }
    }

    /// Attach the network node (after construction).
    pub fn set_node(&self, node: Node) {
        let _ = self.node.set(node);
    }

    fn node(&self) -> &Node {
        self.node.get().expect("node is set after construction")
    }

    /// Change the lookup mode (drops cached lookups).
    pub fn set_mode(&self, mode: LookupMode) {
        *self.mode.write() = mode;
        self.lookups.lock().clear();
    }

    /// `r_c`.
    pub fn r_c(&self) -> usize {
        self.r_c
    }

    /// Current era parameters.
    pub fn params(&self) -> EraParams {
        *self.params.read()
    }

    /// The custody key of a row of a segment this era.
    pub fn key(&self, data_index: DataIndex, row: RowIndex) -> CustodyKey {
        let p = self.params();
        segment_row_key(data_index, row, p.strata, p.era)
    }

    /// Set the era parameters without computing custody (for nodes that custody nothing, such
    /// as the writer). Drops cached lookups.
    pub fn set_params(&self, params: EraParams) {
        *self.params.write() = params;
        self.lookups.lock().clear();
        self.my_topics.write().clear();
    }

    /// At an era change: compute the `256 · S_e` keys and, for each, whether this node is among
    /// the `r_c` closest peers to it in its own routing table (no network traffic). Drops the
    /// lookups cached for the previous era. Returns the number of topics custodied.
    pub async fn assign(&self, params: EraParams) -> usize {
        *self.params.write() = params;
        self.lookups.lock().clear();
        let node = self.node();
        let me = node.id();
        let mut topics = HashSet::new();
        for t in 0..params.strata {
            for r in 0..ROWS {
                let key = custody_key(RowIndex(r as u8), t, params.era);
                let local = node
                    .get_closest_local_peers(das_custody_multihash(&key), None)
                    .await
                    .unwrap_or_default();
                let own = distance(&key, &me);
                let closer = local
                    .iter()
                    .filter(|(p, _)| *p != me && distance(&key, p) < own)
                    .count();
                if closer < self.r_c {
                    topics.insert(key);
                }
            }
        }
        let n = topics.len();
        *self.my_topics.write() = topics;
        n
    }

    /// Whether this node custodies a row of a segment this era.
    pub fn is_custodian(&self, data_index: DataIndex, row: RowIndex) -> bool {
        self.my_topics.read().contains(&self.key(data_index, row))
    }

    /// This node's topics this era.
    pub fn topics(&self) -> HashSet<CustodyKey> {
        self.my_topics.read().clone()
    }

    /// The custodians of a topic, closest first (may include this node), by a lookup cached for
    /// the era.
    pub async fn custodians(&self, key: CustodyKey) -> Arc<Vec<PeerId>> {
        if let Some(found) = self.lookups.lock().get(&key) {
            return Arc::clone(found);
        }
        let start = Instant::now();
        let mode = self.mode.read().clone();
        let node = self.node();
        let found = match mode {
            LookupMode::KnownPeers(peers) => closest(&key, peers.iter().copied(), self.r_c),
            LookupMode::Dht => {
                let mut peers = vec![node.id()];
                match node.get_closest_peers(das_custody_multihash(&key)).await {
                    Ok(stream) => {
                        let collect = stream.collect::<Vec<_>>();
                        match tokio::time::timeout(Duration::from_secs(20), collect).await {
                            Ok(found) => peers.extend(found),
                            Err(_) => debug!("custodian lookup timed out"),
                        }
                    }
                    Err(error) => debug!(%error, "custodian lookup failed"),
                }
                closest(&key, peers, self.r_c)
            }
        };
        self.metrics.lookups.fetch_add(1, Ordering::Relaxed);
        self.metrics
            .lookup_micros
            .fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
        let found = Arc::new(found);
        self.lookups.lock().insert(key, Arc::clone(&found));
        found
    }

    /// Look up the custodians of all `256 · S_e` topics of the era (as a node does once per era,
    /// AIP-7 Section 5), with `parallel` lookups at a time.
    pub async fn lookup_all(&self, parallel: usize) {
        let p = self.params();
        let keys: Vec<CustodyKey> = (0..p.strata)
            .flat_map(|t| (0..ROWS).map(move |r| custody_key(RowIndex(r as u8), t, p.era)))
            .collect();
        futures::stream::iter(keys)
            .map(|key| self.custodians(key))
            .buffer_unordered(parallel.max(1))
            .collect::<Vec<_>>()
            .await;
    }

    /// Drop a cached lookup (a sampler whose custodians all failed looks them up again).
    pub fn forget(&self, key: &CustodyKey) {
        self.lookups.lock().remove(key);
    }

    /// Replace a cached lookup (tests: a lookup that missed the custodians).
    pub fn set_cached_lookup(&self, key: CustodyKey, peers: Vec<PeerId>) {
        self.lookups.lock().insert(key, Arc::new(peers));
    }

    /// Lookups cached this era (for measuring agreement).
    pub fn cached_lookups(&self) -> HashMap<CustodyKey, Arc<Vec<PeerId>>> {
        self.lookups.lock().clone()
    }
}
