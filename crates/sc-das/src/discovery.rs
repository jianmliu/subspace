//! How samplers find reconstructors (PoC-4 step 5).
//!
//! Reconstructors are Kademlia clients: DHT lookups never return them, so a sampler cannot find
//! one by lookup, and cannot dial one without its addresses. Each era, for each stratum it
//! covers, a reconstructor **announces** itself to a small registry kept by the `r_c` DHT
//! servers closest to a well-known key, [`reconstructors_key`]`(era, stratum)` =
//! `blake3("aip7-reconstructors" ‖ era ‖ stratum)`, placed in the XOR metric as custody keys are.
//! It finds those servers with an ordinary lookup (cached per era, like custodian lookups) and
//! sends them `/subspace/das-reconstructors/0.1.0` with its addresses; it re-announces every
//! [`DiscoveryPolicy::announce_interval`], and a registry node drops an entry after
//! [`DiscoveryPolicy::registry_ttl`] without a re-announcement.
//!
//! A sampler **looks up** the same key and asks the registry nodes for the reconstructors they
//! know; it keeps the union of the answers with their addresses, and dials reconstructors with
//! them (as it dials custodians with the addresses its lookups return). It asks at the start of
//! an era; once it knows some, it asks again after as long as it has known them (at least
//! [`DiscoveryPolicy::empty_requery`], 10 s, so the waits about double), up to
//! [`DiscoveryPolicy::query_interval`] (120 s); and every 10 s while it knows none. Reconstructors ask too, to know each
//! other for the rendezvous split of re-seeding.
//!
//! This is a provider-record scheme on the application layer: the DSN's Kademlia keeps no records
//! (`DummyRecordStore`), so a registry node keeps entries in memory, at most
//! [`DiscoveryPolicy::registry_cap`] per era and stratum.
//!
//! **Admission** (PoC-4 step 6). Without it anyone can announce itself, and a flood of
//! announcements pushes honest entries out (the oldest is dropped). With a set of eligible farmer
//! keys ([`DasNode::set_eligible_farmers`]; on chain, the keys that signed a block or vote in the
//! previous era, as for `n̂_e`), an announcement must carry an eligible key and its signature over
//! (era, stratum, peer ID); a registry node keeps one entry per key and drops unsigned ones, and
//! samplers check the signatures of what registry nodes return, so a registry node cannot inject
//! entries either. An entry is not pushed out by a newcomer while it is re-announced in time: when
//! the cap is full, a new key is refused. A registry node also keeps announcements only for keys
//! it is responsible for (its own lookup of the key returns it among the `r_c` closest).

use crate::node::DasNode;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use subspace_core_primitives::hashes::blake3_hash;
use subspace_das::DataIndex;
use subspace_das::custody::stratum;
use subspace_networking::libp2p::identity::PublicKey;
use subspace_networking::libp2p::{Multiaddr, PeerId};
use subspace_networking::protocols::request_response::handlers::das::{
    DasReconstructorAnnouncement, DasReconstructorsRequest, DasReconstructorsResponse,
    das_reconstructor_announcement_message,
};
use tracing::debug;

/// How reconstructors announce themselves and samplers find them.
#[derive(Debug, Clone)]
pub struct DiscoveryPolicy {
    /// Whether the availability loop announces (at a reconstructor) and looks up reconstructors
    /// through the registry
    pub enabled: bool,
    /// A reconstructor re-announces itself this often
    pub announce_interval: Duration,
    /// A registry node drops an entry not re-announced for this long
    pub registry_ttl: Duration,
    /// A node asks the registry again at most this long after its last query (the wait starts
    /// at `empty_requery` in an era and doubles with each query)
    pub query_interval: Duration,
    /// A node asks again this soon while it knows none, and this soon after its first query
    pub empty_requery: Duration,
    /// Entries a registry node keeps per era and stratum (without admission the oldest
    /// announcement is dropped first; with it a new key is refused while the cap is full)
    pub registry_cap: usize,
    /// A registry node keeps announcements only for registry keys its own lookup places it at
    /// (when it has looked the key up)
    pub responsibility_check: bool,
}

