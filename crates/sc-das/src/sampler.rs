//! Sampling a pending segment (AIP-7 Section 3, PoC-4 design Section 6).

use crate::custody::CustodyKey;
use crate::node::DasNode;
use crate::segments::SegmentAnnouncement;
use futures::{FutureExt, StreamExt};
use parity_scale_codec::Encode;
use rand::RngExt;
use rand::seq::SliceRandom;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use subspace_das::sample::Sample;
use subspace_das::{
    CheckedManifest, DataIndex, GROUPS_PER_ROW, GroupIndex, ROWS, RowIndex, SampleId,
};
use subspace_networking::SendRequestError;
use subspace_networking::libp2p::PeerId;
use subspace_networking::protocols::request_response::handlers::das::{
    DasGroupCells, DasSampleRequest,
};
use subspace_networking::protocols::request_response::request_response_factory::{
    OutboundFailure, RequestFailure,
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
    /// Wall time from start to the verdict (including the manifest check and the pull of
    /// missing custody rows)
    pub elapsed: Duration,
    /// Wall time from start until the samples alone were done (verified, or given up at `T_s`)
    pub samples_time: Duration,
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
    /// Requests to the previous era's custodians during the handover overlap
    pub previous_era_requests: u64,
    /// Rows with samples that did not verify by `T_s`
    pub failed_rows: Vec<RowIndex>,
    /// Rows of the segment this node custodies that it did not hold when sampling started
    pub custody_missing: usize,
    /// Of those, rows it pulled while sampling
    pub custody_pulled: usize,
    /// Longest time one row spent waiting for custodian lookups (cached or not)
    pub max_lookup_wait: Duration,
}

impl SamplingReport {
    /// Available to the node (AIP-7 Section 3): all samples verified, the manifest consistent,
    /// and the node holds the rows it custodies.
    pub fn available(&self) -> bool {
        self.samples_ok && self.custody_held
    }
}

/// How one sample request ended (diagnostics, [`DasNode::set_request_log`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestOutcome {
    /// All asked groups returned (verification is counted separately)
    Answered,
    /// Answered with fewer groups than asked ("don't have")
    Incomplete,
    /// Timed out before one of the node's outgoing request permits was free
    PermitTimeout,
    /// Timed out after the request was sent
    Timeout,
    /// The request failed with an error (its kind, e.g. `DialFailure`)
    Error(String),
}

/// One sample request as sent and how it ended (diagnostics).
#[derive(Debug, Clone)]
pub struct RequestRecord {
    /// Start of the segment's sampling
    pub sampling_start: Instant,
    /// When the request was started (before waiting for a permit)
    pub sent: Instant,
    /// Row
    pub row: RowIndex,
    /// Peer asked
    pub peer: PeerId,
    /// Retry round of the row (0: first pass over its custodians)
    pub round: u32,
    /// Position of the peer in the row's order (custodians, previous-era custodians,
    /// reconstructors)
    pub attempt: usize,
    /// Whether the peer was a custodian of the current era (not a previous-era custodian or a
    /// reconstructor)
    pub custodian: bool,
    /// For a request that did not get an answer: whether the peer was in the node's routing
    /// table with an address right after it failed (not probed for answered requests, to keep
    /// the probe off the node runner's command queue)
    pub in_routing_table: Option<bool>,
    /// Whether the request had dial addresses of its own (from the lookup)
    pub had_addresses: bool,
    /// Time waiting for an outgoing request permit (until the timeout, if it never came)
    pub permit_wait: Duration,
    /// Time from start until the outcome
    pub elapsed: Duration,
    /// The per-attempt timeout that applied
    pub timeout: Duration,
    /// DHT lookups of the node in progress when the request started
    pub lookups_in_flight: usize,
    /// Outcome
    pub outcome: RequestOutcome,
}

