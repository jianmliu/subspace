# Implementation Plan and Proofs of Concept

| | |
|---|---|
| **Covers** | AIP-2 to AIP-7 (draft numbers); see the [series overview](./aip-series-overview.md) |
| **Author** | Jianming Liu |
| **Status** | Draft, 2026-12-05. PoC-1, its follow-ups, and the AIP-6 estimator check done; PoC-2 next |

## 1. Purpose

The proofs of concept (PoCs) **validate the designs and produce measurements for discussing the AIPs**. They are not production code. The AIPs will be posted for community discussion once PoC-1 and PoC-2 have produced data.

## 2. Principles

- **Ordered by risk.** Each PoC answers one question. The least certain question that is cheap to test comes first.
- **PoC order is not deployment order.** The PoCs test the riskiest designs first. The deployment order in the series overview (Section 6: AIP-2 first, then AIP-4, then AIP-3 with AIP-6, then AIP-7, then AIP-5) is about how changes would ship.
- **The main line first, AIP-5 last.** This follows the overview: the main line does not depend on witness encryption, and AIP-5 is the series' only bet on it.
- **Three levels:**
  - **L0, library:** changes to existing crates, verified by unit tests and benchmarks; no node.
  - **L1, single-node development chain:** `subspace-node --dev` with one farmer.
  - **L2, multi-node test network:** only where network behaviour matters, such as sampling and reads.
- **Measurements go back into the AIPs.** Every PoC replaces estimates in the AIPs' cost tables with measurements, stating the platform.
- **Where the code lives.** PoC code is in this repository, in its own crate where possible, with changes to existing crates marked `PoC-n`.

## 3. The PoCs

| PoC | Question | Code | Level | Rough effort | Status |
|---|---|---|---|---|---|
| **PoC-1** | Are the cores of AIP-3 and AIP-6 sound? Data segments from commitments alone, the `φ` split, data-slot verification, record replacement, and live-set costs | `subspace-core-primitives`, `subspace-archiving`, `subspace-verification`, `subspace-farmer-components`; new crate `subspace-data-segments` | L0 | 3–4 person-weeks | **done** (Section 4) |
| **PoC-2** | Does the full data segment lifecycle run on chain? Blob write, `Pending`, `Live` (by sudo in place of attestation), farmers plotting data slots, block verification, `Plotted` counting, owner release, hard expiry, refill | `pallet-subspace`, `sc-consensus-subspace` (liveness in block import), farmer | L1 | 6–8 person-weeks | next |
| **PoC-3** | Can drand challenges with Bitcoin anchors replace proof of time (AIP-2)? | `sc-proof-of-time`, `subspace-proof-of-time`, `sp-consensus-subspace`, `pallet-subspace` | first a shadow mode: nodes keep proof of time and compute beacon challenges in parallel, comparing timing and availability (2–3 person-weeks); then a fork that replaces it (8–12 person-weeks) | see left | **shadow mode done** (`aip-2-analysis/shadow/`): real-data results confirm `Δ` = 4 h and `S`, and led to anchor confirmations `k` = 3 and slots anchored at activation (AIP-2 Sections 1–3, 6); fork started: **`pallet-bitcoin-timestamps` done** (Section 7), tested on real Bitcoin headers and Merkle proofs |
| **PoC-4** | AIP-7 sampling: the 16-cell group sample protocol, row custody by stratum with samples routed to custodians, publishing and looking up FK20 proof sets, and the pending-validity window | `subspace-networking`, fork choice | L2 | 4–6 person-weeks | planned |
| **PoC-5** | A minimal AIP-4 Data Domain: object registry, leases, retrieval challenges, publish challenges | a standalone pallet first, without the domains framework | L1 | 6–8 person-weeks | planned |
| **PoC-6** | The Bitcoin side of AIP-5: stake output, slashing transaction, child-pays-for-parent, the Bitcoin-only statement (already measured) | Bitcoin signet and scripts; witness encryption mocked by an escrowed key | L0/L1 | 3–4 person-weeks | planned |
| **Estimator check** | Does AIP-6's plotting-rate estimator (Section 6) track real plotting? Tested on mainnet's recorded block solutions | `aip/aip-6-analysis/solution_history/` (scripts reading an archive node; no node changes) | data only | 2–3 person-days | **done** (Section 6) |
| (optional) Tier-1 reads | Pay-per-piece delivery off chain | extending `subspace-gateway` | L2 | to be decided | — |

