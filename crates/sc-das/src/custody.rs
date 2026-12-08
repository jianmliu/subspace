//! Custody topics and custodians (AIP-7 Section 5, PoC-4 design Section 5).

use crate::metrics::NodeMetrics;
use crate::segments::EraParams;
use futures::StreamExt;
use parking_lot::{Mutex, RwLock};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use subspace_das::custody::{custody_key, segment_row_key};
use subspace_das::{DataIndex, ROWS, RowIndex};
use subspace_networking::Node;
use subspace_networking::libp2p::kad::{KBucketDistance, KBucketKey};
use subspace_networking::libp2p::{Multiaddr, PeerId};
use subspace_networking::protocols::request_response::handlers::das::das_custody_multihash;
use tokio::sync::Semaphore;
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

/// Counts a task in progress while it lives.
struct InFlight<'a>(&'a AtomicUsize);

impl<'a> InFlight<'a> {
    fn new(counter: &'a AtomicUsize) -> Self {
        counter.fetch_add(1, Ordering::Relaxed);
        Self(counter)
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Clears a flag when dropped.
struct ClearOnDrop<'a>(&'a AtomicBool);

impl Drop for ClearOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// The previous era during the handover overlap after an era change.
#[derive(Debug, Clone)]
struct PreviousEra {
    params: EraParams,
    topics: HashSet<CustodyKey>,
    /// End of the overlap: until then, custodians of the previous era keep and serve its rows,
    /// and samplers and new custodians may ask them.
    until: Instant,
}

/// A node's view of custody: which topics it custodies this era (from its own routing table),
/// and who custodies a topic (by lookup, cached per era). After an era change it also keeps the
/// previous era's parameters and topics for the handover overlap.
pub struct CustodyManager {
    node: OnceLock<Node>,
    r_c: usize,
    mode: RwLock<LookupMode>,
    params: RwLock<EraParams>,
    assigned: RwLock<bool>,
    my_topics: RwLock<HashSet<CustodyKey>>,
    lookups: Mutex<HashMap<CustodyKey, Arc<Vec<PeerId>>>>,
    previous: RwLock<Option<PreviousEra>>,
    overlap: RwLock<Duration>,
    metrics: Arc<NodeMetrics>,
    lookups_in_flight: AtomicUsize,
    /// Bounds the bulk lookups of a node (all topics at an era change, refreshes), whatever the
    /// number of callers, so that they never hold more than this many of the node's outgoing
    /// request permits: the rest stay free for sample requests.
    background: Semaphore,
    refreshing: AtomicBool,
    /// Addresses of peers learned by lookups, latest first-hand
    addresses: Mutex<HashMap<PeerId, Vec<Multiaddr>>>,
    /// Cached sets a peer was evicted from, to be looked up again when next used
    stale: Mutex<HashSet<CustodyKey>>,
}

impl CustodyManager {
    /// A manager with `r_c` custodians per topic, and at most `background_lookups` bulk lookups
    /// at a time ([`CustodyManager::lookup_all`], [`CustodyManager::refresh_from_lookups`]).
    pub fn new(
        r_c: usize,
        mode: LookupMode,
        metrics: Arc<NodeMetrics>,
        background_lookups: usize,
    ) -> Self {
        Self {
            node: OnceLock::new(),
            r_c,
            mode: RwLock::new(mode),
            params: RwLock::default(),
            assigned: RwLock::new(false),
            my_topics: RwLock::default(),
            lookups: Mutex::default(),
            previous: RwLock::default(),
            overlap: RwLock::new(Duration::from_secs(60)),
            metrics,
            lookups_in_flight: AtomicUsize::new(0),
            background: Semaphore::new(background_lookups.max(1)),
            refreshing: AtomicBool::new(false),
            addresses: Mutex::default(),
            stale: Mutex::default(),
        }
    }

    /// The handover overlap after an era change (see [`CustodyManager::assign`]).
    pub fn set_overlap(&self, overlap: Duration) {
        *self.overlap.write() = overlap;
    }

    /// The previous era's parameters, while its handover overlap lasts.
    pub fn previous_params(&self) -> Option<EraParams> {
        self.previous
            .read()
            .as_ref()
            .filter(|p| Instant::now() < p.until)
            .map(|p| p.params)
    }

