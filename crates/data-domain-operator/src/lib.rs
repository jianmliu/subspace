//! PoC-5 for AIP-4, step 4: the storage operator.
//!
//! An [`Operator`] follows the chain through [`Chain`] and serves records through a
//! [`RecordService`] that the transport delivers to. Its duties, all driven by [`Operator::poll`]:
//!
//! - **Ingestion**: `PUT` of a record is accepted only from an object that assigns this operator
//!   a replica still `Assigned`, and only if the record matches its commitment (from the block
//!   body, checked against the registry's root); the operator stores it and returns a signed
//!   receipt. When it holds every record, it submits the on-chain `receipt`. With
//!   [`VerifyMode::Opening`] (`OperatorConfig::verify`) the record is checked by the
//!   Fiat–Shamir opening the writer sends with it (about 10 ms) instead of recomputing its
//!   commitment (about 315 ms), and the opening is stored with the record.
//! - **Reads** return the record with its stored opening; with [`VerifyMode::Opening`], a record
//!   held without one (ingested without it) gets one computed once (one MSM) and cached.
//! - **Retrieval challenges** against its replicas: it opens its record at each `α_j`,
//!   decapsulates, and answers with the key; it files D1 if a published `β_j` is wrong and D2
//!   if the key does not match the key hash.
//! - **Publish challenges**: it publishes the record with its Fiat–Shamir opening, the stored
//!   one if it has it (no MSM).
//! - **Repair**: on `RepairAssigned` to it, it fetches the records from the serving replicas
//!   (and the replica it replaces), verifies them, and opens a publish challenge against a
//!   survivor that refuses; then it submits its receipt. As a serving replica, it challenges a
//!   replacement once its receipt is on chain (`Repair` challenges), which makes it serve.
//! - **Audit duty**: in each era, for each object it serves, it audits one other serving replica
//!   chosen by [`audit_duty`], a pure function of the era, the object and the replica set.
//! - **Leases and exit**: it claims its lease once per era; after `request_exit` it asks for a
//!   replacement of each of its replicas (`migrate`), drops its data as replacements take over,
//!   and withdraws its bond once it holds nothing and the exit delay has passed.
//!
//! Fault modes for tests ([`Faults`]): refuse reads, corrupt reads, ignore retrieval or publish
//! challenges, skip audits; and [`Operator::delete_object_data`] for an operator that deletes
//! data it is paid to keep.

pub mod store;

use data_domain_client::chain::{Chain, ChainError, account_of, verified_commitments};
use data_domain_client::challenger::Challenger;
pub use data_domain_client::records::VerifyMode;
use data_domain_client::records::{self, CheckedBy, RecordOpening};
use data_domain_client::transport::{
    IngestReceipt, RecordService, ServedRecord, Transport, TransportError,
};
use data_domain_client::types::*;
use kzg::{Fr as _, G1 as _};
use parking_lot::Mutex;
use sp_core::sr25519;
use sp_data_domain::{Setup, challenge as ch, publish};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};
pub use store::{DiskStore, MemStore, RecordStore, StoreSource};

/// Misbehaviour, for tests.
#[derive(Debug, Clone, Default)]
pub struct Faults {
    /// `GET` is refused (the operator withholds reads).
    pub refuse_reads: bool,
    /// `GET` returns the record with one byte flipped.
    pub corrupt_reads: bool,
    /// Retrieval challenges are not answered.
    pub ignore_challenges: bool,
    /// Publish challenges are not answered.
    pub ignore_publish: bool,
    /// Audit duties are skipped.
    pub skip_audits: bool,
}

/// What an operator registers with.
#[derive(Debug, Clone)]
pub struct OperatorConfig {
    pub endpoint: Vec<u8>,
    pub profile: IndependenceProfile,
    pub bond: Balance,
    pub price_per_mib_era: Balance,
    /// How records it receives (ingestion, repair) are checked, and whether reads are served
    /// with openings computed on demand.
    pub verify: VerifyMode,
}

