//! A header-only Bitcoin chain from a checkpoint: proof of work, linkage, difficulty
//! retargeting, the median-time-past rule, most-work selection, every branch it has seen, and
//! reorganizations of the best chain.
//!
//! Hashes are in Bitcoin's internal byte order ([`BlockHash`]), as `sp-bitcoin-anchor` uses.

use parity_scale_codec::{Decode, Encode};
use primitive_types::U256;
use sp_bitcoin_anchor::{BlockHash, BtcHeader, MTP_SPAN, MtpWindow, median_time_past};
use std::collections::{HashMap, HashSet};

/// Blocks between difficulty adjustments.
pub const RETARGET_INTERVAL: u32 = 2_016;
/// Intended duration of [`RETARGET_INTERVAL`] blocks, in seconds.
pub const TARGET_TIMESPAN: u32 = 14 * 24 * 60 * 60;
/// How far a header's timestamp may be ahead of the local clock, in seconds.
pub const MAX_FUTURE_BLOCK_TIME: u32 = 2 * 60 * 60;

/// Which Bitcoin rules headers follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub enum Network {
    /// Bitcoin mainnet: retargeting every 2,016 blocks, clamped to a factor of 4.
    Mainnet,
    /// Regression test: highest allowed target (`0x207fffff`) and no retargeting, so tests can
    /// mine their own headers.
    Regtest,
}

impl Network {
    /// Highest target a header may have.
    pub fn pow_limit(self) -> U256 {
        match self {
            // 0x00000000ffff...ff
            Network::Mainnet => U256::MAX >> 32,
            // 0x7fffff00...00
            Network::Regtest => U256::from(0x7f_ffffu32) << 232,
        }
    }

    fn retargets(self) -> bool {
        matches!(self, Network::Mainnet)
    }

    /// Lowest version: every mainnet header since BIP 65 (height 388,381) has version 4 or more,
    /// and checkpoints are far above that.
    fn min_version(self) -> i32 {
        match self {
            Network::Mainnet => 4,
            Network::Regtest => 1,
        }
    }
}

/// The target encoded by `bits` (via `sp_bitcoin_anchor::target_from_bits`).
pub fn target(bits: u32) -> Option<U256> {
    sp_bitcoin_anchor::target_from_bits(bits).map(|t| U256::from_big_endian(&t))
}

/// Compact form of `target`, as Bitcoin Core's `GetCompact`.
pub fn compact_from_target(target: U256) -> u32 {
    let mut size = target.bits().div_ceil(8) as u32;
    let mut compact = if size <= 3 {
        (target.low_u64() << (8 * (3 - size))) as u32
    } else {
        (target >> (8 * (size - 3))).low_u32()
    };
    // The sign bit would be set: use one more byte of size
    if compact & 0x0080_0000 != 0 {
        compact >>= 8;
        size += 1;
    }
    compact | (size << 24)
}

/// Expected number of hashes for a block at `bits`: `2^256 / (target + 1)`, as Core's
/// `GetBlockProof`. Zero for invalid bits.
pub fn work_from_bits(bits: u32) -> U256 {
    match target(bits) {
        Some(t) => (!t / (t + U256::one())) + U256::one(),
        None => U256::zero(),
    }
}

/// The bits a header at a retarget height must have, as Core's `CalculateNextWorkRequired`.
pub fn retarget_bits(
    network: Network,
    parent_bits: u32,
    parent_time: u32,
    epoch_start_time: u32,
) -> u32 {
    if !network.retargets() {
        return parent_bits;
    }
    let timespan = (i64::from(parent_time) - i64::from(epoch_start_time)).clamp(
        i64::from(TARGET_TIMESPAN / 4),
        i64::from(TARGET_TIMESPAN) * 4,
    ) as u64;
    let limit = network.pow_limit();
    let Some(t) = target(parent_bits) else {
        return compact_from_target(limit);
    };
    // The target is below 2^224 and the factor below 2^23: no overflow
    let new = t * U256::from(timespan) / U256::from(TARGET_TIMESPAN);
    compact_from_target(new.min(limit))
}

