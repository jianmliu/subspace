# PoC-5 design: a minimal Data Domain (AIP-4)

| | |
|---|---|
| **Covers** | [AIP-4](../aip-4-data-domain-draft.md): object registry and CRUD, replica assignment and caps, leases, retrieval challenges, publish challenges, repair and exit |
| **Plan** | [implementation plan](../implementation-plan.md), PoC-5: "a standalone pallet first, without the domains framework", level L1, 6–8 person-weeks |
| **Status** | Design, 2026-12-05. Steps 1–5 built: cryptography, control plane, challenges on chain, operator and client software, test runtime with L1 scenarios and Wasm measurements (Section 10a) |
| **Code base** | this repository at `b5d40918c` |

This document turns AIP-4 into a code-level plan for PoC-5. It fixes what the PoC answers and leaves out, the crates and their interfaces, the on-chain state machine, the operator and client software, the measurements, and the tests. It also lists the questions the PoC settles for AIP-4 and for the retrieval challenge scheme `aigg:storage:kzg-we-challenge:v1` (Section 9).

## 1. What PoC-5 must answer

1. **Does the control plane fit in blocks?** Registry, leases, assignment by bond weight with independence, per-replica caps, and settlement, with a cost per object that does not grow with the number of objects.
2. **What do KZG witness-encryption challenges cost** on Subspace records (2^15 scalars, about 1 MiB)? Encapsulation and decapsulation per constraint, an opening at a point outside every evaluation domain, and the dispute checks D1 and D2 when they run in the runtime.
3. **What does a publish challenge cost?** Putting a whole record on chain and checking it against its commitment.
4. **Does the lifecycle hold together end to end?** Create, ingest, `Live`, periodic challenges, failure and slashing, repair, publish challenges, update, release, refund, and operator exit, with honest and dishonest operators, writers, and challengers.

## 2. Scope

