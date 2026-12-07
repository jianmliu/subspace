//! The Data Domain at L1: `pallet-data-domain` in `subspace-test-runtime` on the farmerless
//! development chain ([`DevChain`]), operators and clients in process on a `LocalNetwork`,
//! stepped one block at a time. Step 4's `Sim` with the development chain in place of
//! `MockChain`, and balances in AI3 units.

#![allow(dead_code)]

use data_domain_client::chain::{Chain, account_of};
use data_domain_client::reader::Reader;
use data_domain_client::records::{RECORD_PAYLOAD, VerifyMode};
use data_domain_client::transport::LocalNetwork;
use data_domain_client::types::*;
use data_domain_client::writer::Writer;
use data_domain_l1::DevChain;
use data_domain_operator::{DiskStore, MemStore, Operator, OperatorConfig, RecordStore};
use sp_core::{Pair, sr25519};
use std::path::Path;
use std::sync::Arc;
use subspace_runtime_primitives::AI3;

pub const OPERATOR_BOND: Balance = 100 * AI3;
pub const VALUE_AT_RISK: Balance = 3 * AI3;
pub const ENDOWMENT: Balance = 10_000 * AI3;
pub const PRICE_PER_MIB_ERA: Balance = AI3 / 1_000;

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
    pub chain: Arc<DevChain>,
    pub net: Arc<LocalNetwork>,
    pub ops: Vec<Operator<DevChain>>,
    pub writer: Writer<DevChain>,
    pub reader: Reader<DevChain>,
    pub reader_pair: sr25519::Pair,
    pub mode: VerifyMode,
}

impl Sim {
    /// `n` operators, in memory, records checked by Fiat–Shamir openings (AIP-4's mode).
    pub fn new(n: usize) -> Self {
        Self::with(n, None, VerifyMode::Opening, |_| {})
    }

    /// `n` operators, on disk under `disk` if given; `tweak` adjusts each operator's
    /// configuration before it registers.
    pub fn with(
        n: usize,
        disk: Option<&Path>,
        mode: VerifyMode,
        mut tweak: impl FnMut(&mut (usize, OperatorConfig)),
    ) -> Self {
        let mut accounts: Vec<(AccountId, Balance)> = (0..n)
            .map(|i| (account_of(&pair(&format!("Op{i}"))), ENDOWMENT))
            .collect();
        for who in ["Writer", "Reader", "Eve"] {
            accounts.push((account_of(&pair(who)), ENDOWMENT));
        }
        let chain = Arc::new(DevChain::new(&accounts));
        let net = LocalNetwork::new();
        let ops = (0..n)
            .map(|i| {
                let store: Arc<dyn RecordStore> = match disk {
                    Some(d) => Arc::new(DiskStore::new(d.join(format!("op{i}"))).unwrap()),
                    None => Arc::new(MemStore::default()),
                };
                let endpoint = format!("local://op{i}").into_bytes();
                let mut cfg = (
                    i,
                    OperatorConfig {
                        endpoint: endpoint.clone(),
                        profile: profile(i),
                        bond: OPERATOR_BOND,
                        price_per_mib_era: PRICE_PER_MIB_ERA,
                        verify: mode,
                    },
                );
                tweak(&mut cfg);
                let mut op = Operator::new(
                    chain.clone(),
                    pair(&format!("Op{i}")),
                    store,
                    net.clone(),
                    cfg.1,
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

    /// Every actor polls, then the block is imported.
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

    pub fn op(&self, id: OperatorId) -> &Operator<DevChain> {
        self.ops
            .iter()
            .find(|o| o.id() == Some(id))
            .expect("known operator")
    }

    pub fn op_mut(&mut self, id: OperatorId) -> &mut Operator<DevChain> {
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

    /// Records and commitments of `data` (with openings in [`VerifyMode::Opening`]).
    pub fn prepare(
        &self,
        data: &[u8],
        threads: usize,
    ) -> data_domain_client::records::PreparedObject {
        data_domain_client::records::PreparedObject::for_mode(data, threads, self.mode)
            .expect("prepares")
    }

    /// Creates an object of `len` bytes of `kind`, uploads it, and runs until it is `Live`.
    pub fn live_object_of(
        &mut self,
        len: usize,
        seed: u8,
        kind: ObjectKind,
    ) -> (ObjectId, Vec<u8>) {
        let data = payload(len, seed);
        let prepared = self.prepare(&data, 2);
        let id = self
            .writer
            .create(H256::repeat_byte(seed), kind, prepared, VALUE_AT_RISK, 10)
            .expect("creates");
        self.writer.upload(id).expect("uploads");
        self.run_until(60, |s| s.object(id).is_live())
            .expect("goes Live");
        (id, data)
    }

    /// A Mutable object of `len` bytes, `Live`.
    pub fn live_object(&mut self, len: usize, seed: u8) -> (ObjectId, Vec<u8>) {
        self.live_object_of(len, seed, ObjectKind::Mutable)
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

pub fn report(sim: &Sim, label: &str) {
    for op in &sim.ops {
        let s = op.stats();
        println!(
            "[{label}] op {:?}: ingested {}, receipts {}, answers {} ({:.0} ms mean), D1 {}, D2 {}, \
             publish answers {}, audits {}, repair challenges {}, repair records {}, repair publish {}, \
             migrations {}",
            op.id(),
            s.records_ingested,
            s.receipts,
            s.answers,
            mean_ms(&s.answer_times),
            s.disputes_d1,
            s.disputes_d2,
            s.publish_answers,
            s.audits_committed,
            s.repair_challenges_committed,
            s.repair_records_fetched,
            s.repair_publish_opened,
            s.migrations_requested,
        );
    }
    let blocks = sim.chain.block_stats();
    println!(
        "[{label}] {} blocks, {} extrinsics",
        blocks.len(),
        blocks.iter().map(|b| b.extrinsics).sum::<usize>()
    );
}
