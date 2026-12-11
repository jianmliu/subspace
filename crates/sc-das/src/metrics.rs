//! Per-node counters for the test network.

use std::sync::atomic::{AtomicU64, Ordering};

macro_rules! counters {
    ($($(#[$doc:meta])* $name:ident,)*) => {
        /// Live counters of one node.
        #[derive(Debug, Default)]
        pub struct NodeMetrics {
            $($(#[$doc])* pub $name: AtomicU64,)*
        }

        /// A snapshot of [`NodeMetrics`].
        #[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
        pub struct MetricsSnapshot {
            $($(#[$doc])* pub $name: u64,)*
        }

        impl NodeMetrics {
            /// Read all counters.
            pub fn snapshot(&self) -> MetricsSnapshot {
                MetricsSnapshot {
                    $($name: self.$name.load(Ordering::Relaxed),)*
                }
            }
        }

        impl MetricsSnapshot {
            /// Counter differences since `before`.
            pub fn since(&self, before: &Self) -> Self {
                Self {
                    $($name: self.$name - before.$name,)*
                }
            }
        }
    };
}

counters! {
    /// Sample requests sent
    sample_requests_sent,
    /// Sample requests that failed (error, timeout, or no response)
    sample_requests_failed,
    /// Sample requests sent to another custodian after the first
    sample_retries,
    /// Sample requests sent to a reconstructor after all custodians failed
    sample_fallbacks,
    /// Groups received and verified
    sample_groups_ok,
    /// Groups received that failed verification
    sample_groups_invalid,
    /// Groups asked for but not returned
    sample_groups_missing,
    /// Encoded bytes of sample requests sent and responses received
    sample_bytes_received,
    /// Sample requests answered
    sample_requests_served,
    /// Groups served
    sample_groups_served,
    /// Groups of this node's own samples answered from its own custody (no request)
    sample_groups_local,
    /// Encoded bytes of sample requests received and responses sent
    sample_bytes_served,
    /// Row extensions by FFT done to serve samples
    row_extensions,
    /// Time spent on those extensions, microseconds
    row_extension_micros,
    /// Row offers sent
    row_offers_sent,
    /// Rows accepted from offers received
    row_offers_accepted,
    /// Rows offered to this node and declined
    row_offers_declined,
    /// Rows fetched (row protocol, as client)
    row_fetches,
    /// Row fetches that failed
    row_fetches_failed,
    /// Encoded bytes of rows received
    row_bytes_received,
    /// Rows served (row protocol, as server)
    rows_served,
    /// Encoded bytes of rows served
    row_bytes_served,
    /// Rows that passed the custodian's check and were stored
    rows_stored,
    /// Rows that failed the custodian's check
    rows_rejected,
    /// Time spent checking rows, microseconds
    row_check_micros,
    /// DHT lookups of custodians
    lookups,
    /// Time spent in lookups, microseconds
    lookup_micros,
    /// DHT lookups that found no peer (failed or timed out; not cached)
    lookups_empty,
    /// Custody refreshes skipped because one was still in progress
    refreshes_skipped,
    /// Sample requests sent to custodians of the previous era (handover overlap)
    sample_prev_era,
    /// Sample requests refused by a selective policy (adversary model)
    samples_refused,
    /// Row requests refused by a selective policy (adversary model)
    rows_refused,
    /// Custody rows this node pulled itself (handover, joining, repair)
    custody_pulled,
    /// Of those, rows pulled from a custodian of the previous era
    custody_pulled_prev_era,
    /// Rows dropped after the handover overlap (no longer custodied)
    rows_pruned,
    /// Rows recovered by erasure decoding (reconstructor)
    rows_reconstructed,
    /// Time spent decoding, microseconds (wall, all threads)
    reconstruct_micros,
    /// Recovered rows re-encoded and checked against their committed roots (reconstructor)
    rows_encoded,
    /// Time spent on those rows, microseconds (wall per row, summed)
    row_encode_micros,
    /// Recovered rows whose re-encoding does not hash to the committed root: not re-served
    rows_encode_mismatch,
    /// Fraud proofs this node made from a row that failed its check
    fraud_proofs_made,
    /// Fraud proofs received
    fraud_proofs_received,
    /// Of those, valid and new (stored and passed on)
    fraud_proofs_accepted,
    /// Of those received, invalid
    fraud_proofs_invalid,
    /// Fraud proofs offered to peers
    fraud_offers_sent,
    /// Fraud proofs sent to peers (that answered an offer with "wanted")
    fraud_proofs_sent,
    /// Time spent verifying fraud proofs, microseconds
    fraud_verify_micros,
    /// Erasure decoding in core-microseconds (wall time × threads)
    decode_core_micros,
    /// Sampling rounds of a segment after the first (re-sampling after a failed verdict)
    resample_rounds,
    /// Sample requests received at a reconstructor for rows it does not hold (evidence that
    /// samplers fail on the row's custodians)
    fallback_misses,
    /// Reconstruction attempts started by the automatic trigger
    reconstruction_attempts,
    /// Attempts that ended with fewer than 128 rows (nothing recovered)
    reconstruction_short,
    /// Segments a reconstructor gave up on after its last attempt
    reconstructions_given_up,
    /// Segments a reconstructor decoded and re-seeded
    reconstructions_done,
    /// Sample requests sent in re-sampling rounds (rounds after the first)
    resample_requests,
    /// Re-sampling rounds that were due but held back by the re-sampling budget (counted once
    /// per due round)
    resample_deferred,
    /// Trigger (b) confirmations started (pulls of rows that other peers asked for)
    evidence_confirmations,
    /// Of those, confirmations in which every row was obtained (no reconstruction)
    evidence_dismissed,
    /// Rows pulled by confirmations
    evidence_rows_pulled,
    /// Registry lookups (DHT) for reconstructor discovery
    discovery_lookups,
    /// Registry requests sent (announcements and queries)
    discovery_requests,
    /// Time in registry exchanges (lookup and requests), microseconds
    discovery_micros,
    /// Announcements received as a registry node
    registry_announces,
    /// Queries answered as a registry node
    registry_queries,
    /// Removals of a peer from a cached custodian set after a dial failure
    custodians_evicted,
    /// Custodian sets looked up again after an eviction
    stale_relookups,
    /// Announcements refused as a registry node (not admissible, not responsible, or cap full)
    registry_refused,
    /// Sample requests to reconstructors that returned verified groups
    fallback_hits,
    /// Reconstruction notices sent (started and recovered)
    notices_sent,
    /// "Started" notices received from known reconstructors
    started_received,
    /// "Recovered" notices received that moved a re-sampling round forward
    recovered_received,
    /// First sampling rounds held back by the first-round budget
    first_deferred,
}
