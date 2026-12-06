//! Sampling a pending segment (AIP-7 Section 3, PoC-4 design Section 6).

use crate::node::DasNode;
use crate::segments::SegmentAnnouncement;
use futures::StreamExt;
use parity_scale_codec::Encode;
use rand::RngExt;
use rand::seq::SliceRandom;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use subspace_das::sample::Sample;
use subspace_das::{
    CheckedManifest, DataIndex, GROUPS_PER_ROW, GroupIndex, ROWS, RowIndex, SampleId,
};
use subspace_networking::libp2p::PeerId;
use subspace_networking::protocols::request_response::handlers::das::{
    DasGroupCells, DasSampleRequest,
};
use tracing::debug;

/// The outcome of sampling one segment at one node.
#[derive(Debug, Clone, Default)]
pub struct SamplingReport {
    /// Segment
    pub data_index: DataIndex,
    /// All `k` samples verified and the manifest is consistent
    pub samples_ok: bool,
    /// The manifest check passed
    pub manifest_ok: bool,
    /// The node holds every row it custodies of the segment
    pub custody_held: bool,
    /// Rows of the segment this node custodies
    pub custody_rows: usize,
    /// Wall time from start to the last sample (including the manifest check)
    pub elapsed: Duration,
    /// Time of the manifest check
    pub manifest_time: Duration,
    /// CPU time verifying samples
    pub verify_time: Duration,
    /// Samples drawn (`k`)
    pub samples: usize,
    /// Samples verified
    pub verified: usize,
    /// Distinct rows sampled
    pub rows: usize,
    /// Rows answered from this node's own custody
    pub local_rows: usize,
    /// Groups answered from this node's own custody
    pub local_groups: usize,
    /// Rows whose samples all came from the first custodian asked
    pub first_try_rows: usize,
    /// Requests sent
    pub requests: u64,
    /// Requests that failed or timed out
    pub failed_requests: u64,
    /// Of those, requests that timed out (`attempt_timeout`)
    pub timeouts: u64,
    /// Requests to further custodians after the first
    pub retries: u64,
    /// Requests to reconstructors
    pub fallbacks: u64,
    /// Rows whose custodians were looked up again and differed from the cached lookup
    pub relookups: u64,
    /// Groups returned that failed verification
    pub invalid: u64,
    /// Encoded request and response bytes
    pub bytes: u64,
}

impl SamplingReport {
    /// Available to the node (AIP-7 Section 3): all samples verified, the manifest consistent,
    /// and the node holds the rows it custodies.
    pub fn available(&self) -> bool {
        self.samples_ok && self.custody_held
    }
}

#[derive(Default)]
struct RowOutcome {
    verified: usize,
    local_groups: usize,
    local: bool,
    first_try: bool,
    requests: u64,
    failed: u64,
    timeouts: u64,
    retries: u64,
    fallbacks: u64,
    relookups: u64,
    invalid: u64,
    bytes: u64,
    verify_time: Duration,
}

/// `k` distinct `(row, group)` pairs drawn uniformly from the node's secret randomness, grouped by
/// row.
pub fn draw_samples(k: usize) -> BTreeMap<RowIndex, Vec<GroupIndex>> {
    let mut rng = rand::rng();
    let mut drawn = BTreeSet::new();
    while drawn.len() < k {
        let row = rng.random_range(0..ROWS) as u8;
        let group = rng.random_range(0..GROUPS_PER_ROW) as u16;
        drawn.insert((row, group));
    }
    let mut by_row: BTreeMap<RowIndex, Vec<GroupIndex>> = BTreeMap::new();
    for (row, group) in drawn {
        by_row
            .entry(RowIndex(row))
            .or_default()
            .push(GroupIndex::new(group).expect("in range"));
    }
    by_row
}

