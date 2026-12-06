//! An in-process Data Domain: the pallet in `MockChain`, operators and clients on a
//! `LocalNetwork`, stepped one block at a time.

#![allow(dead_code)]

use data_domain_client::chain::{Chain, account_of};
use data_domain_client::mock_chain::MockChain;
use data_domain_client::reader::Reader;
use data_domain_client::records::{RECORD_PAYLOAD, VerifyMode};
use data_domain_client::transport::LocalNetwork;
use data_domain_client::types::*;
use data_domain_client::writer::Writer;
use data_domain_operator::{DiskStore, MemStore, Operator, OperatorConfig, RecordStore};
use sp_core::{Pair, sr25519};
use std::path::Path;
use std::sync::Arc;

pub const OPERATOR_BOND: Balance = 100_000;
pub const VALUE_AT_RISK: Balance = 3_000;
pub const ENDOWMENT: Balance = 1_000_000_000_000;

pub fn pair(name: &str) -> sr25519::Pair {
    sr25519::Pair::from_string(&format!("//{name}"), None).expect("valid seed")
}

/// Distinct beneficial owner and provider per operator.
pub fn profile(i: usize) -> IndependenceProfile {
    IndependenceProfile {
        beneficial_owner: H256::repeat_byte(i as u8 + 1),
        provider: H256::repeat_byte(i as u8 + 101),
        jurisdiction: H256::zero(),
    }
}

/// `len` bytes of deterministic payload.
pub fn payload(len: usize, seed: u8) -> Vec<u8> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64 ^ u64::from(seed);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

pub struct Sim {
    pub chain: Arc<MockChain>,
    pub net: Arc<LocalNetwork>,
    pub ops: Vec<Operator<MockChain>>,
    pub writer: Writer<MockChain>,
    pub reader: Reader<MockChain>,
    pub reader_pair: sr25519::Pair,
    /// How operators and the reader check records; with [`VerifyMode::Opening`] the writer
    /// sends a Fiat–Shamir opening with each record.
    pub mode: VerifyMode,
}

impl Sim {
    /// `n` operators, on disk under `disk` if given, in memory otherwise; records checked by
    /// recomputing commitments.
    pub fn new(n: usize, disk: Option<&Path>) -> Self {
        Self::with_mode(n, disk, VerifyMode::Recompute)
    }

    /// As [`Sim::new`], with every operator and the reader checking records under `mode`.
    pub fn with_mode(n: usize, disk: Option<&Path>, mode: VerifyMode) -> Self {
        let mut accounts: Vec<(AccountId, Balance)> = (0..n)
            .map(|i| (account_of(&pair(&format!("Op{i}"))), ENDOWMENT))
            .collect();
        for who in ["Writer", "Reader", "Eve"] {
            accounts.push((account_of(&pair(who)), ENDOWMENT));
        }
        let chain = Arc::new(MockChain::new(&accounts));
        let net = LocalNetwork::new();
        let ops = (0..n)
            .map(|i| {
                let store: Arc<dyn RecordStore> = match disk {
                    Some(d) => Arc::new(DiskStore::new(d.join(format!("op{i}"))).unwrap()),
                    None => Arc::new(MemStore::default()),
                };
                let endpoint = format!("local://op{i}").into_bytes();
                let mut op = Operator::new(
                    chain.clone(),
                    pair(&format!("Op{i}")),
                    store,
                    net.clone(),
                    OperatorConfig {
                        endpoint: endpoint.clone(),
                        profile: profile(i),
                        bond: OPERATOR_BOND,
                        price_per_mib_era: 1,
                        verify: mode,
                    },
                );
                net.register(&endpoint, op.service());
                op.register().expect("registers");
                op
            })
            .collect();
        let writer = Writer::new(chain.clone(), pair("Writer"), net.clone());
        let reader = Reader::with_mode(chain.clone(), pair("Reader"), net.clone(), mode);
        Self {
            chain,
            net,
            ops,
            writer,
            reader,
            reader_pair: pair("Reader"),
            mode,
        }
    }

    /// Every actor polls, then the block is sealed.
    pub fn step(&mut self) {
        for op in &mut self.ops {
            op.poll();
        }
        self.writer.poll();
        self.chain.advance();
    }

    /// Steps until `done` holds, at most `max` blocks. Returns the blocks stepped.
    pub fn run_until(&mut self, max: u64, mut done: impl FnMut(&Sim) -> bool) -> Option<u64> {
        for n in 0..max {
            if done(self) {
                return Some(n);
            }
            self.step();
        }
        done(self).then_some(max)
    }

    pub fn op(&self, id: OperatorId) -> &Operator<MockChain> {
        self.ops
            .iter()
            .find(|o| o.id() == Some(id))
            .expect("known operator")
    }

    pub fn op_mut(&mut self, id: OperatorId) -> &mut Operator<MockChain> {
        self.ops
            .iter_mut()
            .find(|o| o.id() == Some(id))
            .expect("known operator")
    }

    pub fn object(&self, id: ObjectId) -> ObjectInfo {
        self.chain.object(id).expect("object exists")
    }

    pub fn events(&self) -> Vec<Event> {
        self.chain
            .all_events()
            .into_iter()
            .map(|e| e.event)
            .collect()
    }

    /// Creates an object of `len` bytes, uploads it, and runs until it is `Live`.
    pub fn live_object(&mut self, len: usize, seed: u8) -> (ObjectId, Vec<u8>) {
        let data = payload(len, seed);
        let prepared = self.prepare(&data, 4);
        let id = self
            .writer
            .create(
                H256::repeat_byte(seed),
                ObjectKind::Mutable,
                prepared,
                VALUE_AT_RISK,
                10,
            )
            .expect("creates");
        self.writer.upload(id).expect("uploads");
        self.run_until(60, |s| s.object(id).is_live())
            .expect("goes Live");
        (id, data)
    }
}

impl Sim {
    /// Records and commitments of `data`, with openings in [`VerifyMode::Opening`].
    pub fn prepare(
        &self,
        data: &[u8],
        threads: usize,
    ) -> data_domain_client::records::PreparedObject {
        data_domain_client::records::PreparedObject::for_mode(data, threads, self.mode)
            .expect("prepares")
    }
}

pub fn records(len: usize) -> u32 {
    len.div_ceil(RECORD_PAYLOAD) as u32
}

pub fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

pub fn mean_ms(v: &[std::time::Duration]) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.iter().map(|d| ms(*d)).sum::<f64>() / v.len() as f64
}
