//! The reader: reads records from replicas off chain and verifies each against its commitment
//! (from the block body, checked against the registry's root); when a replica refuses, opens a
//! publish challenge (AIP-4 Section 5a) and reads the record from the block that answers it.
//!
//! With [`VerifyMode::Opening`] a record is checked by the Fiat–Shamir opening the replica
//! returns with it (about 10 ms) instead of recomputing its commitment (about 315 ms); a record
//! served without an opening is still checked by recomputation.

use crate::chain::{Chain, ChainError, verified_commitments};
use crate::records::{self, CheckError, CheckedBy, RecordOpening, VerifyMode};
use crate::transport::{Transport, TransportError};
use crate::types::*;
use crate::writer::ClientError;
use sp_core::sr25519;
use sp_data_domain::Setup;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Why a record from one replica was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordFault {
    Transport(TransportError),
    /// The data does not match the record's commitment.
    Mismatch,
    /// The opening served with the record does not verify against its commitment.
    BadOpening,
}

impl From<CheckError> for RecordFault {
    fn from(e: CheckError) -> Self {
        match e {
            CheckError::Mismatch => RecordFault::Mismatch,
            CheckError::BadOpening => RecordFault::BadOpening,
        }
    }
}

/// A verified read.
#[derive(Debug, Clone)]
pub struct ReadReport {
    pub data: Vec<u8>,
    /// Records rejected on the way: `(operator, index, why)`.
    pub rejected: Vec<(OperatorId, u32, RecordFault)>,
    /// Records accepted by their opening, and by recomputing their commitment.
    pub by_opening: u32,
    pub by_recompute: u32,
    /// Time spent checking records (accepted or not).
    pub verify_time: Duration,
}

pub struct Reader<C: Chain> {
    chain: Arc<C>,
    signer: sr25519::Pair,
    net: Arc<dyn Transport>,
    /// How served records are checked.
    pub mode: VerifyMode,
}

/// One fetched and checked record.
struct Fetched {
    data: Vec<u8>,
    by: CheckedBy,
    verify_time: Duration,
}

impl<C: Chain> Reader<C> {
    /// A reader that recomputes commitments ([`VerifyMode::Recompute`]).
    pub fn new(chain: Arc<C>, signer: sr25519::Pair, net: Arc<dyn Transport>) -> Self {
        Self::with_mode(chain, signer, net, VerifyMode::Recompute)
    }

    pub fn with_mode(
        chain: Arc<C>,
        signer: sr25519::Pair,
        net: Arc<dyn Transport>,
        mode: VerifyMode,
    ) -> Self {
        Self {
            chain,
            signer,
            net,
            mode,
        }
    }

    fn object_and_commitments(
        &self,
        object: ObjectId,
    ) -> Result<(ObjectInfo, Vec<Commitment>), ClientError> {
        let obj = self
            .chain
            .object(object)
            .ok_or(ClientError::UnknownObject(object))?;
        let coms =
            verified_commitments(&*self.chain, &obj).ok_or(ClientError::BadCommitments(object))?;
        Ok((obj, coms))
    }

    /// Record `index` from `operator`, verified against its commitment.
    pub fn read_record_from(
        &self,
        object: ObjectId,
        operator: OperatorId,
        index: u32,
    ) -> Result<Vec<u8>, ClientError> {
        let (_, coms) = self.object_and_commitments(object)?;
        let com = coms
            .get(index as usize)
            .ok_or(ClientError::Unavailable { index })?;
        self.fetch(operator, object, index, com)
            .map(|f| f.data)
            .map_err(|(fault, _)| match fault {
                RecordFault::Transport(error) => ClientError::Transport {
                    operator,
                    index,
                    error,
                },
                RecordFault::Mismatch | RecordFault::BadOpening => {
                    ClientError::Corrupt { operator, index }
                }
            })
    }

