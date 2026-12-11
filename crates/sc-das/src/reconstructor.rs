//! Reconstructors (AIP-7 Section 5, PoC-4 design Section 5): a node that custodies whole
//! strata, holds at least 128 rows of a pending segment, extends it back to 256 rows, and
//! re-seeds custodians that lack their rows.
//!
//! - **Collect.** A reconstructor accepts every row offered to it (it custodies whole strata)
//!   and pulls the rows it lacks from their custodians ([`DasNode::collect_segment`]). Every
//!   row is checked as a custodian checks it (record root against the manifest, both random
//!   combinations).
//! - **Decode.** With at least 128 of 256 rows, the missing records are recovered by erasure
//!   decoding over the record columns, as the archiver's `PiecesReconstructor` does: for each of
//!   the 2^15 chunk positions, `ErasureCoding::recover` on the 256 values of that position
//!   (source and parity interleaved, the piece positions). With fewer than 128 rows nothing is
//!   recovered and the segment is reported unrecoverable.
//! - **Check.** Each recovered row is re-encoded and checked as a custodian checks a row: its
//!   root must be the committed one. A row whose re-encoding does not match cannot be re-served
//!   (AIP-7 Section 5) and is dropped. With hash commitments this takes tens of milliseconds per
//!   row; with KZG, recomputing the row's FK20 proof set took about 8 s.
//! - **Re-seed.** For every row it holds, the reconstructor looks up the row's custodians and
//!   offers each custodian its rows in one offer (`/subspace/das-row-offer/0.1.0`); custodians
//!   that lack a row fetch it, check it, and replicate it to their co-custodians, as on the
//!   writer's push. It also serves samples when a row's custodians all fail.

use crate::node::{DasNode, PullReport, RECORD_BYTES, RowCheckError};
use crate::store::StoredRow;
use futures::StreamExt;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use subspace_das::grid::{CELL_BYTES, RECORD_SCALARS, SOURCE_ROWS};
use subspace_das::{DasSetup, DataIndex, ROWS, RowIndex};
use subspace_kzg::Scalar;
use subspace_networking::libp2p::PeerId;

/// The outcome of reconstructing a segment at a reconstructor.
#[derive(Debug, Clone, Default)]
pub struct ReconstructionReport {
    /// Segment
    pub data_index: DataIndex,
    /// Rows held before decoding
    pub held: usize,
    /// Rows recovered by erasure decoding (and checked against their committed roots)
    pub recovered: usize,
    /// All 256 rows are held afterwards. `false` if fewer than 128 rows were held: then nothing
    /// is recovered or claimed.
    pub complete: bool,
    /// Erasure decoding succeeded (at least 128 checked rows held): the segment is recoverable
    /// from the rows this node holds, whether or not it checked and stored every missing row
    pub decoded: bool,
    /// Missing rows decoded but not checked or stored, because they were left to other
    /// reconstructors ([`DasNode::reconstruct_rows`] with a share)
    pub skipped: usize,
    /// The recovered rows (stored)
    pub rows: Vec<RowIndex>,
    /// Wall time of the erasure decoding
    pub decode_time: Duration,
    /// Recovered rows whose re-encoding does not hash to the committed root (not stored)
    pub mismatched: usize,
    /// Wall time of re-encoding and checking the recovered rows
    pub encode_time: Duration,
    /// Total wall time
    pub elapsed: Duration,
}

/// The outcome of re-seeding custodians from a reconstructor.
#[derive(Debug, Clone, Default)]
pub struct ReseedReport {
    /// Rows offered
    pub rows: usize,
    /// Custodians offered rows (one offer each)
    pub peers: usize,
    /// Rows accepted by custodians (they lacked them and fetch them)
    pub accepted: usize,
    /// Time to send the offers
    pub elapsed: Duration,
}

