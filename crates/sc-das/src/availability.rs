//! A node's own availability loop (PoC-4 step 4): it samples every `Pending` segment, re-samples
//! segments it found unavailable with back-off, and, at a reconstructor, reconstructs a segment
//! on its own when the chain marks it `Live` and it has evidence that samplers fail on it.
//!
//! **Trigger** (AIP-7 Section 5, *Reconstructors*). A reconstructor starts reconstructing a
//! segment when the chain feed reports `mark_live` for it ([`PendingFeed::mark_live`]) and
//! either
//! - (a) its own sampling of the segment failed and it has not found it available since, or
//! - (b) at least [`ReconstructPolicy::evidence_peers`] distinct peers asked it for samples of
//!   rows of the segment that it does not hold. Samplers ask reconstructors only after every
//!   custodian of a row failed, so these requests are evidence that some nodes cannot sample
//!   the segment, even if the adversary serves the reconstructor itself. No new message is
//!   needed.
//!
//! **Attempt.** Collect the rows it lacks from custodians and other reconstructors for
//! [`ReconstructPolicy::collect_window`]; with at least 128 rows, decode, check its share of
//! the missing rows against their committed roots, re-seed custodians, and count the segment as available to
//! itself; it then serves the recovered rows' samples as a fallback. With fewer than 128 rows,
//! wait [`ReconstructPolicy::backoff`] (doubling) and try again, at most
//! [`ReconstructPolicy::max_attempts`] times; rows already collected are kept, so a later attempt
//! only asks for the rows still missing. At most [`ReconstructPolicy::max_concurrent`]
//! reconstructions run at once at a node.
//!
//! Optionally ([`ReconstructPolicy::early`]) a reconstructor starts before `mark_live`, as soon
//! as the trigger's other conditions hold: it only collects rows ([`EarlyStart::Collect`]), so
//! that the attempt at `mark_live` only decodes, or it reconstructs at once
//! ([`EarlyStart::Reconstruct`]). `mark_live` comes at least `D_s` (about 600 s) after a
//! segment becomes `Pending`, verdicts after at most `T_s` (30 s).
//!
//! **Several reconstructors.** With [`ReconstructPolicy::split`], each reconstructor computes
//! re-encodes, checks and re-seeds only its share of the missing rows: those for which a
//! hash of (segment, row, its peer ID) is highest among the reconstructors it knows (rendezvous
//! hashing, [`DasNode::reconstruction_share`]). Later it pulls the
//! other missing rows from the other reconstructors and computes any that are still missing (a
//! reconstructor that did not start, left, or failed). The wait is twice the time the others
//! should need:
//! this node's collection time plus re-encoding the rows left to them
//! ([`ReconstructPolicy::row_estimate`] per row and thread), and at least
//! [`ReconstructPolicy::cover_after`].
//!
//! **Re-sampling.** Every node re-samples a segment it found unavailable while the segment stays
//! in the feed: after [`DasConfig::resample_backoff`], doubling up to
//! [`DasConfig::resample_backoff_max`], with jitter. Each round draws fresh samples. This is
//! how nodes that were not convinced become convinced once the data is re-seeded or served by a
//! reconstructor.
//!
//! [`PendingFeed::mark_live`]: crate::segments::PendingFeed::mark_live
//! [`DasConfig::resample_backoff`]: crate::node::DasConfig::resample_backoff
//! [`DasConfig::resample_backoff_max`]: crate::node::DasConfig::resample_backoff_max

use crate::node::{DasNode, EarlyStart, ReconstructPolicy};
use crate::segments::SegmentAnnouncement;
use rand::RngExt;
use rand::seq::SliceRandom;
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use subspace_core_primitives::hashes::blake3_hash;
use subspace_das::grid::SOURCE_ROWS;
use subspace_das::{DataIndex, ROWS, RowIndex};
use subspace_networking::libp2p::PeerId;
use subspace_networking::protocols::request_response::handlers::das::{
    DasReconstructionEvent, DasReconstructionNotice,
};
use tokio::sync::OwnedSemaphorePermit;
use tokio::task::JoinHandle;