/// Why a header was not added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderError {
    /// The parent is not in the store.
    UnknownParent,
    /// The parent is a checkpoint header other than the last: forks below the checkpoint are
    /// refused.
    ForksBelowCheckpoint,
    /// Version below the network's minimum.
    BadVersion,
    /// Bits differ from what the parent and retargeting require.
    BadBits,
    /// The hash is above the target, or the target above the network's limit.
    InsufficientWork,
    /// Timestamp not above the parent's median time past.
    TimeTooOld,
    /// Timestamp more than two hours ahead of the local clock (may be retried later).
    TimeTooNew,
}

/// Why a checkpoint is unusable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointError {
    /// Fewer than 11 headers: the first child's median time past needs them.
    TooShort,
    /// Headers do not link.
    NotLinked,
    /// A header fails proof of work.
    InsufficientWork,
    /// The last header is at a retarget height but `epoch_start_time` is not its time.
    BadEpochStart,
}

/// A trusted starting point: at least 11 consecutive headers.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct Checkpoint {
    /// Height of `headers[0]`.
    pub height: u32,
    /// Consecutive headers, oldest first.
    pub headers: Vec<BtcHeader>,
    /// Timestamp of the first block of the retarget period that contains the last header.
    pub epoch_start_time: u32,
    /// Chain work before `headers[0]`, big-endian (zero if unknown: only differences matter).
    pub base_work: [u8; 32],
}

impl Checkpoint {
    /// A checkpoint whose last header is at a retarget height, so its epoch start is its own
    /// time.
    pub fn at_retarget(height: u32, headers: Vec<BtcHeader>) -> Self {
        let epoch_start_time = headers.last().map(|h| h.time).unwrap_or_default();
        Self {
            height,
            headers,
            epoch_start_time,
            base_work: [0; 32],
        }
    }

    /// Height of the last header.
    pub fn tip_height(&self) -> u32 {
        self.height + self.headers.len() as u32 - 1
    }
}

/// A stored header and what its children's validation needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The header.
    pub header: BtcHeader,
    /// Its hash.
    pub hash: BlockHash,
    /// Its height.
    pub height: u32,
    /// Cumulative work up to and including it.
    pub chain_work: U256,
    /// Its median time past (`None` for the first ten checkpoint headers).
    pub mtp: Option<u32>,
    /// Time of the first block of its retarget period.
    pub epoch_start_time: u32,
    /// Reported invalid by a validating source, or descends from such a header.
    pub invalid: bool,
    /// Not on the governance checkpoint's line (AIP-2 Section 3, contentious splits).
    pub excluded: bool,
}

/// A change of the best tip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TipChange {
    /// Previous best tip.
    pub old_tip: (u32, BlockHash),
    /// New best tip.
    pub new_tip: (u32, BlockHash),
    /// Highest height the old and new best chains share.
    pub fork_height: u32,
    /// Headers that left the best chain, lowest first (empty unless a reorganization).
    pub disconnected: Vec<(u32, BlockHash)>,
}

impl TipChange {
    /// Depth of the reorganization: blocks removed from the old best chain.
    pub fn reorg_depth(&self) -> u32 {
        self.disconnected.len() as u32
    }
}

/// A known branch off the best chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    /// The branch's tip.
    pub tip: (u32, BlockHash),
    /// Highest height it shares with the best chain.
    pub fork_height: u32,
    /// Blocks past the fork point.
    pub length: u32,
    /// Work of the branch since the fork point.
    pub work: U256,
    /// Work of the best chain since the fork point.
    pub best_work: U256,
    /// Whether a validating source reported it invalid.
    pub invalid: bool,
    /// Whether the governance checkpoint excludes it.
    pub excluded: bool,
}

/// Result of [`HeaderChain::insert`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inserted {
    /// Already known.
    Known,
    /// Added at this height.
    Added(u32),
}

/// The header store and chain selection.
#[derive(Debug, Clone)]
pub struct HeaderChain {
    network: Network,
    entries: HashMap<BlockHash, Entry>,
    children: HashMap<BlockHash, Vec<BlockHash>>,
    /// `best[i]` is the best chain's header at `base + i`.
    best: Vec<BlockHash>,
    base: u32,
    /// Hashes of the checkpoint headers other than the last (no children allowed).
    sealed: HashSet<BlockHash>,
    preferred_tip: Option<BlockHash>,
    governance: Option<(u32, BlockHash)>,
    /// The governance checkpoint and its ancestors.
    governance_line: HashSet<BlockHash>,
}