| In | Out (and why) |
|---|---|
| A FRAME pallet in a development chain | the domains framework, operators as domain block producers, and fraud proofs (AIP-4's own deployment step; the pallet is written so that it can move into a domain runtime unchanged) |
| AI3 bonds held by the pallet | native BTC bonds (AIP-5; PoC-6) |
| Mutable and Sealed objects; `OnRelease` by the owner key and `AtHeight` | `OnRelease` from source pallets (AIP-3's release messages need PoC-2) |
| The stage-1 availability attestation as an event, with `b_avail` reserved | its consumption by AIP-6's `Pending → Live` (PoC-2 uses sudo instead; joined later) |
| Independence profiles as declared, enforced at assignment | proofs of misdeclaration |
| Fixed per-operator prices | a price market |
| One governance-set conversion parameter, swept lazily | a real conversion feed |
| Migration to PoAS (Route C) | (needs PoC-2) |

## 3. Where the code goes

| Crate | `no_std` | Contents |
|---|---|---|
| `sp-data-domain` (new, `crates/`) | yes | types shared by the pallet, operators and clients: `ObjectId`, `ObjectKind`, `ReleaseCondition`, `IndependenceProfile`, challenge records; the tagged hashes and derivations of the challenge scheme; the commitment Merkle tree; KZG witness-encryption **encapsulation and decapsulation** (`std` only) and the **dispute checks** D1 and D2 (`no_std`, for the runtime); the publish-challenge check |
| `pallet-data-domain` (new, `crates/`) | yes | storage operators, objects, assignment, caps, leases, challenges, publish challenges, repair, exit, settlement (Sections 4 and 5) |
| `data-domain-operator` (new, `test/` or `crates/`) | no | storage operator software: ingestion endpoint, record store, receipts, answering challenges and publish challenges, repair fetch, audit duty |
| `data-domain-client` (new) | no | writer, reader, and challenger: chunking and commitments, upload, read with verification, challenges |
| `subspace-test-runtime` | — | adds `pallet-data-domain` at a new index: one block of configuration, no other change |
| `subspace-kzg` | — | an opening at an arbitrary point (`compute_proof_single` of the underlying `rust-kzg-blst`); the check at an arbitrary point already exists (`check_proof_single`, used by `Kzg::verify`, `shared/subspace-kzg/src/lib.rs:792`) |

**Development chain.** L1 runs on `test/subspace-farmerless-dev-node`, which wraps `MockConsensusNode` (`test/subspace-test-service`): blocks are produced on demand without a farmer, so lifecycle tests are fast and deterministic, and the test drives operators and clients in the same process. The test runtime's block length (5 MiB, 75% for normal extrinsics) fits one 1 MiB record per publish answer.

**Records.** Objects use the `subspace-record-v1` profile: an object is cut into records of 2^15 chunks of 31 bytes (1,015,808 bytes of payload), and each record's commitment is the KZG commitment of the inverse FFT of its chunk scalars, computed exactly as the archiver computes source-record commitments. The PoC reuses the archiver's code path through `subspace-data-segments` (PoC-1), so that a Data Domain object can later migrate into AIP-3 data segments without re-encoding.

## 4. On-chain state

### 4.1 Storage operators

```rust
pub struct StorageOperator<AccountId, Balance> {
    pub owner: AccountId,             // signs receipts, answers and disputes
    pub bond: Balance,                // held by the pallet (balances hold reason `DataDomainBond`)
    pub reserved: Balance,            // sum of reservations backing objects
    pub profile: IndependenceProfile, // provider, jurisdiction, beneficial owner (hashes of declared strings)
    pub endpoint: BoundedVec<u8, ConstU32<128>>,
    pub price_per_mib_era: Balance,
    pub status: OperatorStatus,       // Active | Exiting { since } | Exited
    pub strikes: u32,                 // failed challenges in the current window
}
```

- Calls: `register(bond, profile, endpoint, price)` above `MinBond`; `bond_more`; `bond_less` (only free bond, `bond − reserved`); `set_endpoint`; `set_price`; `request_exit`; `withdraw` (after exit completes).
- **Independence.** Two replicas of an object may not share a beneficial owner or a hosting provider; jurisdictions may repeat. (AIP-4 says only "distinct independence profiles"; the PoC uses this rule and reports how it constrains assignment, Section 9.)

### 4.2 Objects

```rust
pub struct Object<AccountId, Balance, BlockNumber> {
    pub owner: AccountId,
    pub namespace_key: H256,          // blake3(namespace ‖ key); namespace = owner account
    pub version: u32,
    pub kind: ObjectKind,             // Mutable | Sealed { release: ReleaseCondition }
    pub n_records: u32,
    pub commitments_root: H256,       // binary Merkle root (BLAKE3) over the records' 48-byte commitments
    pub size: u64,                    // payload bytes
    pub value_at_risk: Balance,       // in AI3 after conversion
    pub lease: Lease<Balance, BlockNumber>,
    pub refund_to: AccountId,
    pub state: ObjectState,           // Pending { deadline } | Live | Repairing | Released | Cancelled
    pub replicas: BoundedVec<Replica, ConstU32<8>>,
}

pub struct Replica { pub operator: OperatorId, pub reserved: Balance, pub state: ReplicaState }
// ReplicaState: Assigned | Received | Live | Failed | Dropped
```

- **Commitments as a Merkle root.** Storing every commitment would cost 48 bytes per MiB of object. The registry stores one root; a challenger supplies the commitment and its path, as the challenge scheme allows (its Section 6.2, option 2). The writer posts the full list once in `create` for operators and readers to fetch from the block, and the pallet checks it against the root.
- **Size limit in the PoC:** 4,096 records (about 4 GiB) per object, bounded by the length of the `create` extrinsic (48 bytes per record).
- Maps: `Objects: ObjectId → Object`, `Handles: namespace_key → ObjectId` (current version), `OperatorObjects: (OperatorId, ObjectId) → ()` (for exit and recomputation), `Challenges: ChallengeId → Challenge`, `PublishChallenges: Id → PublishChallenge`.

### 4.3 Calls

| Call | Who | Effect |
|---|---|---|
| `create(key, kind, commitments, size, value_at_risk, lease_eras, refund_to)` | writer | checks the root; converts value at risk; prepays the lease at the assigned operators' prices; **assigns `r` replicas** (4.4); reserves bond on each; `Pending` with an ingestion deadline |
| `receipt(object, version)` | assigned operator | the operator has the data and checked it against the commitments; replica `Received` |
| `ingestion_check` | (internal) | when all `r` replicas are `Received` and each has passed one retrieval challenge from the writer, the object is `Live` (AIP-4 Section 4) |
| `update(key, commitments, size)` | owner of a Mutable object | creates version `v + 1` as a new object with the same lease terms; on `Live`, the handle moves and version `v` is released |
| `release(object)` | owner, or anyone once `AtHeight` has passed | lease ends; unearned remainder refunded; reservations freed; open challenges `Void` |
| `claim(object)` | anyone | pays each replica its earned lease since the last claim (4.5) |
| challenge calls | Section 5 | |
| `set_conversion(rate)` | root | starts a lazy cap sweep (4.4) |

### 4.4 Assignment and caps

- **Assignment** samples operators by **free bond** with the block's randomness (`pallet_subspace::BlockRandomness` in the test runtime; the beacon of AIP-2 after its fork), rejecting operators that would break the independence rule or whose free bond is below `value_at_risk · margin / r`, until `r` are chosen. Sampling uses a Fenwick tree over operator free bonds kept in storage, so it costs `O(r · log n)` reads, not `O(n)`.
- **Caps.** `cap(object) = r · min_i reserved_i / margin`. `create` fails if no `r` eligible operators exist.
- **Bond changes.** `bond_less` is limited to free bond, so a cap can only break through slashing. After a slash, only that operator's objects are rechecked; an object over its cap goes to `Repairing` and a replacement with enough free bond is assigned.
- **Conversion changes.** `set_conversion` sets a cursor; `on_idle` re-evaluates `K_recomp` objects per block (AIP-4 Section 3).

### 4.5 Leases

- Prepaid at `create`: `Σ_i price_i × size_MiB × lease_eras`, held by the pallet.
- **Lazy settlement.** Each replica accrues its price per era while `Live`; `claim` pays the accrued amount. Nothing iterates over objects per era, so settlement cost is per claim, not per block.
- A replica in `Failed` accrues nothing from its failure to its replacement or recovery. On release or cancellation, the unearned prepayment goes to `refund_to`.
- A share `challenge_share` of each payment funds protocol audits (5.3).

## 5. Challenges

### 5.1 Retrieval challenges (`aigg:storage:kzg-we-challenge:v1`)

The pallet implements the scheme's lifecycle: commit, beacon, publish, answer or dispute, and resolution.

| Step | Call | Runtime work |
|---|---|---|
| Commit | `challenge_commit(object, replica, nonce, salt_commit, ℓ)` with bond `B_ch` | liveness, assignment, rate limits (`L_open`, `L_epoch`), distinct challenger; computes `challenge_id` |
| Beacon | (none) | `R` = block randomness at `commit_height + Δ_beacon` |
| Publish | `challenge_publish(id, salt, com, path, β[ℓ], ct[ℓ], key_hash)` | salt check; derivation of `record_index` and the points `α_j` (outside every power-of-two subgroup); Merkle path to the root; canonical `Fr` scalars and `G2` points (subgroup check) |
| Answer | `challenge_answer(id, k)` by the replica's owner | one tagged BLAKE3 hash: `Passed` |
| Dispute D1 | `challenge_dispute_value(id, j, β', π')` | one KZG check at `α_j` (two pairings): `ChallengerFault` |
| Dispute D2 | `challenge_dispute_key(id, π[ℓ])` | `ℓ` KZG checks and `ℓ` pairings `e(π_j, ct_j)`, then the key: `ChallengerFault` or `Passed` |
| Deadline | `on_initialize` | `Failed` (slash `s` of the replica's reservation; `ρ` of it to the challenger; strike) or `Abandoned` |

- **Pairings in the runtime.** D1 and D2 run in Wasm through `rust-kzg-blst` (already compiled into the runtime for solution verification). The PoC measures their weight (Section 7). If they are too heavy for one extrinsic, they move to a host function, as AIP-4 Section 5 foresees.
- **Pinned encodings** (the scheme's open issues 1, 2 and 4): `GT` as `blst_bendian_from_fp12`; the record mapping of `subspace-record-v1` from the archiver's code; the commitment path as a BLAKE3 binary Merkle path.
- **Strikes.** `MaxStrikes` failures within `P_c` drop the replica, slash its full reservation, and start repair.

### 5.2 Ingestion challenges

The writer holds the data, so the writer challenges each replica once after its receipt. Its bond and compensation follow the scheme; the challenge's `Passed` outcome moves the replica to `Live`.

### 5.3 Protocol audits

The runtime cannot challenge (it does not hold data), so audits are **duties**. Following AIP-4 Section 5, a replica receives one audit per `G_c` (1 GiB) it holds per era, each on an object drawn by size; for each such audit the runtime assigns an **auditor**, another replica of the same object with a different beneficial owner, chosen by the block's randomness. The auditor must commit a challenge within the era. An auditor that skips its duty forfeits its audit fee and accrues a strike. The audit is paid from `challenge_share`. Assignment is lazy: the duty for (object, era) is a pure function of randomness and the replica set, so nothing is stored or iterated per era; an auditor proves its duty when it commits. This settles the scheme's open issue 7 for the PoC, and its weakness (colluding replicas audit each other gently) is the one the scheme states in its Section 12.3.

### 5.4 Publish challenges (AIP-4 Section 5a)

| Step | Call | Runtime work |
|---|---|---|
| Open | `publish_open(object, replica, record_index)` with deposit `d_pub` | liveness |
| Answer | `publish_answer(id, data: [32-byte scalar; 2^15], com, path, y, π)` | Merkle path; `z = H(com ‖ blake3(data))` (Fiat–Shamir); evaluate the submitted values' polynomial at `z` by the barycentric formula over the 2^15 domain; check `y` equals it and that `π` opens `com` to `y` at `z` |
| Deadline (`T_pub`) | `on_initialize` | not answered: slash `s`, deposit returned with a share, repair |

- **Change from AIP-4, since adopted in AIP-4 Section 5a.** AIP-4 had the beacon pick the point *after* submission, which would require keeping 1 MiB in state until the next block. The data are fixed by the commitment, so a Fiat–Shamir point derived from the submitted data is as sound and needs one transaction and no state: a respondent with wrong data would need `z` to be one of at most 2^15 roots of a nonzero polynomial, for each attempt. The reader then reads the record from the block body.
- **Cost.** One barycentric evaluation (2^15 multiplications and one batch inversion) and one KZG check in Wasm, plus 1 MiB of block space. Measured in Section 7.

### 5.5 Repair and exit

- **Repair** starts when a replica is dropped. A replacement is assigned (4.4) and fetches the records from survivors over their endpoints. A survivor that refuses faces a publish challenge from the replacement. The replacement then submits a receipt and must pass a challenge from a surviving replica; the object returns to `Live`.
- **Exit.** `request_exit` marks the operator `Exiting`; each of its objects is repaired as above (a cursor processes `K_exit` objects per block); when none remain and `P_c` has passed, `withdraw` releases the bond.

### 5.6 Stage-1 availability attestation (AIP-6)

For an object created with `attest_for: DataSegmentIds`, each replica additionally reserves `b_avail`, and on `Live` the pallet emits `AvailabilityAttested { object, segments }`. PoC-2's `Pending → Live` uses sudo; joining the two is a later step.

## 6. Off-chain software

- **`data-domain-operator`.**
  - Watches the chain for assignments to it (events through the node's RPC, or in-process in L1 tests).
  - Serves `PUT /object/{id}/record/{i}` for ingestion and `GET` for reads, checks each record against its commitment, keeps records on disk, and submits receipts.
  - Answers retrieval challenges (opening at `α_j`, decapsulation, answer), and files D1 or D2 when a challenge is malformed.
  - Answers publish challenges, performs audit duties, and fetches records during repair.
  - Fault modes for tests: drop records, refuse reads, answer late, collude.
- **`data-domain-client`.** Chunks a file into records and commits them (the archiver's mapping); creates the object; uploads to the assigned endpoints; reads and verifies records; challenges (encapsulation) with honest and malicious modes (wrong `β`, wrong `ct`, wrong key hash, no publication).

## 7. Measurements

| Quantity | How | Reported against |
|---|---|---|
| Encapsulation and decapsulation per constraint | native, one core | FHS24's laptop figures (about 2 ms and 1 ms) |
| Opening one record at a point outside the domain | native: polynomial division of degree 2^15 and an MSM of length 2^15 | the operator's cost per challenge |
| D1 and D2 verification | native and in the Wasm runtime (weights from benchmarks) | block weight; whether a host function is needed |
| Publish answer verification | barycentric evaluation and one KZG check, native and Wasm | block weight; `d_pub` |
| `create`, `receipt`, `claim`, `challenge_*` weights | FRAME benchmarks with 10, 100, 1,000 operators and 10^4–10^6 objects | constant cost per object |
| State per object and per operator | storage sizes | AIP-4 Costs table |
| Time to `Live` | 1 GiB object, three local operators, localhost | ingestion bound by bandwidth |
| Repair throughput | records per second from survivors to a replacement | AIP-4 Section 6's repair-time bound |

## 8. Tests

### 8.1 L0: pallet with a mock runtime, and the crypto crate

- Every state transition of objects, replicas, retrieval challenges (all outcomes of the scheme's Section 11, including `Void` on release during a challenge), and publish challenges.
- Caps: the `r · min` rule, reservation arithmetic, the lopsided-bond case AIP-4 describes, slashing that breaks a cap and triggers re-replication, and the lazy conversion sweep.
- Independence: assignment never pairs a beneficial owner or a provider; assignment fails cleanly when not enough independent bond exists.
- Leases: accrual, claims, refunds on release and cancellation, no accrual while `Failed`.
- Exit with objects outstanding; withdraw only after replacements and `P_c`.
- Challenge crypto: deterministic vectors for every tag and derivation (including a rejected candidate point), encapsulation and decapsulation, D1, both branches of D2, and the scheme's negative cases (non-canonical, off-curve, wrong-subgroup and identity encodings, out-of-range scalars, a reused nonce, a wrong salt, a wrong path, a late answer, an answer after a terminal state).

### 8.2 L1: farmerless development chain, operators and clients in process

| Scenario | Pass condition |
|---|---|
| Happy path | 1 GiB object `Live` on three independent operators; reads verify; audits pass every era; lease paid; release refunds the remainder |
| Lost data | an operator deletes a record; its next audit `Failed`; slash and strike; after `MaxStrikes` it is dropped and repair restores three replicas |
| Withheld reads | an operator answers audits but refuses reads; a publish challenge forces the record on chain, or slashes it if it does not answer |
| Malicious challenger | wrong `β`: D1 upheld; malformed `ct` or key hash: D2 upheld; the challenger's bond is forfeited and the replica compensated |
| Abandoned challenge | no publication: `Abandoned`, part of the bond forfeited |
| Mutable update | version 2 goes `Live`, the handle moves, version 1's replicas are released and refunded |
| Sealed `AtHeight` | release happens at the height; the owner cannot release early |
| Operator exit | all its objects re-replicated before its bond is released |
| Slash breaks a cap | the object is re-replicated with enough bond |
| Self-challenge | a challenger sharing a beneficial owner with the replica is rejected at commit |

## 9. Questions the PoC settles

For AIP-4:

1. Whether the control plane's per-object costs stay constant at 10^6 objects (registry, assignment by Fenwick tree, lazy settlement and audits).
2. Whether dispute pairings fit in the runtime or need a host function.
3. The publish challenge with a Fiat–Shamir point (5.4), and its block-space cost.
4. A concrete independence rule (distinct owner and provider) and how much it constrains assignment.
5. Audit duties among replicas as the source of protocol challenges (AIP-4 open question 5, at PoC scale).

For the retrieval challenge scheme: its open issues 1 (`GT` serialization), 2 (record mapping), 4 (commitments as a Merkle root), and 7 (audit duties), with measured costs for its Section 13. Its issue 3 (the beacon) follows AIP-2: block randomness from the beacon challenges.

## 10a. Step 1 results

The cryptography of step 1 is in [`crates/sp-data-domain`](../../crates/sp-data-domain), with results in [`challenge_costs/`](./challenge_costs/). On one core: encapsulation 1.9 ms per constraint; the replica's opening at a fresh point 291 ms (a full 2^15-point MSM, which FHS24's 1 ms decapsulation figure excludes); answer check 0.2 µs; D1 0.85 ms; D2 1.3 ms per constraint; publish check 10.3 ms. Consequences, adopted in AIP-4 Section 5: `ℓ` = 1 by default, and protocol challenges by volume (one per GiB held per replica per era) rather than per object, since a replica's cost per challenge is fixed and one core answers about 42,000 per era. Still to do in step 1: `no_std` for the runtime, and test vectors.

**Step 2, the control plane, is in [`crates/pallet-data-domain`](../../crates/pallet-data-domain)** (L0, mock runtime; not yet in the test runtime). Storage operators with bonds and independence profiles; objects with the commitments' Merkle root (equal to `sp-data-domain`'s); Mutable and Sealed kinds; assignment by free bond through a Fenwick tree in storage, never pairing a beneficial owner or a provider; per-replica reservations with `cap ≥ value_at_risk`; free-bond-only withdrawal; lazy lease settlement and refunds; Mutable updates that move the handle when the new version goes `Live`; cancellation after the ingestion window; exit and withdrawal. 13 tests cover the lifecycle, lease arithmetic, independence over 60 assignments with shared owners and providers, insufficient independent bond, sampling exactly proportional to free bond, and scale: `create` took 51 µs with 10 operators and no objects and 67 µs with 2,000 operators and 20,000 objects (native, test externalities), the difference being the tree's `log n`. Bonds and leases are held in the pallet's account rather than as balance holds, for simplicity.

**Step 3, challenges on chain, is in the same pallet** (`src/challenges.rs`), with `sp-data-domain`'s verifier side now usable without `std`:
- the full retrieval challenge of `aigg:storage:kzg-we-challenge:v1`: commit with bond, beacon block, publication with the commitment's Merkle path (checked, or `Malformed`), answer, D1, D2, and lazy resolution after deadlines (`Abandoned`, `Failed`, `Void`); one open challenge per replica, nonces not reusable, no self-challenges across a beneficial owner;
- four kinds: ingestion (the owner, before a replica serves, when ingestion challenges are on), repair (a serving replica, for a replacement), audit (a serving replica of another owner, at most one per GiB held per era), and permissionless (paying `C_ans` when answered);
- slashing of `s` = 10% of the reservation per failure, half to the challenger, with the reservation topped up from free bond; at `MaxStrikes` the replica is fully slashed, dropped and replaced;
- publish challenges with the one-transaction Fiat–Shamir check, the reader's deposit paying the replica, or a slash on timeout;
- migration of an exiting operator's replicas, released unslashed once the replacement serves, and an exit delay before withdrawal.

19 tests pass, with real records, openings and witness encryption: ingestion gating `Live`; an audit that fails, then a second failure that drops the replica and a replacement that passes a repair challenge, restoring three replicas and the cap; D1 and D2 upheld against faulty challengers and D2 `Passed` for a well-formed one; malformed, abandoned, void and self-challenges; publish challenges answered and timed out; and an exit with migration. Native costs in the pallet: D1 1.2 ms, D2 1.6 ms per constraint, a publish answer of a 1 MiB record 12.6 ms. Simplifications: audits are not yet assigned by the beacon (an auditor chooses within the quota) and skipped audits are not penalized; audits and repairs pay no `C_ans`; slashed funds stay in the pallet account. Wasm weights come with the test-runtime wiring (step 5).

**Step 4, operator and client software** ([`crates/data-domain-operator`](../../crates/data-domain-operator), [`crates/data-domain-client`](../../crates/data-domain-client); results in [`poc5_step4/`](./poc5_step4/)).
- **Client:** a `Chain` trait (submit a call and get its events, follow events, read pallet state and block-body data), with `MockChain`, the pallet in a real `construct_runtime!` runtime with signed dispatch, and `frame.rs` conversions that step 5 reuses against the test runtime. `subspace-record-v1` chunking and commitments, equal to the archiver's. A writer (create, update, upload with signed off-chain receipts, ingestion challenges, release), a reader (verified reads, publish challenges, reading a published record from the block), and a challenger with fault modes.
- **Operator:** ingestion with commitment checks and on-chain receipts, answers to retrieval and publish challenges with D1 and D2 against wrong challenges, repair from surviving replicas (opening publish challenges when they refuse), repair challenges, audit duty, lease claims, and exit. Fault modes: refusing, corrupting, ignoring challenges and publish challenges, skipping audits, deleting data. Stores in memory and on disk. Transport: in process, by the endpoint each operator registers.
- **Seven end-to-end scenarios pass** with real cryptography on 1 MiB records: ingestion to `Live` (tampered and unassigned uploads rejected); an operator that deleted its data fails audits in two eras, is slashed and dropped, and a spare repairs through publish challenges and passes a repair challenge (three replicas again after 147 blocks); publish challenges answered on chain and a slash on timeout; a corrupted read rejected; operator exit with migration; D1 and D2 upheld against faulty challengers; a Mutable update and release with refund.
- **A pallet bug found and fixed:** a replica dropped for failing could be drawn as its own replacement. `assign_replacement` now excludes it and requires independence from it; regression test `dropped_replica_is_not_its_own_replacement`.
- **Measurements** (4 shared cores): an operator answers a retrieval challenge in 313 ms on one core (301 ms decapsulation); a client commits 3.2 records/s per core (315 ms per record); encapsulation 14 ms per challenge; a publish answer about 0.32 s.
- **Finding: ingestion and verified reads are CPU-bound.** Recomputing each record's commitment costs about 330 core-seconds per GiB for every party that checks, against 8.6 s to move 1 GiB at 1 Gbit/s, so Section 7's "time to `Live` bound by bandwidth" does not hold. A cheaper check: send each record with an opening at a Fiat–Shamir point (about 10 ms to verify), which moves the MSM to the sender. Evaluated and adopted in AIP-4: see the follow-up below.
- **Deviations and not done:** `MockChain` models no fees, weights, signatures, block length or pool; audit duty is chosen by the operator software, not the runtime; no operator-state persistence, late or colluding fault modes, writer retries, or 1 GiB and repair-throughput measurements. Step 5: the test runtime, `Chain` on the farmerless dev node, Wasm weights, the block length of a publish answer, and those measurements.

**Follow-up: checking records by a Fiat–Shamir opening** ([`poc5_fs_ingest/`](./poc5_fs_ingest/)). The writer sends each record with its opening `(y, π)` at the publish challenge's Fiat–Shamir point `z = H(tag ‖ com ‖ BLAKE3(record))`, 80 bytes; the receiver recomputes `z`, evaluates the record at `z` and checks the opening against the on-chain commitment. Error at most `q · 2^-240`; the commitment and the whole record must be hashed, as they are. A check costs **11.0 ms instead of 306 ms**; operators store the opening, serve it with reads (a verified read of 256 records: 80 s → 3.5 s) and answer publish challenges from it in 0.1 ms. The writer pays a second MSM per record (617 ms instead of 306 ms), so time to `Live` for 1 GiB improves only when the writer has more cores than an operator or computes openings while uploading; total ingestion CPU halves (1,292 → 687 core-seconds per GiB with three replicas) and an operator needs about 1.4 cores per Gbit/s instead of 38. Both modes pass all scenarios, and a negative test rejects wrong, foreign and mismatched openings. Also fixed: an all-zero record commits to the identity point, which the publish check rejected, so its replica could not answer a publish challenge. Retrieval challenges on an all-zero record are fixed as well: the publication check and both disputes accept the identity (its key is public, which is sound because the record is determined by its commitment). Adopted in AIP-4 Sections 2, 4, 5a, 6, Security considerations and Costs.

**Step 5, test runtime and L1** ([`crates/data-domain-l1`](../../crates/data-domain-l1); results in [`poc5_step5/`](./poc5_step5/)).
- **Wiring:** `pallet-data-domain` is in `subspace-test-runtime` (index 95, short L1 values, native and Wasm). `DevChain` implements step 4's `Chain` on the farmerless `MockConsensusNode`: signed extrinsics with all extensions and fees through the transaction pool, blocks built and imported in Wasm. `sp-data-domain`'s verifier now builds for Wasm (an embedded `[τ]_2`; `subspace-kzg` only with `std`).
- **All twelve Section 8.2 scenarios pass on the real chain:** happy path (9 audits over 3 eras), ingestion in both modes, lost data (two strikes, drop, repair through publish challenges and a repair challenge, 115 blocks), withheld reads, D1 and D2 upheld, abandoned challenge, mutable update, sealed release height, operator exit, a slash that breaks a cap, self-challenges and corrupted reads rejected.
- **Wasm costs** (shared machine, load about 13): D1 8.3–9.6 ms, D2 about 11 ms per constraint, a publish answer 46–55 ms; 4–8 times native. The placeholder weights are 14–24 times too low.
- **Block fill:** a publish answer is a 1,048,857-byte extrinsic, so a block holds three. Six answers due at once took two blocks; the operator now retries an answer that did not fit, where step 4 dropped it and the replica would have been slashed.
- **Scale and 1 GiB:** `create` stays at 331–383 µs from 10 to 2,000 objects (100 operators); an object with three replicas is about 309 bytes of state. A 1 GiB object (1,058 records): `create` 51 KB and 1.26 ms of Wasm, `Live` 27.1 s after `create` (bound by the writer's preparation, 487 s on two threads, as step 4 found); migration 84 records/s.
- **Deviations:** in-process client APIs instead of JSON-RPC and HTTP; blocks in submission order; weights from Wasm wall time, not FRAME benchmarks; 2,000 objects, not 10^4–10^6; short L1 parameters.
- **Proposed AIP-4 changes** (in the README; adopted in AIP-4 Sections 5a and 9 and Costs, 2026-12-07; the cap on open publish challenges is in the pallet since the finishing step below): Wasm verification figures in Costs and weights set from them; a bounded number of publish answers per block, `T_pub` sized for them and a cap on open publish challenges; `d_pub` at least a publish answer's fee; about 310 bytes of state per object.

**Finishing: the publish-challenge cap and benchmarked weights** ([`poc5_weights/`](./poc5_weights/)).
- **Cap:** at most `MaxOpenPublishChallenges` = `3 · T_pub / 2` publish challenges are open at once (AIP-4 Section 5a); a further opening is refused before the deposit is taken.
- **Benchmarks:** FRAME v2 benchmarks of all 21 calls, run in the Wasm of `subspace-test-runtime` by a small runner crate (`crates/data-domain-benchmark`), replace the placeholder weights. The production runtime is unchanged.
- **Weights at the largest components** (Apple M4): a publish answer 31.8 ms, D1 7.0 ms, D2 0.86 ms + 8.2 ms per constraint, `create` with 4,096 records 6.6 ms; the placeholders were too low by 1.3 to 58 times.
- **Per block:** every call fits in one block. Three publish answers per block remain set by block length; by weight a block holds 212 D1 or 41 D2 at `ℓ` = 4.
- **The 12 L1 scenarios pass** with the new weights and fees.
- **Not done:** reference hardware; AIP-4's parameter values; step 3's simplifications (audits not assigned by the beacon, skipped audits not penalized, slashed funds in the pallet account).

## 10. Work breakdown

| Step | Content | Effort (person-weeks) |
|---|---|---|
| 1 | `sp-data-domain`: types, tagged hashes, derivations, Merkle tree, encapsulation and decapsulation, D1 and D2, publish check, opening at an arbitrary point; vectors and negative tests; native measurements | 1.5 |
| 2 | `pallet-data-domain`: operators, objects, assignment and caps, leases; L0 tests | 1.5 |
| 3 | Challenges, publish challenges, audits, repair, exit; L0 tests; benchmarks and weights, including Wasm pairings | 1.5 |
| 4 | Operator and client software | 1.5 |
| 5 | Test-runtime wiring, L1 scenarios, measurements, report | 1–1.5 |
| | **Total** | **7–7.5** |

Steps 1 and 2 touch no existing crate. Step 5 adds one pallet to `subspace-test-runtime`, the only file shared with PoC-2.

---

## 中文摘要

**PoC-5 详细设计：最小版 Data Domain（AIP-4）**

- **要回答的问题**：控制面（登记、租约、按质押分配副本并保证独立性、每副本上限、结算）每个对象的成本是否与对象总数无关；KZG 见证加密挑战在 Subspace 记录（约 1 MiB）上的实际成本，包括封装、解封、在评估域外的打开，以及争议检查 D1、D2 在运行时里的开销；公布挑战把整条记录上链的成本；整个生命周期能否端到端跑通，包括诚实和不诚实的运营者、写入者和挑战者。
- **范围**：做成独立 pallet，放在开发链上；不接 domains 框架和欺诈证明，不做 BTC 质押（属于 AIP-5）、不做来源 pallet 的释放消息和向 PoAS 迁移（需要 PoC-2），一期可用性证明只发事件。
- **代码**：
  - 新 crate `sp-data-domain`（共享类型、挑战派生、承诺 Merkle 树、见证加密封装解封、D1/D2 和公布检查）；
  - `pallet-data-domain`；
  - 运营者软件和客户端；
  - 测试运行时里只加一个 pallet，这是唯一和 PoC-2 共用的文件。
  - L1 用无需农民的开发节点，按需出块，测试确定且快速。
  - 记录格式与归档器完全一致，日后可直接迁入 AIP-3 数据段。
- **链上设计要点**：
  - 对象只存记录承诺的 Merkle 根（挑战时由挑战者提供路径），不按每 MiB 存 48 字节；
  - 分配按空闲质押加权抽样，用 Fenwick 树做到 O(r log n)，要求同一对象的副本实际所有人和托管商都不同；
  - 质押只能减少空闲部分，上限只会因罚没被打破，此时只重查该运营者的对象并重新复制；
  - 租约懒结算，按需领取，不按 era 遍历对象。
- **挑战**：
  - 按 `aigg:storage:kzg-we-challenge:v1` 实现提交、信标、公布、应答或争议、结算的完整流程；
  - 争议里的配对在 Wasm 运行时里执行并实测，太重就改用宿主函数；
  - 入库挑战由写入者发起；
  - 周期审计由运行时按随机数为每个副本指定另一个副本做审计员，不需要存储或遍历。
  - 公布挑战改用 Fiat–Shamir 取点：数据已由承诺确定，从提交的数据派生评估点，一笔交易完成，不用把 1 MiB 暂存到下一个区块。这是对 AIP-4 的修改建议。
- **测量**：封装、解封、域外打开、D1/D2、公布应答的原生和 Wasm 成本；各调用在 1,000 个运营者、百万对象规模下的权重；每对象状态；1 GiB 对象到 Live 的时间；修复吞吐。
- **测试**：L0 覆盖所有状态转换、上限、独立性、租约、退出和挑战密码学的负面用例；L1 覆盖正常路径、丢数据、拒绝读取、恶意挑战者、放弃挑战、可变对象更新、按高度释放、运营者退出、罚没打破上限、自我挑战。
- **第 4 步结果**：运营者和客户端软件已实现（`data-domain-operator`、`data-domain-client`），用真实密码学和 1 MiB 记录在进程内对接链上 pallet，7 个端到端场景全部通过：摄入到 Live、删数据的运营者两个 era 审计失败被罚没并由备用运营者修复、公布挑战应答与超时罚没、读取时拒绝被篡改的记录、运营者退出与迁移、对恶意挑战者 D1/D2 成立、可变对象更新与释放退款。发现并修复一个 pallet 缺陷：被剔除的副本可能被重新选为自己的替补。实测：运营者应答一次检索挑战 313 ms（单核），客户端每核每秒 3.2 条记录。重要发现：摄入和带校验的读取受 CPU 限制而非带宽——每方每 GiB 重算承诺约 330 核秒，传输 1 GiB 只要 8.6 秒；可改为发送方附带 Fiat–Shamir 点的打开证明（校验约 10 ms），待评估是否写入 AIP-4。
- **后续：按 Fiat–Shamir 打开证明校验记录**：写入者随每条记录发送它在公布挑战 Fiat–Shamir 点上的打开证明（80 字节），接收方校验只需 11.0 ms（重算承诺 306 ms）；运营者保存并随读取返回，读取校验快 28 倍，公布挑战可直接用它应答；写入者每条记录多一次 MSM，所以 1 GiB 到 Live 的时间只有在写入者核数更多或边上传边计算时才缩短，但三副本总摄入 CPU 减半、运营者每 Gbit/s 只需约 1.4 核（原约 38 核）。顺带修复全零记录（承诺为单位元）无法应答公布挑战、也无法对它发起检索挑战或争议的问题。已写入 AIP-4。
- **第 5 步结果**：pallet 已接入 `subspace-test-runtime`，`DevChain` 在免农民的开发节点上用真实签名交易、交易池和 Wasm 出块，8.2 节 12 个场景全部通过。Wasm 下 D1 约 9 ms、D2 每个约束约 11 ms、公布挑战应答约 50 ms，是原生的 4–8 倍，现有占位权重低了 14–24 倍；一个公布应答约 1 MiB，每块只能放 3 个，运营者现在会在下一块重试（原先会被丢弃并导致罚没）；1 GiB 对象 `create` 后 27 秒 Live，瓶颈在写入者准备。建议的 AIP-4 改动见 `poc5_step5/README.md`，已写入 AIP-4（公布挑战数上限尚未在 pallet 中实现）。
- **收尾：公布挑战上限与基准权重**（`poc5_weights/`）：pallet 现在限制同时打开的公布挑战不超过 `3 · T_pub / 2`（超出时在收押金之前拒绝）；21 个调用都有 FRAME v2 基准，在 test runtime 的 Wasm 中运行，替换了占位权重（原来低了 1.3–58 倍）。M4 上：公布应答 31.8 ms，D1 7.0 ms，D2 0.86 ms 加每个约束 8.2 ms；每个调用都放得进一个区块，每块 3 个公布应答仍由区块长度决定。12 个 L1 场景在新权重下全部通过。未做：参考硬件上的基准、AIP-4 的参数值、第 3 步的简化。
- **工作量**：约 7–7.5 人周，在计划的 6–8 人周之内。
