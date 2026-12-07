//! The writer: creates objects, uploads records to the assigned operators, checks their signed
//! receipts, and challenges each replica once after its on-chain receipt (ingestion challenges,
//! AIP-4 Section 4), which is what takes the object `Live`.

use crate::chain::{Chain, ChainError, account_of};
use crate::challenger::{Challenger, RecordSource};
use crate::records::PreparedObject;
use crate::transport::{IngestReceipt, Transport, TransportError};
use crate::types::*;
use sp_core::sr25519;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Client-side failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientError {
    Chain(ChainError),
    UnknownObject(ObjectId),
    UnknownOperator(OperatorId),
    /// The commitment list in the block body does not match the registry's root.
    BadCommitments(ObjectId),
    Transport {
        operator: OperatorId,
        index: u32,
        error: TransportError,
    },
    /// A receipt that is not signed by the operator's owner or names another commitment.
    BadReceipt {
        operator: OperatorId,
        index: u32,
    },
    /// A replica returned record `index` not matching its commitment.
    Corrupt {
        operator: OperatorId,
        index: u32,
    },
    /// No replica returned record `index` matching its commitment.
    Unavailable {
        index: u32,
    },
}

impl From<ChainError> for ClientError {
    fn from(e: ChainError) -> Self {
        ClientError::Chain(e)
    }
}

impl core::fmt::Display for ClientError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for ClientError {}

/// Objects a writer still holds, by id.
#[derive(Default)]
pub struct Held(pub HashMap<ObjectId, Arc<PreparedObject>>);

impl RecordSource for Held {
    fn record(&self, object: ObjectId, index: u32) -> Option<Vec<u8>> {
        self.0.get(&object)?.records.get(index as usize).cloned()
    }
}

/// What an upload did.
#[derive(Debug, Clone)]
pub struct UploadReport {
    pub receipts: Vec<IngestReceipt>,
    pub bytes: u64,
    pub elapsed: Duration,
}

pub struct Writer<C: Chain> {
    chain: Arc<C>,
    signer: sr25519::Pair,
    account: AccountId,
    net: Arc<dyn Transport>,
    pub held: Held,
    pub challenger: Challenger,
    cursor: u64,
    /// Ingestion challenges still to commit: `(object, operator)`.
    to_challenge: BTreeSet<(ObjectId, OperatorId)>,
}

impl<C: Chain> Writer<C> {
    pub fn new(chain: Arc<C>, signer: sr25519::Pair, net: Arc<dyn Transport>) -> Self {
        let (_, cursor) = chain.events_since(u64::MAX);
        Self {
            account: account_of(&signer),
            challenger: Challenger::new(signer.clone()),
            chain,
            signer,
            net,
            held: Held::default(),
            cursor,
            to_challenge: BTreeSet::new(),
        }
    }

    pub fn account(&self) -> &AccountId {
        &self.account
    }

    fn created(events: &[Event]) -> Result<ObjectId, ClientError> {
        events
            .iter()
            .find_map(|e| match e {
                Event::ObjectCreated { object, .. } => Some(*object),
                _ => None,
            })
            .ok_or_else(|| ClientError::Chain(ChainError::Transport("no ObjectCreated".into())))
    }

    /// Creates an object from prepared records; the lease is prepaid from the writer's account.
    pub fn create(
        &mut self,
        key: H256,
        kind: ObjectKind,
        prepared: PreparedObject,
        value_at_risk: Balance,
        lease_eras: u32,
    ) -> Result<ObjectId, ClientError> {
        let events = self.chain.submit(
            &self.signer,
            Call::Create {
                key,
                kind,
                commitments: prepared.commitments.clone(),
                size: prepared.size,
                value_at_risk,
                lease_eras,
                refund_to: self.account.clone(),
            },
        )?;
        let id = Self::created(&events)?;
        self.held.0.insert(id, Arc::new(prepared));
        Ok(id)
    }

    /// A new version of a Mutable object.
    pub fn update(
        &mut self,
        key: H256,
        prepared: PreparedObject,
        lease_eras: u32,
    ) -> Result<ObjectId, ClientError> {
        let events = self.chain.submit(
            &self.signer,
            Call::Update {
                key,
                commitments: prepared.commitments.clone(),
                size: prepared.size,
                lease_eras,
            },
        )?;
        let id = Self::created(&events)?;
        self.held.0.insert(id, Arc::new(prepared));
        Ok(id)
    }

