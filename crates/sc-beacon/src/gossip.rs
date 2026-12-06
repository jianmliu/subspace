//! Beacon gossip between Autonomys nodes (AIP-2 Section 1, *Distribution*): a node that has a
//! verified drand entry announces it to its peers, and peers re-gossip it, so that nodes which
//! cannot reach any drand relay still receive every round.
//!
//! The rules do not depend on the transport ([`GossipTransport`]):
//!
//! - **Verify before forwarding.** An entry is forwarded only after [`BeaconClient::import`]
//!   verified it (sp-beacon's BLS check). An invalid entry is never forwarded.
//! - **Dedupe by round.** A node forwards each round at most once. A second copy of a known
//!   round is a duplicate; a *different* signature for a known round is invalid without a
//!   pairing check (there is one valid signature per round).
//! - **Bounded rounds.** Rounds more than `max_future_rounds` ahead of the node's clock are
//!   dropped unverified (drand cannot have emitted them yet); rounds more than
//!   `max_past_rounds` behind are dropped too, which bounds the dedupe set.
//! - **Per-peer rate limit**, a token bucket.
//! - **Invalid entries count against the peer**: each is reported to the transport (for the
//!   network's reputation system), and after `max_invalid` the peer's messages are ignored.
//!
//! [`memory`] is an in-memory network for tests and simulations. A transport over
//! `sc-network-gossip` (a `Validator` whose `validate` calls [`BeaconGossip::on_message`] and
//! maps [`Verdict`] to keep or discard) belongs with the node service in step 3; it is not
//! written here.

use crate::BeaconClient;
use parity_scale_codec::{Decode, Encode};
use parking_lot::Mutex;
use sp_beacon::BeaconEntry;
use std::collections::{BTreeSet, HashMap};
use std::fmt::Debug;
use std::hash::Hash;
use std::sync::Arc;

/// Size of an encoded entry: round (8 bytes, SCALE little-endian) and signature (48 bytes).
pub const MESSAGE_SIZE: usize = 56;

/// What a node reports to the network about a peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerReport {
    /// The peer sent an entry that does not verify, or conflicts with a verified one.
    InvalidEntry,
    /// The peer sent bytes that are not an entry.
    Malformed,
    /// The peer exceeded its rate limit.
    RateLimited,
    /// The peer reached `max_invalid`; its messages are now ignored.
    Banned,
}

/// A way to reach peers.
pub trait GossipTransport<P>: Send + Sync {
    /// Sends `message` to every connected peer except `except`.
    fn broadcast(&self, message: &[u8], except: Option<&P>);
    /// Reports a peer's misbehaviour to the network's peer set.
    fn report(&self, _peer: &P, _report: PeerReport) {}
}

/// What happened to a received message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// New and valid: imported and forwarded.
    Accepted,
    /// A round already known (or being handled); not forwarded again.
    Duplicate,
    /// Too far ahead of the local clock; dropped unverified.
    TooFarAhead,
    /// Too far behind; dropped unverified.
    TooOld,
    /// The peer is over its rate limit; dropped.
    RateLimited,
    /// Failed verification, or conflicts with the verified entry of its round.
    Invalid,
    /// Not an encoded entry.
    Malformed,
    /// The peer is banned; ignored.
    Banned,
}

/// Configuration of [`BeaconGossip`].
#[derive(Clone)]
pub struct GossipConfig {
    /// Rounds accepted ahead of the newest round the local clock says drand has emitted.
    pub max_future_rounds: u64,
    /// Rounds accepted behind it (also the span of the dedupe set).
    pub max_past_rounds: u64,
    /// Token bucket size per peer.
    pub rate_burst: f64,
    /// Tokens per second per peer.
    pub rate_per_sec: f64,
    /// Invalid or malformed messages after which a peer is ignored.
    pub max_invalid: u32,
    /// The local clock, Unix seconds.
    pub clock: Arc<dyn Fn() -> f64 + Send + Sync>,
}

impl Default for GossipConfig {
    /// One round of clock tolerance (3 s), 24 h of past rounds (AIP-2's emergency trigger is a
    /// 24 h outage; drand's catch-up after an outage republishes old rounds), a burst of 32 and
    /// 2 messages a second per peer (drand emits one round per 3 s and catches up at about one
    /// per 2 s), and 3 invalid messages.
    fn default() -> Self {
        Self {
            max_future_rounds: 1,
            max_past_rounds: 28_800,
            rate_burst: 32.0,
            rate_per_sec: 2.0,
            max_invalid: 3,
            clock: Arc::new(crate::unix_now),
        }
    }
}

/// Per-peer counters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerStats {
    /// New valid entries received first from this peer.
    pub accepted: u64,
    /// Duplicates.
    pub duplicate: u64,
    /// Dropped for being too far ahead or behind.
    pub out_of_range: u64,
    /// Over the rate limit.
    pub rate_limited: u64,
    /// Invalid entries.
    pub invalid: u64,
    /// Malformed messages.
    pub malformed: u64,
    /// Whether the peer is ignored.
    pub banned: bool,
}