/// Version of [`Snapshot`]'s encoding.
const SNAPSHOT_VERSION: u8 = 1;

/// What [`HeaderChain::snapshot`] stores: a checkpoint and the headers above it.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct Snapshot {
    /// Encoding version.
    pub version: u8,
    /// Network rules.
    pub network: Network,
    /// The checkpoint (the best chain's 11 lowest stored headers).
    pub checkpoint: Checkpoint,
    /// Every other stored header, by height.
    pub headers: Vec<BtcHeader>,
    /// Headers reported invalid.
    pub invalid: Vec<BlockHash>,
    /// The validating source's tip.
    pub preferred_tip: Option<BlockHash>,
    /// The governance checkpoint.
    pub governance: Option<(u32, BlockHash)>,
}

impl HeaderChain {
    /// A chain holding just the checkpoint.
    pub fn new(network: Network, checkpoint: Checkpoint) -> Result<Self, CheckpointError> {
        if checkpoint.headers.len() < MTP_SPAN {
            return Err(CheckpointError::TooShort);
        }
        let tip_height = checkpoint.tip_height();
        let last = checkpoint.headers.last().expect("checked above");
        if tip_height.is_multiple_of(RETARGET_INTERVAL) && checkpoint.epoch_start_time != last.time
        {
            return Err(CheckpointError::BadEpochStart);
        }
        let mut entries = HashMap::new();
        let mut best = Vec::new();
        let mut sealed = HashSet::new();
        let mut work = U256::from_big_endian(&checkpoint.base_work);
        for (i, h) in checkpoint.headers.iter().enumerate() {
            let hash = h.block_hash();
            if i > 0 && h.prev_blockhash != best[i - 1] {
                return Err(CheckpointError::NotLinked);
            }
            if !has_proof_of_work(network, h) {
                return Err(CheckpointError::InsufficientWork);
            }
            work += work_from_bits(h.bits);
            let mtp = (i + 1 >= MTP_SPAN).then(|| {
                let mut times = [0u32; MTP_SPAN];
                for (j, t) in times.iter_mut().enumerate() {
                    *t = checkpoint.headers[i + 1 - MTP_SPAN + j].time;
                }
                median_time_past(&times)
            });
            entries.insert(
                hash,
                Entry {
                    header: *h,
                    hash,
                    height: checkpoint.height + i as u32,
                    chain_work: work,
                    mtp,
                    epoch_start_time: checkpoint.epoch_start_time,
                    invalid: false,
                    excluded: false,
                },
            );
            if i + 1 < checkpoint.headers.len() {
                sealed.insert(hash);
            }
            best.push(hash);
        }
        Ok(Self {
            network,
            base: checkpoint.height,
            entries,
            children: HashMap::new(),
            best,
            sealed,
            preferred_tip: None,
            governance: None,
            governance_line: HashSet::new(),
        })
    }

    /// The network's rules.
    pub fn network(&self) -> Network {
        self.network
    }

    /// Number of stored headers, every branch included.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the store is empty (never: it holds the checkpoint).
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether `hash` is stored.
    pub fn contains(&self, hash: &BlockHash) -> bool {
        self.entries.contains_key(hash)
    }

    /// A stored header, on any branch.
    pub fn entry(&self, hash: &BlockHash) -> Option<&Entry> {
        self.entries.get(hash)
    }

    /// The best tip: height and hash.
    pub fn best_tip(&self) -> (u32, BlockHash) {
        (
            self.base + self.best.len() as u32 - 1,
            *self.best.last().expect("never empty"),
        )
    }

    /// The best chain's lowest stored height.
    pub fn base_height(&self) -> u32 {
        self.base
    }

    /// The best chain's hash at `height`.
    pub fn best_hash_at(&self, height: u32) -> Option<BlockHash> {
        height
            .checked_sub(self.base)
            .and_then(|i| self.best.get(i as usize))
            .copied()
    }

    /// The best chain's entry at `height`.
    pub fn best_at(&self, height: u32) -> Option<&Entry> {
        self.best_hash_at(height).and_then(|h| self.entries.get(&h))
    }