impl Default for DiscoveryPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            announce_interval: Duration::from_secs(60),
            registry_ttl: Duration::from_secs(180),
            query_interval: Duration::from_secs(120),
            empty_requery: Duration::from_secs(10),
            registry_cap: 32,
            responsibility_check: true,
        }
    }
}

/// The registry key of the reconstructors of a stratum in an era.
pub fn reconstructors_key(era: u64, stratum: u64) -> [u8; 32] {
    let mut input = b"aip7-reconstructors".to_vec();
    input.extend_from_slice(&era.to_le_bytes());
    input.extend_from_slice(&stratum.to_le_bytes());
    *blake3_hash(&input)
}

/// A registry node's entry.
#[derive(Debug, Clone)]
pub(crate) struct RegistryEntry {
    peer: PeerId,
    announcement: DasReconstructorAnnouncement,
    announced: Instant,
}

/// Whether an announcement is admissible: without a set of eligible keys, always; with one, it
/// must be signed by an eligible key for this era, stratum and peer.
pub fn admissible(
    eligible: Option<&HashSet<Vec<u8>>>,
    era: u64,
    stratum: u64,
    peer: &PeerId,
    announcement: &DasReconstructorAnnouncement,
) -> bool {
    let Some(eligible) = eligible else {
        return true;
    };
    if !eligible.contains(&announcement.farmer_key) {
        return false;
    }
    let Ok(key) = PublicKey::try_decode_protobuf(&announcement.farmer_key) else {
        return false;
    };
    key.verify(
        &das_reconstructor_announcement_message(era, stratum, &peer.to_bytes()),
        &announcement.signature,
    )
}

/// What a node knows about the reconstructors of one stratum and era.
#[derive(Debug, Clone, Default)]
pub struct Discovered {
    /// Reconstructors found by the last query that got an answer
    pub peers: Vec<PeerId>,
    /// End of the last query
    pub queried_at: Option<Instant>,
    /// A query is running
    pub querying: bool,
    /// When the node first knew at least one reconstructor
    pub first_found: Option<Instant>,
    /// Queries sent
    pub queries: u32,
}

/// Discovery state of a node.
#[derive(Debug, Default)]
pub(crate) struct DiscoveryState {
    /// At a registry node: entries by (era, stratum)
    pub(crate) registry: HashMap<(u64, u64), Vec<RegistryEntry>>,
    /// Reconstructors this node found, by (era, stratum)
    pub(crate) found: HashMap<(u64, u64), Discovered>,
    /// At a reconstructor: last announcement by (era, stratum), and whether one is running
    pub(crate) announced: HashMap<(u64, u64), (Option<Instant>, bool)>,
}

impl DasNode {
    /// The reconstructors this node knows for a segment: those set by
    /// [`DasNode::set_reconstructors`] and those found through the registry for the segment's
    /// stratum this era.
    pub fn reconstructors_for(&self, data_index: DataIndex) -> Vec<PeerId> {
        let mut peers = self.reconstructors();
        let params = self.custody.params();
        let t = stratum(data_index, params.strata);
        if let Some(found) = self.discovery.lock().found.get(&(params.era, t)) {
            for p in &found.peers {
                if !peers.contains(p) {
                    peers.push(*p);
                }
            }
        }
        peers
    }

    /// What this node found through the registry for a stratum this era.
    pub fn discovered(&self, stratum: u64) -> Discovered {
        let era = self.custody.params().era;
        self.discovery
            .lock()
            .found
            .get(&(era, stratum))
            .cloned()
            .unwrap_or_default()
    }

    /// Forget registry entries, found reconstructors and announcements (between measurements).
    pub fn clear_discovery(&self) {
        *self.discovery.lock() = DiscoveryState::default();
    }