    /// Uploads every record to every replica still `Assigned`, one thread per replica, and
    /// checks each signed receipt.
    pub fn upload(&self, object: ObjectId) -> Result<UploadReport, ClientError> {
        let prepared = self
            .held
            .0
            .get(&object)
            .cloned()
            .ok_or(ClientError::UnknownObject(object))?;
        let obj = self
            .chain
            .object(object)
            .ok_or(ClientError::UnknownObject(object))?;
        let targets: Vec<OperatorInfo> = obj
            .replicas
            .iter()
            .filter(|r| r.state == ReplicaState::Assigned)
            .map(|r| {
                self.chain
                    .operator(r.operator)
                    .ok_or(ClientError::UnknownOperator(r.operator))
            })
            .collect::<Result<_, _>>()?;
        let start = Instant::now();
        let results: Vec<Result<Vec<IngestReceipt>, ClientError>> = std::thread::scope(|s| {
            let handles: Vec<_> = targets
                .iter()
                .map(|op| {
                    let prepared = &prepared;
                    let net = &self.net;
                    s.spawn(move || {
                        let mut receipts = Vec::new();
                        for (i, rec) in prepared.records.iter().enumerate() {
                            let i = i as u32;
                            let receipt = net
                                .put_record(
                                    &op.endpoint,
                                    object,
                                    i,
                                    rec.clone(),
                                    prepared.opening(i as usize),
                                )
                                .map_err(|error| ClientError::Transport {
                                    operator: op.id,
                                    index: i,
                                    error,
                                })?;
                            if !(receipt.verify()
                                && receipt.signer == op.owner
                                && receipt.object == object
                                && receipt.record_index == i
                                && receipt.commitment == prepared.commitments[i as usize])
                            {
                                return Err(ClientError::BadReceipt {
                                    operator: op.id,
                                    index: i,
                                });
                            }
                            receipts.push(receipt);
                        }
                        Ok(receipts)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("upload thread"))
                .collect()
        });
        let mut receipts = Vec::new();
        for r in results {
            receipts.extend(r?);
        }
        Ok(UploadReport {
            bytes: (prepared.records.len() * crate::records::RECORD_PAYLOAD
                + prepared.openings.len() * crate::records::RecordOpening::BYTES)
                as u64
                * targets.len() as u64,
            receipts,
            elapsed: start.elapsed(),
        })
    }

    /// Follows the chain: challenges each replica of its own `Pending` objects once its receipt
    /// is on chain, publishes and resolves its challenges.
    pub fn poll(&mut self) {
        let (events, cursor) = self.chain.events_since(self.cursor);
        self.cursor = cursor;
        let ingestion = self.chain.params().ingestion_challenges;
        for e in &events {
            if let Event::ReceiptAccepted { object, operator } = e.event
                && ingestion
                && self.held.0.contains_key(&object)
            {
                self.to_challenge.insert((object, operator));
            }
        }
        let pending: Vec<_> = self.to_challenge.iter().copied().collect();
        for (object, operator) in pending {
            let still = self.chain.object(object).is_some_and(|o| {
                o.owner == self.account
                    && matches!(o.state, ObjectState::Pending { .. })
                    && o.replica(operator)
                        .is_some_and(|r| r.state == ReplicaState::Received)
            });
            if !still {
                self.to_challenge.remove(&(object, operator));
                continue;
            }
            if self.challenger.is_open(object, operator) {
                continue;
            }
            match self.challenger.commit(&*self.chain, object, operator) {
                Ok(_) => {
                    self.to_challenge.remove(&(object, operator));
                }
                Err(e) if e.is("ChallengeOpen") => {}
                Err(_) => {
                    self.to_challenge.remove(&(object, operator));
                }
            }
        }
        self.challenger.poll(&*self.chain, &self.held, &events);
    }

    /// Releases an object (owner).
    pub fn release(&mut self, object: ObjectId) -> Result<(), ClientError> {
        self.chain.submit(&self.signer, Call::Release { object })?;
        Ok(())
    }

    /// Submits any call as the writer.
    pub fn submit(&self, call: Call) -> Result<Vec<Event>, ChainError> {
        self.chain.submit(&self.signer, call)
    }
}