Effort estimates assume one engineer familiar with Substrate and Subspace. They are for ordering, not commitments.

**Sequence:**

```text
step 1   PoC-1 (library, AIP-3/6 core)          ∥  PoC-3 shadow mode (AIP-2)
step 2   PoC-2 (data segment lifecycle on a development chain)   [AIP-6 estimator check on mainnet data: done]
step 3   PoC-4 (sampling)                       ∥  PoC-5 (minimal Data Domain)
step 4   PoC-3 fork (replacing proof of time)
last     PoC-6 (AIP-5, Bitcoin side; WE mocked)
```

**Each PoC delivers:**
- code in this repository, with tests that include negative cases;
- a measurement report whose figures go into the cost tables of the AIPs concerned;
- a conclusion stating which designs must change.

## 4. PoC-1 results (done)

Code: crate `crates/subspace-data-segments` and module `crates/subspace-farmer-components/src/replacement.rs`. Platform: x86-64, Intel Xeon @ 2.30 GHz, 4 vCPU.

**Questions, all passed** (12 new tests including every planned negative case; the 35 existing tests of the touched crates still pass):

| # | Result |
|---|---|
| Q1 | A data segment built from its 128 source record commitments equals the one built from 124 MiB of bytes. Parity commitments derived homomorphically equal commitments to the parity records' bytes, so the segment is the consistent two-dimensional code that AIP-7 samples. |
| Q2 | Data segment headers form their own chain; `SegmentHeader` is unchanged. |
| Q3 | Recent-history interleaving keeps its 10% share within history slots. Data slots are uniform over the live list and over piece positions (χ² tests). |
| Q4 | Data-slot pieces verify; every planned negative case is rejected with its own error. |
| Q5 | After replacing the data slots of a plotted sector with data-segment pieces, every slot reads back correctly. Audit and proving produce solutions from both history and data slots that pass `verify_solution` and the slot's piece check. |
| Q6 | Live-set proofs verify, and fail when tampered with. |

**Measurements:**

| What | Result |
|---|---|
| Plotting, existing benchmark | 0.264 s per record |
| Reading one piece from a plot, existing benchmark | 1.36 s |
| Building a data segment from 128 commitments (every node) | 1.4 s per segment |
| Building it from bytes (writer) | 42 s per segment |
| Data-slot piece check | 0.86 ms; the live-set proof adds about 1 µs |
| Live set of 541,000 segments | built in 88 ms; proof 640 bytes, verified in 1.6 µs |
| Replacing 10%, 25%, 50%, 100% of a 200-record sector | 6.9, 16.1, 31.3, 62.2 s: **0.31 s per replaced record, the same as plotting**, plus about 0.5 s to extract and rewrite |

**Design changes it caused, now in the AIPs:**
1. **Data segments in their own header chain** (AIP-3 Section 1). This leaves every existing `SegmentHeader` user unchanged.
2. **No forced refresh** (AIP-3 Section 5).
   - Requiring every data slot to be refreshed within `L` versions would re-encode every data slot every `L + 1` versions. At `L` = 8 that is about 230 times the plotting the network realized at its recent low, and a whole-sector rewrite each time.
   - Slots now count while their segment counts; every version's root is kept; dead slots are refilled at the farmer's choice.
3. **AIP-6 evidence for `Plotted`** now uses only solutions from slots filled after a blob became `Live` (AIP-6 Section 5.4), so it does not depend on how fast farmers replot.

**Follow-ups for the PoC code** (done):
- Each data slot's proof-of-space seed is bound to its version and record commitment (`pos_seed_data`, AIP-3 Section 6). Replacement encodes with it, and reading and verification accept it through `read_piece_with_pos_seed` and `verify_solution_with_pos_seed`; the existing functions delegate with today's seed. The end-to-end test checks that a data-slot proof of space fails under the per-offset seed and under another version's seed.
- History slots are counted as `⌊φ · M⌋`, as AIP-3 specifies.