    /// Serve `/subspace/das-reconstructors/0.1.0`: record an announcement, and answer with the
    /// live entries for the era and stratum. Only the current era and its neighbours are kept.
    pub(crate) fn handle_reconstructors(
        &self,
        peer: PeerId,
        request: DasReconstructorsRequest,
    ) -> Option<DasReconstructorsResponse> {
        let policy = &self.config.discovery;
        let era = self.custody.params().era;
        if request.era.abs_diff(era) > 1 || self.policy.read().hide_reconstructors {
            return Some(DasReconstructorsResponse {
                reconstructors: Vec::new(),
            });
        }
        let now = Instant::now();
        let key = (request.era, request.stratum);
        let mut state = self.discovery.lock();
        state.registry.retain(|(e, _), _| e.abs_diff(era) <= 1);
        let entries = state.registry.entry(key).or_default();
        entries.retain(|e| now.duration_since(e.announced) < policy.registry_ttl);
        if let Some(mut announcement) = request.announce {
            self.metrics
                .registry_announces
                .fetch_add(1, Ordering::Relaxed);
            announcement
                .addresses
                .truncate(DasReconstructorsRequest::MAX_ADDRESSES);
            let eligible = self.eligible.read().clone();
            let responsible = !policy.responsibility_check
                || peer == self.id()
                || self
                    .custody
                    .cached_lookup(&reconstructors_key(request.era, request.stratum))
                    .is_none_or(|closest| closest.contains(&self.id()));
            let admitted = responsible
                && admissible(
                    eligible.as_deref(),
                    request.era,
                    request.stratum,
                    &peer,
                    &announcement,
                );
            if !admitted {
                self.metrics
                    .registry_refused
                    .fetch_add(1, Ordering::Relaxed);
            } else if let Some(e) = entries.iter_mut().find(|e| {
                e.peer == peer
                    || (eligible.is_some() && e.announcement.farmer_key == announcement.farmer_key)
            }) {
                // One entry per peer, and with admission one per farmer key (the newest peer).
                e.peer = peer;
                e.announcement = announcement;
                e.announced = now;
            } else if eligible.is_some() && entries.len() >= policy.registry_cap.max(1) {
                // Entries re-announced in time are not pushed out by newcomers.
                self.metrics
                    .registry_refused
                    .fetch_add(1, Ordering::Relaxed);
            } else {
                if entries.len() >= policy.registry_cap.max(1) {
                    // Drop the oldest announcement.
                    if let Some(oldest) = entries
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, e)| e.announced)
                        .map(|(i, _)| i)
                    {
                        entries.swap_remove(oldest);
                    }
                }
                entries.push(RegistryEntry {
                    peer,
                    announcement,
                    announced: now,
                });
            }
        } else {
            self.metrics
                .registry_queries
                .fetch_add(1, Ordering::Relaxed);
        }
        Some(DasReconstructorsResponse {
            reconstructors: entries
                .iter()
                .map(|e| (e.peer.to_bytes(), e.announcement.clone()))
                .collect(),
        })
    }

    /// This node's announcement for an era and stratum: its listen addresses, signed by its
    /// farmer key if it has one.
    pub fn announcement(&self, era: u64, stratum: u64) -> DasReconstructorAnnouncement {
        let addresses = self
            .node()
            .listeners()
            .into_iter()
            .take(DasReconstructorsRequest::MAX_ADDRESSES)
            .map(|a| a.to_vec())
            .collect();
        let (farmer_key, signature) = match self.farmer_key.read().as_ref() {
            Some(key) => (
                key.public().encode_protobuf(),
                key.sign(&das_reconstructor_announcement_message(
                    era,
                    stratum,
                    &self.id().to_bytes(),
                ))
                .unwrap_or_default(),
            ),
            None => (Vec::new(), Vec::new()),
        };
        DasReconstructorAnnouncement {
            addresses,
            farmer_key,
            signature,
        }
    }

    /// Announce this node to the registry of a stratum now, whether or not it is a reconstructor
    /// (test harnesses: a node that claims to be one).
    pub async fn announce_now(self: &Arc<Self>, era: u64, stratum: u64) {
        self.registry_exchange(era, stratum, true).await;
    }

    /// The entries a registry node holds for an era and stratum (diagnostics).
    pub fn registry_entries(&self, era: u64, stratum: u64) -> Vec<PeerId> {
        self.discovery
            .lock()
            .registry
            .get(&(era, stratum))
            .map(|v| v.iter().map(|e| e.peer).collect())
            .unwrap_or_default()
    }

    /// From the availability loop: announce (at a reconstructor) and ask the registry when due.
    pub(crate) fn discovery_tick(self: &Arc<Self>, now: Instant) {
        let policy = &self.config.discovery;
        if !policy.enabled {
            return;
        }
        let params = self.feed.era();
        if self.custody.params().era != params.era {
            // Custody has not moved to the feed's era yet.
            return;
        }
        let mut to_announce = Vec::new();
        let mut to_query = Vec::new();
        {
            let mut state = self.discovery.lock();
            state.found.retain(|(e, _), _| *e == params.era);
            state.announced.retain(|(e, _), _| *e == params.era);
            for t in 0..params.strata {
                let key = (params.era, t);
                if self.is_reconstructor() {
                    let (last, running) = state.announced.entry(key).or_default();
                    if !*running
                        && last.is_none_or(|l| now.duration_since(l) >= policy.announce_interval)
                    {
                        *running = true;
                        to_announce.push(t);
                    }
                }
                let found = state.found.entry(key).or_default();
                // Early in an era announcements are still arriving: ask again after as long as the
                // node has known reconstructors (at least 10 s, so the waits about double), up to
                // the query interval; every 10 s while it knows none.
                let wait = match found.first_found {
                    Some(first) if !found.peers.is_empty() => now
                        .saturating_duration_since(first)
                        .clamp(policy.empty_requery, policy.query_interval),
                    _ => policy.empty_requery,
                };
                if !found.querying
                    && found
                        .queried_at
                        .is_none_or(|q| now.duration_since(q) >= wait)
                {
                    found.querying = true;
                    to_query.push(t);
                }
            }
        }
        for t in to_announce {
            let das = Arc::clone(self);
            tokio::spawn(async move {
                das.registry_exchange(params.era, t, true).await;
                if let Some(a) = das.discovery.lock().announced.get_mut(&(params.era, t)) {
                    *a = (Some(Instant::now()), false);
                }
            });
        }
        for t in to_query {
            let das = Arc::clone(self);
            tokio::spawn(async move {
                das.registry_exchange(params.era, t, false).await;
            });
        }
    }

    /// Look up the registry nodes of a stratum and send each an announcement or a query; record
    /// the reconstructors they return and their addresses.
    async fn registry_exchange(self: &Arc<Self>, era: u64, t: u64, announce: bool) {
        let start = Instant::now();
        let key = reconstructors_key(era, t);
        let me = self.id();
        let lookups_before = self.metrics.lookups.load(Ordering::Relaxed);
        let registry = self.custody.custodians(key).await;
        if self.metrics.lookups.load(Ordering::Relaxed) != lookups_before {
            self.metrics
                .discovery_lookups
                .fetch_add(1, Ordering::Relaxed);
        }
        let announcement = announce.then(|| self.announcement(era, t));
        let request = DasReconstructorsRequest {
            era,
            stratum: t,
            announce: announcement,
        };
        let eligible = self.eligible.read().clone();
        let mut answered = 0;
        let mut found: Vec<(PeerId, Vec<Multiaddr>)> = Vec::new();
        let mut record = |response: DasReconstructorsResponse| {
            for (peer, announcement) in response.reconstructors {
                let Ok(peer) = PeerId::from_bytes(&peer) else {
                    continue;
                };
                // A registry node cannot add entries: check what it returns.
                if !admissible(eligible.as_deref(), era, t, &peer, &announcement) {
                    continue;
                }
                let addrs: Vec<Multiaddr> = announcement
                    .addresses
                    .into_iter()
                    .filter_map(|a| Multiaddr::try_from(a).ok())
                    .collect();
                if !found.iter().any(|(p, _)| *p == peer) {
                    found.push((peer, addrs));
                }
            }
        };
        let requests = registry.iter().filter(|&&p| p != me).map(|&peer| {
            let request = request.clone();
            let das = Arc::clone(self);
            async move {
                das.metrics
                    .discovery_requests
                    .fetch_add(1, Ordering::Relaxed);
                tokio::time::timeout(
                    Duration::from_secs(10),
                    das.node()
                        .send_generic_request(peer, das.custody.addresses(&peer), request),
                )
                .await
            }
        });
        for response in futures::future::join_all(requests).await {
            match response {
                Ok(Ok(response)) => {
                    answered += 1;
                    record(response);
                }
                Ok(Err(error)) => debug!(%error, "registry request failed"),
                Err(_) => debug!("registry request timed out"),
            }
        }
        if registry.contains(&me)
            && let Some(response) = self.handle_reconstructors(me, request)
        {
            answered += 1;
            record(response);
        }
        self.metrics
            .discovery_micros
            .fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
        let now = Instant::now();
        let mut state = self.discovery.lock();
        if era != self.custody.params().era {
            return;
        }
        let entry = state.found.entry((era, t)).or_default();
        if !announce {
            entry.querying = false;
            entry.queried_at = Some(now);
            entry.queries += 1;
        }
        // A query no registry node answered keeps what the node knew. An announcement's answer
        // only adds.
        if answered > 0 {
            let peers: Vec<PeerId> = found.iter().map(|(p, _)| *p).collect();
            if announce {
                let known: HashSet<PeerId> = entry.peers.iter().copied().collect();
                entry
                    .peers
                    .extend(peers.into_iter().filter(|p| !known.contains(p)));
            } else {
                entry.peers = peers;
            }
            if !entry.peers.is_empty() {
                entry.first_found.get_or_insert(now);
            }
        }
        drop(state);
        for (peer, addrs) in found {
            if peer != me && !addrs.is_empty() {
                self.custody.remember_addresses(peer, addrs);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_announcements() {
        use subspace_networking::libp2p::identity::Keypair;
        let farmer = Keypair::generate_ed25519();
        let other = Keypair::generate_ed25519();
        let peer = PeerId::random();
        let sign = |key: &Keypair, era: u64, t: u64, peer: &PeerId| DasReconstructorAnnouncement {
            addresses: Vec::new(),
            farmer_key: key.public().encode_protobuf(),
            signature: key
                .sign(&das_reconstructor_announcement_message(
                    era,
                    t,
                    &peer.to_bytes(),
                ))
                .unwrap(),
        };
        let eligible: HashSet<Vec<u8>> = [farmer.public().encode_protobuf()].into();
        let good = sign(&farmer, 3, 0, &peer);
        assert!(admissible(Some(&eligible), 3, 0, &peer, &good));
        // Without a set of eligible keys anything goes (step 5's registry).
        let unsigned = DasReconstructorAnnouncement {
            addresses: Vec::new(),
            farmer_key: Vec::new(),
            signature: Vec::new(),
        };
        assert!(admissible(None, 3, 0, &peer, &unsigned));
        assert!(!admissible(Some(&eligible), 3, 0, &peer, &unsigned));
        // Not replayable for another era, stratum or peer.
        assert!(!admissible(Some(&eligible), 4, 0, &peer, &good));
        assert!(!admissible(Some(&eligible), 3, 1, &peer, &good));
        assert!(!admissible(Some(&eligible), 3, 0, &PeerId::random(), &good));
        // A key that is not eligible, or an eligible key with another key's signature.
        assert!(!admissible(
            Some(&eligible),
            3,
            0,
            &peer,
            &sign(&other, 3, 0, &peer)
        ));
        let mut forged = sign(&other, 3, 0, &peer);
        forged.farmer_key = farmer.public().encode_protobuf();
        assert!(!admissible(Some(&eligible), 3, 0, &peer, &forged));
    }

    #[test]
    fn registry_keys_differ_by_era_and_stratum() {
        let k = reconstructors_key(1, 0);
        assert_ne!(k, reconstructors_key(2, 0));
        assert_ne!(k, reconstructors_key(1, 1));
        assert_ne!(
            k,
            subspace_das::custody::custody_key(subspace_das::RowIndex(0), 0, 1)
        );
    }
}