/// A node's budget for re-sampling segments it found unavailable (PoC-4 step 5). First rounds
/// are not limited: every `Pending` segment gets a verdict. Due re-sampling rounds start in
/// order of priority: segments a block marked `Live` first; then by the share of rows that failed
/// in the segment's last round, in eighths, smallest first (a segment that cannot be
/// reconstructed lacks more than half of its rows, so about half of a round's rows or more fail
/// on it, while a recoverable segment that a few custodians withhold fails on few); then the
/// newest. A round held back for [`ResampleBudget::max_defer`] goes first, and so does one that a
/// reconstructor's "recovered" notice moved forward ([`ReconstructPolicy::notices`]).
///
/// First rounds (PoC-4 step 6) are bounded separately: at most
/// [`ResampleBudget::first_segments`] at a time, oldest first, and re-sampling rounds that are not
/// overdue wait while first rounds are queued. A burst of new `Pending` segments otherwise
/// overloads the network (step 5: 0–2 of 48 nodes convinced at the verdict when 13 segments
/// arrived within 36 s). `T_s` counts from the start of a segment's first round, so queuing does
/// not shorten it; `D_s` (about 600 s) leaves time for the queue.
#[derive(Debug, Clone)]
pub struct ResampleBudget {
    /// Segments re-sampled at a time (0: no bound)
    pub max_segments: usize,
    /// Sample requests per minute spent on re-sampling rounds, as a token bucket holding at most
    /// one minute's worth (0: no bound). A round is charged its previous round's requests when
    /// it starts, and the difference when it ends.
    pub requests_per_minute: u64,
    /// A due round held back this long goes ahead of all others (no segment starves; the bounds
    /// above still apply)
    pub max_defer: Duration,
    /// First sampling rounds at a time (0: no bound, step 5's behaviour)
    pub first_segments: usize,
}

impl Default for ResampleBudget {
    fn default() -> Self {
        Self {
            max_segments: 4,
            requests_per_minute: 600,
            max_defer: Duration::from_secs(120),
            first_segments: 4,
        }
    }
}

impl ResampleBudget {
    /// No budget (step 4's behaviour).
    pub fn unbounded() -> Self {
        Self {
            max_segments: 0,
            requests_per_minute: 0,
            max_defer: Duration::from_secs(120),
            first_segments: 0,
        }
    }
}

/// At a reconstructor: requests for samples of rows of a segment it does not hold.
#[derive(Debug, Clone, Default)]
pub struct Evidence {
    /// Distinct peers that asked (bounded)
    pub peers: HashSet<PeerId>,
    /// Rows they asked for
    pub rows: BTreeSet<RowIndex>,
}

/// How a node came to find a segment available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvailableBy {
    /// All samples verified and custody rows held
    Sampling,
    /// This node decoded the segment from at least 128 checked rows (a reconstructor)
    Reconstruction,
}

/// What started a reconstruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// `mark_live` while the node's own sampling of the segment failed
    OwnSampling,
    /// `mark_live` and sample requests from other peers for rows the node lacks
    Evidence,
}

/// A reconstructor's work on one segment.
#[derive(Debug, Clone, Default)]
pub struct ReconstructionStatus {
    /// First trigger
    pub triggered_at: Option<Instant>,
    /// What triggered it
    pub trigger: Option<Trigger>,
    /// Attempts started
    pub attempts: u32,
    /// An attempt is running
    pub running: bool,
    /// Given up after [`ReconstructPolicy::max_attempts`] attempts with fewer than 128 rows
    pub gave_up: bool,
    /// Decoded and re-seeded
    pub done: bool,
    /// When the first attempt that decoded finished (decode, own share, re-seed)
    pub done_at: Option<Instant>,
    /// Earliest start of the next attempt
    pub next_attempt: Option<Instant>,
    /// Rows held after the last collection
    pub held: usize,
    /// Rows this node recovered and checked, in its own share
    pub recovered: Vec<RowIndex>,
    /// Rows it recovered later, covering for other reconstructors
    pub covered: Vec<RowIndex>,
    /// Rows missing after collection that were left to other reconstructors
    pub left_to_others: usize,
    /// Of those, rows pulled from them when covering
    pub pulled_from_others: usize,
    /// Rows accepted by custodians on re-seeding
    pub reseed_accepted: usize,
    /// Rows collected before `mark_live` ([`EarlyStart::Collect`])
    pub prefetched: Option<usize>,
    /// A collection before `mark_live` is running
    pub prefetching: bool,
    /// Trigger (b) confirmations run (pulls of rows that other peers asked for)
    pub confirmations: u32,
    /// Of those, confirmations in which every row was obtained (evidence dismissed)
    pub dismissed: u32,
    /// Rows pulled by confirmations
    pub confirm_pulled: usize,
    /// A confirmation is running
    pub confirming: bool,
    /// A confirmation found a row it could not obtain: trigger (b) holds
    pub evidence_confirmed: bool,
    /// When a confirmation first found a row it could not obtain
    pub confirmed_at: Option<Instant>,
    /// Earliest start of the next confirmation
    pub next_confirm: Option<Instant>,
}

