//! PoC-3 for AIP-2: the node's Bitcoin follower (fork design, Sections 5, 6 and 10).
//!
//! - [`HeaderSource`] backends: Bitcoin Core's JSON-RPC ([`CoreRpcSource`], validating), an
//!   Esplora REST API ([`EsploraSource`], header-only), and recorded headers
//!   ([`ReplaySource`]).
//! - [`HeaderChain`]: header-only validation from a checkpoint (proof of work against the
//!   header's `bits`, linkage, mainnet difficulty retargeting with its 4× clamp, regtest's fixed
//!   difficulty, the median-time-past rule, the two-hour future limit), every branch seen,
//!   most-work selection (or the validating source's choice), and reorganizations.
//! - [`BitcoinFollower`]: polls the sources, keeps the store (pruned, snapshotted to a file or
//!   aux storage), reports tip changes, and serves the anchor rule of AIP-2 Section 3 through
//!   `sp-bitcoin-anchor`: [`BitcoinFollower::anchor`] for producers and
//!   [`BitcoinFollower::check_anchor`] for verifiers.
//! - Contentious splits (AIP-2 Section 3, fork design Section 10.2): a branch off the best chain
//!   with at least 6 blocks past its fork point and at least 1/4 of the best chain's work since
//!   then is a [`Status::Split`]; once the anchor of the current round would lie above the fork
//!   point, it is [`Status::Halted`] and authoring stops until a governance (or
//!   `--bitcoin-checkpoint`) checkpoint picks a branch ([`BitcoinFollower::set_checkpoint`]).
//! - [`BitcoinFollower::authoring_allowed`]: the client rule of fork design Section 10.1:
//!   authoring needs a validating source unless the operator opts out
//!   (`--unsafe-bitcoin-header-only`).

pub mod chain;
pub mod source;
pub mod testing;

pub use chain::{
    Branch, Checkpoint, CheckpointError, HeaderChain, HeaderError, Network, Snapshot, TipChange,
};
pub use source::{
    ChainTip, CoreRpcSource, EsploraSource, HeaderSource, ReplaySource, SourceError, TipStatus,
    display_hash,
};

use futures::StreamExt;
use parking_lot::{Mutex, RwLock};
use sp_bitcoin_anchor::{AnchorError, AnchorLookup, AnchorRef, BlockHash, BtcHeader};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;
use tracing::{debug, info, warn};

/// Key under which a node keeps the follower's snapshot in its aux storage.
pub const AUX_KEY: &[u8] = b"sc-bitcoin-follower/snapshot/v1";

/// Current Unix time in seconds.
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970")
        .as_secs()
}

/// When a competing branch is a contentious split (AIP-2 Section 3): at least
/// `min_branch_len` blocks past its fork point, with at least
/// `work_numerator / work_denominator` of the best chain's work since then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitParams {
    /// Blocks past the fork point (AIP-2: 6).
    pub min_branch_len: u32,
    /// Work fraction numerator (AIP-2: 1).
    pub work_numerator: u64,
    /// Work fraction denominator (AIP-2: 4).
    pub work_denominator: u64,
}

impl Default for SplitParams {
    fn default() -> Self {
        Self {
            min_branch_len: 6,
            work_numerator: 1,
            work_denominator: 4,
        }
    }
}

/// Configuration of [`BitcoinFollower`].
#[derive(Debug, Clone)]
pub struct Config {
    /// Bitcoin rules.
    pub network: Network,
    /// AIP-2 `Δ`, seconds.
    pub anchor_lag: u64,
    /// AIP-2 `k`.
    pub confirmations: u32,
    /// Split thresholds.
    pub split: SplitParams,
    /// `--unsafe-bitcoin-header-only`: author without a validating source.
    pub unsafe_header_only: bool,
    /// Interval between polls of the sources (Core's ZMQ is not implemented; fork design
    /// Section 5.2 names a 10 s poll as its fallback).
    pub poll_interval: Duration,
    /// Most headers fetched from one source in one poll.
    pub max_headers_per_poll: u32,
    /// Requests in flight per source while catching up.
    pub fetch_concurrency: usize,
    /// Headers kept below the best tip (fork design Section 5.3 needs about 100; two retarget
    /// periods are kept so that branches and retargets can always be validated).
    pub keep_depth: u32,
}