/// Recover the missing records of a segment from at least 128 of its 256 records, by erasure
/// decoding each of the 2^15 chunk positions across the rows (the archiver's piece recovery,
/// `ErasureCoding::recover`), on `threads` threads. `rows` is indexed by piece position (source
/// and parity interleaved). Returns the recovered records, by row.
pub fn recover_records(
    setup: &DasSetup,
    rows: &[Option<Arc<Vec<u8>>>],
    threads: usize,
) -> Result<Vec<(RowIndex, Vec<u8>)>, String> {
    if rows.len() != ROWS {
        return Err(format!("expected {ROWS} rows, got {}", rows.len()));
    }
    let held = rows.iter().filter(|r| r.is_some()).count();
    if held < SOURCE_ROWS {
        return Err(format!(
            "only {held} of {ROWS} rows held, at least {SOURCE_ROWS} needed"
        ));
    }
    if rows.iter().flatten().any(|r| r.len() != RECORD_BYTES) {
        return Err("record of the wrong length".into());
    }
    let missing: Vec<usize> = (0..ROWS).filter(|&r| rows[r].is_none()).collect();
    if missing.is_empty() {
        return Ok(Vec::new());
    }
    let threads = threads.clamp(1, 64);
    let per_thread = RECORD_SCALARS.div_ceil(threads);
    let parts: Vec<Result<Vec<Vec<u8>>, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|t| {
                let missing = &missing;
                scope.spawn(move || {
                    let from = t * per_thread;
                    let to = ((t + 1) * per_thread).min(RECORD_SCALARS);
                    let mut out = vec![Vec::with_capacity((to - from) * CELL_BYTES); missing.len()];
                    let mut shards: Vec<Option<Scalar>> = Vec::with_capacity(ROWS);
                    for column in from..to {
                        shards.clear();
                        let at = column * CELL_BYTES;
                        for row in rows {
                            shards.push(match row {
                                Some(record) => {
                                    let bytes: &[u8; CELL_BYTES] = record[at..at + CELL_BYTES]
                                        .try_into()
                                        .expect("length checked");
                                    Some(Scalar::try_from(bytes).map_err(|e| {
                                        format!("chunk {column} is not a scalar: {e}")
                                    })?)
                                }
                                None => None,
                            });
                        }
                        let recovered = setup.erasure_coding.recover(&shards)?;
                        for (i, &r) in missing.iter().enumerate() {
                            out[i].extend_from_slice(&recovered[r].to_bytes());
                        }
                    }
                    Ok(out)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("decoding does not panic"))
            .collect()
    });
    let mut records = vec![Vec::with_capacity(RECORD_BYTES); missing.len()];
    for part in parts {
        for (record, chunk) in records.iter_mut().zip(part?) {
            record.extend_from_slice(&chunk);
        }
    }
    Ok(missing
        .into_iter()
        .map(|r| RowIndex(r as u8))
        .zip(records)
        .collect())
}

impl DasNode {
    /// A reconstructor's intake of a pending segment: pull every row it lacks from the row's
    /// custodians (and other reconstructors) until `deadline`, checking each.
    pub async fn collect_segment(
        self: &Arc<Self>,
        data_index: DataIndex,
        deadline: Instant,
    ) -> PullReport {
        let missing: Vec<RowIndex> = (0..=u8::MAX)
            .map(RowIndex)
            .filter(|&row| !self.store.contains(&(data_index, row)))
            .collect();
        self.pull_rows(data_index, missing, deadline, 4 * self.config.pull_parallel)
            .await
    }

    /// Extend a pending segment back to 256 rows from the rows this node holds: erasure
    /// decoding if it holds at least 128 rows, then the record check of each recovered row,
    /// which is stored with the others if its root is the committed one. With fewer than 128 rows, nothing is recovered and
    /// [`ReconstructionReport::complete`] is `false`.
    pub async fn reconstruct_segment(
        self: &Arc<Self>,
        data_index: DataIndex,
        threads: usize,
    ) -> ReconstructionReport {
        self.reconstruct_rows(data_index, threads, None).await
    }