impl DasNode {
    /// Sample a pending segment: check its manifest (cached), draw `k` samples, ask a random
    /// custodian of each row and the others for up to `T_s`, then reconstructors, and verify
    /// every group against `C_row` from the manifest.
    pub async fn sample_segment(self: &Arc<Self>, segment: &SegmentAnnouncement) -> SamplingReport {
        let start = Instant::now();
        let mut report = SamplingReport {
            data_index: segment.data_index,
            samples: self.config.samples_per_segment,
            ..SamplingReport::default()
        };
        let manifest = match self.manifests.get(segment).await {
            Ok((m, t)) => {
                report.manifest_time = t;
                report.manifest_ok = true;
                m
            }
            Err(_) => {
                report.elapsed = start.elapsed();
                return report;
            }
        };
        let draws = draw_samples(self.config.samples_per_segment);
        report.rows = draws.len();
        let outcomes: Vec<RowOutcome> = futures::stream::iter(draws)
            .map(|(row, groups)| {
                let das = Arc::clone(self);
                let manifest = Arc::clone(&manifest);
                async move {
                    das.sample_row(segment.data_index, row, groups, &manifest, start)
                        .await
                }
            })
            .buffer_unordered(self.config.parallel_rows.max(1))
            .collect()
            .await;
        for o in outcomes {
            report.verified += o.verified;
            report.local_rows += usize::from(o.local);
            report.local_groups += o.local_groups;
            report.first_try_rows += usize::from(o.first_try);
            report.requests += o.requests;
            report.failed_requests += o.failed;
            report.timeouts += o.timeouts;
            report.retries += o.retries;
            report.fallbacks += o.fallbacks;
            report.relookups += o.relookups;
            report.invalid += o.invalid;
            report.bytes += o.bytes;
            report.verify_time += o.verify_time;
        }
        report.samples_ok = report.manifest_ok && report.verified == report.samples;
        let (held, custodied) = self.holds_custody_rows(segment.data_index);
        report.custody_held = held;
        report.custody_rows = custodied;
        report.elapsed = start.elapsed();
        let m = &self.metrics;
        m.sample_groups_local
            .fetch_add(report.local_groups as u64, Ordering::Relaxed);
        m.sample_requests_sent
            .fetch_add(report.requests, Ordering::Relaxed);
        m.sample_requests_failed
            .fetch_add(report.failed_requests, Ordering::Relaxed);
        m.sample_retries
            .fetch_add(report.retries, Ordering::Relaxed);
        m.sample_fallbacks
            .fetch_add(report.fallbacks, Ordering::Relaxed);
        m.sample_groups_ok
            .fetch_add(report.verified as u64, Ordering::Relaxed);
        m.sample_groups_invalid
            .fetch_add(report.invalid, Ordering::Relaxed);
        m.sample_groups_missing
            .fetch_add((report.samples - report.verified) as u64, Ordering::Relaxed);
        m.sample_bytes_received
            .fetch_add(report.bytes, Ordering::Relaxed);
        report
    }