/// A node's view of one pending segment.
#[derive(Debug, Clone, Default)]
pub struct SegmentStatus {
    /// Start of the first sampling round
    pub first_sampling: Option<Instant>,
    /// End of the first sampling round, and whether it found the segment available
    pub first_verdict: Option<(Instant, bool)>,
    /// When the node found the segment available
    pub available_at: Option<Instant>,
    /// How
    pub available_by: Option<AvailableBy>,
    /// Sampling rounds finished
    pub rounds: u32,
    /// Sample requests over all rounds
    pub requests: u64,
    /// Failed sample requests over all rounds
    pub failed_requests: u64,
    /// Sample requests to reconstructors over all rounds
    pub fallbacks: u64,
    /// A sampling round is running
    pub sampling: bool,
    /// Earliest start of the next round
    pub next_sample: Option<Instant>,
    /// Sample requests in rounds after the first
    pub resample_requests: u64,
    /// Requests of the last round
    pub last_requests: u64,
    /// Rows sampled and rows failed in the last round
    pub last_rows: (usize, usize),
    /// A due re-sampling round is held back by the budget
    pub deferred: bool,
    /// Requests charged to the budget at the start of the running round
    pub charged: u64,
    /// When a due re-sampling round was first held back by the budget
    pub deferred_since: Option<Instant>,
    /// When the driver first saw the segment
    pub seen: Option<Instant>,
    /// The first round was held back by [`ResampleBudget::first_segments`]
    pub first_deferred: bool,
    /// A reconstructor's "recovered" notice moved the next round forward
    pub notified: bool,
    /// "Recovered" notices received for the segment
    pub notices: u32,
    /// Reconstructors whose "recovered" notice was counted
    pub notified_by: Vec<PeerId>,
    /// Reconstruction (reconstructors only)
    pub reconstruction: ReconstructionStatus,
}

/// The reconstructor among `reconstructors` that recovers and re-seeds a missing row: the one
/// with the highest rendezvous weight ([`DasNode::reconstruction_share`]).
pub fn share_owner(
    data_index: DataIndex,
    row: RowIndex,
    reconstructors: &[PeerId],
) -> Option<PeerId> {
    reconstructors
        .iter()
        .max_by_key(|p| (share_weight(data_index, row, p), p.to_bytes()))
        .copied()
}

/// Rendezvous weight of a reconstructor for a missing row.
fn share_weight(data_index: DataIndex, row: RowIndex, peer: &PeerId) -> [u8; 32] {
    let mut input = b"aip7-reconstruct".to_vec();
    input.extend_from_slice(&data_index.0.to_le_bytes());
    input.push(row.0);
    input.extend_from_slice(&peer.to_bytes());
    *blake3_hash(&input)
}