/// A short name of a request error's kind.
fn error_kind(error: &SendRequestError) -> String {
    match error {
        SendRequestError::ProtocolFailure(RequestFailure::Network(failure)) => match failure {
            OutboundFailure::DialFailure => "DialFailure".into(),
            OutboundFailure::Timeout => "NetworkTimeout".into(),
            OutboundFailure::ConnectionClosed => "ConnectionClosed".into(),
            OutboundFailure::UnsupportedProtocols => "UnsupportedProtocols".into(),
            OutboundFailure::Io(_) => "Io".into(),
        },
        SendRequestError::ProtocolFailure(failure) => format!("{failure:?}"),
        SendRequestError::IncorrectResponseFormat(_) => "IncorrectResponseFormat".into(),
        SendRequestError::SendCommand(_) | SendRequestError::NodeRunnerDropped => {
            "NodeStopped".into()
        }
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
    previous_era: u64,
    row: RowIndex,
    failed_row: bool,
    lookup_wait: Duration,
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
        let custodied_at_start: Vec<RowIndex> = (0..=u8::MAX)
            .map(RowIndex)
            .filter(|&row| self.custody.is_custodian(segment.data_index, row))
            .collect();
        let draws = draw_samples(self.config.samples_per_segment);
        report.rows = draws.len();
        let sampling = futures::stream::iter(draws)
            .map(|(row, groups)| {
                let das = Arc::clone(self);
                let manifest = Arc::clone(&manifest);
                async move {
                    das.sample_row(segment.data_index, row, groups, &manifest, start)
                        .await
                }
            })
            .buffer_unordered(self.config.parallel_rows.max(1))
            .collect::<Vec<RowOutcome>>()
            .map(|outcomes| (outcomes, start.elapsed()));
        // A node holds the rows it custodies before it finds a segment available (AIP-7
        // Section 3); rows it lacks (handover after an era change, joining, repair) are pulled
        // while it samples, within the same `T_s`.
        let custody = self.ensure_custody(segment.data_index, start + self.config.sample_window);
        let ((outcomes, samples_time), pull) = futures::join!(sampling, custody);
        report.samples_time = samples_time;
        report.custody_missing = pull.missing;
        report.custody_pulled = pull.pulled;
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
            report.previous_era_requests += o.previous_era;
            report.max_lookup_wait = report.max_lookup_wait.max(o.lookup_wait);
            if o.failed_row {
                report.failed_rows.push(o.row);
            }
        }
        report.failed_rows.sort();
        report.samples_ok = report.manifest_ok && report.verified == report.samples;
        // The custody condition applies to the rows the node custodied when it started
        // sampling: its topics can change meanwhile (a refresh under churn, an era change), and
        // rows it newly custodies are pulled by the next refresh's pull.
        report.custody_held = custodied_at_start
            .iter()
            .all(|&row| self.store.contains(&(segment.data_index, row)));
        report.custody_rows = custodied_at_start.len();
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
        let mut outcome = RowOutcome {
            row,
            ..RowOutcome::default()
        };
        let total = groups.len();
        let me = self.id();
        let key = (data_index, row);
        let mut pending = groups;

        // A row this node holds (its own custody): check locally, no request.
        let deadline = start + self.config.sample_window;
        let lookup_start = Instant::now();
        let custodians = self
            .custodians_until(self.custody.key(data_index, row), deadline)
            .await;
        outcome.lookup_wait += lookup_start.elapsed();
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

        // Reconstructors that served this node before come first, those that only failed it last
        // (PoC-4 step 6): an announced reconstructor that holds nothing then costs a request
        // only until others serve.
        let mut reconstructors = self.reconstructors_for(data_index);
        reconstructors.shuffle(&mut rand::rng());
        {
            let score = self.fallback_score.lock();
            reconstructors.sort_by_key(|p| {
                let (hits, misses) = score.get(p).copied().unwrap_or_default();
                std::cmp::Reverse(i64::from(hits) - i64::from(misses))
            });
        }
        // During the handover overlap, the previous era's custodians of the row come after the
        // current ones and before reconstructors.
        let lookup_start = Instant::now();
        let previous = match self.custody.previous_key(data_index, row) {
            Some(key) if self.samples_previous_custodians() => {
                Some(self.custodians_until(key, deadline).await)
            }
            _ => None,
        };
        outcome.lookup_wait += lookup_start.elapsed();
        let make_order = |custodians: &[PeerId]| {
            let mut order: Vec<_> = custodians.iter().copied().filter(|p| *p != me).collect();
            order.shuffle(&mut rand::rng());
            let count = order.len();
            let mut old: Vec<_> = previous
                .iter()
                .flat_map(|p| p.iter().copied())
                .filter(|p| *p != me && !order.contains(p))
                .collect();
            old.shuffle(&mut rand::rng());
            let old_count = old.len();
            order.extend(old);
            let fallback: Vec<_> = reconstructors
                .iter()
                .copied()
                .filter(|p| *p != me && !order.contains(p))
                .collect();
            order.extend(fallback);
            (order, count, old_count)
        };
        let (mut order, mut custodian_count, mut previous_count) = make_order(&custodians);
        let mut relooked = false;
        let mut attempt = 0usize;
        let mut round = 0u32;

        // Ask the custodians in random order, then reconstructors; repeat in rounds, with a
        // back-off between rounds and doubled per-attempt timeouts, until all groups verified
        // or `T_s` has passed. After the first failed round, look the custodians up again
        // once: a cached lookup that missed custodians would otherwise fail the row. With no
        // one to ask (the lookup found no peer), look up again every round.
        'rounds: while !pending.is_empty() && Instant::now() < deadline {
            if round > 0 {
                // Back off, so that custodians that answer at once without the groups
                // (withheld, or custody still filling) are not flooded.
                let backoff = self.config.attempt_timeout * 2u32.pow((round - 1).min(4));
                let left = deadline.saturating_duration_since(Instant::now());
                tokio::time::sleep(backoff.min(left)).await;
            }
            if order.is_empty() {
                let key = self.custody.key(data_index, row);
                self.custody.forget(&key);
                let lookup_start = Instant::now();
                let fresh = self.custodians_until(key, deadline).await;
                outcome.lookup_wait += lookup_start.elapsed();
                outcome.relookups += 1;
                (order, custodian_count, previous_count) = make_order(&fresh);
                if order.is_empty() {
                    round += 1;
                    continue;
                }
            }
            let attempt_timeout = self.config.attempt_timeout * 2u32.pow(round.min(4));
            for (i, &peer) in order.iter().enumerate() {
                if pending.is_empty() || Instant::now() >= deadline {
                    break 'rounds;
                }
                let is_fallback = i >= custodian_count + previous_count;
                if is_fallback {
                    outcome.fallbacks += 1;
                } else if i >= custodian_count {
                    outcome.previous_era += 1;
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
                    let logging = self.request_log.lock().is_some();
                    let addresses = if self.config.dial_lookup_addresses {
                        self.custody.addresses(&peer)
                    } else {
                        Vec::new()
                    };
                    let had_addresses = !addresses.is_empty();
                    let sent = Instant::now();
                    let lookups_in_flight = self.custody.lookups_in_flight();
                    // The permit wait is timed apart from the request (diagnostics); taking
                    // the permit through a batch handle is what `send_generic_request` does.
                    let permit_micros = AtomicU64::new(u64::MAX);
                    let response = tokio::time::timeout(wait, async {
                        let handle = self.node().get_requests_batch_handle().await;
                        permit_micros.store(sent.elapsed().as_micros() as u64, Ordering::Relaxed);
                        handle.send_generic_request(peer, addresses, request).await
                    })
                    .await;
                    let elapsed = sent.elapsed();
                    let permit = permit_micros.load(Ordering::Relaxed);
                    let request_outcome = match &response {
                        Ok(Ok(r)) if r.groups.len() == chunk.len() => RequestOutcome::Answered,
                        Ok(Ok(_)) => RequestOutcome::Incomplete,
                        Ok(Err(error)) => RequestOutcome::Error(error_kind(error)),
                        Err(_) if permit == u64::MAX => RequestOutcome::PermitTimeout,
                        Err(_) => RequestOutcome::Timeout,
                    };
                    let in_routing_table = if logging
                        && !matches!(
                            request_outcome,
                            RequestOutcome::Answered | RequestOutcome::Incomplete
                        ) {
                        Some(self.in_routing_table(peer).await)
                    } else {
                        None
                    };
                    if logging && let Some(log) = self.request_log.lock().as_mut() {
                        log.push(RequestRecord {
                            sampling_start: start,
                            sent,
                            row,
                            peer,
                            round,
                            attempt: i,
                            custodian: i < custodian_count,
                            in_routing_table,
                            had_addresses,
                            permit_wait: if permit == u64::MAX {
                                elapsed
                            } else {
                                Duration::from_micros(permit)
                            },
                            elapsed,
                            timeout: wait,
                            lookups_in_flight,
                            outcome: request_outcome,
                        });
                    }
                    let score = |hit: bool| {
                        if is_fallback {
                            let mut score = self.fallback_score.lock();
                            let e = score.entry(peer).or_default();
                            if hit {
                                e.0 = e.0.saturating_add(1);
                                self.metrics.fallback_hits.fetch_add(1, Ordering::Relaxed);
                            } else {
                                e.1 = e.1.saturating_add(1);
                            }
                        }
                    };
                    let response = match response {
                        Ok(Ok(r)) if r.groups.len() == chunk.len() => r,
                        Ok(Ok(_)) => {
                            outcome.failed += 1;
                            score(false);
                            continue;
                        }
                        Ok(Err(error)) => {
                            debug!(%error, %peer, "sample request failed");
                            self.note_request_error(peer, &error);
                            outcome.failed += 1;
                            score(false);
                            continue;
                        }
                        Err(_) => {
                            outcome.failed += 1;
                            outcome.timeouts += 1;
                            score(false);
                            continue;
                        }
                    };
                    outcome.bytes += request_bytes + response.encoded_size() as u64;
                    let (ok, invalid, t) = self
                        .verify_groups(data_index, row, chunk, response.groups, manifest)
                        .await;
                    outcome.verify_time += t;
                    outcome.invalid += invalid;
                    score(!ok.is_empty());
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
                let lookup_start = Instant::now();
                let fresh = self.custodians_until(key, deadline).await;
                outcome.lookup_wait += lookup_start.elapsed();
                if *fresh != *custodians {
                    outcome.relookups += 1;
                    (order, custodian_count, previous_count) = make_order(&fresh);
                    // A fresh set is tried at once.
                    continue;
                }
            }
            round += 1;
        }
        outcome.failed_row = outcome.verified < total;
        outcome
    }

    /// The custodians of a topic ([`crate::custody::CustodyManager::custodians`]), or none if
    /// the lookup does not finish by `deadline`: a slow lookup must not delay the verdict past
    /// `T_s`.
    async fn custodians_until(
        self: &Arc<Self>,
        key: CustodyKey,
        deadline: Instant,
    ) -> Arc<Vec<PeerId>> {
        // A set that lost a departed peer is used as it is now and looked up again in the
        // background.
        self.relookup_if_stale(key);
        tokio::time::timeout(
            deadline.saturating_duration_since(Instant::now()),
            self.custody.custodians(key),
        )
        .await
        .unwrap_or_default()
    }

    /// Whether `peer` is in this node's routing table with an address (diagnostics).
    async fn in_routing_table(&self, peer: PeerId) -> bool {
        self.node()
            .get_closest_local_peers(peer.into(), None)
            .await
            .is_ok_and(|peers| peers.iter().any(|(p, _)| *p == peer))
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
        let _permit = self
            .config
            .verify_cpu
            .as_ref()
            .unwrap_or(&self.config.cpu)
            .acquire()
            .await
            .expect("never closed");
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
