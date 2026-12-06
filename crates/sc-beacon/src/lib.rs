//! PoC-3 for AIP-2: the node's drand client.
//!
//! - Fetches beacon entries from several relays at once; the first entry that verifies wins.
//!   A relay that serves an invalid entry is counted and skipped, never trusted.
//! - Caches verified entries by round (bounded).
//! - [`BeaconClient::run`] follows the chain: it asks for each round shortly after drand emits
//!   it, retries until it has it, fills gaps, and publishes each new entry on a broadcast stream
//!   (to the slot source, and later to gossip).
//! - [`BeaconClient::import`] takes entries from elsewhere (Autonomys gossip): they are
//!   self-authenticating, so they are verified and cached like relay entries.
//!
//! - [`gossip`]: re-gossip of verified entries between Autonomys nodes, transport-agnostic, with
//!   an in-memory network for tests. Wiring it to `sc-network-gossip` (`/autonomys/beacon/1`)
//!   needs the node service and is part of the fork's step 3 (fork design, Section 3).

use futures::stream::{FuturesUnordered, StreamExt};
use parking_lot::Mutex;
use sp_beacon::{BeaconEntry, BeaconError, BeaconParameters};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;
use tracing::{debug, warn};

pub mod gossip;
mod http;
pub use http::HttpRelay;

/// Public drand relays serving quicknet.
pub const PUBLIC_RELAYS: &[&str] = &[
    "https://api.drand.sh",
    "https://api2.drand.sh",
    "https://api3.drand.sh",
    "https://drand.cloudflare.com",
];

/// Why a relay did not deliver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayError {
    /// The round is not out yet at this relay.
    NotYet,
    /// Transport or HTTP error.
    Transport(String),
    /// The response could not be parsed.
    Malformed(String),
}

/// A source of drand entries, unverified.
#[async_trait::async_trait]
pub trait Relay: Send + Sync {
    /// Name for logs and statistics.
    fn name(&self) -> &str;
    /// The entry of `round`, or the latest entry if `None`.
    async fn fetch(&self, round: Option<u64>) -> Result<BeaconEntry, RelayError>;
}

/// Why no entry could be obtained.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// Every relay failed; per relay, the reason.
    AllFailed(Vec<(String, String)>),
}

/// Per-relay counters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RelayStats {
    /// Entries that verified.
    pub valid: u64,
    /// Entries that failed verification or had the wrong round.
    pub invalid: u64,
    /// Requests that failed (transport, not yet, malformed).
    pub errors: u64,
    /// Times this relay delivered first.
    pub first: u64,
}

/// Configuration of [`BeaconClient`].
#[derive(Debug, Clone)]
pub struct Config {
    /// The drand chain.
    pub params: BeaconParameters,
    /// Entries kept in the cache.
    pub cache_capacity: usize,
    /// How long after a round's emission the first request goes out.
    pub first_poll_delay: Duration,
    /// Interval between retries while a round is missing.
    pub retry_interval: Duration,
    /// Per-request timeout.
    pub request_timeout: Duration,
}

impl Config {
    /// Defaults for quicknet. The first request goes out 0.8 s after emission: shadow mode saw
    /// rounds at the first relay after 1.11 s median, never before 0.9 s.
    pub fn quicknet() -> Self {
        Self {
            params: sp_beacon::QUICKNET,
            cache_capacity: 4096,
            first_poll_delay: Duration::from_millis(800),
            retry_interval: Duration::from_millis(100),
            request_timeout: Duration::from_secs(2),
        }
    }
}

/// When a round arrived, relative to its emission.
#[derive(Debug, Clone, PartialEq)]
pub struct Arrival {
    /// The round.
    pub round: u64,
    /// Seconds after drand emitted it (negative would mean a clock skew).
    pub delay_secs: f64,
    /// Where it came from: a relay's name, or `import`.
    pub source: String,
}

struct Inner {
    cache: BTreeMap<u64, BeaconEntry>,
    stats: BTreeMap<String, RelayStats>,
    arrivals: Vec<Arrival>,
}

/// The drand client.
#[derive(Clone)]
pub struct BeaconClient {
    config: Config,
    relays: Arc<Vec<Arc<dyn Relay>>>,
    inner: Arc<Mutex<Inner>>,
    new_entries: broadcast::Sender<BeaconEntry>,
}