    async fn sample_row(
        self: &Arc<Self>,
        data_index: DataIndex,
        row: RowIndex,
        groups: Vec<GroupIndex>,
        manifest: &Arc<CheckedManifest>,
        start: Instant,
    ) -> RowOutcome {
        let mut outcome = RowOutcome::default();
        let me = self.id();
        let key = (data_index, row);
        let mut pending = groups;

        // A row this node holds (its own custody): check locally, no request.
        let custodians = self
            .custody
            .custodians(self.custody.key(data_index, row))
            .await;
        if self.store.contains(&key)
            && let Some(ext) = self.extended_row(key).await
            && let Some(stored) = self.store.get(&key)
        {
            let answers = pending
                .iter()
                .map(|&g| {
                    let at = usize::from(g.get()) * subspace_das::proof_set::PROOF_BYTES;
                    Some(DasGroupCells {
                        cells: ext.group_cell_bytes(g),
                        proof: stored.proof_set[at..at + 48].try_into().expect("length"),
                    })
                })
                .collect();
            let (ok, invalid, t) = self
                .verify_groups(data_index, row, &pending, answers, manifest)
                .await;
            outcome.verify_time += t;
            outcome.invalid += invalid;
            pending.retain(|g| !ok.contains(g));
            outcome.verified += ok.len();
            outcome.local_groups += ok.len();
            if pending.is_empty() {
                outcome.local = true;
                outcome.first_try = true;
                return outcome;
            }
        }

        let reconstructors = self.reconstructors();
        let make_order = |custodians: &[PeerId]| {
            let mut order: Vec<_> = custodians.iter().copied().filter(|p| *p != me).collect();
            order.shuffle(&mut rand::rng());
            let count = order.len();
            order.extend(reconstructors.iter().copied().filter(|p| *p != me));
            (order, count)
        };
        let (mut order, mut custodian_count) = make_order(&custodians);
        let deadline = start + self.config.sample_window;
        let mut relooked = false;
        let mut attempt = 0usize;
        let mut round = 0u32;

        // Ask the custodians in random order, then reconstructors; repeat in rounds, with a
        // back-off between rounds and doubled per-attempt timeouts, until all groups verified
        // or `T_s` has passed. After the first failed round, look the custodians up again
        // once: a cached lookup that missed custodians would otherwise fail the row.
        'rounds: while !pending.is_empty() && Instant::now() < deadline && !order.is_empty() {
            if round > 0 {
                // Back off, so that custodians that answer at once without the groups
                // (withheld, or custody still filling) are not flooded.
                let backoff = self.config.attempt_timeout * 2u32.pow((round - 1).min(4));
                let left = deadline.saturating_duration_since(Instant::now());
                tokio::time::sleep(backoff.min(left)).await;
            }
            let attempt_timeout = self.config.attempt_timeout * 2u32.pow(round.min(4));
            for (i, &peer) in order.iter().enumerate() {
                if pending.is_empty() || Instant::now() >= deadline {
                    break 'rounds;
                }
                if i >= custodian_count {
                    outcome.fallbacks += 1;
                } else if attempt > 0 {
                    outcome.retries += 1;
                }
                attempt += 1;
                for chunk in pending.clone().chunks(DasSampleRequest::MAX_GROUPS) {
                    let request = DasSampleRequest {
                        data_index: data_index.0,
                        row: row.0,
                        groups: chunk.iter().map(|g| g.get()).collect(),
                    };
                    outcome.requests += 1;
                    let request_bytes = request.encoded_size() as u64;
                    let wait =
                        attempt_timeout.min(deadline.saturating_duration_since(Instant::now()));
                    let response = tokio::time::timeout(
                        wait,
                        self.node().send_generic_request(peer, Vec::new(), request),
                    )
                    .await;
                    let response = match response {
                        Ok(Ok(r)) if r.groups.len() == chunk.len() => r,
                        Ok(Ok(_)) => {
                            outcome.failed += 1;
                            continue;
                        }
                        Ok(Err(error)) => {
                            debug!(%error, %peer, "sample request failed");
                            outcome.failed += 1;
                            continue;
                        }
                        Err(_) => {
                            outcome.failed += 1;
                            outcome.timeouts += 1;
                            continue;
                        }
                    };
                    outcome.bytes += request_bytes + response.encoded_size() as u64;
                    let (ok, invalid, t) = self
                        .verify_groups(data_index, row, chunk, response.groups, manifest)
                        .await;
                    outcome.verify_time += t;
                    outcome.invalid += invalid;
                    outcome.verified += ok.len();
                    pending.retain(|g| !ok.contains(g));
                }
                if attempt == 1 && pending.is_empty() {
                    outcome.first_try = true;
                }
            }
            if !pending.is_empty() && !relooked {
                relooked = true;
                let key = self.custody.key(data_index, row);
                self.custody.forget(&key);
                let fresh = self.custody.custodians(key).await;
                if *fresh != *custodians {
                    outcome.relookups += 1;
                    (order, custodian_count) = make_order(&fresh);
                    // A fresh set is tried at once.
                    continue;
                }
            }
            round += 1;
        }
        outcome
    }

    /// Verify the returned groups; returns those that verified, the number that failed, and the
    /// CPU time.
    async fn verify_groups(
        &self,
        data_index: DataIndex,
        row: RowIndex,
        asked: &[GroupIndex],
        answers: Vec<Option<DasGroupCells>>,
        manifest: &Arc<CheckedManifest>,
    ) -> (Vec<GroupIndex>, u64, Duration) {
        let samples: Vec<Sample> = asked
            .iter()
            .zip(answers)
            .filter_map(|(&group, answer)| {
                let answer = answer?;
                Some(Sample {
                    id: SampleId {
                        data_index,
                        row,
                        group,
                    },
                    cells: answer.cells,
                    proof: answer.proof,
                })
            })
            .collect();
        if samples.is_empty() {
            return (Vec::new(), 0, Duration::ZERO);
        }
        let setup = Arc::clone(&self.setup);
        let manifest = Arc::clone(manifest);
        let _permit = self.config.cpu.acquire().await.expect("never closed");
        tokio::task::spawn_blocking(move || {
            let start = Instant::now();
            let mut ok = Vec::new();
            let mut invalid = 0;
            for sample in &samples {
                if sample.verify(&setup, &sample.id, &manifest).is_ok() {
                    ok.push(sample.id.group);
                } else {
                    invalid += 1;
                }
            }
            (ok, invalid, start.elapsed())
        })
        .await
        .expect("verification does not panic")
    }
}