/// Counters and timings.
#[derive(Debug, Clone, Default)]
pub struct Stats {
    pub records_ingested: u32,
    /// Verification of an ingested record against its commitment.
    pub ingest_verify_times: Vec<Duration>,
    /// Ingested records accepted by their opening, and by recomputing the commitment.
    pub ingest_by_opening: u32,
    pub ingest_by_recompute: u32,
    /// Records rejected at ingestion (mismatch or bad opening).
    pub ingest_rejected: u32,
    /// Openings it computed itself (to serve a read or answer a publish challenge), and their
    /// times (one MSM each).
    pub openings_computed: u32,
    pub opening_compute_times: Vec<Duration>,
    /// Publish answers made from a stored opening (no MSM).
    pub publish_answers_from_stored: u32,
    pub receipts: u32,
    /// Answered retrieval challenges: time from reading the record to having the key (load,
    /// inverse FFT, openings, pairings, key), and the opening alone.
    pub answer_times: Vec<Duration>,
    pub opening_times: Vec<Duration>,
    pub answers: u32,
    /// Challenges it could not answer (record missing).
    pub unanswerable: u32,
    pub disputes_d1: u32,
    pub disputes_d2: u32,
    pub publish_answers: u32,
    pub publish_answer_times: Vec<Duration>,
    pub repair_records_fetched: u32,
    pub repair_publish_opened: u32,
    pub audits_committed: u32,
    pub repair_challenges_committed: u32,
    pub migrations_requested: u32,
}

#[derive(Debug, Clone)]
struct Held {
    /// Commitments, once read from the chain and checked.
    coms: Option<Vec<Commitment>>,
    /// Fetch from other replicas (repair or migration) instead of waiting for uploads.
    repair: bool,
    receipted: bool,
}

/// The record service an operator exposes to the transport.
pub struct Service<C: Chain> {
    chain: Arc<C>,
    signer: sr25519::Pair,
    account: AccountId,
    store: Arc<dyn RecordStore>,
    faults: Arc<Mutex<Faults>>,
    stats: Arc<Mutex<Stats>>,
    verify: VerifyMode,
}

impl<C: Chain> Service<C> {
    /// The opening of a stored record: the stored one, or (with [`VerifyMode::Opening`]) one
    /// computed from the chain's commitment and cached.
    fn opening(&self, object: ObjectId, index: u32, data: &[u8]) -> Option<RecordOpening> {
        if let Some(o) = self.store.get_opening(object, index) {
            return Some(o);
        }
        if self.verify != VerifyMode::Opening {
            return None;
        }
        let obj = self.chain.object(object)?;
        let coms = verified_commitments(&*self.chain, &obj)?;
        let start = Instant::now();
        let o = records::opening_for(&Setup::get(), data, coms.get(index as usize)?).ok()?;
        {
            let mut s = self.stats.lock();
            s.openings_computed += 1;
            s.opening_compute_times.push(start.elapsed());
        }
        let _ = self.store.put_opening(object, index, &o);
        Some(o)
    }
}

