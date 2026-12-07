//! The challenger's side of `aigg:storage:kzg-we-challenge:v1`, shared by writers (ingestion
//! challenges), operators (audit and repair challenges) and anyone holding the data
//! (permissionless challenges): commit with a salt, wait for the beacon block, derive the record
//! and points, encapsulate a key with the record it holds, publish with the commitment's Merkle
//! path, and resolve the challenge if the replica does not answer in time.
//!
//! Faulty modes for tests: a wrong `β`, a wrong key hash, or no publication.

use crate::chain::{Chain, ChainError, account_of, verified_commitments};
use crate::records;
use crate::types::*;
use kzg::Fr as _;
use rand::RngExt;
use sp_core::sr25519;
use sp_data_domain::{Setup, challenge as ch, curve};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Where a challenger gets the records it challenges with.
pub trait RecordSource {
    /// Record `index` of `object` ([`records::RECORD_PAYLOAD`] bytes), if held.
    fn record(&self, object: ObjectId, index: u32) -> Option<Vec<u8>>;
}

/// How the challenger behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChallengerMode {
    #[default]
    Honest,
    /// Publishes `β_0 + 1`: the replica's D1 is upheld.
    WrongBeta,
    /// Publishes an arbitrary key hash: the replica's D2 is upheld.
    WrongKeyHash,
    /// Commits and never publishes: `Abandoned`.
    NoPublish,
}

#[derive(Debug, Clone)]
struct Open {
    object: ObjectId,
    operator: OperatorId,
    kind: ChallengeKind,
    salt: [u8; 32],
    width: u32,
    commit_height: BlockNumber,
    published_at: Option<BlockNumber>,
    mode: ChallengerMode,
    /// The key the replica must reveal (kept for the record; the chain checks its hash).
    key: Option<[u8; 32]>,
}

/// A resolved challenge this challenger made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub id: ChallengeId,
    pub object: ObjectId,
    pub operator: OperatorId,
    pub kind: ChallengeKind,
    pub outcome: Outcome,
}

/// One account's challenges.
pub struct Challenger {
    signer: sr25519::Pair,
    account: AccountId,
    next_nonce: u64,
    open: HashMap<ChallengeId, Open>,
    pub resolved: Vec<Resolved>,
    /// The mode of the next challenges.
    pub mode: ChallengerMode,
    /// Constraints per challenge (`ℓ`).
    pub width: u32,
    /// Time spent encapsulating (derivations, `f(α)`, encapsulation), per publication.
    pub encapsulation_times: Vec<Duration>,
}

impl Challenger {
    pub fn new(signer: sr25519::Pair) -> Self {
        Self {
            account: account_of(&signer),
            signer,
            next_nonce: 0,
            open: HashMap::new(),
            resolved: Vec::new(),
            mode: ChallengerMode::Honest,
            width: 1,
            encapsulation_times: Vec::new(),
        }
    }

    pub fn account(&self) -> &AccountId {
        &self.account
    }

    /// Challenges not yet resolved.
    pub fn open_count(&self) -> usize {
        self.open.len()
    }

    /// Whether a challenge of ours against `(object, operator)` is open.
    pub fn is_open(&self, object: ObjectId, operator: OperatorId) -> bool {
        self.open
            .values()
            .any(|o| o.object == object && o.operator == operator)
    }

    /// The outcome of a challenge, once resolved.
    pub fn outcome(&self, id: &ChallengeId) -> Option<Outcome> {
        self.resolved
            .iter()
            .find(|r| &r.id == id)
            .map(|r| r.outcome)
    }

    /// Commits a challenge against `operator`'s replica of `object`.
    pub fn commit<C: Chain + ?Sized>(
        &mut self,
        chain: &C,
        object: ObjectId,
        operator: OperatorId,
    ) -> Result<ChallengeId, ChainError> {
        let salt: [u8; 32] = rand::rng().random();
        loop {
            let nonce = self.next_nonce;
            self.next_nonce += 1;
            let res = chain.submit(
                &self.signer,
                Call::ChallengeCommit {
                    object,
                    operator,
                    nonce,
                    salt_commit: ch::salt_commit(&salt),
                    width: self.width,
                },
            );
            let events = match res {
                Err(e) if e.is("NonceUsed") => continue,
                r => r?,
            };
            let (id, kind) = events
                .iter()
                .find_map(|e| match e {
                    Event::ChallengeCommitted {
                        id,
                        object: o,
                        operator: op,
                        kind,
                    } if *o == object && *op == operator => Some((*id, *kind)),
                    _ => None,
                })
                .ok_or_else(|| ChainError::Transport("no ChallengeCommitted event".into()))?;
            self.open.insert(
                id,
                Open {
                    object,
                    operator,
                    kind,
                    salt,
                    width: self.width,
                    commit_height: chain.best_number(),
                    published_at: None,
                    mode: self.mode,
                    key: None,
                },
            );
            return Ok(id);
        }
    }