    /// Whether the handover overlap of the previous era has ended (or there was none).
    pub fn overlap_ended(&self) -> bool {
        self.previous_params().is_none()
    }

    /// End the overlap now (the harness, once handover is measured), and drop the previous
    /// era's lookups.
    pub fn end_overlap(&self) {
        let previous = self.previous.write().take();
        if let Some(p) = previous {
            let keys: HashSet<CustodyKey> = (0..p.params.strata)
                .flat_map(|t| {
                    (0..ROWS).map(move |r| custody_key(RowIndex(r as u8), t, p.params.era))
                })
                .collect();
            self.lookups.lock().retain(|key, _| !keys.contains(key));
        }
    }

    /// The custody key of a row of a segment in the previous era, during the overlap.
    pub fn previous_key(&self, data_index: DataIndex, row: RowIndex) -> Option<CustodyKey> {
        self.previous_params()
            .map(|p| segment_row_key(data_index, row, p.strata, p.era))
    }

    /// Whether this node custodied a row of a segment in the previous era (during the overlap).
    pub fn was_custodian(&self, data_index: DataIndex, row: RowIndex) -> bool {
        let previous = self.previous.read();
        previous.as_ref().is_some_and(|p| {
            Instant::now() < p.until
                && p.topics.contains(&segment_row_key(
                    data_index,
                    row,
                    p.params.strata,
                    p.params.era,
                ))
        })
    }