impl<C: Chain> RecordService for Service<C> {
    fn put_record(
        &self,
        object: ObjectId,
        index: u32,
        data: Vec<u8>,
        opening: Option<RecordOpening>,
    ) -> Result<IngestReceipt, TransportError> {
        let me = self
            .chain
            .operator_of(&self.account)
            .ok_or_else(|| TransportError::Refused("not registered".into()))?;
        let obj = self.chain.object(object).ok_or(TransportError::NotFound)?;
        if obj
            .replica(me)
            .is_none_or(|r| r.state != ReplicaState::Assigned)
        {
            return Err(TransportError::Refused("not assigned".into()));
        }
        let coms = verified_commitments(&*self.chain, &obj)
            .ok_or_else(|| TransportError::Refused("commitments unavailable".into()))?;
        let com = coms.get(index as usize).ok_or(TransportError::NotFound)?;
        let start = Instant::now();
        let checked = records::check(&Setup::get(), self.verify, &data, com, opening.as_ref());
        {
            let mut s = self.stats.lock();
            s.ingest_verify_times.push(start.elapsed());
            match checked {
                Ok(CheckedBy::Opening) => s.ingest_by_opening += 1,
                Ok(CheckedBy::Recompute) => s.ingest_by_recompute += 1,
                Err(_) => s.ingest_rejected += 1,
            }
        }
        if let Err(e) = checked {
            return Err(TransportError::Rejected(format!(
                "does not match commitment: {e:?}"
            )));
        }
        self.store
            .put(object, index, &data)
            .map_err(|e| TransportError::Refused(format!("store: {e}")))?;
        if let Some(o) = &opening {
            self.store
                .put_opening(object, index, o)
                .map_err(|e| TransportError::Refused(format!("store: {e}")))?;
        }
        self.stats.lock().records_ingested += 1;
        Ok(IngestReceipt::sign(&self.signer, object, index, *com))
    }

    fn get_record(&self, object: ObjectId, index: u32) -> Result<ServedRecord, TransportError> {
        let f = self.faults.lock().clone();
        if f.refuse_reads {
            return Err(TransportError::Refused("withheld".into()));
        }
        let mut data = self
            .store
            .get(object, index)
            .ok_or(TransportError::NotFound)?;
        let opening = self.opening(object, index, &data);
        if f.corrupt_reads && !data.is_empty() {
            let mid = data.len() / 2;
            data[mid] ^= 0x5a;
        }
        Ok(ServedRecord { data, opening })
    }
}

/// The audit duty of `auditor` for `object` in `era`: the replica it audits and the block offset
/// in the era at which it commits. `serving` lists the serving replicas with their beneficial
/// owners. A pure function of public data, so anyone can check who should have audited whom.
///
/// The serving replicas, sorted by id, audit the replica `1 + (H(era, object) mod (n − 1))`
/// places after them: a permutation, so each replica is audited once per object and era. No
/// duty if the target shares the auditor's beneficial owner.
pub fn audit_duty(
    era: u64,
    object: ObjectId,
    serving: &[(OperatorId, H256)],
    auditor: OperatorId,
    era_length: BlockNumber,
) -> Option<(OperatorId, BlockNumber)> {
    let mut list = serving.to_vec();
    list.sort_by_key(|(id, _)| *id);
    let n = list.len();
    if n < 2 {
        return None;
    }
    let pos = list.iter().position(|(id, _)| *id == auditor)?;
    let h = |extra: &[u8]| {
        let mut x = blake3::Hasher::new();
        x.update(b"autonomys-data-domain-audit-duty-v1");
        x.update(&era.to_le_bytes());
        x.update(&object.to_le_bytes());
        x.update(extra);
        u64::from_le_bytes(x.finalize().as_bytes()[..8].try_into().expect("8 bytes"))
    };
    let shift = 1 + (h(&[]) % (n as u64 - 1)) as usize;
    let (target, owner) = list[(pos + shift) % n];
    if owner == list[pos].1 {
        return None;
    }
    let offset = h(&auditor.to_le_bytes()) % (era_length / 2).max(1);
    Some((target, offset))
}

pub struct Operator<C: Chain> {
    chain: Arc<C>,
    signer: sr25519::Pair,
    account: AccountId,
    store: Arc<dyn RecordStore>,
    net: Arc<dyn Transport>,
    service: Arc<Service<C>>,
    pub faults: Arc<Mutex<Faults>>,
    stats: Arc<Mutex<Stats>>,
    pub config: OperatorConfig,
    id: Option<OperatorId>,
    cursor: u64,
    held: BTreeMap<ObjectId, Held>,
    pub challenger: Challenger,
    to_answer: BTreeSet<ChallengeId>,
    to_publish: BTreeSet<PublishId>,
    /// Replacements to challenge: `(object, operator)`.
    to_repair_challenge: BTreeSet<(ObjectId, OperatorId)>,
    /// Audits done or given up: `(era, object)`.
    audited: BTreeSet<(u64, ObjectId)>,
    /// Publish challenges it opened to fetch a record during repair.
    fetch_publish: HashMap<PublishId, (ObjectId, u32)>,
    claimed_era: Option<u64>,
    withdrawn: bool,
}