impl DasNode {
    /// Start the node's availability loop ([`crate::availability`]): sample every pending
    /// segment, re-sample those found unavailable with back-off, and, if the node is a
    /// reconstructor, reconstruct on the trigger. Abort the handle to stop it (rounds and
    /// reconstructions already running finish on their own).
    pub fn start_driver(self: &Arc<Self>) -> JoinHandle<()> {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                let Some(das) = weak.upgrade() else {
                    return;
                };
                das.driver_tick();
                let tick = das.config.driver_tick;
                drop(das);
                tokio::time::sleep(tick).await;
            }
        })
    }

    /// This node's view of a pending segment, if the driver has seen it.
    pub fn segment_status(&self, data_index: DataIndex) -> Option<SegmentStatus> {
        self.status.lock().get(&data_index).cloned()
    }

    /// Forget all segment state (between measurements).
    pub fn clear_segment_status(&self) {
        self.status.lock().clear();
        self.evidence.lock().clear();
    }

    /// Distinct peers that asked this reconstructor for samples of rows of a segment it did not
    /// hold.
    pub fn fallback_evidence(&self, data_index: DataIndex) -> usize {
        self.evidence
            .lock()
            .get(&data_index)
            .map_or(0, |e| e.peers.len())
    }

    pub(crate) fn note_fallback_miss(&self, data_index: DataIndex, row: RowIndex, peer: PeerId) {
        self.metrics.fallback_misses.fetch_add(1, Ordering::Relaxed);
        if self.feed.get(data_index).is_none() {
            return;
        }
        let mut evidence = self.evidence.lock();
        let e = evidence.entry(data_index).or_default();
        // Only the count up to the threshold matters; bound the set.
        if e.peers.len() < 64 {
            e.peers.insert(peer);
        }
        e.rows.insert(row);
        drop(evidence);
        let mut askers = self.askers.lock();
        let a = askers.entry(data_index).or_default();
        if a.len() < 512 {
            a.insert(peer);
        }
    }

    /// Send a reconstruction notice about a segment to peers (in the background).
    pub(crate) fn send_notices(
        self: &Arc<Self>,
        data_index: DataIndex,
        event: DasReconstructionEvent,
        peers: Vec<PeerId>,
    ) {
        let me = self.id();
        for peer in peers.into_iter().filter(|p| *p != me) {
            let das = Arc::clone(self);
            das.metrics.notices_sent.fetch_add(1, Ordering::Relaxed);
            tokio::spawn(async move {
                let notice = DasReconstructionNotice {
                    data_index: data_index.0,
                    event,
                };
                let addresses = das.custody.addresses(&peer);
                let _ = tokio::time::timeout(
                    Duration::from_secs(10),
                    das.node().send_generic_request(peer, addresses, notice),
                )
                .await;
            });
        }
    }

    /// A reconstruction notice from `peer`. Only notices from reconstructors this node knows for
    /// the segment count, and a "recovered" notice moves a round forward once per segment and
    /// reconstructor, so a stranger cannot make the node sample.
    pub(crate) fn handle_notice(&self, peer: PeerId, notice: DasReconstructionNotice) {
        let d = DataIndex(notice.data_index);
        if self.feed.get(d).is_none() || !self.reconstructors_for(d).contains(&peer) {
            return;
        }
        match notice.event {
            DasReconstructionEvent::Started => {
                if self.started_by.lock().entry(d).or_default().insert(peer) {
                    self.metrics
                        .started_received
                        .fetch_add(1, Ordering::Relaxed);
                }
            }
            DasReconstructionEvent::Recovered => {
                let now = Instant::now();
                let mut status = self.status.lock();
                let Some(st) = status.get_mut(&d) else {
                    return;
                };
                if st.notified_by.contains(&peer) {
                    return;
                }
                st.notified_by.push(peer);
                st.notices += 1;
                if st.available_at.is_none() && st.rounds > 0 && !st.sampling && !st.notified {
                    st.next_sample = Some(now);
                    st.notified = true;
                    self.metrics
                        .recovered_received
                        .fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    /// The missing rows this reconstructor checks and re-seeds (all of them without
    /// [`ReconstructPolicy::split`] or other reconstructors): by rendezvous hashing, the rows for
    /// which `blake3("aip7-reconstruct" ‖ data_index ‖ row ‖ peer)` is highest for this node
    /// among the reconstructors it knows.
    ///
    /// Not by closeness to the row's custody key: rows are captured because their custody keys
    /// share the same `r_c` closest nodes, so they lie close together in key space, and a split
    /// by closeness gives a whole captured cluster to one reconstructor (observed in this step:
    /// 14 of 14 and 6 of 8 rows to one of two reconstructors).
    pub fn reconstruction_share(
        &self,
        data_index: DataIndex,
        missing: &[RowIndex],
    ) -> HashSet<RowIndex> {
        let me = self.id();
        // With notices, only reconstructors that said they started on the segment get a share: a
        // known reconstructor that never starts would otherwise hold its share until the cover
        // check.
        let started = self.notices.load(Ordering::Relaxed).then(|| {
            self.started_by
                .lock()
                .get(&data_index)
                .cloned()
                .unwrap_or_default()
        });
        let others: Vec<PeerId> = self
            .reconstructors_for(data_index)
            .into_iter()
            .filter(|&p| p != me && started.as_ref().is_none_or(|s| s.contains(&p)))
            .collect();
        if !self.config.reconstruct.split || others.is_empty() {
            return missing.iter().copied().collect();
        }
        let mut all = others;
        all.push(me);
        missing
            .iter()
            .copied()
            .filter(|&row| share_owner(data_index, row, &all) == Some(me))
            .collect()
    }

    fn driver_tick(self: &Arc<Self>) {
        let now = Instant::now();
        self.discovery_tick(now);
        let pending = self.feed.pending();
        let ids: HashSet<DataIndex> = pending.iter().map(|s| s.data_index).collect();
        self.evidence.lock().retain(|d, _| ids.contains(d));
        self.askers.lock().retain(|d, _| ids.contains(d));
        self.started_by.lock().retain(|d, _| ids.contains(d));
        let mut to_sample = Vec::new();
        let mut to_reconstruct = Vec::new();
        let mut to_prefetch = Vec::new();
        let mut to_confirm = Vec::new();
        let mut due_resample = Vec::new();
        let mut due_first = Vec::new();
        let mut candidates = Vec::new();
        // Live first; then the share of the last round's rows that failed, in eighths, smallest
        // first (a segment that cannot be reconstructed lacks more than half of its rows, so
        // about half of a round's rows or more fail on it; a recoverable one that some
        // custodians withhold fails on few); then the newest.
        let priority = |status: &std::collections::HashMap<DataIndex, SegmentStatus>,
                        segment: &SegmentAnnouncement| {
            let live = self.feed.live_since(segment.data_index).is_some();
            let (rows, failed) = status
                .get(&segment.data_index)
                .map_or((0, 0), |st| st.last_rows);
            let eighths = (8 * failed).checked_div(rows).unwrap_or(8);
            (live, std::cmp::Reverse(eighths), segment.data_index)
        };
        {
            let mut status = self.status.lock();
            status.retain(|d, _| ids.contains(d));
            for segment in pending {
                let d = segment.data_index;
                let st = status.entry(d).or_default();
                st.seen.get_or_insert(now);
                if self.inconsistent_since(d).is_some() {
                    // A valid fraud proof: unavailable for good (AIP-7 Section 4).
                    continue;
                }
                if st.available_at.is_none()
                    && !st.sampling
                    && st.next_sample.is_none_or(|t| now >= t)
                {
                    if st.rounds == 0 {
                        due_first.push(segment.clone());
                    } else {
                        due_resample.push(segment.clone());
                    }
                }
                if !self.is_reconstructor() || !self.trigger_enabled.load(Ordering::Relaxed) {
                    continue;
                }
                let early = *self.early.lock();
                if self.feed.live_since(d).is_none() && early != EarlyStart::Reconstruct {
                    let r = &mut st.reconstruction;
                    if early == EarlyStart::Collect
                        && st.available_at.is_none()
                        && st.rounds > 0
                        && r.prefetched.is_none()
                        && !r.prefetching
                    {
                        r.prefetching = true;
                        to_prefetch.push(d);
                    }
                    continue;
                }
                let r = &st.reconstruction;
                if r.prefetching
                    || r.running
                    || r.done
                    || r.gave_up
                    || r.next_attempt.is_some_and(|t| now < t)
                {
                    continue;
                }
                if r.confirming {
                    continue;
                }
                let policy = &self.config.reconstruct;
                let own_failed = st.available_at.is_none() && st.rounds > 0;
                let evidence =
                    r.evidence_confirmed || self.fallback_evidence(d) >= policy.evidence_peers;
                let trigger = if own_failed {
                    Trigger::OwnSampling
                } else if evidence {
                    // Requests alone are cheap to fake: confirm them first by pulling some of the
                    // rows asked for, unless a confirmation already found one unobtainable.
                    if self.confirm_rows.load(Ordering::Relaxed) > 0 && !r.evidence_confirmed {
                        if r.next_confirm.is_none_or(|t| now >= t) {
                            st.reconstruction.confirming = true;
                            to_confirm.push(d);
                        }
                        continue;
                    }
                    Trigger::Evidence
                } else {
                    continue;
                };
                candidates.push((segment.clone(), trigger));
            }
            // Triggered segments take the node's reconstruction permits in the order of the
            // re-sampling priority ([`ResampleBudget`]), so that a segment that cannot be
            // reconstructed does not hold the permit while a recoverable one waits.
            candidates.sort_by_key(|(s, _)| std::cmp::Reverse(priority(&status, s)));
            for (segment, trigger) in candidates {
                let Ok(permit) = Arc::clone(&self.reconstructions).try_acquire_owned() else {
                    // At the bound: try again on a later tick.
                    break;
                };
                let d = segment.data_index;
                let r = &mut status.get_mut(&d).expect("inserted above").reconstruction;
                r.running = true;
                r.attempts += 1;
                r.triggered_at.get_or_insert(now);
                r.trigger.get_or_insert(trigger);
                to_reconstruct.push((d, r.attempts, permit));
            }
            // First rounds: oldest first, at most `first_segments` at a time.
            let budget = self.resample_budget.read().clone();
            let mut first_running = status
                .values()
                .filter(|st| st.sampling && st.rounds == 0)
                .count();
            due_first.sort_by_key(|s| (status[&s.data_index].seen, s.data_index));
            let mut first_queued = false;
            for segment in due_first {
                let st = status.get_mut(&segment.data_index).expect("inserted above");
                if budget.first_segments > 0 && first_running >= budget.first_segments {
                    first_queued = true;
                    if !st.first_deferred {
                        st.first_deferred = true;
                        self.metrics.first_deferred.fetch_add(1, Ordering::Relaxed);
                    }
                    continue;
                }
                st.sampling = true;
                st.first_sampling.get_or_insert(now);
                first_running += 1;
                to_sample.push(segment);
            }
            // Re-sampling rounds that are due, within the budget, by priority.
            let mut tokens = self.budget.lock();
            if budget.requests_per_minute > 0 {
                let rate = budget.requests_per_minute as f64;
                let refill = now.saturating_duration_since(tokens.1).as_secs_f64() / 60.0 * rate;
                tokens.0 = (tokens.0 + refill).min(rate);
                tokens.1 = now;
            }
            let mut running = status
                .values()
                .filter(|st| st.sampling && st.rounds > 0)
                .count();
            let ahead = |st: &SegmentStatus| {
                st.notified
                    || st
                        .deferred_since
                        .is_some_and(|t| now.saturating_duration_since(t) >= budget.max_defer)
            };
            due_resample.sort_by_key(|s| {
                std::cmp::Reverse((ahead(&status[&s.data_index]), priority(&status, s)))
            });
            for segment in due_resample {
                let st = status.get_mut(&segment.data_index).expect("inserted above");
                // While first rounds are queued, only rounds that go ahead of the queue start.
                let within = (budget.max_segments == 0 || running < budget.max_segments)
                    && (budget.requests_per_minute == 0 || tokens.0 > 0.0)
                    && (!first_queued || ahead(st));
                if !within {
                    if !st.deferred {
                        st.deferred = true;
                        st.deferred_since = Some(now);
                        self.metrics
                            .resample_deferred
                            .fetch_add(1, Ordering::Relaxed);
                    }
                    continue;
                }
                st.deferred = false;
                st.deferred_since = None;
                st.notified = false;
                st.sampling = true;
                if budget.requests_per_minute > 0 {
                    st.charged = st.last_requests.max(1);
                    tokens.0 -= st.charged as f64;
                }
                running += 1;
                to_sample.push(segment);
            }
        }
        for d in to_confirm {
            let das = Arc::clone(self);
            tokio::spawn(async move { das.confirm_evidence(d).await });
        }
        for segment in to_sample {
            let das = Arc::clone(self);
            tokio::spawn(async move { das.sampling_round(segment).await });
        }
        for d in to_prefetch {
            let das = Arc::clone(self);
            tokio::spawn(async move {
                let window = das.config.reconstruct.collect_window;
                let report = das.collect_segment(d, Instant::now() + window).await;
                das.update_reconstruction(d, |st| {
                    st.reconstruction.prefetching = false;
                    st.reconstruction.prefetched = Some(report.pulled);
                });
            });
        }
        for (d, attempt, permit) in to_reconstruct {
            let das = Arc::clone(self);
            tokio::spawn(async move { das.reconstruction_attempt(d, attempt, permit).await });
        }
    }

    async fn sampling_round(self: Arc<Self>, segment: SegmentAnnouncement) {
        let report = self.sample_segment(&segment).await;
        let now = Instant::now();
        let mut status = self.status.lock();
        let Some(st) = status.get_mut(&segment.data_index) else {
            return;
        };
        st.sampling = false;
        if st.rounds > 0 {
            self.metrics.resample_rounds.fetch_add(1, Ordering::Relaxed);
            self.metrics
                .resample_requests
                .fetch_add(report.requests, Ordering::Relaxed);
            st.resample_requests += report.requests;
            if self.resample_budget.read().requests_per_minute > 0 {
                let mut tokens = self.budget.lock();
                tokens.0 += st.charged as f64 - report.requests as f64;
            }
            st.charged = 0;
        }
        st.last_requests = report.requests;
        st.last_rows = (report.rows, report.failed_rows.len());
        st.rounds += 1;
        st.requests += report.requests;
        st.failed_requests += report.failed_requests;
        st.fallbacks += report.fallbacks;
        st.first_verdict.get_or_insert((now, report.available()));
        if report.available() {
            st.available_at.get_or_insert(now);
            st.available_by.get_or_insert(AvailableBy::Sampling);
            st.next_sample = None;
        } else if st.available_at.is_none() {
            let base = self.config.resample_backoff * 2u32.pow((st.rounds - 1).min(8));
            let wait = base
                .min(self.config.resample_backoff_max)
                .mul_f64(rand::rng().random_range(0.8..1.2));
            st.next_sample = Some(now + wait);
        }
    }

    /// Trigger (b) confirmation: pull up to [`ReconstructPolicy::confirm_rows`] of the rows that
    /// other peers asked this reconstructor for and that it lacks. If one cannot be obtained, the
    /// evidence is confirmed and the next tick starts an attempt; otherwise the evidence is
    /// dismissed (the pulled rows are kept and served) and new requests from
    /// [`ReconstructPolicy::evidence_peers`] peers are needed, after
    /// [`ReconstructPolicy::confirm_interval`].
    async fn confirm_evidence(self: Arc<Self>, d: DataIndex) {
        let policy: ReconstructPolicy = self.config.reconstruct.clone();
        let mut rows: Vec<RowIndex> = self
            .evidence
            .lock()
            .remove(&d)
            .map(|e| e.rows.into_iter().collect())
            .unwrap_or_default();
        rows.retain(|&row| !self.store.contains(&(d, row)));
        rows.shuffle(&mut rand::rng());
        rows.truncate(self.confirm_rows.load(Ordering::Relaxed));
        let mut pulled = 0;
        if !rows.is_empty() {
            self.metrics
                .evidence_confirmations
                .fetch_add(1, Ordering::Relaxed);
            let report = self
                .pull_rows(
                    d,
                    rows.clone(),
                    Instant::now() + policy.confirm_window,
                    rows.len(),
                )
                .await;
            pulled = report.pulled;
            self.metrics
                .evidence_rows_pulled
                .fetch_add(report.pulled as u64, Ordering::Relaxed);
        }
        let unobtainable = rows.iter().any(|&row| !self.store.contains(&(d, row)));
        if !rows.is_empty() && !unobtainable {
            self.metrics
                .evidence_dismissed
                .fetch_add(1, Ordering::Relaxed);
        }
        let now = Instant::now();
        tracing::info!(%d, rows = rows.len(), pulled, unobtainable, "reconstruction: evidence confirmation");
        self.update_reconstruction(d, |st| {
            let r = &mut st.reconstruction;
            r.confirming = false;
            if !rows.is_empty() {
                r.confirmations += 1;
                r.confirm_pulled += pulled;
            }
            if unobtainable {
                r.evidence_confirmed = true;
                r.confirmed_at.get_or_insert(now);
            } else {
                if !rows.is_empty() {
                    r.dismissed += 1;
                }
                r.next_confirm = Some(now + policy.confirm_interval);
            }
        });
    }

    /// Tell the samplers that asked for rows this node lacked that it now serves them; askers
    /// that come later are told after the next recovery.
    fn notify_recovered(self: &Arc<Self>, d: DataIndex) {
        let askers: Vec<PeerId> = self
            .askers
            .lock()
            .remove(&d)
            .map(|a| a.into_iter().collect())
            .unwrap_or_default();
        self.send_notices(d, DasReconstructionEvent::Recovered, askers);
    }

    fn update_reconstruction(&self, d: DataIndex, f: impl FnOnce(&mut SegmentStatus)) {
        if let Some(st) = self.status.lock().get_mut(&d) {
            f(st);
        }
    }

    async fn reconstruction_attempt(
        self: Arc<Self>,
        d: DataIndex,
        attempt: u32,
        permit: OwnedSemaphorePermit,
    ) {
        let policy: ReconstructPolicy = self.config.reconstruct.clone();
        self.metrics
            .reconstruction_attempts
            .fetch_add(1, Ordering::Relaxed);
        let start = Instant::now();
        let notices = self.notices.load(Ordering::Relaxed);
        if notices && attempt == 1 {
            // Before collecting: the others' share is computed after their own collection, so
            // the notice normally arrives in time to count this node in.
            self.send_notices(
                d,
                DasReconstructionEvent::Started,
                self.reconstructors_for(d),
            );
        }
        // Collect in passes while a pass still gets rows: a row collected is checked against its
        // own root, while a row missing at decoding is re-encoded and re-seeded by this node.
        // Refused rows fail fast in each pass.
        for _ in 0..policy.collect_passes.max(1) {
            let report = self
                .collect_segment(d, Instant::now() + policy.collect_window)
                .await;
            if report.pulled == 0 || self.store.rows_of(d).len() == ROWS {
                break;
            }
        }
        let collect_time = start.elapsed();
        let held = self.store.rows_of(d).len();
        if held < SOURCE_ROWS {
            self.metrics
                .reconstruction_short
                .fetch_add(1, Ordering::Relaxed);
            let gave_up = attempt >= policy.max_attempts;
            if gave_up {
                self.metrics
                    .reconstructions_given_up
                    .fetch_add(1, Ordering::Relaxed);
            }
            let next = Instant::now() + policy.backoff * 2u32.pow((attempt - 1).min(8));
            self.update_reconstruction(d, |st| {
                let r = &mut st.reconstruction;
                r.running = false;
                r.held = held;
                r.gave_up = gave_up;
                r.next_attempt = (!gave_up).then_some(next);
            });
            tracing::info!(%d, held, attempt, gave_up, "reconstruction: fewer than 128 rows");
            return;
        }

        // Decode; check and store this node's share of the missing rows.
        let missing: Vec<RowIndex> = (0..=u8::MAX)
            .map(RowIndex)
            .filter(|&row| !self.store.contains(&(d, row)))
            .collect();
        let share = self.reconstruction_share(d, &missing);
        let report = self.reconstruct_rows(d, policy.threads, Some(&share)).await;
        if !report.decoded {
            // Rows that passed the checks always decode; count it as a short attempt.
            let next = Instant::now() + policy.backoff;
            self.update_reconstruction(d, |st| {
                let r = &mut st.reconstruction;
                r.running = false;
                r.held = held;
                r.gave_up = attempt >= policy.max_attempts;
                r.next_attempt = Some(next);
            });
            return;
        }
        let reseed = self.reseed_segment(d, 8).await;
        self.metrics
            .reconstructions_done
            .fetch_add(1, Ordering::Relaxed);
        let own_time = start.elapsed();
        let now = Instant::now();
        self.update_reconstruction(d, |st| {
            st.available_at.get_or_insert(now);
            st.available_by.get_or_insert(AvailableBy::Reconstruction);
            let r = &mut st.reconstruction;
            r.held = held;
            r.done = true;
            r.done_at = Some(now);
            r.recovered = report.rows.clone();
            r.left_to_others = report.skipped;
            r.reseed_accepted = reseed.accepted;
        });
        tracing::info!(
            %d, held, recovered = report.recovered, left = report.skipped,
            accepted = reseed.accepted, secs = own_time.as_secs_f64(),
            "reconstruction: decoded and re-seeded"
        );
        drop(permit);
        if notices {
            self.notify_recovered(d);
        }

        // Cover rows left to other reconstructors if they are still missing later.
        let left: Vec<RowIndex> = missing
            .iter()
            .copied()
            .filter(|r| !share.contains(r))
            .collect();
        if !left.is_empty() {
            // Wait for twice what the others' share should take them: collection as here, plus
            // re-encoding the rows left to them on as many threads as this node has.
            let others = collect_time
                + policy
                    .row_estimate
                    .mul_f64(left.len() as f64 / policy.threads.max(1) as f64);
            // Check once after the time the others should need: if they have none of these rows
            // yet, they are not working on the segment (they may not have been triggered: their
            // own sampling can succeed, PoC-4 step 5), and this node computes the rows at once.
            // If they have some, they are working: wait as long again (step 4's twice) for the
            // rest.
            tokio::time::sleep(others.max(policy.cover_after)).await;
            let mut pulled_total = 0;
            for check in 0..2 {
                if self.feed.get(d).is_none() {
                    break;
                }
                let pulled = self
                    .pull_rows(
                        d,
                        left.iter()
                            .copied()
                            .filter(|&row| !self.store.contains(&(d, row)))
                            .collect(),
                        Instant::now() + Duration::from_secs(10),
                        4 * self.config.pull_parallel,
                    )
                    .await;
                pulled_total += pulled.pulled;
                let still = left.iter().any(|&row| !self.store.contains(&(d, row)));
                if check == 1 || pulled.pulled == 0 || !still {
                    break;
                }
                tokio::time::sleep(others.max(policy.cover_after)).await;
            }
            if self.feed.get(d).is_some() {
                let pulled = crate::node::PullReport {
                    pulled: pulled_total,
                    ..Default::default()
                };
                let still: HashSet<RowIndex> = left
                    .iter()
                    .copied()
                    .filter(|&row| !self.store.contains(&(d, row)))
                    .collect();
                let mut covered = Vec::new();
                if !still.is_empty() {
                    let _permit = Arc::clone(&self.reconstructions)
                        .acquire_owned()
                        .await
                        .expect("never closed");
                    let report = self.reconstruct_rows(d, policy.threads, Some(&still)).await;
                    self.reseed_segment(d, 8).await;
                    covered = report.rows;
                    if notices && !covered.is_empty() {
                        self.notify_recovered(d);
                    }
                }
                self.update_reconstruction(d, |st| {
                    st.reconstruction.pulled_from_others = pulled.pulled;
                    st.reconstruction.covered = covered;
                });
            }
        }
        self.update_reconstruction(d, |st| st.reconstruction.running = false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_owner_splits_rows_evenly() {
        let peers: Vec<PeerId> = (0..2).map(|_| PeerId::random()).collect();
        // Every row has exactly one owner, whatever the order of the list.
        let mut reversed = peers.clone();
        reversed.reverse();
        let mut counts = [0usize; 2];
        for d in 0..8 {
            for r in 0..=u8::MAX {
                let owner = share_owner(DataIndex(d), RowIndex(r), &peers).unwrap();
                assert_eq!(
                    Some(owner),
                    share_owner(DataIndex(d), RowIndex(r), &reversed)
                );
                counts[usize::from(owner == peers[1])] += 1;
            }
        }
        // 2,048 rows: each side within 10% of half (about 9 standard deviations).
        assert!(counts.iter().all(|&c| c.abs_diff(1024) < 103), "{counts:?}");
        // Adjacent rows (as captured rows cluster in custody-key space) are split too.
        let cluster: Vec<_> = (0..16u8)
            .map(|r| share_owner(DataIndex(1), RowIndex(r), &peers).unwrap())
            .collect();
        assert!(cluster.contains(&peers[0]) && cluster.contains(&peers[1]));
    }
}