    /// Follows `events`, publishes challenges whose beacon is known, and resolves those whose
    /// deadline has passed.
    pub fn poll<C: Chain + ?Sized>(
        &mut self,
        chain: &C,
        source: &dyn RecordSource,
        events: &[BlockEvent],
    ) {
        for e in events {
            if let Event::ChallengeResolved { id, outcome } = &e.event
                && let Some(o) = self.open.remove(id)
            {
                self.resolved.push(Resolved {
                    id: *id,
                    object: o.object,
                    operator: o.operator,
                    kind: o.kind,
                    outcome: *outcome,
                });
            }
        }
        let p = chain.params();
        let now = chain.best_number();
        let ids: Vec<ChallengeId> = self.open.keys().copied().collect();
        for id in ids {
            let o = self.open[&id].clone();
            match o.published_at {
                None => {
                    let beacon_height = o.commit_height + p.beacon_delay;
                    if now > beacon_height + p.publish_window {
                        // Too late to publish (or never meant to): free the bond.
                        // The outcome arrives as an event on the next poll.
                        let _ = chain.submit(&self.signer, Call::ChallengeResolve { id });
                    } else if now > beacon_height && o.mode != ChallengerMode::NoPublish {
                        self.publish(chain, source, id, &o, beacon_height);
                    }
                }
                Some(at) => {
                    if now > at + p.answer_window {
                        // The outcome arrives as an event on the next poll.
                        let _ = chain.submit(&self.signer, Call::ChallengeResolve { id });
                    }
                }
            }
        }
    }

    fn publish<C: Chain + ?Sized>(
        &mut self,
        chain: &C,
        source: &dyn RecordSource,
        id: ChallengeId,
        o: &Open,
        beacon_height: BlockNumber,
    ) {
        let Some(beacon) = chain.beacon_at(beacon_height) else {
            return;
        };
        let Some(obj) = chain.object(o.object) else {
            return;
        };
        let Some(coms) = verified_commitments(chain, &obj) else {
            return;
        };
        let start = Instant::now();
        let d = ch::derive(&id, &beacon, &o.salt, obj.n_records, o.width);
        let idx = d.record_index as usize;
        let Some(data) = source.record(o.object, d.record_index) else {
            return;
        };
        let setup = Setup::get();
        let Ok(rec) = records::record_with_commitment(&setup, &data, &coms[idx]) else {
            return;
        };
        let mut rng = rand::rng();
        let rnd: Vec<[u8; 64]> = (0..o.width)
            .map(|_| {
                let mut r = [0u8; 64];
                rng.fill(&mut r[..]);
                r
            })
            .collect();
        let (mut published, key) = ch::encapsulate(&setup, &id, &rec, &d.alphas, &rnd);
        self.encapsulation_times.push(start.elapsed());
        match o.mode {
            ChallengerMode::WrongBeta => {
                let b = curve::fr_decode(&published.betas[0]).expect("own encoding");
                published.betas[0] = b.add(&curve::Fr::one()).to_bytes();
            }
            ChallengerMode::WrongKeyHash => published.key_hash = rng.random(),
            _ => {}
        }
        let call = Call::ChallengePublish {
            id,
            salt: o.salt,
            com: published.com,
            path: sp_data_domain::merkle::path(&coms, idx),
            betas: published.betas,
            cts: published.cts,
            key_hash: published.key_hash,
        };
        if chain.submit(&self.signer, call).is_ok()
            && let Some(open) = self.open.get_mut(&id)
        {
            open.published_at = Some(chain.best_number());
            open.key = Some(key);
        }
    }
}
