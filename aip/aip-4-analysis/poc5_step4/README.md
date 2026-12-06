# PoC-5 step 4: storage operator and client software (draft results)

Step 4 of the [PoC-5 design](../poc-5-design.md) (Sections 3 and 6): the storage operator and the client (writer, reader, challenger), driven end to end in process against `pallet-data-domain` with the real `sp-data-domain` cryptography on full 1 MiB records.

```bash
cargo test --release -p data-domain-client --features mock-chain -p data-domain-operator
cargo run --release -p data-domain-operator --example measure      # RECORDS=16 CHALLENGES=10
```

Measurement output: [`measure_output.txt`](./measure_output.txt).

## What was built

Two new crates in `crates/` (members through the workspace's `crates/*` glob):

| Crate | Contents |
|---|---|
| [`data-domain-client`](../../../crates/data-domain-client) | the `Chain` and `Transport` abstractions shared with operators; plain types and their conversion to and from the pallet for any runtime; chunking and commitments; `Writer`, `Reader`, `Challenger`; `MockChain` (feature `mock-chain`) |
| [`data-domain-operator`](../../../crates/data-domain-operator) | `Operator` (ingestion, receipts, retrieval and publish challenges, disputes, repair fetch, repair challenges, audit duty, lease claims, exit), `RecordService`, record stores (memory, disk), fault modes; the end-to-end tests and the `measure` example |

### Interfaces

- **`Chain`** (`data-domain-client/src/chain.rs`). `submit(signer, Call) -> Result<Vec<Event>, ChainError>` signs, submits and waits for inclusion, returning the pallet events the call emitted; `events_since(cursor)` follows the event stream with a cursor each follower keeps; state reads (`object`, `operator`, `operator_of`, `challenge`, `open_challenge`, `publish_challenge`, `handle`, `beacon_at`, `free_balance`, `params`); and the two block-body reads, `commitments(object)` (the list posted in `create`/`update`, which the caller checks against the registry's Merkle root with `verified_commitments`) and `published_record(id)` (the scalars of a `publish_answer`). `Call`, `Event`, `ObjectInfo`, `OperatorInfo`, `ChallengeInfo`, `PublishChallengeInfo` and `Params` are plain types (accounts `AccountId32`, balances `u128`, block numbers `u64`); the pallet's `Config`-free types (`ObjectKind`, `ReplicaState`, `IndependenceProfile`, `ChallengeKind`, `Outcome`, `PublishAnswer`) are reused as they are. `frame.rs` converts calls, events and storage items for any `T: pallet_data_domain::Config` whose account type converts to and from `AccountId32`, so step 5 reuses it against the test runtime.
- **`MockChain`** (`mock_chain.rs`). The pallet in a `construct_runtime!` runtime (frame-system with `AccountId32`, balances, the pallet) inside `TestExternalities`. Every call is dispatched through the pallet as a signed call (transactional, with the pallet's errors and events). `advance()` seals a block with `frame_system`'s `finalize` and starts the next with `initialize`, so a block's hash, and therefore the challenge beacon, is the real header hash and is unknown until the block is sealed. The commitment list and published records are kept as block-body data. Configuration: the pallet's mock values (`r` = 3, eras of 100 blocks, `MaxStrikes` 2, `Δ_beacon` 2, `W_publish` = `T_answer` = `T_pub` = 10, exit delay 20), with ingestion challenges on.
- **`Transport`** (`transport.rs`). `put_record(endpoint, object, index, data) -> IngestReceipt` and `get_record(endpoint, object, index)`, the design's `PUT`/`GET /object/{id}/record/{i}`. The choice for step 4 is **`LocalNetwork`, in-process delivery by endpoint string** (the endpoint each operator registers on chain), with byte counters; data are copied per call. An HTTP transport is the same trait. An `IngestReceipt` is an sr25519 signature by the operator's owner key over `BLAKE3("autonomys-data-domain-ingest-receipt-v1" ‖ object ‖ index ‖ commitment)`; the writer checks the signer is the assigned operator's owner and the commitment is the record's.
- **Records** (`records.rs`). A payload is cut into records of 2^15 chunks of 31 bytes (1,015,808 bytes, the last zero-padded); chunk `i` becomes the scalar `0x00 ‖ chunk`; the commitment is `sp_data_domain::Record`'s (inverse FFT and a 2^15-point MSM). A test checks it equals `subspace-data-segments::builder::record_commitment` over `subspace_kzg::Scalar::from(&[u8; 31])` chunks, the archiver's path. `PreparedObject::new(payload, threads)` commits on several threads. `record_with_commitment` rebuilds a record's polynomial with a commitment already known from the chain, skipping the MSM, for openings and encapsulation.
- **`Writer`**: `create`, `update`, `upload` (one thread per assigned replica, every receipt checked), `poll` (commits an ingestion challenge for each replica of its `Pending` objects once its on-chain receipt appears, and publishes and resolves them), `release`.
- **`Reader`**: `read` (each record from the serving replicas in turn, verified by recomputing its commitment; rejections reported), `read_record_from`, `publish_open`, `published` (the record from the block body, verified), `publish_resolve`.
- **`Challenger`**: commit with a random salt and a fresh nonce, publication after the beacon block (derivations, `f(α)` and encapsulation from the record it holds, the commitment's Merkle path), resolution after the answer or publication deadline, outcomes from events. Modes: honest, wrong `β`, wrong key hash, no publication. A `RecordSource` supplies records (the writer's prepared object, an operator's store).
- **`Operator`**: `register`, `request_exit`, `poll`, `service()` (the `RecordService` to register with the transport), `stats()`, `faults` (refuse reads, corrupt reads, ignore retrieval challenges, ignore publish challenges, skip audits), `delete_object_data`. `poll` follows events and does, in order: ingestion receipts once all records are stored; repair fetch from serving replicas, verifying each record, with a publish challenge against a survivor when no survivor serves a record, and a receipt when complete; answers to retrieval challenges (D1 when a published `β_j` is not its value, otherwise decapsulation and the key, or D2 when the key does not match the key hash); publish answers; repair challenges against a replacement whose receipt appeared; audit duties; one `claim` per era for its `Live` objects; during exit, `migrate` for each of its replicas and `withdraw` once it holds none and the exit delay has passed; then its challenger's publications and resolutions. It drops an object's records on `ObjectReleased`, `ObjectCancelled`, its own `ReplicaDropped`, and when a replacement of its replica serves.
- **Audit duty** (`audit_duty`). For object `o` in era `e`, the serving replicas sorted by id audit the replica `1 + (H(e, o) mod (n − 1))` places after them (a permutation: each replica is audited once per object and era), at a block offset `H(e, o, auditor) mod (era/2)`; no duty when target and auditor share a beneficial owner. It is a pure function of public data, so anyone can check who should have audited whom; the pallet's per-GiB quota still bounds audits per replica per era.
- **Stores**: `MemStore`, and `DiskStore` (`dir/{object}/{index}.rec`, written to a temporary file and renamed).

## Scenarios

`crates/data-domain-operator/tests/e2e.rs`, 7 tests, 27 s in release on the shared machine. Every challenge, answer, dispute and publish check runs the real cryptography on full records.

| Test | What happens | Result |
|---|---|---|
| `ingest_receipts_and_live` | 4 operators on disk; a 2-record object; upload returns 6 signed receipts; a tampered record is rejected by an assigned operator and any record by an unassigned one; operators submit receipts; the writer's 3 ingestion challenges pass | `Live` 5 blocks after the upload; each replica holds 2 records on disk; a verified read returns the payload |
| `audits_slashing_and_repair` | one replica deletes its data; the two survivors refuse reads | it fails its audit in era 0 and in era 1 (strikes 1 and 2), is slashed 10% then fully, and is dropped; the spare is assigned; it opens two publish challenges, the survivors answer on chain, it takes both records from the block bodies, submits its receipt and passes a repair challenge from a survivor; 3 serving replicas after 147 blocks; honest audits pass |
| `publish_challenges_force_reads` | a replica refuses reads; another ignores publish challenges | the first publishes the record on chain (the reader's deposit pays it) and the reader gets the record from the block; the second is slashed after `T_pub` and the reader gets its deposit back with half the slash |
| `read_rejects_corrupted_record` | the first serving replica flips a byte in what it serves | `read_record_from` returns `Corrupt`; `read` rejects both of its records and completes from another replica |
| `operator_exit` | a replica requests exit | it migrates its replica; the spare fetches the record from a serving replica, receipts, passes a repair challenge; the exiting replica is removed, its data dropped, and its bond withdrawn after the exit delay, 21 blocks after the request |
| `malicious_challengers_are_disputed` | a permissionless challenger publishes a wrong `β`, a wrong key hash, nothing, and finally an honest challenge | D1 upheld (`ChallengerFault`), D2 upheld (`ChallengerFault`), `Abandoned`, `Passed` |
| `mutable_update_and_release` | version 2 of a Mutable object | `Live` on its own replicas; the handle moves; version 1 is released and every operator drops it; releasing version 2 refunds the unearned lease and operators drop it |

## Measurements

4-core 2.3 GHz Xeon (cloud), **shared with another agent's builds and tests: load average 10–11 during the runs**, so all-core figures are pessimistic and the one-core figures (`taskset -c 3`) are closer to the step-1 figures. `rust-kzg-blst` is built without its `parallel` feature, so each MSM uses one thread.

| Quantity | One core | All cores (shared) |
|---|---|---|
| Client: commitment per record (inverse FFT and 2^15-point MSM) | 315 ms (3.2 records/s, 3.1 MiB/s) | 345 ms on 1 thread; 4 threads: 4.2 records/s (4.1 MiB/s), a 1.45× speed-up under contention |
| Operator: verification of an ingested record (a fresh commitment) | ≈ 315 ms of CPU | 705 ms mean wall (3 operators verifying at once) |
| Upload of 16 records to 3 operators, one thread per replica | — | 12.3 s, 1.3 records/s per replica, bound by the operators' verification |
| Create to `Live` (receipts, 3 ingestion challenges) | 5 blocks | 5 blocks; 13.4 s wall for 16 records |
| **Operator per retrieval challenge**, `ℓ` = 1: record load, inverse FFT, opening at a fresh point, pairing, key | **313 ms** mean (304–351), of which decapsulation 301 ms | 317 ms mean (303–346), of which decapsulation 304 ms |
| Challenger per challenge: record load, inverse FFT, `f(α)`, encapsulation | 14 ms | 14 ms |
| Operator per publish answer: inverse FFT, Fiat–Shamir point, `f(z)`, opening | 317 ms | 326 ms |

The operator's per-challenge time is step 1's opening (291 ms there, 301 ms here with the pairing) plus about 12 ms to load the stored record and rebuild its polynomial by an inverse FFT.

### Findings

1. **Ingestion is CPU-bound, not bandwidth-bound, at about 3 records per second per core.** Every party that checks a record recomputes its commitment: the writer once, each of `r` operators once, and a reader once per record read. At 315 ms per record, 1 GiB (1,057 records) costs about 330 core-seconds per party; three operators with 4 cores each need about 83 s of verification, against 8.6 s to move 1 GiB at 1 Gbit/s. The design's "time to `Live` bound by bandwidth" (Section 7) does not hold with this check; step 5's 1 GiB measurement should report it. Cheaper checks exist: the writer could send, with each record, an opening at the Fiat–Shamir point `z = H(com ‖ data)` (the publish check, 10 ms to verify), moving one MSM per record to the writer instead of one per verifier.
2. **Verified reads cost the same 315 ms per record to the reader** (4 MiB/s on 4 cores). The same Fiat–Shamir opening, computed by the replica and sent with the record, would make reads cheap to verify and costly to serve (one MSM per record served), which is the right side for a paid read but makes serving reads as expensive as answering a challenge.
3. **A replica's challenge cost is as step 1 measured** (about 0.31 core-seconds with `ℓ` = 1), so the by-volume audit schedule stands.
4. **Repair through publish challenges works** when every survivor withholds reads: two publish answers, read from block bodies, gave the replacement both records within one block.
5. **Pallet bug found and fixed** (below): a dropped replica could be drawn as its own replacement.

## Changes to step 3

- **`pallet-data-domain`: a replica dropped for failing is no longer drawn as its own replacement.** `slash_replica` removed the failing replica and then called `assign_replacement`, which drew among operators independent of the remaining replicas, so the dropped operator (still bonded, now independent of everyone) was eligible. In the end-to-end test it was drawn: the operator that had deleted the data was reassigned the object. `assign_replacement` now takes an excluded operator, passed by `slash_replica`; the draw treats it as a fixed member, so the replacement must also be independent of it (no shared beneficial owner or provider). Migration passes none. New test `dropped_replica_is_not_its_own_replacement` (3 operators: repair now waits with `RepairPending`); it fails without the fix. All 19 earlier pallet tests pass unchanged.
- `sp-data-domain`: unchanged.

## Deviations from the design

- **Chain**: `MockChain`, the pallet in an in-memory runtime, not the farmerless development node (step 5). Not modelled: signature checks (the origin is the signer's account), fees and weights, block length (a 1 MiB publish answer is not checked against the block limit), the transaction pool (a call is included at once in the current block).
- **Transport**: in process (`LocalNetwork`), not HTTP.
- **Audit duty** is chosen by the operator software (`audit_duty`), not assigned by the runtime from the beacon, and the pallet still does not penalize a skipped duty (step 3's simplification). Objects are not drawn by size: an operator audits one peer per object it serves per era, and the pallet's per-GiB quota rejects audits beyond it.
- **On-chain receipts** are the `receipt` call by the operator's owner; the signed off-chain `IngestReceipt` is an addition for the writer.
- **Repair challenges** are committed by any serving replica that sees the replacement's receipt; the first commit wins and the others see `ChallengeOpen`.

## Not done

- HTTP transport and a `Chain` over the node's RPC; operators and clients on the farmerless dev node (step 5). `frame.rs` already converts for any runtime.
- Persistence of operator state other than records (event cursor, held objects): a restarted operator does not resume.
- Fault modes "answer late" and "collude" (an ignored challenge stands in for a late one).
- Writer retries: a failed ingestion challenge, or a replica that never receipts, is not re-challenged or reassigned (the pallet only cancels after the ingestion window).
- The 1 GiB object and repair-throughput measurements (Section 7), the Sealed `AtHeight` and self-challenge scenarios at the client level (covered by pallet tests), and operator price or profitability logic.

## What step 5 must do

1. Add `pallet-data-domain` to `subspace-test-runtime` and implement `Chain` against the farmerless development node (submit signed extrinsics, read storage and events, read `create`/`publish_answer` bodies from blocks), reusing `frame.rs`.
2. Run the step-4 scenarios there, with an HTTP transport (or keep `LocalNetwork` in process, as the design allows for L1).
3. Measure Wasm weights of D1, D2 and the publish answer, and check a 1 MiB publish answer against the block length.
4. Measure time to `Live` for 1 GiB on three operators and repair throughput, taking finding 1 into account.

---

## 中文摘要

**PoC-5 第 4 步：存储运营者与客户端软件（结果草稿）**

- **做了什么**：新增两个 crate。`data-domain-client`：链抽象 `Chain`（提交签名调用、读取 pallet 状态和事件、从区块体读取承诺列表和公布的记录）、传输抽象 `Transport`（进程内 `LocalNetwork`，按链上登记的 endpoint 投递）、按归档器方式切分记录并计算承诺（与 `subspace-data-segments` 的结果一致，有测试）、写入者、读取者、挑战者，以及把 pallet 放进内存运行时的 `MockChain`。`data-domain-operator`：运营者软件，负责接收数据并核对承诺、返回签名回执、提交链上回执、应答取回挑战（必要时发起 D1/D2 争议）、应答公布挑战、修复时从幸存副本取数（幸存者拒绝时发起公布挑战并从区块里读出记录）、对替补发起修复挑战、按纯函数计算的审计职责做审计、每个 era 领取租金、退出时迁移副本并在延迟后取回质押。
- **场景（7 个端到端测试，全部用真实密码学）**：创建 → 上传 → 签名回执 → 链上回执 → 入库挑战 → Live；删除数据的运营者两次审计失败，被罚没、剔除，替补通过公布挑战修复后通过修复挑战；拒绝读取的副本被迫上链公布，忽略公布挑战的副本被罚没；读取时拒绝被篡改的记录；运营者退出并取回质押；恶意挑战者被 D1/D2 判错或放弃；可变对象更新与释放退款。
- **测量（4 核，与另一个代理共用 CPU，负载约 10）**：运营者每次挑战约 0.31 核秒（与第 1 步一致）；客户端每条记录承诺约 315 ms，单核约 3.2 条/秒，4 线程在竞争下约 4.2 条/秒；公布应答约 0.32 秒。
- **发现**：入库受 CPU 限制而不是带宽：写入者、每个运营者和读取者都要为每条记录重算一次承诺，1 GiB 每方约 330 核秒；可改为随记录附带 Fiat–Shamir 点上的打开证明（验证约 10 ms）。
- **修复的 bug**：被剔除的副本可能被抽中作为自己的替补；现已排除，并新增回归测试，原有 19 个测试不变通过。
- **未做**：HTTP 传输与基于节点 RPC 的 `Chain`、运营者状态持久化、“迟到”和“串谋”故障模式、1 GiB 与修复吞吐测量，这些留给第 5 步。