    /// Record `index` from `operator`, checked under [`Self::mode`]; on failure, the fault and
    /// the time spent checking.
    fn fetch(
        &self,
        operator: OperatorId,
        object: ObjectId,
        index: u32,
        com: &Commitment,
    ) -> Result<Fetched, (RecordFault, Duration)> {
        let op = self.chain.operator(operator).ok_or((
            RecordFault::Transport(TransportError::Unreachable),
            Duration::ZERO,
        ))?;
        let served = self
            .net
            .get_record(&op.endpoint, object, index)
            .map_err(|e| (RecordFault::Transport(e), Duration::ZERO))?;
        let start = Instant::now();
        let checked = records::check(
            &Setup::get(),
            self.mode,
            &served.data,
            com,
            served.opening.as_ref(),
        );
        let verify_time = start.elapsed();
        match checked {
            Ok(by) => Ok(Fetched {
                data: served.data,
                by,
                verify_time,
            }),
            Err(e) => Err((e.into(), verify_time)),
        }
    }

    /// Reads a whole object, trying serving replicas in turn for each record and rejecting
    /// any record that does not match its commitment.
    pub fn read(&self, object: ObjectId) -> Result<ReadReport, ClientError> {
        let (obj, coms) = self.object_and_commitments(object)?;
        let replicas = obj.serving();
        let mut out = Vec::with_capacity(coms.len());
        let mut rejected = Vec::new();
        let (mut by_opening, mut by_recompute) = (0, 0);
        let mut verify_time = Duration::ZERO;
        for (i, com) in coms.iter().enumerate() {
            let i = i as u32;
            let mut got = None;
            for &op in &replicas {
                match self.fetch(op, object, i, com) {
                    Ok(f) => {
                        verify_time += f.verify_time;
                        match f.by {
                            CheckedBy::Opening => by_opening += 1,
                            CheckedBy::Recompute => by_recompute += 1,
                        }
                        got = Some(f.data);
                        break;
                    }
                    Err((fault, t)) => {
                        verify_time += t;
                        rejected.push((op, i, fault));
                    }
                }
            }
            out.push(got.ok_or(ClientError::Unavailable { index: i })?);
        }
        Ok(ReadReport {
            data: records::join(&out, obj.size),
            rejected,
            by_opening,
            by_recompute,
            verify_time,
        })
    }

    /// Opens a publish challenge against `operator` for record `index`.
    pub fn publish_open(
        &self,
        object: ObjectId,
        operator: OperatorId,
        index: u32,
    ) -> Result<PublishId, ChainError> {
        let events = self.chain.submit(
            &self.signer,
            Call::PublishOpen {
                object,
                operator,
                record_index: index,
            },
        )?;
        events
            .iter()
            .find_map(|e| match e {
                Event::PublishChallengeOpened { id, .. } => Some(*id),
                _ => None,
            })
            .ok_or_else(|| ChainError::Transport("no PublishChallengeOpened".into()))
    }

    /// The record published in answer to `id`, from the block body, checked against its
    /// commitment (the runtime checked it too); with [`VerifyMode::Opening`] by the answer's
    /// own opening, which is the record's Fiat–Shamir opening.
    pub fn published(&self, object: ObjectId, index: u32, id: PublishId) -> Option<Vec<u8>> {
        let answer = self.chain.published_answer(id)?;
        let data = records::payload_from_scalars(&answer.data)?;
        let (_, coms) = self.object_and_commitments(object).ok()?;
        let opening = RecordOpening {
            y: answer.y,
            proof: answer.proof,
        };
        records::check(
            &Setup::get(),
            self.mode,
            &data,
            coms.get(index as usize)?,
            Some(&opening),
        )
        .is_ok()
        .then_some(data)
    }

    /// After the deadline: slashes the replica and returns the deposit with a share.
    pub fn publish_resolve(&self, id: PublishId) -> Result<Vec<Event>, ChainError> {
        self.chain.submit(&self.signer, Call::PublishResolve { id })
    }
}