    /// Whether `hash` is on the best chain.
    pub fn is_on_best(&self, hash: &BlockHash) -> bool {
        self.entries
            .get(hash)
            .is_some_and(|e| self.best_hash_at(e.height) == Some(*hash))
    }

    fn recent_times(&self, parent: &Entry) -> [u32; MTP_SPAN] {
        let mut times = [0u32; MTP_SPAN];
        let mut cur = Some(parent);
        for t in times.iter_mut().rev() {
            match cur {
                Some(e) => {
                    *t = e.header.time;
                    cur = self.entries.get(&e.header.prev_blockhash);
                }
                // Only below a pruned base: never reached for headers we validate, since the
                // checkpoint and pruning keep at least 11 headers under the best tip.
                None => *t = 0,
            }
        }
        times
    }

    /// Validates `header` against its stored parent and stores it. `now` is the local clock
    /// (Unix seconds). The best chain does not change until [`Self::select_best`].
    pub fn insert(&mut self, header: BtcHeader, now: u64) -> Result<Inserted, HeaderError> {
        let hash = header.block_hash();
        if self.entries.contains_key(&hash) {
            return Ok(Inserted::Known);
        }
        if self.sealed.contains(&header.prev_blockhash) {
            return Err(HeaderError::ForksBelowCheckpoint);
        }
        let parent = self
            .entries
            .get(&header.prev_blockhash)
            .ok_or(HeaderError::UnknownParent)?;
        if header.version < self.network.min_version() {
            return Err(HeaderError::BadVersion);
        }
        let height = parent.height + 1;
        let expected_bits = if height.is_multiple_of(RETARGET_INTERVAL) {
            retarget_bits(
                self.network,
                parent.header.bits,
                parent.header.time,
                parent.epoch_start_time,
            )
        } else {
            parent.header.bits
        };
        if header.bits != expected_bits {
            return Err(HeaderError::BadBits);
        }
        if !has_proof_of_work(self.network, &header) {
            return Err(HeaderError::InsufficientWork);
        }
        let times = self.recent_times(parent);
        if header.time <= median_time_past(&times) {
            return Err(HeaderError::TimeTooOld);
        }
        if u64::from(header.time) > now.saturating_add(u64::from(MAX_FUTURE_BLOCK_TIME)) {
            return Err(HeaderError::TimeTooNew);
        }
        let mut own = [0u32; MTP_SPAN];
        own[..MTP_SPAN - 1].copy_from_slice(&times[1..]);
        own[MTP_SPAN - 1] = header.time;
        let excluded = parent.excluded
            || (self.governance.is_some_and(|(gh, _)| parent.height < gh)
                && !self.governance_line.contains(&hash));
        let entry = Entry {
            header,
            hash,
            height,
            chain_work: parent.chain_work + work_from_bits(header.bits),
            mtp: Some(median_time_past(&own)),
            epoch_start_time: if height.is_multiple_of(RETARGET_INTERVAL) {
                header.time
            } else {
                parent.epoch_start_time
            },
            invalid: parent.invalid,
            excluded,
        };
        self.children
            .entry(header.prev_blockhash)
            .or_default()
            .push(hash);
        self.entries.insert(hash, entry);
        Ok(Inserted::Added(height))
    }

    fn descendants(&self, root: BlockHash) -> Vec<BlockHash> {
        let mut out = vec![root];
        let mut i = 0;
        while i < out.len() {
            if let Some(c) = self.children.get(&out[i]) {
                out.extend(c.iter().copied());
            }
            i += 1;
        }
        out
    }

    /// Marks `hash` and its descendants invalid (a validating source said so). Returns whether
    /// it was known.
    pub fn mark_invalid(&mut self, hash: &BlockHash) -> bool {
        if !self.entries.contains_key(hash) {
            return false;
        }
        for h in self.descendants(*hash) {
            if let Some(e) = self.entries.get_mut(&h) {
                e.invalid = true;
            }
        }
        true
    }

    /// Prefers `tip` as the best tip (a validating source's active chain), or most work if
    /// `None`.
    pub fn set_preferred_tip(&mut self, tip: Option<BlockHash>) {
        self.preferred_tip = tip;
    }

    /// The governance checkpoint, if set.
    pub fn governance_checkpoint(&self) -> Option<(u32, BlockHash)> {
        self.governance
    }