impl<C: Chain + 'static> Operator<C> {
    pub fn new(
        chain: Arc<C>,
        signer: sr25519::Pair,
        store: Arc<dyn RecordStore>,
        net: Arc<dyn Transport>,
        config: OperatorConfig,
    ) -> Self {
        let account = account_of(&signer);
        let faults = Arc::new(Mutex::new(Faults::default()));
        let stats = Arc::new(Mutex::new(Stats::default()));
        let service = Arc::new(Service {
            chain: chain.clone(),
            signer: signer.clone(),
            account: account.clone(),
            store: store.clone(),
            faults: faults.clone(),
            stats: stats.clone(),
            verify: config.verify,
        });
        let (_, cursor) = chain.events_since(u64::MAX);
        Self {
            challenger: Challenger::new(signer.clone()),
            chain,
            signer,
            account,
            store,
            net,
            service,
            faults,
            stats,
            config,
            id: None,
            cursor,
            held: BTreeMap::new(),
            to_answer: BTreeSet::new(),
            to_publish: BTreeSet::new(),
            to_repair_challenge: BTreeSet::new(),
            audited: BTreeSet::new(),
            fetch_publish: HashMap::new(),
            claimed_era: None,
            withdrawn: false,
        }
    }

    /// What to register with the transport under the endpoint.
    pub fn service(&self) -> Arc<dyn RecordService> {
        self.service.clone()
    }

    pub fn account(&self) -> &AccountId {
        &self.account
    }

    pub fn id(&self) -> Option<OperatorId> {
        self.id
    }

    pub fn store(&self) -> &Arc<dyn RecordStore> {
        &self.store
    }

    pub fn stats(&self) -> Stats {
        self.stats.lock().clone()
    }

    pub fn withdrawn(&self) -> bool {
        self.withdrawn
    }

    /// Objects it holds or is fetching.
    pub fn objects(&self) -> Vec<ObjectId> {
        self.held.keys().copied().collect()
    }

    /// Registers on chain with the configured bond, profile, endpoint and price.
    pub fn register(&mut self) -> Result<OperatorId, ChainError> {
        let events = self.chain.submit(
            &self.signer,
            Call::Register {
                bond: self.config.bond,
                profile: self.config.profile,
                endpoint: self.config.endpoint.clone(),
                price_per_mib_era: self.config.price_per_mib_era,
            },
        )?;
        let id = events
            .iter()
            .find_map(|e| match e {
                Event::OperatorRegistered { operator, .. } => Some(*operator),
                _ => None,
            })
            .ok_or_else(|| ChainError::Transport("no OperatorRegistered".into()))?;
        self.id = Some(id);
        Ok(id)
    }

    /// Starts exiting: no new assignments; replicas are migrated by `poll`.
    pub fn request_exit(&mut self) -> Result<(), ChainError> {
        self.chain.submit(&self.signer, Call::RequestExit)?;
        Ok(())
    }

    /// Deletes the records of `object` while pretending to keep them (a dishonest operator).
    pub fn delete_object_data(&self, object: ObjectId) {
        self.store.remove_object(object);
    }

    fn submit(&self, call: Call) -> Result<Vec<Event>, ChainError> {
        self.chain.submit(&self.signer, call)
    }

    fn drop_object(&mut self, object: ObjectId) {
        self.held.remove(&object);
        self.store.remove_object(object);
    }

    fn coms(&mut self, object: ObjectId) -> Option<Vec<Commitment>> {
        let held = self.held.get_mut(&object)?;
        if held.coms.is_none() {
            let obj = self.chain.object(object)?;
            held.coms = verified_commitments(&*self.chain, &obj);
        }
        held.coms.clone()
    }

    /// One step: follow events and do whatever is due.
    pub fn poll(&mut self) {
        let Some(me) = self.id else { return };
        if self.withdrawn {
            return;
        }
        let (events, cursor) = self.chain.events_since(self.cursor);
        self.cursor = cursor;
        for e in &events {
            self.on_event(me, &e.event);
        }
        self.ingestion_receipts(me);
        self.repair_fetch(me);
        self.answer_challenges(me);
        self.answer_publish_challenges();
        self.repair_challenges(me);
        self.audit_duties(me);
        self.claim();
        self.exit(me);
        self.challenger
            .poll(&*self.chain, &StoreSource(&*self.store), &events);
    }

    fn on_event(&mut self, me: OperatorId, e: &Event) {
        match e {
            Event::ObjectCreated {
                object, replicas, ..
            } if replicas.contains(&me) => {
                self.held.insert(
                    *object,
                    Held {
                        coms: None,
                        repair: false,
                        receipted: false,
                    },
                );
            }
            Event::RepairAssigned {
                object, operator, ..
            } if *operator == me => {
                self.held.insert(
                    *object,
                    Held {
                        coms: None,
                        repair: true,
                        receipted: false,
                    },
                );
            }
            Event::ChallengePublished { id, .. } => {
                if self.chain.challenge(id).is_some_and(|c| c.operator == me) {
                    self.to_answer.insert(*id);
                }
            }
            Event::PublishChallengeOpened { id, operator, .. } if *operator == me => {
                self.to_publish.insert(*id);
            }
            Event::PublishChallengeAnswered { id } => {
                if let Some((object, index)) = self.fetch_publish.remove(id) {
                    self.take_published(object, index, *id);
                }
            }
            Event::PublishChallengeFailed { id } => {
                // The survivor was slashed; the record is fetched again from another source.
                self.fetch_publish.remove(id);
            }
            Event::ReceiptAccepted { object, operator }
                if *operator != me && self.held.contains_key(object) =>
            {
                self.to_repair_challenge.insert((*object, *operator));
            }
            Event::ObjectReleased { object, .. } | Event::ObjectCancelled { object, .. }
                if self.held.contains_key(object) =>
            {
                self.drop_object(*object);
            }
            Event::ReplicaDropped { object, operator } if *operator == me => {
                self.drop_object(*object);
            }
            // A replacement of ours took over (exit): our replica is gone.
            Event::ReplicaLive { object, .. }
                if self.held.contains_key(object)
                    && self
                        .chain
                        .object(*object)
                        .is_some_and(|o| o.replica(me).is_none()) =>
            {
                self.drop_object(*object);
            }
            _ => {}
        }
    }

    fn has_all(&mut self, object: ObjectId) -> Option<bool> {
        let coms = self.coms(object)?;
        Some((0..coms.len() as u32).all(|i| self.store.has(object, i)))
    }

    fn send_receipt(&mut self, me: OperatorId, object: ObjectId) {
        let assigned = self.chain.object(object).is_some_and(|o| {
            o.replica(me)
                .is_some_and(|r| r.state == ReplicaState::Assigned)
        });
        if !assigned {
            if let Some(h) = self.held.get_mut(&object) {
                h.receipted = true;
            }
            return;
        }
        if self.submit(Call::Receipt { object }).is_ok() {
            self.stats.lock().receipts += 1;
            if let Some(h) = self.held.get_mut(&object) {
                h.receipted = true;
            }
        }
    }

    fn ingestion_receipts(&mut self, me: OperatorId) {
        let due: Vec<ObjectId> = self
            .held
            .iter()
            .filter(|(_, h)| !h.repair && !h.receipted)
            .map(|(o, _)| *o)
            .collect();
        for object in due {
            if self.has_all(object) == Some(true) {
                self.send_receipt(me, object);
            }
        }
    }

    fn take_published(&mut self, object: ObjectId, index: u32, id: PublishId) {
        let Some(coms) = self.coms(object) else {
            return;
        };
        let Some(answer) = self.chain.published_answer(id) else {
            return;
        };
        // The publish answer's `(y, π)` is the record's Fiat–Shamir opening.
        let opening = RecordOpening {
            y: answer.y,
            proof: answer.proof,
        };
        if let Some(data) = records::payload_from_scalars(&answer.data)
            && records::check(
                &Setup::get(),
                self.config.verify,
                &data,
                &coms[index as usize],
                Some(&opening),
            )
            .is_ok()
            && self.store.put(object, index, &data).is_ok()
        {
            let _ = self.store.put_opening(object, index, &opening);
            self.stats.lock().repair_records_fetched += 1;
        }
    }

    /// Repair and migration: fetch missing records from the other replicas.
    fn repair_fetch(&mut self, me: OperatorId) {
        let due: Vec<ObjectId> = self
            .held
            .iter()
            .filter(|(_, h)| h.repair && !h.receipted)
            .map(|(o, _)| *o)
            .collect();
        let setup = Setup::get();
        for object in due {
            let Some(obj) = self.chain.object(object) else {
                continue;
            };
            let Some(coms) = self.coms(object) else {
                continue;
            };
            // Sources: serving replicas and the replica being replaced, not us.
            let sources: Vec<OperatorId> = obj
                .replicas
                .iter()
                .filter(|r| r.operator != me && r.state == ReplicaState::Live)
                .map(|r| r.operator)
                .collect();
            for (i, com) in coms.iter().enumerate() {
                let i = i as u32;
                if self.store.has(object, i)
                    || self.fetch_publish.values().any(|v| *v == (object, i))
                {
                    continue;
                }
                let mut got = false;
                for &src in &sources {
                    let Some(op) = self.chain.operator(src) else {
                        continue;
                    };
                    if let Ok(served) = self.net.get_record(&op.endpoint, object, i)
                        && records::check(
                            &setup,
                            self.config.verify,
                            &served.data,
                            com,
                            served.opening.as_ref(),
                        )
                        .is_ok()
                        && self.store.put(object, i, &served.data).is_ok()
                    {
                        if let Some(o) = &served.opening {
                            let _ = self.store.put_opening(object, i, o);
                        }
                        self.stats.lock().repair_records_fetched += 1;
                        got = true;
                        break;
                    }
                }
                if !got && obj.is_live() {
                    // Every survivor refused: force one to publish the record on chain.
                    for &src in &sources {
                        if let Ok(events) = self.submit(Call::PublishOpen {
                            object,
                            operator: src,
                            record_index: i,
                        }) && let Some(id) = events.iter().find_map(|e| match e {
                            Event::PublishChallengeOpened { id, .. } => Some(*id),
                            _ => None,
                        }) {
                            self.fetch_publish.insert(id, (object, i));
                            self.stats.lock().repair_publish_opened += 1;
                            break;
                        }
                    }
                }
            }
            if self.has_all(object) == Some(true) {
                self.send_receipt(me, object);
            }
        }
    }

    fn answer_challenges(&mut self, me: OperatorId) {
        let ids: Vec<ChallengeId> = std::mem::take(&mut self.to_answer).into_iter().collect();
        if self.faults.lock().ignore_challenges {
            return;
        }
        for id in ids {
            self.answer(me, id);
        }
    }

    /// Answers one retrieval challenge, or disputes it.
    fn answer(&mut self, me: OperatorId, id: ChallengeId) {
        let Some(c) = self.chain.challenge(&id) else {
            return;
        };
        let Some(p) = c.published.clone() else {
            return;
        };
        if c.operator != me {
            return;
        }
        let Some(obj) = self.chain.object(c.object) else {
            return;
        };
        let setup = Setup::get();
        let start = Instant::now();
        let Some(data) = self.store.get(c.object, p.record_index) else {
            self.stats.lock().unanswerable += 1;
            return;
        };
        // The runtime checked `com` against the registry's root at publication.
        let Ok(rec) = records::record_with_commitment(&setup, &data, &p.com) else {
            return;
        };
        let d = ch::derive(&id, &p.beacon, &p.salt, obj.n_records, c.width);
        let Ok(checked) = ch::check_published(
            &ch::Published {
                com: p.com,
                betas: p.betas.clone(),
                cts: p.cts.clone(),
                key_hash: p.key_hash,
            },
            c.width as usize,
        ) else {
            return;
        };
        // D1 if a published value is not our record's value at that point.
        for (j, (alpha, beta)) in d.alphas.iter().zip(&checked.betas).enumerate() {
            let value = rec.evaluate(alpha);
            if !value.equals(beta) {
                let proof = rec.open(&setup, alpha);
                if self
                    .submit(Call::ChallengeDisputeValue {
                        id,
                        j: j as u32,
                        beta: value.to_bytes(),
                        proof: proof.to_bytes(),
                    })
                    .is_ok()
                {
                    self.stats.lock().disputes_d1 += 1;
                }
                return;
            }
        }
        let open_start = Instant::now();
        let (key, proofs) = ch::decapsulate(&setup, &id, &rec, &d.alphas, &checked.cts);
        let opening = open_start.elapsed();
        let elapsed = start.elapsed();
        if ch::answer_ok(&p.key_hash, &key) {
            if self.submit(Call::ChallengeAnswer { id, key }).is_ok() {
                let mut s = self.stats.lock();
                s.answers += 1;
                s.answer_times.push(elapsed);
                s.opening_times.push(opening);
            }
        } else if self
            .submit(Call::ChallengeDisputeKey {
                id,
                proofs: proofs.iter().map(|p| p.to_bytes()).collect(),
            })
            .is_ok()
        {
            self.stats.lock().disputes_d2 += 1;
        }
    }

    fn answer_publish_challenges(&mut self) {
        let ids: Vec<PublishId> = std::mem::take(&mut self.to_publish).into_iter().collect();
        if self.faults.lock().ignore_publish {
            return;
        }
        let setup = Setup::get();
        for id in ids {
            let Some(pc) = self.chain.publish_challenge(id) else {
                continue;
            };
            let Some(coms) = self.coms(pc.object) else {
                continue;
            };
            let idx = pc.record_index as usize;
            let Some(data) = self.store.get(pc.object, pc.record_index) else {
                continue;
            };
            let start = Instant::now();
            // The stored opening is the publish answer's `(y, π)`: no inverse FFT, no MSM.
            let stored = self.store.get_opening(pc.object, pc.record_index);
            let (scalars, y, proof) = match stored {
                Some(o) => (records::scalars(&data), o.y, o.proof),
                None => {
                    let Ok(rec) = records::record_with_commitment(&setup, &data, &coms[idx]) else {
                        continue;
                    };
                    let (y, proof) = publish::answer(&setup, &rec);
                    let o = RecordOpening {
                        y: y.to_bytes(),
                        proof: proof.to_bytes(),
                    };
                    let _ = self.store.put_opening(pc.object, pc.record_index, &o);
                    (
                        rec.values.iter().map(|v| v.to_bytes()).collect(),
                        o.y,
                        o.proof,
                    )
                }
            };
            let answer = PublishAnswer {
                data: scalars,
                com: coms[idx],
                path: sp_data_domain::merkle::path(&coms, idx),
                y,
                proof,
            };
            let elapsed = start.elapsed();
            match self.submit(Call::PublishAnswer { id, answer }) {
                Ok(_) => {
                    let mut s = self.stats.lock();
                    s.publish_answers += 1;
                    s.publish_answer_times.push(elapsed);
                    if stored.is_some() {
                        s.publish_answers_from_stored += 1;
                    }
                }
                // Not included (on a chain with a block length limit, a block holds three
                // 1 MiB answers): try again in the next block, within `T_pub`.
                Err(ChainError::Transport(_)) => {
                    self.to_publish.insert(id);
                }
                Err(ChainError::Dispatch(_)) => {}
            }
        }
    }

    /// As a serving replica, challenges a replacement that has submitted its receipt.
    fn repair_challenges(&mut self, me: OperatorId) {
        let due: Vec<_> = self.to_repair_challenge.iter().copied().collect();
        for (object, target) in due {
            let ready = self.chain.object(object).is_some_and(|o| {
                o.is_live()
                    && o.replica(me).is_some_and(|r| r.state == ReplicaState::Live)
                    && o.replica(target)
                        .is_some_and(|r| r.state == ReplicaState::Received)
            });
            if !ready {
                self.to_repair_challenge.remove(&(object, target));
                continue;
            }
            if self.chain.open_challenge(object, target).is_some() {
                continue;
            }
            match self.challenger.commit(&*self.chain, object, target) {
                Ok(_) => {
                    self.stats.lock().repair_challenges_committed += 1;
                    self.to_repair_challenge.remove(&(object, target));
                }
                Err(e) if e.is("ChallengeOpen") => {}
                Err(_) => {
                    self.to_repair_challenge.remove(&(object, target));
                }
            }
        }
    }

    fn audit_duties(&mut self, me: OperatorId) {
        if self.faults.lock().skip_audits {
            return;
        }
        let p = self.chain.params();
        let now = self.chain.best_number();
        let era = now / p.era_length;
        let objects: Vec<ObjectId> = self.held.keys().copied().collect();
        for object in objects {
            if self.audited.contains(&(era, object)) {
                continue;
            }
            let Some(obj) = self.chain.object(object) else {
                continue;
            };
            if !obj.is_live()
                || obj
                    .replica(me)
                    .is_none_or(|r| r.state != ReplicaState::Live)
            {
                continue;
            }
            let serving: Vec<(OperatorId, H256)> = obj
                .serving()
                .into_iter()
                .filter_map(|id| {
                    self.chain
                        .operator(id)
                        .map(|op| (id, op.profile.beneficial_owner))
                })
                .collect();
            let Some((target, offset)) = audit_duty(era, object, &serving, me, p.era_length) else {
                self.audited.insert((era, object));
                continue;
            };
            if now < era * p.era_length + offset || self.challenger.is_open(object, target) {
                continue;
            }
            match self.challenger.commit(&*self.chain, object, target) {
                Ok(_) => {
                    self.stats.lock().audits_committed += 1;
                    self.audited.insert((era, object));
                }
                // Another challenge is open on the replica: try again later in the era.
                Err(e) if e.is("ChallengeOpen") => {}
                Err(_) => {
                    self.audited.insert((era, object));
                }
            }
        }
    }

    fn claim(&mut self) {
        let p = self.chain.params();
        let era = self.chain.best_number() / p.era_length;
        if self.claimed_era == Some(era) {
            return;
        }
        self.claimed_era = Some(era);
        let objects: Vec<ObjectId> = self.held.keys().copied().collect();
        for object in objects {
            if self.chain.object(object).is_some_and(|o| o.is_live()) {
                let _ = self.submit(Call::Claim { object });
            }
        }
    }

    fn exit(&mut self, me: OperatorId) {
        let Some(op) = self.chain.operator(me) else {
            return;
        };
        let Some(since) = op.exiting_since else {
            return;
        };
        let objects: Vec<ObjectId> = self.held.keys().copied().collect();
        for object in objects {
            let needs = self.chain.object(object).is_some_and(|o| {
                o.replica(me).is_some() && !o.replicas.iter().any(|r| r.replaces == Some(me))
            });
            if needs
                && self
                    .submit(Call::Migrate {
                        operator: me,
                        object,
                    })
                    .is_ok()
            {
                self.stats.lock().migrations_requested += 1;
            }
        }
        let p = self.chain.params();
        if op.replicas_held == 0
            && self.chain.best_number() >= since + p.exit_delay
            && self.submit(Call::Withdraw).is_ok()
        {
            self.withdrawn = true;
        }
    }
}