/// Current Unix time in seconds, as a float.
pub fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970")
        .as_secs_f64()
}

impl BeaconClient {
    /// A client over `relays`.
    pub fn new(config: Config, relays: Vec<Arc<dyn Relay>>) -> Self {
        let stats = relays
            .iter()
            .map(|r| (r.name().to_string(), RelayStats::default()))
            .collect();
        let (new_entries, _) = broadcast::channel(256);
        Self {
            config,
            relays: Arc::new(relays),
            inner: Arc::new(Mutex::new(Inner {
                cache: BTreeMap::new(),
                stats,
                arrivals: Vec::new(),
            })),
            new_entries,
        }
    }

    /// A client over the public quicknet relays.
    pub fn quicknet_public() -> Self {
        let config = Config::quicknet();
        let relays = PUBLIC_RELAYS
            .iter()
            .map(|base| {
                Arc::new(HttpRelay::new(
                    base,
                    &config.params.chain_hash,
                    config.request_timeout,
                )) as Arc<dyn Relay>
            })
            .collect();
        Self::new(config, relays)
    }

    /// The chain's parameters.
    pub fn params(&self) -> &BeaconParameters {
        &self.config.params
    }

    /// A cached, verified entry.
    pub fn entry(&self, round: u64) -> Option<BeaconEntry> {
        self.inner.lock().cache.get(&round).copied()
    }

    /// The highest cached round.
    pub fn latest_round(&self) -> Option<u64> {
        self.inner.lock().cache.keys().next_back().copied()
    }

    /// New verified entries, in the order they were obtained.
    pub fn subscribe(&self) -> broadcast::Receiver<BeaconEntry> {
        self.new_entries.subscribe()
    }

    /// Per-relay counters.
    pub fn relay_stats(&self) -> BTreeMap<String, RelayStats> {
        self.inner.lock().stats.clone()
    }

    /// Arrival times of entries first obtained by this client.
    pub fn arrivals(&self) -> Vec<Arrival> {
        self.inner.lock().arrivals.clone()
    }

    fn verify(&self, entry: &BeaconEntry) -> Result<(), BeaconError> {
        sp_beacon::verify_entry(&self.config.params.public_key, entry)
    }

    /// Caches a verified entry; returns whether it was new.
    fn insert(&self, entry: BeaconEntry, source: &str) -> bool {
        let mut inner = self.inner.lock();
        if inner.cache.contains_key(&entry.round) {
            return false;
        }
        inner.cache.insert(entry.round, entry);
        while inner.cache.len() > self.config.cache_capacity {
            inner.cache.pop_first();
        }
        let delay_secs = unix_now() - self.config.params.emission_time(entry.round) as f64;
        inner.arrivals.push(Arrival {
            round: entry.round,
            delay_secs,
            source: source.to_string(),
        });
        drop(inner);
        // No receivers is fine.
        let _ = self.new_entries.send(entry);
        true
    }

    /// Takes an entry from elsewhere, such as Autonomys gossip. It is verified before caching.
    /// Returns `Ok(true)` if it was new.
    pub fn import(&self, entry: BeaconEntry) -> Result<bool, BeaconError> {
        if self.entry(entry.round).is_some() {
            return Ok(false);
        }
        self.verify(&entry)?;
        Ok(self.insert(entry, "import"))
    }

