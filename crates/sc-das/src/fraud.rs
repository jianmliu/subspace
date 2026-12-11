//! Fraud proofs (AIP-7 Section 4, AIP-6 Section 5.1a).
//!
//! A custodian or reconstructor whose record check finds a committed record that fails a random
//! combination makes a fraud proof from the record's source half and offers it to every peer it
//! is connected to on `/subspace/das-fraud-proof/0.1.0`, standing in for gossip; a peer that has
//! no proof for that (segment, record) and is not fetching one asks for it. A node that receives
//! one verifies it (membership first, then the failing combination) before it acts on it or
//! passes it on, and passes on at most one proof per (segment, record). Offering first keeps a
//! node from receiving the 1 MiB proof from each of its peers: in the 32-node test network,
//! pushing it to every peer sent 6–28 MiB per node. A node that holds
//! a valid proof treats the segment as unavailable for good: it stops sampling and
//! reconstructing it, and [`DasNode::is_available`] is false whatever samples showed.
//!
//! A record whose committed chunks are not a row codeword is not proven here: a holder receives
//! only the source half, whose recomputed root differs from the committed one, so the row looks
//! corrupt rather than fraudulent. Proving it needs all 2^16 committed chunks
//! ([`subspace_das::FraudEvidence::NotRowCodeword`]); see the design document.

use crate::node::DasNode;
use crate::store::RowKey;
use futures::future::join_all;
use parity_scale_codec::{Decode, Encode};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use subspace_das::{CheckedManifest, DataIndex, FraudEvidence, FraudProof};
use subspace_networking::libp2p::PeerId;
use subspace_networking::protocols::request_response::handlers::das::{
    DasFraudProofRequest, DasFraudProofResponse,
};
use tracing::{debug, info, warn};

/// What a node knows of one segment's inconsistency.
#[derive(Debug, Clone)]
pub struct FraudRecord {
    /// When the node first held a valid proof
    pub known_at: Instant,
    /// Records proven inconsistent
    pub records: BTreeSet<u16>,
    /// Who sent the first proof (`None`: this node made it)
    pub from: Option<PeerId>,
}

/// How long a node waits for a proof it asked for before it asks another peer.
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// Fraud proofs known to a node, and those it asked for or is verifying.
#[derive(Debug, Default)]
pub struct FraudState {
    segments: HashMap<DataIndex, FraudRecord>,
    fetching: HashMap<(DataIndex, u16), Instant>,
}

impl DasNode {
    /// When this node first held a valid fraud proof for the segment, if it does.
    pub fn inconsistent_since(&self, data_index: DataIndex) -> Option<Instant> {
        self.fraud
            .lock()
            .segments
            .get(&data_index)
            .map(|r| r.known_at)
    }

    /// What this node knows of the segment's inconsistency.
    pub fn fraud_record(&self, data_index: DataIndex) -> Option<FraudRecord> {
        self.fraud.lock().segments.get(&data_index).cloned()
    }

    /// Whether the segment is available to this node (AIP-7 Section 3): its samples verified and
    /// it knows of no valid fraud proof. (Custody rows are checked by the caller with
    /// [`DasNode::holds_custody_rows`].)
    pub fn is_available(&self, data_index: DataIndex) -> bool {
        self.inconsistent_since(data_index).is_none()
            && self
                .segment_status(data_index)
                .is_some_and(|s| s.available_at.is_some())
    }

    /// Store a valid proof; returns whether it was new for its (segment, record).
    fn note_fraud(&self, data_index: DataIndex, record: u16, from: Option<PeerId>) -> bool {
        let mut state = self.fraud.lock();
        let entry = state
            .segments
            .entry(data_index)
            .or_insert_with(|| FraudRecord {
                known_at: Instant::now(),
                records: BTreeSet::new(),
                from,
            });
        entry.records.insert(record)
    }

    /// A row of `key` failed a combination: make the proof, store it, and push it to peers.
    pub(crate) async fn prove_inconsistent(
        &self,
        manifest: &Arc<CheckedManifest>,
        key: RowKey,
        record: &Arc<Vec<u8>>,
    ) {
        let (data_index, row) = (key.0, u16::from(key.1.0));
        if !self.note_fraud(data_index, row, None) {
            return;
        }

        let chunks = record.as_chunks::<32>().0.to_vec();
        let proof = manifest.fraud_proof(usize::from(row), FraudEvidence::Inconsistent(chunks));
        self.metrics
            .fraud_proofs_made
            .fetch_add(1, Ordering::Relaxed);
        info!(%data_index, row, "segment inconsistent: fraud proof made");
        self.spread_fraud_proof(data_index, row, Arc::new(proof.encode()), None)
            .await;
    }