struct PeerState {
    tokens: f64,
    last: f64,
    stats: PeerStats,
}

struct State<P> {
    /// Rounds announced or being handled.
    announced: BTreeSet<u64>,
    peers: HashMap<P, PeerState>,
}

/// The gossip engine of one node.
pub struct BeaconGossip<P> {
    client: BeaconClient,
    transport: Arc<dyn GossipTransport<P>>,
    config: GossipConfig,
    state: Mutex<State<P>>,
}

/// Encodes an entry for gossip.
pub fn encode(entry: &BeaconEntry) -> Vec<u8> {
    entry.encode()
}

/// Decodes [`encode`]'s output; `None` unless exactly one entry.
pub fn decode(mut bytes: &[u8]) -> Option<BeaconEntry> {
    if bytes.len() != MESSAGE_SIZE {
        return None;
    }
    BeaconEntry::decode(&mut bytes).ok()
}

impl<P: Clone + Eq + Hash + Debug + Send + Sync + 'static> BeaconGossip<P> {
    /// Gossip for `client`'s entries over `transport`.
    pub fn new(
        client: BeaconClient,
        transport: Arc<dyn GossipTransport<P>>,
        config: GossipConfig,
    ) -> Arc<Self> {
        Arc::new(Self {
            client,
            transport,
            config,
            state: Mutex::new(State {
                announced: BTreeSet::new(),
                peers: HashMap::new(),
            }),
        })
    }

    /// The client whose entries are gossiped.
    pub fn client(&self) -> &BeaconClient {
        &self.client
    }

    /// The newest round drand has emitted by the local clock.
    fn clock_round(&self) -> u64 {
        let p = self.client.params();
        let now = (self.config.clock)().max(0.0) as u64;
        // emission_time(r) = genesis + period · (r − 1) ≤ now
        if now < p.genesis_time {
            0
        } else {
            (now - p.genesis_time) / p.period + 1
        }
    }

    /// Announces an entry this node obtained itself (from relays): sends it to every peer once.
    /// Returns whether it was sent.
    pub fn announce(&self, entry: &BeaconEntry) -> bool {
        if !self.state.lock().announced.insert(entry.round) {
            return false;
        }
        self.transport.broadcast(&encode(entry), None);
        true
    }

    fn penalize(&self, state: &mut State<P>, from: &P, report: PeerReport) {
        let max_invalid = self.config.max_invalid;
        let peer = state.peers.get_mut(from).expect("created on receipt");
        match report {
            PeerReport::InvalidEntry => peer.stats.invalid += 1,
            PeerReport::Malformed => peer.stats.malformed += 1,
            _ => {}
        }
        self.transport.report(from, report);
        if !peer.stats.banned && peer.stats.invalid + peer.stats.malformed >= u64::from(max_invalid)
        {
            peer.stats.banned = true;
            self.transport.report(from, PeerReport::Banned);
        }
    }

    /// Handles a message from `from`. Forwards it to the other peers if it is a new, valid
    /// entry.
    pub fn on_message(&self, from: &P, bytes: &[u8]) -> Verdict {
        let now = (self.config.clock)();
        let current = self.clock_round();
        let mut state = self.state.lock();
        let peer = state
            .peers
            .entry(from.clone())
            .or_insert_with(|| PeerState {
                tokens: self.config.rate_burst,
                last: now,
                stats: PeerStats::default(),
            });
        if peer.stats.banned {
            return Verdict::Banned;
        }
        peer.tokens = (peer.tokens + (now - peer.last).max(0.0) * self.config.rate_per_sec)
            .min(self.config.rate_burst);
        peer.last = now;
        if peer.tokens < 1.0 {
            peer.stats.rate_limited += 1;
            self.transport.report(from, PeerReport::RateLimited);
            return Verdict::RateLimited;
        }
        peer.tokens -= 1.0;
        let Some(entry) = decode(bytes) else {
            self.penalize(&mut state, from, PeerReport::Malformed);
            return Verdict::Malformed;
        };
        if entry.round > current + self.config.max_future_rounds {
            state.peers.get_mut(from).expect("above").stats.out_of_range += 1;
            return Verdict::TooFarAhead;
        }
        if entry.round + self.config.max_past_rounds < current {
            state.peers.get_mut(from).expect("above").stats.out_of_range += 1;
            return Verdict::TooOld;
        }
        // Keep the dedupe set to the window.
        let floor = current.saturating_sub(self.config.max_past_rounds);
        while state.announced.first().is_some_and(|&r| r < floor) {
            state.announced.pop_first();
        }
        if let Some(known) = self.client.entry(entry.round) {
            return if known == entry {
                state.peers.get_mut(from).expect("above").stats.duplicate += 1;
                Verdict::Duplicate
            } else {
                // One valid signature per round: no pairing needed.
                self.penalize(&mut state, from, PeerReport::InvalidEntry);
                Verdict::Invalid
            };
        }
        // Reserve the round, so that it is handled once even if it arrives from several peers
        // at the same time, then verify without holding the lock.
        if !state.announced.insert(entry.round) {
            state.peers.get_mut(from).expect("above").stats.duplicate += 1;
            return Verdict::Duplicate;
        }
        drop(state);
        match self.client.import(entry) {
            Ok(_) => {
                // Also when the relays delivered the same round meanwhile: this node reserved
                // the round, so it forwards it.
                self.state
                    .lock()
                    .peers
                    .get_mut(from)
                    .expect("above")
                    .stats
                    .accepted += 1;
                self.transport.broadcast(bytes, Some(from));
                Verdict::Accepted
            }
            Err(_) => {
                let mut state = self.state.lock();
                state.announced.remove(&entry.round);
                self.penalize(&mut state, from, PeerReport::InvalidEntry);
                Verdict::Invalid
            }
        }
    }

    /// Per-peer counters.
    pub fn peer_stats(&self) -> HashMap<P, PeerStats> {
        self.state
            .lock()
            .peers
            .iter()
            .map(|(p, s)| (p.clone(), s.stats.clone()))
            .collect()
    }

    /// Announces every entry the client obtains (from relays) until `stop` resolves. Entries
    /// that arrived by gossip were already forwarded and are skipped.
    pub async fn run(self: Arc<Self>, stop: impl std::future::Future<Output = ()>) {
        let mut rx = self.client.subscribe();
        tokio::pin!(stop);
        loop {
            tokio::select! {
                _ = &mut stop => return,
                e = rx.recv() => match e {
                    Ok(entry) => {
                        self.announce(&entry);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        // Entries were missed on the stream: announce what the cache holds
                        // around them (announcing is idempotent).
                        if let Some(latest) = self.client.latest_round() {
                            for r in latest.saturating_sub(n + 512)..=latest {
                                if let Some(e) = self.client.entry(r) {
                                    self.announce(&e);
                                }
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                },
            }
        }
    }
}

/// An in-memory network for tests and simulations: nodes, undirected links, and a log of every
/// delivery.
pub mod memory {
    use super::{GossipTransport, PeerReport};
    use parking_lot::Mutex;
    use std::collections::HashMap;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    /// A node's identity.
    pub type NodeId = u32;

    /// A delivered message: sender, receiver, bytes.
    pub type Delivery = (NodeId, NodeId, Vec<u8>);

    /// A node's inbox: `(sender, bytes)`.
    pub type Inbox = mpsc::UnboundedReceiver<(NodeId, Vec<u8>)>;

    type InboxSender = mpsc::UnboundedSender<(NodeId, Vec<u8>)>;

    /// The network.
    #[derive(Default)]
    pub struct MemoryNetwork {
        links: Mutex<HashMap<NodeId, Vec<NodeId>>>,
        inboxes: Mutex<HashMap<NodeId, InboxSender>>,
        log: Mutex<Vec<Delivery>>,
        reports: Mutex<Vec<(NodeId, NodeId, PeerReport)>>,
    }

    impl MemoryNetwork {
        /// An empty network.
        pub fn new() -> Arc<Self> {
            Arc::new(Self::default())
        }

        /// Adds a node: its transport and its inbox of `(sender, bytes)`.
        pub fn join(self: &Arc<Self>, id: NodeId) -> (Arc<MemoryTransport>, Inbox) {
            let (tx, rx) = mpsc::unbounded_channel();
            self.inboxes.lock().insert(id, tx);
            (
                Arc::new(MemoryTransport {
                    id,
                    net: self.clone(),
                }),
                rx,
            )
        }

        /// Links two nodes.
        pub fn connect(&self, a: NodeId, b: NodeId) {
            let mut links = self.links.lock();
            links.entry(a).or_default().push(b);
            links.entry(b).or_default().push(a);
        }

        /// Sends one message directly (to model a peer that ignores the rules).
        pub fn send(&self, from: NodeId, to: NodeId, bytes: Vec<u8>) {
            self.log.lock().push((from, to, bytes.clone()));
            if let Some(tx) = self.inboxes.lock().get(&to) {
                let _ = tx.send((from, bytes));
            }
        }

        /// Every delivery so far.
        pub fn log(&self) -> Vec<Delivery> {
            self.log.lock().clone()
        }

        /// Every report: (reporter, peer, report).
        pub fn reports(&self) -> Vec<(NodeId, NodeId, PeerReport)> {
            self.reports.lock().clone()
        }

        /// Number of links of a node.
        pub fn degree(&self, id: NodeId) -> usize {
            self.links.lock().get(&id).map_or(0, |l| l.len())
        }
    }

    /// A node's transport on a [`MemoryNetwork`].
    pub struct MemoryTransport {
        id: NodeId,
        net: Arc<MemoryNetwork>,
    }

    impl GossipTransport<NodeId> for MemoryTransport {
        fn broadcast(&self, message: &[u8], except: Option<&NodeId>) {
            let peers = self
                .net
                .links
                .lock()
                .get(&self.id)
                .cloned()
                .unwrap_or_default();
            for p in peers {
                if Some(&p) != except {
                    self.net.send(self.id, p, message.to_vec());
                }
            }
        }

        fn report(&self, peer: &NodeId, report: PeerReport) {
            self.net.reports.lock().push((self.id, *peer, report));
        }
    }
}