    /// The custodians of a row in the previous era (by lookup of the previous era's key, cached
    /// with the other lookups), during the overlap.
    pub async fn previous_custodians(
        &self,
        data_index: DataIndex,
        row: RowIndex,
    ) -> Option<Arc<Vec<PeerId>>> {
        let key = self.previous_key(data_index, row)?;
        Some(self.custodians(key).await)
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
    /// the `r_c` closest peers to it in its own routing table (no network traffic). Returns the
    /// number of topics custodied.
    ///
    /// If `params` is a new era, the current era's parameters and topics become the previous
    /// era's for the handover overlap ([`CustodyManager::set_overlap`]), and lookups cached
    /// before are dropped. If it is the same era, this is a refresh within the era (after
    /// nodes joined or left): topics are recomputed and lookups kept.
    pub async fn assign(&self, params: EraParams) -> usize {
        let new_era = {
            let current = *self.params.read();
            let assigned = *self.assigned.read();
            if assigned && current.era != params.era {
                *self.previous.write() = Some(PreviousEra {
                    params: current,
                    topics: self.my_topics.read().clone(),
                    until: Instant::now() + *self.overlap.read(),
                });
            }
            !assigned || current.era != params.era
        };
        *self.params.write() = params;
        *self.assigned.write() = true;
        if new_era {
            // Keep the previous era's lookups for the overlap (its keys differ: the key
            // includes the era).
            let keep: HashSet<CustodyKey> = self
                .previous_params()
                .map(|p| {
                    (0..p.strata)
                        .flat_map(|t| {
                            (0..ROWS).map(move |r| custody_key(RowIndex(r as u8), t, p.era))
                        })
                        .collect()
                })
                .unwrap_or_default();
            self.lookups.lock().retain(|key, _| keep.contains(key));
        }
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

    /// A refresh within the era from lookups (churn): look up all topics again and add those
    /// whose `r_c` closest found by lookup include this node. A node's routing table keeps peers
    /// that left (Kademlia removes them only after failed dials), while a lookup returns only
    /// peers that answered, so after departures a node learns from lookups that it moved into
    /// the `r_c` closest. Returns the topics added.
    ///
    /// A node runs one refresh at a time: a call while another is in progress returns `None`
    /// at once. (Overlapping refreshes, started on a timer while earlier ones were still slow,
    /// held all of a node's request permits and starved its sample requests: PoC-4 step 3b.)
    pub async fn refresh_from_lookups(&self, parallel: usize) -> Option<usize> {
        if self.refreshing.swap(true, Ordering::AcqRel) {
            self.metrics
                .refreshes_skipped
                .fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let _refreshing = ClearOnDrop(&self.refreshing);
        let p = self.params();
        let keys: Vec<CustodyKey> = (0..p.strata)
            .flat_map(|t| (0..ROWS).map(move |r| custody_key(RowIndex(r as u8), t, p.era)))
            .collect();
        // Each fresh result replaces the cached one as it arrives; the cache is never emptied
        // first, so samplers and pulls keep using the previous lookups meanwhile instead of
        // waiting for lookups of their own (PoC-4 step 3b).
        let found: Vec<(CustodyKey, Arc<Vec<PeerId>>)> = futures::stream::iter(keys)
            .map(|key| async move {
                let _permit = self.background.acquire().await.expect("never closed");
                let (found, cache) = self.lookup(key).await;
                if cache {
                    self.lookups.lock().insert(key, Arc::clone(&found));
                }
                (key, found)
            })
            .buffer_unordered(parallel.max(1))
            .collect()
            .await;
        let me = self.node().id();
        let mut topics = self.my_topics.write();
        let mut added = 0;
        for (key, found) in found {
            if found.contains(&me) && topics.insert(key) {
                added += 1;
            }
        }
        Some(added)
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
    /// the era. A cached set that lost a peer to [`CustodyManager::evict`] is looked up again
    /// here (the sampler instead takes the mark first and looks it up in the background); if
    /// that lookup finds no peer, the cached set is returned and stays marked.
    pub async fn custodians(&self, key: CustodyKey) -> Arc<Vec<PeerId>> {
        let stale = self.take_stale(&key);
        let cached = self.lookups.lock().get(&key).cloned();
        if let Some(found) = &cached
            && !stale
        {
            return Arc::clone(found);
        }
        let (found, cache) = self.lookup(key).await;
        if cache {
            self.lookups.lock().insert(key, Arc::clone(&found));
            if stale {
                self.metrics.stale_relookups.fetch_add(1, Ordering::Relaxed);
            }
        } else if let Some(cached) = cached {
            self.stale.lock().insert(key);
            return cached;
        }
        found
    }

    /// Look up the custodians of a topic, closest first, without the cache; returns them and
    /// whether the result may be cached.
    async fn lookup(&self, key: CustodyKey) -> (Arc<Vec<PeerId>>, bool) {
        let start = Instant::now();
        let mode = self.mode.read().clone();
        let node = self.node();
        // A DHT lookup that found no peer (it failed or timed out, as under load) is not
        // cached: a set holding only this node would make a sampler give up on the row at once.
        let mut cache = true;
        let found = match mode {
            LookupMode::KnownPeers(peers) => closest(&key, peers.iter().copied(), self.r_c),
            LookupMode::Dht => {
                let _in_flight = InFlight::new(&self.lookups_in_flight);
                let mut peers = vec![node.id()];
                match node
                    .get_closest_peers_with_addresses(das_custody_multihash(&key))
                    .await
                {
                    Ok(stream) => {
                        let collect = stream.collect::<Vec<_>>();
                        match tokio::time::timeout(Duration::from_secs(20), collect).await {
                            Ok(found) => {
                                // Keep the addresses the query learned: a custodian found by
                                // lookup need not be in this node's routing table, and without
                                // them it cannot be dialled once the query has ended (PoC-4
                                // step 3b).
                                let mut addresses = self.addresses.lock();
                                for (peer, addrs) in found {
                                    if !addrs.is_empty() {
                                        addresses.insert(peer, addrs);
                                    }
                                    peers.push(peer);
                                }
                            }
                            Err(_) => debug!("custodian lookup timed out"),
                        }
                    }
                    Err(error) => debug!(%error, "custodian lookup failed"),
                }
                if peers.len() == 1 {
                    cache = false;
                    self.metrics.lookups_empty.fetch_add(1, Ordering::Relaxed);
                }
                closest(&key, peers, self.r_c)
            }
        };
        self.metrics.lookups.fetch_add(1, Ordering::Relaxed);
        self.metrics
            .lookup_micros
            .fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
        (Arc::new(found), cache)
    }

    /// The addresses a lookup returned for `peer` (empty if none did), to dial it with a
    /// request when it is not in this node's routing table.
    pub fn addresses(&self, peer: &PeerId) -> Vec<Multiaddr> {
        self.addresses.lock().get(peer).cloned().unwrap_or_default()
    }

    /// Remember addresses of a peer that lookups do not find (a reconstructor, which is a
    /// Kademlia client), to dial it with requests.
    pub fn remember_addresses(&self, peer: PeerId, addresses: Vec<Multiaddr>) {
        self.addresses.lock().insert(peer, addresses);
    }

    /// DHT lookups of this node in progress.
    pub fn lookups_in_flight(&self) -> usize {
        self.lookups_in_flight.load(Ordering::Relaxed)
    }

    /// Look up the custodians of all `256 · S_e` topics of the era (as a node does once per era,
    /// AIP-7 Section 5), with `parallel` lookups at a time, within the node's budget of bulk
    /// lookups.
    pub async fn lookup_all(&self, parallel: usize) {
        let p = self.params();
        let keys: Vec<CustodyKey> = (0..p.strata)
            .flat_map(|t| (0..ROWS).map(move |r| custody_key(RowIndex(r as u8), t, p.era)))
            .collect();
        futures::stream::iter(keys)
            .map(|key| async move {
                let _permit = self.background.acquire().await.expect("never closed");
                self.custodians(key).await
            })
            .buffer_unordered(parallel.max(1))
            .collect::<Vec<_>>()
            .await;
    }

    /// Remove a peer from every cached custodian set (a request could not dial it: it left).
    /// The sets it was in are marked stale and looked up again when next used
    /// ([`CustodyManager::take_stale`]). Returns the number of sets it was removed from.
    pub fn evict(&self, peer: &PeerId) -> usize {
        let mut affected = Vec::new();
        {
            let mut lookups = self.lookups.lock();
            for (key, set) in lookups.iter_mut() {
                if set.contains(peer) {
                    *set = Arc::new(set.iter().copied().filter(|p| p != peer).collect());
                    affected.push(*key);
                }
            }
        }
        if !affected.is_empty() {
            self.addresses.lock().remove(peer);
            self.metrics
                .custodians_evicted
                .fetch_add(affected.len() as u64, Ordering::Relaxed);
        }
        let n = affected.len();
        self.stale.lock().extend(affected);
        n
    }

    /// Whether a cached set lost a peer to [`CustodyManager::evict`] since it was looked up; the
    /// mark is cleared (the caller looks it up again).
    pub fn take_stale(&self, key: &CustodyKey) -> bool {
        self.stale.lock().remove(key)
    }

    /// Look a topic up again in the background budget and replace the cached set (after an
    /// eviction).
    pub async fn relookup(&self, key: CustodyKey) {
        let _permit = self.background.acquire().await.expect("never closed");
        let (found, cache) = self.lookup(key).await;
        if cache {
            self.lookups.lock().insert(key, found);
        }
        self.metrics.stale_relookups.fetch_add(1, Ordering::Relaxed);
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

    /// The cached lookup of one key, if any.
    pub fn cached_lookup(&self, key: &CustodyKey) -> Option<Arc<Vec<PeerId>>> {
        self.lookups.lock().get(key).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evict_removes_a_peer_from_cached_sets_and_marks_them_stale() {
        let peers: Vec<PeerId> = (0..6).map(|_| PeerId::random()).collect();
        let custody = CustodyManager::new(
            4,
            LookupMode::KnownPeers(Arc::new(peers.clone())),
            Arc::new(NodeMetrics::default()),
            4,
        );
        let (a, b) = ([1u8; 32], [2u8; 32]);
        custody.set_cached_lookup(a, peers[..4].to_vec());
        custody.set_cached_lookup(b, peers[2..6].to_vec());
        custody.remember_addresses(peers[0], vec!["/ip4/127.0.0.1/tcp/1".parse().unwrap()]);
        assert_eq!(custody.evict(&peers[0]), 1);
        let cached = custody.cached_lookups();
        assert_eq!(*cached[&a], peers[1..4].to_vec());
        assert_eq!(*cached[&b], peers[2..6].to_vec());
        assert!(custody.addresses(&peers[0]).is_empty());
        assert!(custody.take_stale(&a));
        assert!(!custody.take_stale(&a));
        assert!(!custody.take_stale(&b));
        // A peer in both sets.
        assert_eq!(custody.evict(&peers[3]), 2);
        assert!(custody.take_stale(&a) && custody.take_stale(&b));
    }
}
