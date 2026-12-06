//! The writer's push of a segment's rows to custodians (AIP-7 Section 5, "Publication").
//!
//! The writer is a [`DasNode`] whose store holds all rows of its segments (it also serves them
//! with the row protocol, and samples as a reconstructor). For each row it looks up the
//! custodians of the row's topic and offers the row to them, closest first, until one accepts;
//! that custodian fetches the row, checks it, and replicates it to the other custodians.

use crate::node::DasNode;
use crate::store::StoredRow;
use futures::StreamExt;
use std::sync::Arc;
use std::time::{Duration, Instant};
use subspace_das::{DataIndex, RowIndex};

/// The outcome of pushing a segment.
#[derive(Debug, Clone, Default)]
pub struct PushReport {
    /// Rows pushed (accepted by a custodian)
    pub pushed: usize,
    /// Rows that no custodian found by lookup accepted
    pub refused: usize,
    /// Offers sent
    pub offers: usize,
    /// Time to send all offers (custodians fetch and check afterwards)
    pub elapsed: Duration,
}

/// Put a segment's rows into the writer's own store.
pub fn load_segment(writer: &DasNode, data_index: DataIndex, rows: &[(StoredRow, RowIndex)]) {
    for (stored, row) in rows {
        writer.store.insert((data_index, *row), stored.clone());
    }
}

/// Offer each of `rows` of a segment (which must be in the writer's store) once to one custodian
/// found by lookup, with up to `concurrency` rows in flight.
pub async fn push_segment(
    writer: &Arc<DasNode>,
    data_index: DataIndex,
    rows: Vec<RowIndex>,
    concurrency: usize,
) -> PushReport {
    let start = Instant::now();
    let results = futures::stream::iter(rows)
        .map(|row| {
            let writer = Arc::clone(writer);
            async move {
                let key = writer.custody.key(data_index, row);
                let custodians = writer.custody.custodians(key).await;
                let mut offers = 0;
                for &peer in custodians.iter() {
                    if peer == writer.id() {
                        continue;
                    }
                    offers += 1;
                    if let Some(accepted) = writer.offer_rows(peer, data_index, vec![row.0]).await
                        && accepted.contains(&row.0)
                    {
                        return (true, offers);
                    }
                }
                (false, offers)
            }
        })
        .buffer_unordered(concurrency.max(1))
        .collect::<Vec<_>>()
        .await;
    let mut report = PushReport::default();
    for (ok, offers) in results {
        report.offers += offers;
        if ok {
            report.pushed += 1;
        } else {
            report.refused += 1;
        }
    }
    report.elapsed = start.elapsed();
    report
}