    /// As [`DasNode::reconstruct_segment`], but checks and stores only the recovered rows in
    /// `only`, if given; the other missing rows are decoded
    /// and dropped (left to other reconstructors, [`DasNode::reconstruction_share`]).
    pub async fn reconstruct_rows(
        self: &Arc<Self>,
        data_index: DataIndex,
        threads: usize,
        only: Option<&HashSet<RowIndex>>,
    ) -> ReconstructionReport {
        let start = Instant::now();
        let rows: Vec<Option<StoredRow>> = (0..=u8::MAX)
            .map(|r| self.store.get(&(data_index, RowIndex(r))))
            .collect();
        let held = rows.iter().filter(|r| r.is_some()).count();
        let mut report = ReconstructionReport {
            data_index,
            held,
            complete: held == ROWS,
            decoded: held == ROWS,
            ..ReconstructionReport::default()
        };
        if held == ROWS || held < SOURCE_ROWS {
            report.elapsed = start.elapsed();
            return report;
        }

        // Erasure decoding on `threads` of the shared CPU permits.
        let threads = threads.max(1);
        let records: Vec<Option<Arc<Vec<u8>>>> = rows
            .iter()
            .map(|r| r.as_ref().map(|r| Arc::clone(&r.record)))
            .collect();
        let decoded = {
            let _permits = self
                .config
                .cpu
                .acquire_many(threads as u32)
                .await
                .expect("never closed");
            let setup = Arc::clone(&self.setup);
            let decode_start = Instant::now();
            let decoded =
                tokio::task::spawn_blocking(move || recover_records(&setup, &records, threads))
                    .await
                    .expect("decoding does not panic");
            report.decode_time = decode_start.elapsed();
            decoded
        };
        let decoded = match decoded {
            Ok(decoded) => decoded,
            Err(error) => {
                tracing::warn!(%error, %data_index, "reconstruction failed");
                report.elapsed = start.elapsed();
                return report;
            }
        };
        report.decoded = true;
        self.metrics
            .reconstruct_micros
            .fetch_add(report.decode_time.as_micros() as u64, Ordering::Relaxed);
        self.metrics.decode_core_micros.fetch_add(
            report.decode_time.as_micros() as u64 * threads as u64,
            Ordering::Relaxed,
        );
        let all = decoded.len();
        let decoded: Vec<(RowIndex, Vec<u8>)> = decoded
            .into_iter()
            .filter(|(row, _)| only.is_none_or(|only| only.contains(row)))
            .collect();
        report.skipped = all - decoded.len();

        // Check the recovered rows against their committed roots, one row per CPU permit.
        let manifest = match self.feed.get(data_index) {
            Some(segment) => self.manifests.get(&segment).await.ok().map(|(m, _)| m),
            None => None,
        };
        let Some(manifest) = manifest else {
            report.elapsed = start.elapsed();
            return report;
        };
        let encode_start = Instant::now();
        let checked: Vec<(RowIndex, StoredRow, Result<_, RowCheckError>)> =
            futures::stream::iter(decoded)
                .map(|(row, record)| {
                    let manifest = Arc::clone(&manifest);
                    async move {
                        let row_start = Instant::now();
                        let stored = StoredRow {
                            record: Arc::new(record),
                        };
                        let result = self.check_row(&manifest, row, &stored).await;
                        self.metrics.rows_encoded.fetch_add(1, Ordering::Relaxed);
                        self.metrics
                            .row_encode_micros
                            .fetch_add(row_start.elapsed().as_micros() as u64, Ordering::Relaxed);
                        (row, stored, result)
                    }
                })
                .buffer_unordered(threads)
                .collect()
                .await;
        report.encode_time = encode_start.elapsed();
        for (row, stored, result) in checked {
            match result {
                Ok(tree) => {
                    self.store.put_extended((data_index, row), tree);
                    self.store.insert((data_index, row), stored);
                    report.recovered += 1;
                    report.rows.push(row);
                }
                Err(error) => {
                    tracing::warn!(?error, %data_index, row = row.0, "recovered row does not match its commitment");
                    self.metrics
                        .rows_encode_mismatch
                        .fetch_add(1, Ordering::Relaxed);
                    report.mismatched += 1;
                }
            }
        }
        report.rows.sort();
        self.metrics
            .rows_reconstructed
            .fetch_add(report.recovered as u64, Ordering::Relaxed);
        report.complete = self.store.rows_of(data_index).len() == ROWS;
        report.elapsed = start.elapsed();
        report
    }