## 5. PoC-2 (next)

- **Goal:** run the data segment lifecycle end to end on a single-node development chain, and measure block import and vote verification with data slots.
- **Scope:**
  - blob extrinsics (AIP-6 Section 2), with `Live` set by sudo in place of attestation;
  - data segment status per blob, live-set versions as a copy-on-write sum tree with queued changes under `B_live`, the rate limiter, and the grace period in `pallet-subspace`, with the storage-write cost per block benchmarked (AIP-3 Section 4a);
  - `Solution` carrying the data-slot witness (about 660 bytes);
  - data-slot checks in block import and for votes;
  - farmer plotting with the `φ` split, per-slot versions, empty slots, and refills of dead slots;
  - `Plotted` and `Recoverable` counting with storage tickets, stage E1: tickets in blocks, the per-era ticket range, the replication floor, and per-segment counters (AIP-6 Section 5.4; see `aip-6-analysis/plotted_stats/` and `aip-6-analysis/tickets/`).
- **Environment:** building the full node and farmer needs more than the 4-vCPU cloud session. A Mac mini is available.
  - It is attached to the session as a Remote Control folder.
  - The first attempt failed: the computer listed its folders but did not offer them to cloud sessions. Updating the Claude desktop app, or keeping the folder outside hidden directories and `~/Library`, are the usual fixes.
  - The two machines differ in architecture, so measurements are compared only on the same machine.

### 5.1 `B_live` storage cost (measured)

The live-set sum tree of AIP-3 Section 4a is implemented in `pallet-subspace` (`live_sum_tree.rs`), with tests against a directly computed root and `select`. `tests_live_sum_tree.rs::live_sum_tree_cost` measures one block of `B_live` random leaf updates on a state holding the whole tree:

```bash
SKIP_WASM_BUILD=1 cargo test -p pallet-subspace --release live_sum_tree_cost -- --ignored --nocapture
```

The test reports storage reads and writes, hashes, overlay time, state-root time and commit time, and the weight under `ParityDbWeight` (8 µs per read, 50 µs per write), the database weight of `subspace-runtime`. Results are averaged over 20 blocks, on the 4-vCPU cloud session, native, with an in-memory trie. At 100× the index space is 86 million entries (337,000 leaves, 22,500 storage items):

| Leaf updates per block | Reads / writes | Hashes | Native time (apply + root + commit) | Weight (`ParityDbWeight`) | Share of normal dispatch (1.5 s) |
|---|---|---|---|---|---|
| 64 | 178 | 3,663 | 2.5 ms | 10 ms | 0.7% |
| 512 (`B_live`) | 1,022 | 23,396 | 15.9 ms (6.7 + 7.4 + 1.8) | 59 ms | 4.0% |
| 1,024 | 1,804 | 43,026 | 32.8 ms | 105 ms | 7.0% |
| 2,752 (10% cap, one-segment blobs) | 3,826 | 98,612 | 73.8 ms | 222 ms | 14.8% |

Today's index space (5,300 leaves) costs 1.1% of normal dispatch at 512 updates.

