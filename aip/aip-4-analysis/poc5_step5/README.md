# PoC-5 step 5: the Data Domain on the development chain (draft results)

Step 5 of the [PoC-5 design](../poc-5-design.md) (Sections 3, 7, 8.2, 10): `pallet-data-domain` in `subspace-test-runtime`, a `Chain` for the step-4 operators and clients on the farmerless development node, the L1 scenarios, and the measurements that need the real runtime (Wasm costs, extrinsic sizes, block fill, fees, 1 GiB ingestion, repair throughput).

```bash
cargo test --release -p data-domain-l1 --test l1 -- --test-threads 2          # 12 L1 scenarios
L1_STATS_DIR=aip/aip-4-analysis/poc5_step5/data \
  cargo test --release -p data-domain-l1 --test measure -- --ignored --nocapture --test-threads 1
```

Outputs: [`measure_output.txt`](./measure_output.txt) (Wasm costs, scale), [`measure_gib_output.txt`](./measure_gib_output.txt) (1 GiB), [`native_vs_wasm_output.txt`](./native_vs_wasm_output.txt) (paired native and Wasm run), and [`data/`](./data/): per extrinsic (`*_calls.csv`: block, call, length, Wasm apply time, pool validation time, declared weight, fee, error) and per block (`*_blocks.csv`: extrinsics, length, `System::BlockWeight`, build and import time) for every scenario and measurement.

**Machine.** 4-core 2.3 GHz Xeon (cloud), shared with two other agents' builds and tests. Load average 10–15 during the paired native/Wasm run, 25–30 during the scenarios and the 1 GiB run (logged in the outputs). All times are wall times under that load; the paired run is the one to compare.

## What was built