impl Config {
    /// AIP-2's parameters on mainnet.
    pub fn mainnet() -> Self {
        Self {
            network: Network::Mainnet,
            anchor_lag: sp_bitcoin_anchor::ANCHOR_LAG_SECS,
            confirmations: sp_bitcoin_anchor::ANCHOR_CONFIRMATIONS,
            split: SplitParams::default(),
            unsafe_header_only: false,
            poll_interval: Duration::from_secs(10),
            max_headers_per_poll: 2_016,
            fetch_concurrency: 8,
            keep_depth: 2 * chain::RETARGET_INTERVAL,
        }
    }

    /// The same on regtest.
    pub fn regtest() -> Self {
        Self {
            network: Network::Regtest,
            ..Self::mainnet()
        }
    }
}

/// A detected contentious split.
#[derive(Debug, Clone, PartialEq)]
pub struct SplitInfo {
    /// The competing branch.
    pub branch: Branch,
    /// MTP of the fork point: anchors stay below it while `T(r) − Δ < fork_mtp`.
    pub fork_mtp: u32,
    /// The branch's work since the fork point over the best chain's.
    pub work_ratio: f64,
}

/// The follower's state, for the slot worker, RPC and metrics.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// A source has a tip the store lacks; `remote` is `None` if no source answered the last
    /// poll.
    Behind {
        /// Local best height.
        local: u32,
        /// Highest tip a source reported.
        remote: Option<u32>,
    },
    /// Up to date with every source that answered.
    Synced {
        /// Best height.
        height: u32,
        /// Best hash.
        hash: BlockHash,
    },
    /// A contentious split; anchors are still below the fork point, so authoring continues,
    /// with an alarm.
    Split(SplitInfo),
    /// A contentious split that could reach anchors: authoring stops until a checkpoint picks a
    /// branch.
    Halted(SplitInfo),
}

/// Why the node must not author.
#[derive(Debug, Clone, PartialEq)]
pub enum AuthoringBlocked {
    /// No validating source and no `--unsafe-bitcoin-header-only`.
    HeaderOnly,
    /// A contentious split reaches anchors.
    Halted(Box<SplitInfo>),
}

/// The anchor for a round, for a producer.
#[derive(Debug, Clone, PartialEq)]
pub enum AnchorStatus {
    /// Usable: it has `k` confirmations.
    Usable(AnchorRef),
    /// Exists but has fewer than `k` confirmations: the slot waits.
    Unconfirmed(AnchorRef),
    /// No header crosses `T(r) − Δ` yet: the slot waits for Bitcoin.
    NotYet,
    /// The store starts above the anchor (older headers are needed).
    WindowTooShort,
    /// A contentious split reaches this round's anchor.
    Halted(SplitInfo),
}

/// Why a received anchor is not accepted now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorCheckError {
    /// The hash is not in the store: hold the block until headers arrive.
    Unknown,
    /// The hash is stored at another height.
    WrongHeight,
    /// The hash is on a branch, not on the best chain: invalid for this node, but not to be
    /// cached as permanently bad (fork design Section 6.2).
    NotOnBestChain,
    /// The anchor rule fails (or, for `Unconfirmed` and `NotInWindow`, cannot pass yet).
    Rule(AnchorError),
}

impl AnchorCheckError {
    /// Whether the block should be held (re-checked later) rather than rejected.
    pub fn is_hold(&self) -> bool {
        matches!(
            self,
            Self::Unknown | Self::Rule(AnchorError::Unconfirmed | AnchorError::NotInWindow)
        )
    }
}

/// Per-source counters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceStats {
    /// Last tip reported.
    pub tip: Option<(u32, BlockHash)>,
    /// Whether the last poll reached it.
    pub last_ok: bool,
    /// Headers fetched and added.
    pub added: u64,
    /// Headers it served that failed validation.
    pub rejected: u64,
    /// Failed requests.
    pub errors: u64,
    /// Last error.
    pub last_error: Option<String>,
}

/// What one poll did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PollReport {
    /// Headers added.
    pub added: usize,
    /// Best-tip change.
    pub change: Option<TipChange>,
    /// Sources that failed, with the reason.
    pub errors: Vec<(String, String)>,
}

/// The Bitcoin follower.
#[derive(Clone)]
pub struct BitcoinFollower {
    config: Config,
    sources: Arc<Vec<Arc<dyn HeaderSource>>>,
    chain: Arc<RwLock<HeaderChain>>,
    stats: Arc<Mutex<BTreeMap<String, SourceStats>>>,
    events: broadcast::Sender<TipChange>,
    store: Option<PathBuf>,
}