- **`B_live` = 512 is cheap.** It costs 4% of a block's normal dispatch by the runtime's own weight model. Natively it costs about a quarter of that.
- **The hard-expiry cap fits even in the worst case.** 2,752 updates a block, which honours `x` = 10% at 100× even if every change is a one-segment blob, costs 15% of normal dispatch. `B_live` can therefore be raised if expiry queues grow.
- **The weight model is conservative.** A plain overwrite of a 512-byte item costs 9.1 µs at 100× state (root plus commit) in memory, against the 50 µs `ParityDbWeight` charges.
- **PoC-2's earlier live set did not scale, and has been replaced.** It rebuilt the root over the whole live list at each version and kept the list in one storage item. That was 0.86 s natively at 5.5 million segments, so about 9 s at 55 million, and a single item of 423 MiB.
  - The live set is now the sum tree. The version commitment is the tree's root, and `live_v[i]` is the `i`-th live segment in increasing order.
  - A data-slot witness carries the leaf word and the sibling nodes, 32 + 40 bytes per level: 832 bytes at 100×.
  - Status changes are queued and applied in `on_initialize` under `B_live`. The PoC's root call `advance_live_set_version` stands for the era boundary: it applies what is still queued and seals the working tree.
  - Tree items are copied on write once per version, so every sealed version stays readable without copying the tree (next bullet but one).
  - `SubspaceApi::live_set_memberships(version, indexes)` returns each index's segment and proof by reading one path of the tree. The RPCs `subspace_liveSetMembership` and `subspace_liveSetMemberships` use it in one runtime call per request, at most 1,024 indexes, so they no longer fetch the whole list and are no longer unsafe. `subspace_liveSet` still returns the whole list and stays unsafe.
  - Rerun on this version, the cost is the same: 1,022 reads and writes per block at 512 updates, 59 ms of weight, 4% of normal dispatch.
- **Superseded items are now deleted.** Before this they were kept forever: about 0.6 MB a block at a saturated `B_live`.
  - Items are keyed by their position and their *birth*, the version they were written for. A node item also stores its entries' births.
  - Within a version, a changed item is overwritten in place, so the many updates between two seals leave nothing behind.
  - The first change to an item after a seal writes a new item. The old item is recorded as retired at the last version that holds it.
  - Equal subtrees at different positions are separate items, so no reference counts are needed: each item has one position and one lifetime.
  - Each block, `on_initialize` deletes up to 512 retired items of versions before the kept window: the active version and the one before it, plus every newer version.
  - Older versions keep their root and length, so slots filled at them stay valid (AIP-3 Section 5). Their memberships are no longer served, so a farmer keeps the proof of each slot from when it filled it.
  - Tests check that storage holds exactly the items of the kept versions and the working tree, both before and after pruning, and that the kept versions' proofs still verify.

| Block at 100× | Reads | Writes | Deletes | Weight | Share of normal dispatch |
|---|---|---|---|---|---|
| 512 updates, same version as the last block | 1,023 | 1,022 | 0 | 59 ms | 4.0% |
| 512 updates, first block after a seal | 1,022 | 2,041 | 0 | 110 ms | 7.3% |
| 2,742 updates, first block after a seal | 3,824 | 7,645 | 0 | 413 ms | 27.5% |
| Pruning 512 retired items | 513 | 1 | 1,023 | 55 ms | 3.7% |

- Each delete is charged as a write. The "after seal" rows seal before every block, so they are the worst case.
  - Over one version, the extra writes are at most one retirement per item of the tree. At 100× the tree has 22,473 items, about 1.1 s of weight per version, and pruning those items takes 44 blocks.
  - Right after a seal, `B_live` costs up to twice as much. A production runtime should either budget for that or apply fewer leaves in the first blocks of a version.
- **Not measured:**
  - Wasm execution, which slows hashing.
  - ParityDb itself.
  - A larger surrounding state.
  - The tree recomputes all 15 inner nodes of a changed item, so the hash count is about four times the minimum. It is still under 7 ms.

## 6. AIP-6 estimator check (done)

- **Question:** AIP-6 sets its write quota from a plotting rate it measures on chain. Does the estimate follow real plotting?
- **Data:** read from a mainnet archive node, from launch (2024-11) to 2026-12 ([`aip-6-analysis/solution_history`](./aip-6-analysis/solution_history/)):
  - the author's solution in every 250th block, 42,834 samples;
  - the archived segment count at every era boundary;
  - the space history.
- **Results:**