    /// Offer a proof to every connected peer except `except`, and send it to those that ask.
    async fn spread_fraud_proof(
        &self,
        data_index: DataIndex,
        record: u16,
        proof: Arc<Vec<u8>>,
        except: Option<PeerId>,
    ) {
        let peers = match self.node().connected_peers().await {
            Ok(peers) => peers,
            Err(error) => {
                warn!(?error, "cannot list peers to offer a fraud proof");
                return;
            }
        };
        let sends = peers
            .into_iter()
            .filter(|p| Some(*p) != except)
            .map(|peer| {
                let proof = Arc::clone(&proof);
                async move {
                    let addresses = self.custody.addresses(&peer);
                    self.metrics
                        .fraud_offers_sent
                        .fetch_add(1, Ordering::Relaxed);
                    let offer = DasFraudProofRequest {
                        data_index: data_index.0,
                        record,
                        proof: None,
                    };
                    match self
                        .node()
                        .send_generic_request(peer, addresses.clone(), offer)
                        .await
                    {
                        Ok(DasFraudProofResponse::Wanted) => {}
                        Ok(_) => return,
                        Err(error) => {
                            debug!(%error, %peer, "fraud proof offer not delivered");
                            return;
                        }
                    }
                    self.metrics
                        .fraud_proofs_sent
                        .fetch_add(1, Ordering::Relaxed);
                    let request = DasFraudProofRequest {
                        data_index: data_index.0,
                        record,
                        proof: Some(proof.as_ref().clone()),
                    };
                    if let Err(error) = self
                        .node()
                        .send_generic_request(peer, addresses, request)
                        .await
                    {
                        debug!(%error, %peer, "fraud proof not delivered");
                    }
                }
            });
        join_all(sends).await;
    }

    pub(crate) async fn handle_fraud_proof(
        self: Arc<Self>,
        peer: PeerId,
        request: DasFraudProofRequest,
    ) -> Option<DasFraudProofResponse> {
        let data_index = DataIndex(request.data_index);
        let record = request.record;
        let key = (data_index, record);
        let Some(bytes) = request.proof else {
            // An offer: ask for the proof unless one is held or being fetched.
            let mut state = self.fraud.lock();
            let known = state
                .segments
                .get(&data_index)
                .is_some_and(|r| r.records.contains(&record));
            let fetching = state
                .fetching
                .get(&key)
                .is_some_and(|since| since.elapsed() < FETCH_TIMEOUT);
            if known || fetching || self.feed.get(data_index).is_none() {
                return Some(DasFraudProofResponse::NotWanted);
            }
            state.fetching.insert(key, Instant::now());
            return Some(DasFraudProofResponse::Wanted);
        };
        self.metrics
            .fraud_proofs_received
            .fetch_add(1, Ordering::Relaxed);
        let rejected = Some(DasFraudProofResponse::Rejected);
        let proof = match FraudProof::decode(&mut bytes.as_slice()) {
            Ok(proof) if proof.record_index == record => proof,
            _ => {
                self.metrics
                    .fraud_proofs_invalid
                    .fetch_add(1, Ordering::Relaxed);
                return rejected;
            }
        };
        let known = self
            .fraud
            .lock()
            .segments
            .get(&data_index)
            .is_some_and(|r| r.records.contains(&record));
        if known {
            return rejected;
        }
        let valid = match self.feed.get(data_index) {
            Some(segment) => {
                let setup = Arc::clone(&self.setup);
                let _permit = self.config.cpu.acquire().await.ok()?;
                let start = Instant::now();
                let valid = tokio::task::spawn_blocking(move || {
                    proof.verify(
                        &setup.erasure_coding,
                        &segment.segment_root,
                        &segment.y_digest,
                    )
                })
                .await
                .unwrap_or(false);
                self.metrics
                    .fraud_verify_micros
                    .fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
                valid
            }
            None => false,
        };
        self.fraud.lock().fetching.remove(&key);
        if !valid {
            self.metrics
                .fraud_proofs_invalid
                .fetch_add(1, Ordering::Relaxed);
            return rejected;
        }
        if !self.note_fraud(data_index, record, Some(peer)) {
            return rejected;
        }
        self.metrics
            .fraud_proofs_accepted
            .fetch_add(1, Ordering::Relaxed);
        info!(%data_index, record, %peer, "segment inconsistent: fraud proof received");
        let das = Arc::clone(&self);
        let bytes = Arc::new(bytes);
        tokio::spawn(async move {
            das.spread_fraud_proof(data_index, record, bytes, Some(peer))
                .await
        });
        Some(DasFraudProofResponse::Accepted)
    }
}