impl BitcoinFollower {
    /// A follower starting from `checkpoint`.
    pub fn new(
        config: Config,
        checkpoint: Checkpoint,
        sources: Vec<Arc<dyn HeaderSource>>,
    ) -> Result<Self, CheckpointError> {
        let chain = HeaderChain::new(config.network, checkpoint)?;
        Ok(Self::from_chain(config, chain, sources))
    }

    /// A follower over an existing store.
    pub fn from_chain(
        config: Config,
        chain: HeaderChain,
        sources: Vec<Arc<dyn HeaderSource>>,
    ) -> Self {
        let stats = sources
            .iter()
            .map(|s| (s.name().to_string(), SourceStats::default()))
            .collect();
        let (events, _) = broadcast::channel(64);
        Self {
            config,
            sources: Arc::new(sources),
            chain: Arc::new(RwLock::new(chain)),
            stats: Arc::new(Mutex::new(stats)),
            events,
            store: None,
        }
    }

    /// A follower persisted at `path`: resumes from the snapshot there if it is readable and of
    /// the same network, otherwise starts from `checkpoint`. Saves after every poll that changed
    /// the store.
    pub fn with_file_store(
        config: Config,
        checkpoint: Checkpoint,
        sources: Vec<Arc<dyn HeaderSource>>,
        path: &Path,
    ) -> Result<Self, CheckpointError> {
        let loaded = std::fs::read(path)
            .ok()
            .and_then(|b| chain::decode_snapshot(&b))
            .filter(|s| s.network == config.network)
            .and_then(|s| HeaderChain::from_snapshot(s).ok());
        let mut this = match loaded {
            Some(chain) => {
                info!(path = %path.display(), tip = chain.best_tip().0, "resumed Bitcoin headers");
                Self::from_chain(config, chain, sources)
            }
            None => Self::new(config, checkpoint, sources)?,
        };
        this.store = Some(path.to_path_buf());
        Ok(this)
    }