| # | Finding | Change to AIP-6 Section 6 |
|---|---|---|
| 1 | The drafted `f × S / days` read about half the rate. A sector plotted during the window can win only after it is plotted. Weighting each solution by its time since the window's start matched twice the drafted estimate (median ratio 1.00, 80% of windows within ±7%). | `R̂ = N / Σ τ_i / S_i` |
| 2 | Mainnet archives a segment only every 9–29 hours. A sector plotted before the next segment kept the starting `history_size` and was missed. At this sampling the fix shows no systematic shift (median 0.96), but it changes single windows by up to 2 times. | the window starts when segment `h0` was archived; count `history_size ≥ h0` |
| 3 | Net growth of space is no check on plotting after launch, because plots go online and offline. In one week of January 2026, space rose by 4 × 10^6 sectors a day while about 3 × 10^4 a day were plotted. | the space history is used only for the launch months |
| 4 | The estimator, an age profile of `history_size`, and the separate realized-rate analysis agree: about 1–1.8 × 10^7 sectors a day at launch, and 5,000–12,000 in late 2026. | figures in AIP-6 and the overview |

- **Limits:** this check sampled one block in 250, with no votes. Below about 6,000 sectors a day at today's space, a window reads 0. On chain every block and vote counts, for a standard error of about 5% at today's rate.
- **Left to PoC-2:** an exact check, on a development chain where plotting is known, of farmer lag and of sectors plotted with an older `history_size`.

## 7. PoC-3 fork: Bitcoin timestamps (`pallet-bitcoin-timestamps`)

The runtime side of AIP-2 Section 6, wired into `subspace-runtime` at pallet index 15.

- **Header relay.** Starting from a trusted checkpoint of at least 11 headers, anyone relays Bitcoin headers in an unsigned extrinsic. Each header is checked as a Bitcoin node checks it:
  - the link to its parent and its proof of work;
  - the retarget every 2,016 blocks, recomputed exactly as Bitcoin Core does, including the 4× clamp;
  - a timestamp above the median time past and at most 2 h ahead of the chain's clock;
  - version 4 or more on mainnet.
  
  The canonical chain is the one with the most work, and reorganizations rewrite it back to the common ancestor.
- **Era ends.** `frame_system` keeps only 250 block hashes, but a commitment arrives hours after its era. So the pallet records each era's last block (number, hash, time) and the latest archived segment header hash at the start of the next block. `pallet-subspace` now keeps that segment header hash.
- **Timestamps.** Anyone submits, unsigned, a Bitcoin transaction with the 72-byte commitment, its Merkle branch, and a Bitcoin block on the canonical chain with at least 6 confirmations.
  - The runtime checks the genesis prefix, the era's recorded end, and the segment header prefix.
  - It records whether the era is timely: the block's median time past is at most the era's end plus `S` = 6 h.
  - A proof in a lower Bitcoin block replaces a recorded one.
  - Transactions may carry witnesses. The txid is computed without them.
  - A transaction that is 64 bytes without witnesses is refused, because it could be an inner Merkle node.
- **Tested on real mainnet data** (`crates/pallet-bitcoin-timestamps/testdata/`, fetched by `fetch.py` from mempool.space and checked against the block hashes it reports):
  - 2,067 headers, heights 975,734 to 977,800. The checkpoint ends at the retarget height 975,744. The relay crosses the retarget at 977,760, where the bits change from `0x17021673` to `0x1701f0a3`, and recomputes them exactly.
  - Tampered headers are rejected: old bits at the retarget, a changed nonce, gaps, out-of-order headers, and timestamps too far ahead.
  - Merkle branches of four real transactions of block 977,780 (4,872 transactions) reach its Merkle root: the coinbase, a segwit transaction, an `OP_RETURN` transaction, and the last one. Through the pallet they pass every inclusion check and stop only at the missing AIP-2 commitment. A wrong index, a changed sibling, or a truncated transaction is refused.
  - No AIP-2 commitment is on mainnet yet, so the commitment path runs on regtest chains mined in the tests. Those tests cover recording, timely and untimely eras, replacement by a lower block, wrong genesis, era, hash and segment header, too few confirmations, a commitment on a branch that lost a reorganization, and the 64-byte case.
- **Not done:**
  - The relayer reward: an account named in an unsigned call can be front-run.
  - The relayer itself.
  - Header pruning: about 150 bytes per header, 8 MB a year.
  - Benchmarked weights.
  - Revisiting a timestamp whose Bitcoin block is later reorganized away.

