//! The reader: reads records from replicas off chain and verifies each against its commitment
//! (from the block body, checked against the registry's root); when a replica refuses, opens a
//! publish challenge (AIP-4 Section 5a) and reads the record from the block that answers it.

use crate::chain::{Chain, ChainError, verified_commitments};
use crate::records;
use crate::transport::{Transport, TransportError};
use crate::types::*;
use crate::writer::ClientError;
use sp_core::sr25519;
use sp_data_domain::Setup;
use std::sync::Arc;

/// Why a record from one replica was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordFault {
    Transport(TransportError),
    /// The data does not match the record's commitment.
    Mismatch,
}

/// A verified read.
#[derive(Debug, Clone)]
pub struct ReadReport {
    pub data: Vec<u8>,
    /// Records rejected on the way: `(operator, index, why)`.
    pub rejected: Vec<(OperatorId, u32, RecordFault)>,
}

pub struct Reader<C: Chain> {
    chain: Arc<C>,
    signer: sr25519::Pair,
    net: Arc<dyn Transport>,
}

impl<C: Chain> Reader<C> {
    pub fn new(chain: Arc<C>, signer: sr25519::Pair, net: Arc<dyn Transport>) -> Self {
        Self { chain, signer, net }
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
            .map_err(|fault| match fault {
                RecordFault::Transport(error) => ClientError::Transport {
                    operator,
                    index,
                    error,
                },
                RecordFault::Mismatch => ClientError::Corrupt { operator, index },
            })
    }

    fn fetch(
        &self,
        operator: OperatorId,
        object: ObjectId,
        index: u32,
        com: &Commitment,
    ) -> Result<Vec<u8>, RecordFault> {
        let op = self
            .chain
            .operator(operator)
            .ok_or(RecordFault::Transport(TransportError::Unreachable))?;
        let data = self
            .net
            .get_record(&op.endpoint, object, index)
            .map_err(RecordFault::Transport)?;
        if records::verify(&Setup::get(), &data, com) {
            Ok(data)
        } else {
            Err(RecordFault::Mismatch)
        }
    }

    /// Reads a whole object, trying serving replicas in turn for each record and rejecting
    /// any record that does not match its commitment.
    pub fn read(&self, object: ObjectId) -> Result<ReadReport, ClientError> {
        let (obj, coms) = self.object_and_commitments(object)?;
        let replicas = obj.serving();
        let mut out = Vec::with_capacity(coms.len());
        let mut rejected = Vec::new();
        for (i, com) in coms.iter().enumerate() {
            let i = i as u32;
            let mut got = None;
            for &op in &replicas {
                match self.fetch(op, object, i, com) {
                    Ok(d) => {
                        got = Some(d);
                        break;
                    }
                    Err(f) => rejected.push((op, i, f)),
                }
            }
            out.push(got.ok_or(ClientError::Unavailable { index: i })?);
        }
        Ok(ReadReport {
            data: records::join(&out, obj.size),
            rejected,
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
    /// commitment (the runtime checked it too).
    pub fn published(&self, object: ObjectId, index: u32, id: PublishId) -> Option<Vec<u8>> {
        let scalars = self.chain.published_record(id)?;
        let data = records::payload_from_scalars(&scalars)?;
        let (_, coms) = self.object_and_commitments(object).ok()?;
        records::verify(&Setup::get(), &data, coms.get(index as usize)?).then_some(data)
    }

    /// After the deadline: slashes the replica and returns the deposit with a share.
    pub fn publish_resolve(&self, id: PublishId) -> Result<Vec<Event>, ChainError> {
        self.chain.submit(&self.signer, Call::PublishResolve { id })
    }
}