| Change | Where |
|---|---|
| `pallet-data-domain` at index 95 of `subspace-test-runtime`: one `Config` block (the L1 values of the pallet's mock: `r` = 3, eras of 100 blocks, `Δ_beacon` 2, `W_publish` = `T_answer` = `T_pub` = 10, `MaxStrikes` 2, exit delay 20; balances in AI3: `B_ch` 1, `C_ans` 0.1, `G_resp` 0.3, `d_pub` 0.05, minimum bond 1); `Randomness = Subspace`; `std` feature wired. `spec_version` unchanged. Builds native and Wasm | `test/subspace-test-runtime/{Cargo.toml,src/lib.rs}` (+44 lines) |
| New crate `data-domain-l1`: `DevChain`, the `Chain` of step 4 on a `MockConsensusNode` (the library `subspace-farmerless-dev-node` wraps); the L1 scenarios; the measurements | `crates/data-domain-l1/` |
| `sp-data-domain` builds for the runtime: `subspace-kzg` is `std`-only (not `no_std` at all), so the verifier now uses `[τ]_2` as a 96-byte constant `TAU_G2`; `subspace-kzg` is an optional `std` dependency; test `tau_g2_is_the_embedded_one` | `crates/sp-data-domain/` |
| Operator: a publish answer that is not included (block full) is retried in the next block instead of dropped | `crates/data-domain-operator/src/lib.rs` |

### `DevChain`

- **Node.** `MockConsensusNode` with the test chain spec, Ferdie as author, ParityDb in a temporary directory, the runtime in Wasm (wasmtime, compiled, pooling copy-on-write), blocks on demand, no farmer. Accounts are funded by transfers from Alice in block 1.
- **`submit`.** Signs the call as the test runtime's `UncheckedExtrinsic` (sr25519, all twelve transaction extensions, immortal, nonce from state), submits it to the node's transaction pool (validation in Wasm), then builds the pending block, on the best block, with every extrinsic submitted since and this one, using the node's block builder and the node's own digest and inherents. The call's dispatch result, fee and events are read from that block's state (`EventSegments`). An extrinsic that does not apply (for example, the block is full) is removed from the pool and reported as `ChainError::Transport`; one that fails dispatch is in the block and has paid its fee (unlike `MockChain`, where it is rolled back).
- **`advance`.** Imports exactly the pending block through the node's block import (same slot, parent and extrinsics; its hash is checked against the built one). Several calls therefore share a block, as in `MockChain`, and the step-4 scenarios keep their block arithmetic.
- **Reads.** `data_domain_client::frame` unchanged, run against the best state (prefixes `DataDomain`, `System`, `TransactionPayment`, `TransactionFees`) with the pending block's changes on top. `commitments` and `published_answer` are read from block bodies: the extrinsics of the pending block and then of the imported block, decoded and paired with their `ObjectCreated` / `PublishChallengeAnswered` events.
- **Measurements.** Per extrinsic: encoded length, wall time of the block builder's `apply_extrinsic` (the runtime in Wasm: extensions, fee, dispatch, events), pool validation time, declared weight, fee paid (`TransactionFeePaid`). Per block: length, `System::BlockWeight`, build and import time.

## Scenarios (design Section 8.2)

`crates/data-domain-l1/tests/l1.rs`, 12 tests, all pass in 144 s (two at a time, load about 30). Real cryptography on full 1 MiB records; records checked by Fiat–Shamir openings (AIP-4's mode), plus one ingestion test by recomputation.

| Scenario (8.2) | Test | Result at L1 |
|---|---|---|
| Happy path | `happy_path` | 2-record object `Live` on three operators with distinct owners and providers; verified read; 9 audits over blocks 8–300, all `Passed` (every replica audited in every full era); lease paid 0.0176 AI3; release refunds 0.0416 AI3 to the writer (balance checked net of the release fee); operators drop the data. The 1 GiB object is in the measurements below |
| (ingestion) | `ingest_receipts_and_live_{opening,recompute}` | `Live` 6 blocks after `create`; tampered upload rejected, unassigned operator refuses; commitment list read from the pending block body and again from the imported one |
| Lost data | `lost_data_slash_and_repair` | strikes 1 and 2 in two eras, slashed, dropped; spare assigned, repairs both records through publish challenges (survivors withhold reads), passes a repair challenge: three serving replicas 115 blocks after the deletion |
| Withheld reads | `withheld_reads_publish_challenges` | 1 MiB `publish_answer` included; the reader reads the record from the block body; reader's balance = before − `d_pub` − fees. Ignored publish challenge: replica slashed, reader gets `d_pub` back plus half the slash (balance exact net of fees) |
| Malicious challenger, abandoned challenge | `malicious_and_abandoned_challenges` | wrong `β`: D1 upheld, `ChallengerFault`; wrong key hash: D2 upheld, `ChallengerFault`; in both the challenger loses exactly `B_ch` = 1 AI3 and the replica owner gains `G_resp` = 0.3 AI3 (net of fees). No publication: `Abandoned`, the challenger loses 0.1 AI3. Honest: `Passed` |
| Mutable update | `mutable_update_and_release` | v2 `Live`, handle moves, v1 `Released` and dropped by its replicas; release of v2 refunds the unearned lease |
| Sealed `AtHeight` | `sealed_at_height` | before the height the owner and a third party both get `CannotReleaseYet`; at the height a third party releases and the refund goes to `refund_to` |
| Operator exit | `operator_exit` | migration, replacement `Live` before `OperatorWithdrawn`; bond returned (net of fees); 21 blocks |
| Slash breaks a cap | `slash_breaks_a_cap` | an operator with no free bond (it called `bond_less`) fails one audit: slashed 10%, cannot top up, dropped at its first strike; re-replicated on the spare; `cap = r · min reserved / margin ≥ value_at_risk` again; 51 blocks |
| Self-challenge | `self_challenge_rejected` | an operator sharing the replica's beneficial owner, and the replica's own owner, get `SelfChallenge` at commit; an independent account may commit |
| (corrupted read) | `read_rejects_corrupted_record` | rejected by opening, read completes from another replica |

Every Section 8.2 scenario runs at L1; nothing fell back to the step-4 runtime.

## Measurements

### Wasm cost of each call (design Section 7: "D1 and D2 ... in the Wasm runtime", "publish answer verification ... Wasm")

Wall time of `apply_extrinsic` in the node's Wasm executor, from the paired run ([`native_vs_wasm_output.txt`](./native_vs_wasm_output.txt), load about 13). It includes about 0.2 ms of per-extrinsic overhead (an empty `System::remark`: 0.15–0.23 ms median). Native: the same check in the pallet's mock runtime, in the same session.

| Call | Wasm | Native (pallet) | Wasm / native | Declared weight | Under heavier load (scenarios, load ≈ 30) |
|---|---|---|---|---|---|
| `challenge_dispute_value` (D1) | **8.3–9.6 ms** | 1.12–1.16 ms | ≈ 8 | 0.5 ms | 32 ms |
| `challenge_dispute_key` (D2), `ℓ` = 1 | **12.0–12.1 ms** | 1.63–1.65 ms | ≈ 7 | 0.8 ms | 36 ms |
| `challenge_dispute_key` (D2), `ℓ` = 4 | **44.6–46.4 ms** (≈ 11 ms per constraint) | — | | 3.2 ms | |
| `publish_answer` (1 MiB record) | **46–55 ms** (median 48 ms) | 12.0–12.1 ms | ≈ 4 | 2 ms | 153–167 ms |
| `challenge_publish`, `ℓ` = 1 / 4 (Merkle path, point derivation, subgroup checks) | 1.0–1.8 / 2.4–2.6 ms | | | 0.15 / 0.16 ms | |
| `create`, 1 record / 1,058 records (1 GiB) | 0.41–0.45 / 1.26 ms | | | 0.2 / 0.22 ms | |
| `register`, `receipt`, `claim`, `challenge_commit`, `challenge_answer`, `publish_open`, `release`, `migrate`, `withdraw` | 0.14–0.6 ms (0.0–0.4 ms above the remark) | | | 0.03–0.2 ms | |

Pool validation (`validate_transaction` in Wasm) of a 1 MiB `publish_answer`: 7–10 ms (it hashes the payload for the signature); other calls 0.2–0.7 ms.

- **Pairings in Wasm cost 7–8 times native**, the publish check about 4 times (its barycentric evaluation over 2^15 scalars dominates and suffers less than the pairings). blst compiles to Wasm without its assembly.
- **The pallet's placeholder weights are far too low**: by 14–18× for D1 and D2, 24× for `publish_answer`, about 7× for `challenge_publish`. The fees and the block's weight accounting follow the declared weights: the block with three publish answers recorded 9.0 ms of weight and took 158–170 ms to build and import.
- **No host function is needed for the PoC's volumes** with correct weights: in a 2 s block (1.5 s for normal extrinsics) about 150 D1, 120 D2 constraints or 30 publish answers fit by weight; publish answers are limited by length first (below). AIP-4 already plans pairing host functions in the domain executor and `sp-domains-fraud-proof` for fraud proofs; with them the costs would be the native ones.

### Extrinsic sizes and block fill

| Extrinsic | Encoded length |
|---|---|
| `publish_answer` (2^15 scalars, commitment, Merkle path, `y`, `π`) | 1,048,825–1,048,857 bytes |
| `create` | 248 bytes with 1 record; 50,987 bytes with 1,058 records (48 bytes per record) |
| `challenge_publish` | 381 (`ℓ` = 1, 1 record) to 797 bytes (`ℓ` = 4, 2 records) |
| others | 106–296 bytes |

The test runtime allows 3.75 MiB of normal extrinsics in a 5 MiB block, so **a block holds three publish answers** (3,146,571 bytes). In `wasm_costs` six publish challenges were opened in one block: three answers went into that block, the other three did not apply there (the block builder rejected them at the length limit) and went into the next block. Before this step the operator dropped an answer that was not included, and the replica would have been slashed after `T_pub`; it now retries.

### Fees (test runtime)

`WeightToFee` is 100,000 Shannon per unit of ref time and the byte fee is 1 Shannon (the test runtime's `TransactionFees`), so fees follow the declared weights: 0.000034 AI3 for a remark, 0.00004–0.00005 AI3 for most calls, 0.000083 (D1), 0.00011 (D2, `ℓ` = 1), 0.00035 (D2, `ℓ` = 4) and **0.00023 AI3 for a 1 MiB publish answer, of which the length is 10^-12 AI3**. With weights from the measured Wasm times a publish answer would cost about 0.005 AI3 of compute. The block-space price of 1 MiB comes from the storage fee (`TransactionByteFee`), which is dynamic on the real chain and 1 Shannon per byte in the test runtime, so `d_pub` ("the block-space cost of one piece", AIP-4 Section 9) cannot be read off this chain.

### Control plane at scale (design Section 7: "constant cost per object")

`create_at_scale`: 100 operators, objects created 20 per block. Median Wasm `create` time over the last 20: **365 µs at 10 objects, 331 at 100, 333 at 1,000, 383 at 2,000**, flat within noise ([`data/scale_create.csv`](./data/scale_create.csv)). State: an object (1 record, 3 replicas) is 309 bytes encoded, an operator 201 bytes, plus key overhead. The design's 10^4–10^6 objects were not reached at L1 (each object is an extrinsic here); step 2 measured native `create` flat up to 20,000 objects.

### 1 GiB object, three operators (design Section 7: time to `Live`, repair throughput)

`one_gib_live_and_migration` ([`measure_gib_output.txt`](./measure_gib_output.txt)), operators on disk, Fiat–Shamir openings, load about 27.

| Step | Measured |
|---|---|
| Writer: commitments and openings of 1,058 records, 2 threads | 487 s (921 ms per record per thread; 617 ms in `poc5_fs_ingest` at lower load) |
| `create` with 1,058 commitments | one 51 KB extrinsic, 1.26 ms in Wasm |
| Upload to three operators (one thread per replica, each record checked by its opening) | 26.1 s; opening check 22 ms per record (11 ms unloaded) |
| `create` to `Live` (receipts, three ingestion challenges) | **27.1 s, 6 blocks** |
| Migration to a fourth operator: 1,058 records fetched from serving replicas and checked | **12.5 s: 84 records/s (82 MiB/s)**; replacement `Live` (receipt, repair challenge) 13.5 s after the exit request, 7 blocks |

Time to `Live` is bound by the writer's preparation (two MSMs per record), as `poc5_fs_ingest` predicted, not by bandwidth or the chain: once records exist, the chain needs 6 blocks. Repair from survivors runs at the receiver's opening checks (in process, no network), about 80 MiB/s on a loaded machine.

## Comparison with the step 3 and 4 estimates

| Quantity | Estimate | Step 5 |
|---|---|---|
| D1 / D2 on chain | 1.2 / 1.6 ms native (step 3); "weights in Wasm with step 5" | 8–10 / 12 ms in Wasm (11 per constraint at `ℓ` = 4); ×7–8 |
| Publish answer | 12.6 ms native, 1 MiB (step 3) | 46–55 ms in Wasm; 3 per block by length |
| `create` per object | flat 51–67 µs native, 10–2,000 operators (step 2) | flat 330–380 µs Wasm per extrinsic, 100 operators, 10–2,000 objects |
| Opening check per record | 11 ms (`poc5_fs_ingest`) | 22 ms at load 27 |
| Time to `Live`, 1 GiB | bound by the writer, not by bandwidth (step 4, `poc5_fs_ingest`) | confirmed: 487 s of preparation on 2 threads, then 27 s and 6 blocks |
| Operator per challenge | 0.31 core-seconds | 0.32–0.34 s per answer in the scenarios |

## Deviations

- **Node and transport.** `DevChain` drives `MockConsensusNode` in process through the client's APIs (block builder, storage, block bodies, transaction pool) rather than JSON-RPC to the `subspace-farmerless-dev-node` binary; it is the same node code. Records travel over the in-process `LocalNetwork`, not HTTP (the design allows both for L1).
- **Block contents.** Blocks hold the submitted extrinsics in submission order (each also validated by the pool), not the pool's priority order, so that `submit` can return each call's events at once, as the `Chain` trait requires. The block is built once per submission and imported at `advance`; its hash is checked.
- **Weights are not FRAME benchmarks.** The pallet has no `benchmarking.rs` and the test runtime no benchmark API; weights are measured as the Wasm wall time of `apply_extrinsic` on the shared machine, minus a remark baseline, with the paired native run for comparison. 10^4–10^6 objects were not reached (2,000 at L1).
- **The 1 GiB happy path** is in `measure.rs` (ingestion, `Live`, migration); audits over eras, lease and release are tested on a 2-record object in `happy_path`.
- **Runtime values** are the L1 test values (short eras and windows), not AIP-4's (eras of 2,016 blocks, `T_pub` 100).
- **Step 3's "no_std verifier"** had not been built for Wasm: `subspace-kzg` has no `no_std` mode. Fixed by the `TAU_G2` constant.

## Proposed AIP-4 changes

Adopted in AIP-4 (Section 5a, Section 9 and Costs) on 2026-12-07. The cap on open publish challenges is not yet in the pallet.

1. **Costs, "On-chain verification"**: add the Wasm figures. Proposed wording: "in disputes 0.85 ms (D1) or 1.3 ms per constraint (D2) natively, about 9 ms and 11 ms per constraint in the Wasm runtime without host functions; a publish answer 10.3 ms natively, about 50 ms in Wasm, plus 1 MiB of block space (measured in PoC-5 step 5). Weights must be set from the Wasm figures unless the pairing host functions are registered."
2. **Section 5a, block space**: "A Data Domain block holds a bounded number of publish answers (three per block with 5 MiB blocks and 75% for normal extrinsics). A replica whose answer is not included retries in the next block; `T_pub` must leave room for the answers due in the same blocks, and the runtime limits the publish challenges open at once (proposed: `3 · T_pub / 2` per domain, further openings rejected until some resolve), so that an answer due cannot be crowded out." This needs a cap in the pallet (not in the PoC yet).
3. **Section 9, `d_pub`**: "at least the fee of a publish answer: 1 MiB at the storage fee plus its verification weight (about 50 ms of Wasm without host functions)", instead of only "the block-space cost of one piece".
4. **Costs, "Domain state"**: "about 310 bytes per object with three replicas, plus 48 bytes per record in the `create` body (51 KB for 1 GiB), not in state".

## Open issues

- Real weights: a `benchmarking.rs` for the pallet and benchmarks on reference hardware (this machine is shared; heavier load tripled the Wasm times).
- The cap on open publish challenges (proposal 2) and a test that floods publish challenges against one replica.
- HTTP transport and a `Chain` over JSON-RPC for out-of-process operators; operator state persistence; the "answer late" and "collude" fault modes (from step 4).
- Audit duty assignment by the runtime and penalties for skipped duties (step 3 simplification).
- Fees on the real chain: the dynamic storage fee for a 1 MiB answer.

---

## 中文摘要

**PoC-5 第 5 步：开发链上的数据域（结果草稿）**

- **做了什么**：把 `pallet-data-domain` 接入 `subspace-test-runtime`（索引 95，一个配置块，原生和 Wasm 都能编译）；新增 `data-domain-l1` crate，用 `MockConsensusNode`（无农民开发节点所用的同一套代码）实现第 4 步的 `Chain`：签名外部交易、进入交易池、在 Wasm 中执行、从区块状态读事件、从区块体读承诺列表和公布的记录，`advance` 时导入同一个区块并校验哈希。为了让运行时能编译，`sp-data-domain` 改用 96 字节的 `[τ]_2` 常量（`subspace-kzg` 不支持 `no_std`）；运营者在区块已满时会在下一块重试公布应答。
- **场景**：设计第 8.2 节的全部场景在 L1 上通过（12 个测试）：正常路径（每个 era 审计都通过、租金支付、释放退款）、数据丢失（两次罚没后剔除并修复）、拒绝读取（公布挑战上链或罚没）、恶意挑战者（D1/D2 成立，挑战者损失 1 AI3，副本获得 0.3 AI3）、放弃的挑战、可变对象更新、Sealed `AtHeight`、运营者退出、罚没破坏上限后重新复制、自我挑战被拒。
- **测量（共享 4 核，负载 10–30）**：Wasm 中 D1 约 9 ms、D2 每个约束约 11–12 ms、1 MiB 公布应答约 48 ms，分别是原生的约 8 倍、7 倍、4 倍；pallet 里的占位权重低估了 14–24 倍。一个区块最多放 3 个 1 MiB 公布应答。`create` 的 Wasm 开销在 10 到 2,000 个对象之间保持不变（约 0.35 ms）；每个对象约 309 字节状态。1 GiB 对象：写入者准备 487 秒（2 线程），之后 6 个块、27 秒进入 `Live`；迁移到新运营者 84 条记录/秒。
- **建议修改 AIP-4**：在成本中加入 Wasm 数字并要求按 Wasm 设定权重（或注册配对宿主函数）；第 5a 节说明每块公布应答的上限、重试以及对同时打开的公布挑战设上限；`d_pub` 至少覆盖一个公布应答的费用；补充每个对象的状态大小。