## 8. When the AIPs go to the forum

After PoC-1 (done) and PoC-2 have produced data. The AIP drafts are edited in this repository's `aip/` directory only, so that there is one source.

---

## 中文摘要

**实施计划与 PoC**

- **目的**：PoC 用来验证设计、为 AIP 讨论提供实测数据，不是生产代码；等 PoC-1 和 PoC-2 拿到数据后，再把 AIP 发到论坛讨论。
- **原则**：
  - 按风险排序，每个 PoC 只回答一个问题；
  - PoC 的顺序不等于部署顺序，部署顺序以总览第 6 节为准；
  - 主线优先，AIP-5 最后；
  - 分三级：库级、单节点开发链、多节点测试网；
  - 测量结果回填到 AIP 的成本表，并注明平台。
- **六个 PoC**：
  - PoC-1：AIP-3/6 核心（库级），已完成；
  - PoC-2：开发链上的数据段完整生命周期，下一步；
  - PoC-3：用 drand 加比特币锚点替换 PoT，先做影子模式，再做替换分支；**影子模式已完成**：真实数据验证了 Δ = 4 h 和 S 的取值，并据此在 AIP-2 中加入锚点确认数 k = 3、slot 从激活时刻起算；替换分支已开始：**`pallet-bitcoin-timestamps` 已完成**（运行时内的比特币区块头中继与时间戳提交），用跨难度调整边界的真实区块头和真实 Merkle 证明测试；
  - PoC-4：AIP-7 抽样；
  - PoC-5：最小版 Data Domain；
  - PoC-6：AIP-5 的比特币侧，WE 用模拟。
  - 另有一项估计量检验（已完成，只用数据）：用主网每 250 个区块抽一个的出块 solution 检验 AIP-6 绘图速率估计量。结论：原公式因时间平均少算约一半，改为按时间加权；窗口从起点那一段归档时算起，避免漏掉下一段归档前绘制的扇区；上线后空间净增长不能代表绘图量（矿工上下线）；三种测量一致，上线时每天约 1,000–1,800 万个扇区，2026 年底约 5,000–12,000 个。
  - 顺序：PoC-1 与 PoC-3 影子模式并行 → PoC-2（估计量检验已先完成）→ PoC-4 与 PoC-5 并行 → PoC-3 正式分支 → PoC-6。
- **PoC-1 结果**：
  - Q1–Q6 全部通过；
  - 记录替换每条 0.31 秒，与绘图相同；数据槽验证 0.86 ms；54.1 万个段的活数据集合证明 640 字节；
  - 带来的设计修改都已写进 AIP：数据段使用独立的头链；取消强制刷新（原规则成本约为全网近期实际绘图量的 230 倍）；Plotted 只用 Live 之后填充的槽作证据；
  - PoC 代码的两处跟进已完成：数据槽的 PoS 种子同时绑定版本号和记录承诺（端到端测试确认，用原来按偏移推导的种子或其他版本的种子都无法通过验证），历史槽数量改为向下取整。
- **`B_live` 存储写成本（已实测，第 5.1 节）**：计数和树已在 `pallet-subspace` 实现并测试；100 倍规模下每块 512 次叶子更新约 1,000 次读写，按运行时自己的 `ParityDbWeight` 计约 59 ms，占普通交易预算 4%（原生内存测量 15.9 ms）；按 10% 上限、全是单段 blob 的最坏情况每块 2,752 次也只占 15%；PoC-2 现有的“每版本重建整表根、整表存一个存储项”在 5,500 万段时约 9 秒、单项 423 MiB，不可行。未测：wasm 执行、ParityDb 实盘、写时复制版本。
- **PoC-2**：在单节点开发链上跑通写入 → Pending → Live → 绘图 → 验证 → Plotted → 释放 → 硬过期 → 重填的全过程，并测量区块导入和投票验证的开销。需要用 Mac mini 编译整个节点，第一次接入没有成功，需要更新 Claude 桌面应用或调整文件夹位置后再试。
- **AIP 只在本仓库的 `aip/` 目录下编辑**，保持单一来源。