    /// Sets the governance (or `--bitcoin-checkpoint`) checkpoint: from now on, only chains
    /// through it are eligible, and branches off its line are not splits. It must be stored.
    pub fn set_governance_checkpoint(&mut self, height: u32, hash: BlockHash) -> bool {
        match self.entries.get(&hash) {
            Some(e) if e.height == height => {}
            _ => return false,
        }
        let mut line = HashSet::new();
        let mut cur = Some(hash);
        while let Some(h) = cur {
            line.insert(h);
            cur = self.entries.get(&h).map(|e| e.header.prev_blockhash);
            if cur.is_some_and(|p| !self.entries.contains_key(&p)) {
                break;
            }
        }
        let keep: HashSet<BlockHash> = self.descendants(hash).into_iter().collect();
        for e in self.entries.values_mut() {
            e.excluded = !(line.contains(&e.hash) || keep.contains(&e.hash));
        }
        self.governance = Some((height, hash));
        self.governance_line = line;
        true
    }

    fn eligible(&self, e: &Entry) -> bool {
        !e.invalid && !e.excluded
    }

    /// Re-selects the best tip: the preferred tip if it is stored and eligible, otherwise the
    /// eligible header with the most work (the current tip on a tie). Returns the change, if any.
    pub fn select_best(&mut self) -> Option<TipChange> {
        let (old_height, old_hash) = self.best_tip();
        let current = &self.entries[&old_hash];
        let target = match self
            .preferred_tip
            .and_then(|p| self.entries.get(&p))
            .filter(|e| self.eligible(e))
        {
            Some(p) => p.hash,
            None => {
                let mut best = if self.eligible(current) {
                    Some(current)
                } else {
                    None
                };
                for e in self.entries.values() {
                    if self.eligible(e) && best.is_none_or(|b| e.chain_work > b.chain_work) {
                        best = Some(e);
                    }
                }
                best?.hash
            }
        };
        if target == old_hash {
            return None;
        }
        // Path from the target back to the best chain.
        let mut path = Vec::new();
        let mut cur = self.entries.get(&target)?;
        while self.best_hash_at(cur.height) != Some(cur.hash) {
            path.push(cur.hash);
            cur = self.entries.get(&cur.header.prev_blockhash)?;
        }
        let fork_height = cur.height;
        let keep = (fork_height - self.base + 1) as usize;
        let disconnected = self.best[keep..]
            .iter()
            .enumerate()
            .map(|(i, h)| (fork_height + 1 + i as u32, *h))
            .collect();
        self.best.truncate(keep);
        self.best.extend(path.into_iter().rev());
        Some(TipChange {
            old_tip: (old_height, old_hash),
            new_tip: self.best_tip(),
            fork_height,
            disconnected,
        })
    }

