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
//! [`ReconstructPolicy::collect_window`]; with at least 128 rows, decode, compute proof sets of
//! its share of the missing rows, re-seed custodians, and count the segment as available to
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
//! proof sets (FK20, 97% of the cost) only for its share of the missing rows: those for which a
//! hash of (segment, row, its peer ID) is highest among the reconstructors it knows (rendezvous
//! hashing, [`DasNode::reconstruction_share`]). Later it pulls the
//! other missing rows from the other reconstructors and computes any that are still missing (a
//! reconstructor that did not start, left, or failed). The wait is twice the time the others
//! should need:
//! this node's collection time plus FK20 of the rows left to them
//! ([`ReconstructPolicy::fk20_row_estimate`] per row and thread), and at least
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
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use subspace_core_primitives::hashes::blake3_hash;
use subspace_das::grid::SOURCE_ROWS;
use subspace_das::{DataIndex, ROWS, RowIndex};
use subspace_networking::libp2p::PeerId;
use tokio::sync::OwnedSemaphorePermit;
use tokio::task::JoinHandle;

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
    /// Rows this node recovered and gave proof sets, in its own share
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
    /// Reconstruction (reconstructors only)
    pub reconstruction: ReconstructionStatus,
}

/// The reconstructor among `reconstructors` that computes the proof set of a missing row: the one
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
        self.evidence.lock().get(&data_index).map_or(0, |p| p.len())
    }

    pub(crate) fn note_fallback_miss(&self, data_index: DataIndex, peer: PeerId) {
        self.metrics.fallback_misses.fetch_add(1, Ordering::Relaxed);
        if self.feed.get(data_index).is_none() {
            return;
        }
        let mut evidence = self.evidence.lock();
        let peers = evidence.entry(data_index).or_default();
        // Only the count up to the threshold matters; bound the set.
        if peers.len() < 64 {
            peers.insert(peer);
        }
    }

    /// The missing rows whose proof sets this reconstructor computes (all of them without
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
        let others: Vec<PeerId> = self
            .reconstructors()
            .into_iter()
            .filter(|&p| p != me)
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
        let pending = self.feed.pending();
        let ids: HashSet<DataIndex> = pending.iter().map(|s| s.data_index).collect();
        self.evidence.lock().retain(|d, _| ids.contains(d));
        let mut to_sample = Vec::new();
        let mut to_reconstruct = Vec::new();
        let mut to_prefetch = Vec::new();
        {
            let mut status = self.status.lock();
            status.retain(|d, _| ids.contains(d));
            for segment in pending {
                let d = segment.data_index;
                let st = status.entry(d).or_default();
                if st.available_at.is_none()
                    && !st.sampling
                    && st.next_sample.is_none_or(|t| now >= t)
                {
                    st.sampling = true;
                    st.first_sampling.get_or_insert(now);
                    to_sample.push(segment);
                }
                if !self.is_reconstructor() {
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
                let own_failed = st.available_at.is_none() && st.rounds > 0;
                let evidence = self.fallback_evidence(d) >= self.config.reconstruct.evidence_peers;
                let trigger = if own_failed {
                    Trigger::OwnSampling
                } else if evidence {
                    Trigger::Evidence
                } else {
                    continue;
                };
                let Ok(permit) = Arc::clone(&self.reconstructions).try_acquire_owned() else {
                    // At the bound: try again on a later tick.
                    continue;
                };
                let r = &mut st.reconstruction;
                r.running = true;
                r.attempts += 1;
                r.triggered_at.get_or_insert(now);
                r.trigger.get_or_insert(trigger);
                to_reconstruct.push((d, r.attempts, permit));
            }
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
        }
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
        // Collect in passes while a pass still gets rows: each row missing at decoding costs an
        // FK20 proof set (about 24 times a row check), so a row that was only slow (a busy
        // custodian) must not be left to FK20. Refused rows fail fast in each pass.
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

        // Decode; proof sets for this node's share of the missing rows.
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

        // Cover rows left to other reconstructors if they are still missing later.
        let left: Vec<RowIndex> = missing
            .iter()
            .copied()
            .filter(|r| !share.contains(r))
            .collect();
        if !left.is_empty() {
            // Wait for twice what the others' share should take them: collection as here, plus
            // FK20 of the rows left to them on as many threads as this node has.
            let others = collect_time
                + policy
                    .fk20_row_estimate
                    .mul_f64(left.len() as f64 / policy.threads.max(1) as f64);
            tokio::time::sleep((others * 2).max(policy.cover_after)).await;
            if self.feed.get(d).is_some() {
                let pulled = self
                    .pull_rows(
                        d,
                        left.clone(),
                        Instant::now() + Duration::from_secs(10),
                        4 * self.config.pull_parallel,
                    )
                    .await;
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
