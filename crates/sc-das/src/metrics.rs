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
}