    /// Branches off the best chain: one per stored header that has no children and is not on
    /// the best chain.
    pub fn branches(&self) -> Vec<Branch> {
        let best_tip = &self.entries[self.best.last().expect("never empty")];
        let mut out = Vec::new();
        for e in self.entries.values() {
            if self.children.contains_key(&e.hash) || self.is_on_best(&e.hash) {
                continue;
            }
            let mut cur = e;
            let mut invalid = false;
            let mut ok = true;
            while self.best_hash_at(cur.height) != Some(cur.hash) {
                invalid |= cur.invalid;
                match self.entries.get(&cur.header.prev_blockhash) {
                    Some(p) => cur = p,
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                continue;
            }
            out.push(Branch {
                tip: (e.height, e.hash),
                fork_height: cur.height,
                length: e.height - cur.height,
                work: e.chain_work - cur.chain_work,
                best_work: best_tip.chain_work - cur.chain_work,
                invalid,
                excluded: e.excluded,
            });
        }
        out.sort_by_key(|b| (b.fork_height, b.tip.0));
        out
    }

    /// The best chain's median times past from the lowest height that has one.
    pub fn mtps(&self) -> (u32, Vec<u32>) {
        let mut first = None;
        let mut mtps = Vec::with_capacity(self.best.len());
        for (i, h) in self.best.iter().enumerate() {
            if let Some(m) = self.entries[h].mtp {
                first.get_or_insert(self.base + i as u32);
                mtps.push(m);
            }
        }
        (first.unwrap_or(self.base), mtps)
    }

    /// Runs `f` on the best chain's [`MtpWindow`].
    pub fn with_mtp_window<R>(&self, f: impl FnOnce(MtpWindow<'_>) -> R) -> R {
        let (first_height, mtps) = self.mtps();
        f(MtpWindow {
            first_height,
            mtps: &mtps,
        })
    }

    /// Drops headers more than `keep` below the best tip (at least 2 × 11 are kept), on every
    /// branch. Returns how many were dropped.
    pub fn prune(&mut self, keep: u32) -> usize {
        let keep = keep.max(2 * MTP_SPAN as u32);
        let (tip, _) = self.best_tip();
        let cutoff = tip.saturating_sub(keep);
        if cutoff <= self.base {
            return 0;
        }
        let drop: Vec<BlockHash> = self
            .entries
            .values()
            .filter(|e| e.height < cutoff)
            .map(|e| e.hash)
            .collect();
        for h in &drop {
            self.entries.remove(h);
            self.children.remove(h);
            self.sealed.remove(h);
        }
        self.best.drain(..(cutoff - self.base) as usize);
        self.base = cutoff;
        drop.len()
    }

    /// The store as a [`Snapshot`]: the best chain's 11 lowest headers as the checkpoint, and
    /// every other header. Branches that fork inside those 11 are left out.
    pub fn snapshot(&self) -> Snapshot {
        let cp_hashes = &self.best[..MTP_SPAN];
        let first = &self.entries[&cp_hashes[0]];
        let last = &self.entries[&cp_hashes[MTP_SPAN - 1]];
        let base_work = first.chain_work - work_from_bits(first.header.bits);
        let checkpoint = Checkpoint {
            height: self.base,
            headers: cp_hashes.iter().map(|h| self.entries[h].header).collect(),
            epoch_start_time: last.epoch_start_time,
            base_work: base_work.to_big_endian(),
        };
        let cp_top = self.base + MTP_SPAN as u32 - 1;
        let mut rest: Vec<&Entry> = self
            .entries
            .values()
            .filter(|e| e.height > cp_top)
            .collect();
        rest.sort_by_key(|e| e.height);
        Snapshot {
            version: SNAPSHOT_VERSION,
            network: self.network,
            checkpoint,
            headers: rest.iter().map(|e| e.header).collect(),
            invalid: self
                .entries
                .values()
                .filter(|e| {
                    e.invalid
                        && self
                            .entries
                            .get(&e.header.prev_blockhash)
                            .is_none_or(|p| !p.invalid)
                })
                .map(|e| e.hash)
                .collect(),
            preferred_tip: self.preferred_tip,
            governance: self.governance,
        }
    }

    /// Rebuilds a chain from a snapshot, re-validating every header (except the clock check).
    pub fn from_snapshot(s: Snapshot) -> Result<Self, CheckpointError> {
        let mut chain = Self::new(s.network, s.checkpoint)?;
        for h in s.headers {
            // Headers whose parents fork inside the checkpoint are skipped.
            let _ = chain.insert(h, u64::MAX);
        }
        for h in &s.invalid {
            chain.mark_invalid(h);
        }
        if let Some((height, hash)) = s.governance {
            chain.set_governance_checkpoint(height, hash);
        }
        chain.preferred_tip = s.preferred_tip;
        chain.select_best();
        Ok(chain)
    }
}

/// Whether the header's hash is at most its target, and its target at most the network's limit.
pub fn has_proof_of_work(network: Network, header: &BtcHeader) -> bool {
    target(header.bits).is_some_and(|t| {
        t <= network.pow_limit()
            && U256::from_big_endian(&header.block_hash().to_display_bytes()) <= t
    })
}

/// Encodes a snapshot for a file or the node's aux storage.
pub fn encode_snapshot(s: &Snapshot) -> Vec<u8> {
    s.encode()
}

/// Decodes [`encode_snapshot`]'s output; `None` if malformed or of another version.
pub fn decode_snapshot(mut bytes: &[u8]) -> Option<Snapshot> {
    let s = Snapshot::decode(&mut bytes).ok()?;
    (s.version == SNAPSHOT_VERSION && bytes.is_empty()).then_some(s)
}