    /// Re-seed custodians from this node's rows of a pending segment: look up each row's
    /// custodians this era and offer every custodian, in one offer, the rows it custodies.
    /// Custodians that lack a row fetch it, check it, and replicate it.
    pub async fn reseed_segment(
        self: &Arc<Self>,
        data_index: DataIndex,
        parallel: usize,
    ) -> ReseedReport {
        let start = Instant::now();
        let me = self.id();
        let rows = self.store.rows_of(data_index);
        let mut by_peer: BTreeMap<PeerId, Vec<u8>> = BTreeMap::new();
        for &row in &rows {
            let custodians = self
                .custody
                .custodians(self.custody.key(data_index, row))
                .await;
            for &peer in custodians.iter() {
                if peer != me {
                    by_peer.entry(peer).or_default().push(row.0);
                }
            }
        }
        let peers = by_peer.len();
        let accepted: usize = futures::stream::iter(by_peer)
            .map(|(peer, rows)| {
                let das = Arc::clone(self);
                async move {
                    das.offer_rows(peer, data_index, rows)
                        .await
                        .map_or(0, |a| a.len())
                }
            })
            .buffer_unordered(parallel.max(1))
            .collect::<Vec<usize>>()
            .await
            .into_iter()
            .sum();
        ReseedReport {
            rows: rows.len(),
            peers,
            accepted,
            elapsed: start.elapsed(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A valid segment (each chunk position a Reed–Solomon codeword over the 256 rows), random
    /// in its first columns and zero elsewhere, built with the archiver's `extend`.
    fn segment(setup: &DasSetup, random_columns: usize) -> Vec<Vec<u8>> {
        let mut rows = vec![vec![0u8; RECORD_BYTES]; ROWS];
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        for column in 0..random_columns {
            let source: Vec<Scalar> = (0..SOURCE_ROWS)
                .map(|_| {
                    let mut bytes = [0u8; 31];
                    for b in bytes.iter_mut() {
                        x ^= x << 13;
                        x ^= x >> 7;
                        x ^= x << 17;
                        *b = x as u8;
                    }
                    Scalar::from(&bytes)
                })
                .collect();
            let parity = setup.erasure_coding.extend(&source).unwrap();
            for (i, (s, p)) in source.iter().zip(&parity).enumerate() {
                let at = column * CELL_BYTES;
                rows[2 * i][at..at + CELL_BYTES].copy_from_slice(&s.to_bytes());
                rows[2 * i + 1][at..at + CELL_BYTES].copy_from_slice(&p.to_bytes());
            }
        }
        rows
    }

    #[test]
    fn recovers_from_any_half_and_not_from_less() {
        let setup = DasSetup::get();
        let full = segment(&setup, 64);
        // Keep 128 rows: all parity rows and no source rows except the last (the hardest case
        // has the source rows missing), minus one parity row.
        let mut kept: Vec<usize> = (0..ROWS).filter(|r| r % 2 == 1).collect();
        kept.pop();
        kept.push(254);
        assert_eq!(kept.len(), SOURCE_ROWS);
        let rows: Vec<Option<Arc<Vec<u8>>>> = (0..ROWS)
            .map(|r| kept.contains(&r).then(|| Arc::new(full[r].clone())))
            .collect();
        let recovered = recover_records(&setup, &rows, 4).unwrap();
        assert_eq!(recovered.len(), ROWS - SOURCE_ROWS);
        for (row, record) in &recovered {
            assert!(!kept.contains(&usize::from(row.0)));
            assert_eq!(record, &full[usize::from(row.0)], "row {}", row.0);
        }

        // 127 rows: refused.
        let mut fewer = rows.clone();
        fewer[kept[0]] = None;
        assert!(recover_records(&setup, &fewer, 4).is_err());
    }
}