    /// Asks every relay at once for `round` (or the latest round); the first entry that
    /// verifies, for the round asked, is cached and returned. Invalid entries are counted
    /// against their relay.
    pub async fn fetch(&self, round: Option<u64>) -> Result<BeaconEntry, FetchError> {
        if let Some(e) = round.and_then(|r| self.entry(r)) {
            return Ok(e);
        }
        let mut pending: FuturesUnordered<_> = self
            .relays
            .iter()
            .cloned()
            .map(|relay| async move {
                let res = relay.fetch(round).await;
                (relay, res)
            })
            .collect();
        let mut failures = Vec::new();
        while let Some((relay, res)) = pending.next().await {
            let name = relay.name().to_string();
            match res {
                Ok(entry) if round.is_none_or(|r| r == entry.round) => {
                    match self.verify(&entry) {
                        Ok(()) => {
                            let mut inner = self.inner.lock();
                            let s = inner.stats.entry(name.clone()).or_default();
                            s.valid += 1;
                            s.first += 1;
                            drop(inner);
                            self.insert(entry, &name);
                            // Let the slower relays finish in the background for their stats.
                            let this = self.clone();
                            tokio::spawn(async move {
                                while let Some((relay, res)) = pending.next().await {
                                    this.record_late(relay.name(), round, res);
                                }
                            });
                            return Ok(entry);
                        }
                        Err(e) => {
                            warn!(relay = %name, round = entry.round, ?e, "invalid beacon entry");
                            self.inner
                                .lock()
                                .stats
                                .entry(name.clone())
                                .or_default()
                                .invalid += 1;
                            failures.push((name, format!("invalid: {e:?}")));
                        }
                    }
                }
                Ok(entry) => {
                    warn!(relay = %name, asked = ?round, got = entry.round, "wrong round");
                    self.inner
                        .lock()
                        .stats
                        .entry(name.clone())
                        .or_default()
                        .invalid += 1;
                    failures.push((name, format!("wrong round {}", entry.round)));
                }
                Err(e) => {
                    debug!(relay = %name, ?round, ?e, "relay failed");
                    self.inner
                        .lock()
                        .stats
                        .entry(name.clone())
                        .or_default()
                        .errors += 1;
                    failures.push((name, format!("{e:?}")));
                }
            }
        }
        Err(FetchError::AllFailed(failures))
    }

    fn record_late(&self, name: &str, round: Option<u64>, res: Result<BeaconEntry, RelayError>) {
        let mut inner = self.inner.lock();
        let ok = match &res {
            Ok(e) => round.is_none_or(|r| r == e.round) && inner.cache.get(&e.round) == Some(e),
            Err(_) => false,
        };
        let s = inner.stats.entry(name.to_string()).or_default();
        match res {
            Ok(_) if ok => s.valid += 1,
            // A late entry that differs from the cached, verified one cannot be valid: there is
            // one signature per round.
            Ok(_) => s.invalid += 1,
            Err(_) => s.errors += 1,
        }
    }

    /// Fetches `round`, retrying every `retry_interval` until it succeeds or `give_up` passes.
    pub async fn fetch_with_retry(&self, round: u64, give_up: Duration) -> Option<BeaconEntry> {
        let deadline = tokio::time::Instant::now() + give_up;
        loop {
            if let Ok(e) = self.fetch(Some(round)).await {
                return Some(e);
            }
            if tokio::time::Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(self.config.retry_interval).await;
        }
    }

    /// Follows the chain until `stop` resolves: for each round, waits until `first_poll_delay`
    /// after its emission, then fetches it with retries. On start, and after an outage, it
    /// catches up from the last cached round (at most `cache_capacity` rounds back).
    pub async fn run(&self, stop: impl std::future::Future<Output = ()>) {
        tokio::pin!(stop);
        let p = self.config.params;
        let mut next = match self.latest_round() {
            Some(r) => r + 1,
            None => p.round_at(unix_now() as u64) + 1,
        };
        loop {
            // drand's current round by the clock
            let current = p.round_at(unix_now() as u64) + 1;
            if next + self.config.cache_capacity as u64 <= current {
                next = current + 1 - self.config.cache_capacity as u64;
            }
            if next <= current.saturating_sub(1) {
                // behind: catch up without waiting
                tokio::select! {
                    _ = &mut stop => return,
                    _ = self.fetch_with_retry(next, Duration::from_secs(p.period)) => {}
                }
                if self.entry(next).is_some() {
                    next += 1;
                }
                continue;
            }
            let due = p.emission_time(next) as f64 + self.config.first_poll_delay.as_secs_f64();
            let wait = (due - unix_now()).max(0.0);
            tokio::select! {
                _ = &mut stop => return,
                _ = tokio::time::sleep(Duration::from_secs_f64(wait)) => {}
            }
            tokio::select! {
                _ = &mut stop => return,
                got = self.fetch_with_retry(next, Duration::from_secs(p.period)) => {
                    if got.is_some() {
                        next += 1;
                    } else {
                        warn!(round = next, "beacon round not available one period after emission");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