    /// Writes the snapshot to the file store (atomically, by rename).
    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = &self.store else {
            return Ok(());
        };
        let bytes = chain::encode_snapshot(&self.chain.read().snapshot());
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, path)
    }

    /// The snapshot for aux storage under [`AUX_KEY`].
    pub fn aux_snapshot(&self) -> (Vec<u8>, Vec<u8>) {
        (
            AUX_KEY.to_vec(),
            chain::encode_snapshot(&self.chain.read().snapshot()),
        )
    }

    /// The configuration.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Read access to the store.
    pub fn chain(&self) -> parking_lot::RwLockReadGuard<'_, HeaderChain> {
        self.chain.read()
    }

    /// Whether some source validates blocks in full (Bitcoin Core).
    pub fn is_validating(&self) -> bool {
        self.sources.iter().any(|s| s.is_validating())
    }

    /// Best tip: height and hash.
    pub fn best_tip(&self) -> (u32, BlockHash) {
        self.chain.read().best_tip()
    }

    /// The best chain's header at `height`.
    pub fn header_at(&self, height: u32) -> Option<BtcHeader> {
        self.chain.read().best_at(height).map(|e| e.header)
    }

    /// A stored header on any branch, with its height.
    pub fn header_by_hash(&self, hash: &BlockHash) -> Option<(u32, BtcHeader)> {
        self.chain.read().entry(hash).map(|e| (e.height, e.header))
    }

    /// Known branches off the best chain.
    pub fn chain_tips(&self) -> Vec<Branch> {
        self.chain.read().branches()
    }

    /// Best-tip changes, reorganizations included.
    pub fn subscribe(&self) -> broadcast::Receiver<TipChange> {
        self.events.subscribe()
    }

    /// Per-source counters.
    pub fn source_stats(&self) -> BTreeMap<String, SourceStats> {
        self.stats.lock().clone()
    }

    fn stat(&self, name: &str, f: impl FnOnce(&mut SourceStats)) {
        f(self.stats.lock().entry(name.to_string()).or_default())
    }

    /// Inserts headers in order; stops at the first that fails. Returns how many were added
    /// and whether all were processed.
    fn insert_all(&self, src: &dyn HeaderSource, headers: &[BtcHeader], now: u64) -> (usize, bool) {
        let mut chain = self.chain.write();
        let mut added = 0;
        for h in headers {
            match chain.insert(*h, now) {
                Ok(chain::Inserted::Added(_)) => added += 1,
                Ok(chain::Inserted::Known) => {}
                Err(HeaderError::UnknownParent) => {
                    // The source's chain moved while we fetched; the next poll retries.
                    debug!(source = src.name(), "header does not link; retry next poll");
                    return (added, false);
                }
                Err(HeaderError::TimeTooNew) => {
                    debug!(
                        source = src.name(),
                        "header too far in the future; retry later"
                    );
                    return (added, false);
                }
                Err(e) => {
                    warn!(source = src.name(), ?e, hash = %display_hash(&h.block_hash()), "invalid header");
                    drop(chain);
                    self.stat(src.name(), |s| s.rejected += 1);
                    return (added, false);
                }
            }
        }
        (added, true)
    }

    /// The highest height at most `start` (stepping back exponentially) whose hash on the
    /// source's best chain is stored.
    async fn find_known(&self, src: &dyn HeaderSource, start: u32) -> Result<u32, SourceError> {
        let base = self.chain.read().base_height();
        let mut h = start.max(base);
        let mut step = 1;
        loop {
            let hash = src.hash_at(h).await?;
            if self.chain.read().contains(&hash) {
                return Ok(h);
            }
            if h == base {
                return Err(SourceError::Malformed(
                    "the source's chain does not contain the store's base".into(),
                ));
            }
            h = h.saturating_sub(step).max(base);
            step *= 2;
        }
    }

    /// Fetches the source's best chain from `from` to `to`, in chunks, `fetch_concurrency`
    /// requests at a time.
    async fn fetch_range(
        &self,
        src: &dyn HeaderSource,
        from: u32,
        to: u32,
        now: u64,
    ) -> Result<usize, SourceError> {
        let mut added = 0;
        let mut start = from;
        while start <= to {
            let end = to.min(start + 499);
            let results: Vec<Result<BtcHeader, SourceError>> = futures::stream::iter(start..=end)
                .map(|h| async move {
                    let hash = src.hash_at(h).await?;
                    src.header(&hash).await
                })
                .buffered(self.config.fetch_concurrency.max(1))
                .collect()
                .await;
            let mut headers = Vec::with_capacity(results.len());
            let mut err = None;
            for r in results {
                match r {
                    Ok(h) => headers.push(h),
                    Err(e) => {
                        err = Some(e);
                        break;
                    }
                }
            }
            let (n, complete) = self.insert_all(src, &headers, now);
            added += n;
            if let Some(e) = err {
                if added == 0 {
                    return Err(e);
                }
                // Keep what was fetched; record the failure (for example a rate limit).
                debug!(source = src.name(), ?e, "Bitcoin source failed mid-range");
                self.stat(src.name(), |s| {
                    s.errors += 1;
                    s.last_error = Some(format!("{e:?}"));
                });
                return Ok(added);
            }
            if !complete {
                break;
            }
            start = end + 1;
        }
        Ok(added)
    }

    /// Fetches a branch by walking back from `tip` through parent hashes until a stored header,
    /// at most `max_len` headers.
    async fn fetch_branch(
        &self,
        src: &dyn HeaderSource,
        tip: BlockHash,
        max_len: u32,
        now: u64,
    ) -> Result<usize, SourceError> {
        let mut headers = Vec::new();
        let mut cur = tip;
        while !self.chain.read().contains(&cur) {
            if headers.len() as u32 >= max_len {
                return Ok(0);
            }
            let h = src.header(&cur).await?;
            cur = h.prev_blockhash;
            headers.push(h);
        }
        headers.reverse();
        Ok(self.insert_all(src, &headers, now).0)
    }

    async fn sync_source(&self, src: &dyn HeaderSource, now: u64) -> Result<usize, SourceError> {
        let (tip_height, tip_hash) = src.tip().await?;
        self.stat(src.name(), |s| s.tip = Some((tip_height, tip_hash)));
        let mut added = 0;
        if !self.chain.read().contains(&tip_hash) {
            let best = self.chain.read().best_tip().0;
            let known = self.find_known(src, tip_height.min(best)).await?;
            let end = tip_height.min(known + self.config.max_headers_per_poll);
            added += self.fetch_range(src, known + 1, end, now).await?;
        }
        // Competing tips once the active chain is in, so that their fork points are stored.
        if src.is_validating() {
            for t in src.chain_tips().await? {
                if t.status == TipStatus::Active || self.chain.read().contains(&t.hash) {
                    if t.status == TipStatus::Invalid {
                        self.chain.write().mark_invalid(&t.hash);
                    }
                    continue;
                }
                // A branch that cannot be fetched (or forks below the store) is skipped.
                if let Ok(n) = self.fetch_branch(src, t.hash, t.branch_len + 1, now).await {
                    added += n;
                }
                if t.status == TipStatus::Invalid {
                    self.chain.write().mark_invalid(&t.hash);
                }
            }
        }
        if src.is_validating() && self.chain.read().contains(&tip_hash) {
            self.chain.write().set_preferred_tip(Some(tip_hash));
        }
        Ok(added)
    }

    /// Polls every source once, re-selects the best chain, prunes, and saves.
    pub async fn poll_once(&self) -> PollReport {
        let now = unix_now();
        let mut report = PollReport::default();
        for src in self.sources.iter() {
            match self.sync_source(src.as_ref(), now).await {
                Ok(n) => {
                    report.added += n;
                    self.stat(src.name(), |s| {
                        s.added += n as u64;
                        s.last_ok = true;
                    });
                }
                Err(e) => {
                    debug!(source = src.name(), ?e, "Bitcoin source failed");
                    self.stat(src.name(), |s| {
                        s.errors += 1;
                        s.last_ok = false;
                        s.last_error = Some(format!("{e:?}"));
                    });
                    report
                        .errors
                        .push((src.name().to_string(), format!("{e:?}")));
                }
            }
        }
        let change = {
            let mut chain = self.chain.write();
            let change = chain.select_best();
            chain.prune(self.config.keep_depth);
            change
        };
        if let Some(c) = &change {
            if c.disconnected.is_empty() {
                debug!(height = c.new_tip.0, hash = %display_hash(&c.new_tip.1), "new Bitcoin tip");
            } else {
                warn!(
                    depth = c.reorg_depth(),
                    fork = c.fork_height,
                    new_tip = c.new_tip.0,
                    "Bitcoin reorganization"
                );
            }
            let _ = self.events.send(c.clone());
        }
        if (report.added > 0 || change.is_some())
            && let Err(e) = self.save()
        {
            warn!(?e, "could not save Bitcoin headers");
        }
        report.change = change;
        report
    }

    /// Polls until `stop` resolves.
    pub async fn run(&self, stop: impl std::future::Future<Output = ()>) {
        tokio::pin!(stop);
        loop {
            self.poll_once().await;
            tokio::select! {
                _ = &mut stop => return,
                _ = tokio::time::sleep(self.config.poll_interval) => {}
            }
        }
    }

    /// Contentious splits by the AIP-2 rule, lowest fork point first.
    pub fn splits(&self) -> Vec<SplitInfo> {
        let chain = self.chain.read();
        let p = self.config.split;
        chain
            .branches()
            .into_iter()
            .filter(|b| !b.excluded && b.length >= p.min_branch_len)
            .filter(|b| {
                b.work.saturating_mul(p.work_denominator.into())
                    >= b.best_work.saturating_mul(p.work_numerator.into())
            })
            .map(|b| {
                let fork_mtp = chain
                    .best_at(b.fork_height)
                    .and_then(|e| e.mtp)
                    .unwrap_or(0);
                let ratio = if b.best_work.is_zero() {
                    f64::INFINITY
                } else {
                    u256_f64(b.work) / u256_f64(b.best_work)
                };
                SplitInfo {
                    branch: b,
                    fork_mtp,
                    work_ratio: ratio,
                }
            })
            .collect()
    }

    /// The status at round time `t_round` (`T(r)` of the round in progress).
    pub fn status(&self, t_round: u64) -> Status {
        if let Some(s) = self.splits().into_iter().next() {
            let threshold = t_round.saturating_sub(self.config.anchor_lag);
            // The anchor is the lowest height with MTP > threshold: it lies at or below the fork
            // point (shared by both branches) exactly while MTP(fork point) > threshold.
            return if u64::from(s.fork_mtp) > threshold {
                Status::Split(s)
            } else {
                Status::Halted(s)
            };
        }
        let chain = self.chain.read();
        let (height, hash) = chain.best_tip();
        let stats = self.stats.lock();
        if !stats.values().any(|s| s.last_ok) {
            return Status::Behind {
                local: height,
                remote: None,
            };
        }
        let missing = stats
            .values()
            .filter(|s| s.last_ok)
            .filter_map(|s| s.tip)
            .filter(|(_, h)| !chain.contains(h))
            .map(|(height, _)| height)
            .max();
        match missing {
            Some(remote) => Status::Behind {
                local: height,
                remote: Some(remote),
            },
            None => Status::Synced { height, hash },
        }
    }

    /// The client's authoring rule (fork design Section 10.1 and 10.2).
    pub fn authoring_allowed(&self, t_round: u64) -> Result<(), AuthoringBlocked> {
        if !self.is_validating() && !self.config.unsafe_header_only {
            return Err(AuthoringBlocked::HeaderOnly);
        }
        match self.status(t_round) {
            Status::Halted(s) => Err(AuthoringBlocked::Halted(Box::new(s))),
            _ => Ok(()),
        }
    }

    /// `anchor(r)` for a round whose `T(r)` is `t_round`, on the best chain, with `k`
    /// confirmations.
    pub fn anchor(&self, t_round: u64) -> AnchorStatus {
        if let Status::Halted(s) = self.status(t_round) {
            return AnchorStatus::Halted(s);
        }
        let chain = self.chain.read();
        let lookup = chain.with_mtp_window(|w| {
            sp_bitcoin_anchor::anchor_height(
                w,
                t_round,
                self.config.anchor_lag,
                self.config.confirmations,
            )
        });
        let anchor_ref = |h: u32| AnchorRef {
            height: h,
            hash: chain.best_hash_at(h).expect("lookup is inside the window"),
        };
        match lookup {
            AnchorLookup::Usable(h) => AnchorStatus::Usable(anchor_ref(h)),
            AnchorLookup::Unconfirmed(h) => AnchorStatus::Unconfirmed(anchor_ref(h)),
            AnchorLookup::NotYet => AnchorStatus::NotYet,
            AnchorLookup::WindowTooShort => AnchorStatus::WindowTooShort,
        }
    }

    /// Checks a received anchor for a round whose `T(r)` is `t_round` (fork design Section
    /// 6.2). For archived blocks pass `require_confirmations = false` (Section 7).
    pub fn check_anchor(
        &self,
        anchor: AnchorRef,
        t_round: u64,
        require_confirmations: bool,
    ) -> Result<(), AnchorCheckError> {
        let chain = self.chain.read();
        let e = chain.entry(&anchor.hash).ok_or(AnchorCheckError::Unknown)?;
        if e.height != anchor.height {
            return Err(AnchorCheckError::WrongHeight);
        }
        if !chain.is_on_best(&anchor.hash) {
            return Err(AnchorCheckError::NotOnBestChain);
        }
        chain
            .with_mtp_window(|w| {
                sp_bitcoin_anchor::check_anchor(
                    w,
                    anchor.height,
                    t_round,
                    self.config.anchor_lag,
                    self.config.confirmations,
                    require_confirmations,
                )
            })
            .map_err(AnchorCheckError::Rule)
    }

    /// Records a governance (or `--bitcoin-checkpoint`) checkpoint: the follower follows the
    /// most-work chain through it, and branches off it no longer count as splits. Fetches the
    /// checkpoint's header from the sources if it is not stored. Returns whether it was set.
    pub async fn set_checkpoint(&self, height: u32, hash: BlockHash) -> bool {
        if !self.chain.read().contains(&hash) {
            let now = unix_now();
            for src in self.sources.iter() {
                if self
                    .fetch_branch(src.as_ref(), hash, self.config.keep_depth, now)
                    .await
                    .is_ok_and(|n| n > 0)
                {
                    break;
                }
            }
        }
        let change = {
            let mut chain = self.chain.write();
            if !chain.set_governance_checkpoint(height, hash) {
                return false;
            }
            // The validating source's tip may be off the checkpoint's line.
            chain.set_preferred_tip(None);
            chain.select_best()
        };
        info!(height, hash = %display_hash(&hash), "Bitcoin checkpoint set");
        if let Some(c) = change {
            let _ = self.events.send(c);
        }
        let _ = self.save();
        true
    }
}

fn u256_f64(x: primitive_types::U256) -> f64 {
    let mut out = 0f64;
    for (i, limb) in x.0.iter().enumerate() {
        out += (*limb as f64) * 2f64.powi(64 * i as i32);
    }
    out
}

#[cfg(test)]
mod tests;
