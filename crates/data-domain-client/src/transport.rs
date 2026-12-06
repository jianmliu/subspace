//! Off-chain transport between clients and operators, and between operators during repair.
//!
//! Two calls, as the design's HTTP endpoints `PUT/GET /object/{id}/record/{i}`: put a record
//! (ingestion; answered with a signed receipt) and get a record (reads and repair). Endpoints are
//! the byte strings operators register on chain. [`LocalNetwork`] delivers calls in process by
//! endpoint; an HTTP transport implements the same trait for the development node.

use crate::types::{AccountId, Commitment, ObjectId};
use parking_lot::RwLock;
use sp_core::{Pair as _, sr25519};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Why a transport call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    /// No service at the endpoint.
    Unreachable,
    /// The service refused (an operator withholding reads, or not assigned).
    Refused(String),
    /// The service does not have the record.
    NotFound,
    /// The service rejected the data (it does not match the commitment).
    Rejected(String),
}

impl core::fmt::Display for TransportError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for TransportError {}

/// An operator's signed acknowledgement that it stored a record matching a commitment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IngestReceipt {
    pub object: ObjectId,
    pub record_index: u32,
    pub commitment: Commitment,
    /// The operator's owner account (an sr25519 public key).
    pub signer: AccountId,
    pub signature: [u8; 64],
}

impl IngestReceipt {
    /// The signed message: `BLAKE3("autonomys-data-domain-ingest-receipt-v1" ‖ object ‖ index ‖
    /// commitment)`.
    pub fn message(object: ObjectId, record_index: u32, commitment: &Commitment) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        h.update(b"autonomys-data-domain-ingest-receipt-v1");
        h.update(&object.to_le_bytes());
        h.update(&record_index.to_le_bytes());
        h.update(commitment);
        *h.finalize().as_bytes()
    }

    pub fn sign(
        pair: &sr25519::Pair,
        object: ObjectId,
        record_index: u32,
        commitment: Commitment,
    ) -> Self {
        let sig = pair.sign(&Self::message(object, record_index, &commitment));
        Self {
            object,
            record_index,
            commitment,
            signer: crate::chain::account_of(pair),
            signature: sig.0,
        }
    }

    /// Whether the signature is valid for `signer`.
    pub fn verify(&self) -> bool {
        let public = sr25519::Public::from_raw(*self.signer.as_ref());
        let sig = sr25519::Signature::from_raw(self.signature);
        sr25519::Pair::verify(
            &sig,
            Self::message(self.object, self.record_index, &self.commitment),
            &public,
        )
    }
}

/// What an operator serves.
pub trait RecordService: Send + Sync {
    /// Stores a record after checking it against the object's commitment.
    fn put_record(
        &self,
        object: ObjectId,
        index: u32,
        data: Vec<u8>,
    ) -> Result<IngestReceipt, TransportError>;
    /// Returns a stored record.
    fn get_record(&self, object: ObjectId, index: u32) -> Result<Vec<u8>, TransportError>;
}

/// How clients and operators reach an endpoint.
pub trait Transport: Send + Sync {
    fn put_record(
        &self,
        endpoint: &[u8],
        object: ObjectId,
        index: u32,
        data: Vec<u8>,
    ) -> Result<IngestReceipt, TransportError>;
    fn get_record(
        &self,
        endpoint: &[u8],
        object: ObjectId,
        index: u32,
    ) -> Result<Vec<u8>, TransportError>;
}

/// In-process delivery by endpoint, with byte counters.
#[derive(Default)]
pub struct LocalNetwork {
    services: RwLock<HashMap<Vec<u8>, Arc<dyn RecordService>>>,
    pub bytes_put: AtomicU64,
    pub bytes_got: AtomicU64,
}

impl LocalNetwork {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn register(&self, endpoint: &[u8], service: Arc<dyn RecordService>) {
        self.services.write().insert(endpoint.to_vec(), service);
    }

    /// Takes an endpoint offline.
    pub fn unregister(&self, endpoint: &[u8]) {
        self.services.write().remove(endpoint);
    }

    fn service(&self, endpoint: &[u8]) -> Result<Arc<dyn RecordService>, TransportError> {
        self.services
            .read()
            .get(endpoint)
            .cloned()
            .ok_or(TransportError::Unreachable)
    }
}

impl Transport for LocalNetwork {
    fn put_record(
        &self,
        endpoint: &[u8],
        object: ObjectId,
        index: u32,
        data: Vec<u8>,
    ) -> Result<IngestReceipt, TransportError> {
        let s = self.service(endpoint)?;
        self.bytes_put
            .fetch_add(data.len() as u64, Ordering::Relaxed);
        s.put_record(object, index, data)
    }

    fn get_record(
        &self,
        endpoint: &[u8],
        object: ObjectId,
        index: u32,
    ) -> Result<Vec<u8>, TransportError> {
        let data = self.service(endpoint)?.get_record(object, index)?;
        self.bytes_got
            .fetch_add(data.len() as u64, Ordering::Relaxed);
        Ok(data)
    }
}
