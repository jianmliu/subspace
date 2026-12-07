# Implementation Plan and Proofs of Concept

| | |
|---|---|
| **Covers** | AIP-2 to AIP-7 (draft numbers); see the [series overview](./aip-series-overview.md) |
| **Author** | Jianming Liu |
| **Status** | Draft, 2026-12-06. PoC-1, its follow-ups, and the AIP-6 estimator check done; PoC-2 in progress; PoC-3 shadow mode and fork steps 1–2 done; PoC-4 steps 1–4 and two rounds of fork-choice simulation done; PoC-5 steps 1–4 and the Fiat–Shamir ingestion check done; PoC-6 consensus layer done |

## 1. Purpose

The proofs of concept (PoCs) **validate the designs and produce measurements for discussing the AIPs**. They are not production code. The AIPs will be posted for community discussion once PoC-1 and PoC-2 have produced data.

## 2. Principles

- **Ordered by risk.** Each PoC answers one question. The least certain question that is cheap to test comes first.
- **PoC order is not deployment order.** The PoCs test the riskiest designs first. The deployment order in the series overview (Section 6: AIP-2 first, then AIP-4, optionally with or followed by the capped AIP-5 MVP, which ships only after AIP-2, then AIP-3 with AIP-6, then AIP-7, then AIP-5 at full scale) is about how changes would ship.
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
| **PoC-2** | Does the full data segment lifecycle run on chain? Blob write, `Pending`, `Live` (by sudo in place of attestation), farmers plotting data slots, block verification, `Plotted` and `Recoverable` counting, owner release, hard expiry, refill | `pallet-subspace`, `sc-consensus-subspace` (liveness in block import), farmer | L1 | 6–8 person-weeks | in progress |
| **PoC-3** | Can drand challenges with Bitcoin anchors replace proof of time (AIP-2)? | `sc-proof-of-time`, `subspace-proof-of-time`, `sp-consensus-subspace`, `pallet-subspace` | first a shadow mode: nodes keep proof of time and compute beacon challenges in parallel, comparing timing and availability (2–3 person-weeks); then a fork that replaces it (8–12 person-weeks) | see left | **shadow mode done** (`aip-2-analysis/shadow/`): real-data results confirm `Δ` = 4 h and `S`, and led to anchor confirmations `k` = 3 and slots anchored at activation (AIP-2 Sections 1–3, 6); **fork designed** ([`aip-2-analysis/poc-3-fork-design.md`](./aip-2-analysis/poc-3-fork-design.md): 11–13.5 person-weeks once votes, domain bundles and the runtime header relay are counted), step 1 built (`crates/sp-beacon`, `crates/sp-bitcoin-anchor`: the anchor rule reproduces the shadow replay exactly; one BLS check 0.72 ms); step 2 built: drand client and gossip `crates/sc-beacon` (600 of 600 live rounds verified within 0.55 s; gossip reached all 6 test nodes from one relay) and Bitcoin follower `crates/sc-bitcoin-follower` (2,067 real mainnet headers and 10,337 anchors match; 30 minutes live on mainnet). Next: step 3, blocks on wall-clock slots, which edits the same consensus code as PoC-2 |
| **PoC-4** | AIP-7 sampling: the 16-cell group sample protocol, row custody by stratum with samples routed to custodians, publishing and looking up FK20 proof sets, and the pending-validity window | `subspace-networking`, fork choice | L2 | 4–6 person-weeks | **steps 1–4 and the step 5 network rules built** ([`aip-7-analysis/poc-4-design.md`](./aip-7-analysis/poc-4-design.md): 5–5.5 person-weeks; steps 1–4 can run alongside PoC-2); step 1 built (`crates/subspace-das`: FK20 7.88 s per record, batched check of a row's proofs 113 ms); step 2 built (`crates/sc-das`, 568-byte samples: 16- and 32-node test networks find every honest segment available and every withheld one unavailable, no false alarms); step 3 built (reconstructor, era handover, churn, selective custodians, 64 and 128 nodes; led to AIP-7's handover rule); step 3b fixed every false alarm (0 of 254 verdicts under heavy churn; 0 failed requests at 128 nodes with lookup addresses); step 4 built the automatic reconstruction trigger and re-sampling (all honest nodes healed 141–334 s after the `Live` block, or before it with an early start; adopted in AIP-7 Sections 3 and 5); the reconstructor registry, a re-sampling budget, a confirmed request trigger and eviction of departed peers (samplers find all reconstructors in 12–16 s, re-sampling load about halved, Sybil peers can no longer force a decode; adopted in AIP-7 Sections 3 and 5); fork-choice event simulation ([`aip-7-analysis/fork_choice`](./aip-7-analysis/fork_choice/): AIP-7 as first written split in up to 59% of runs, the re-admission and archiving guard in none of 312,000; a second, per-node round with three contested blocks showed the guard must be keyed to the fork point, then none of 52,800; a fourth round with several contested blocks and a searched adversary found no split with delays within 3 s, but slow honest nodes split off at `H` = 12 s, so `H` became 48 s; adopted in AIP-7 Sections 4 and 7); step 6 built registry admission by farmer-key signature, "started" and "recovered" notices and a first-round budget (with 40 fake reconstructors every honest node still found the real ones and healed in 561 s, none without admission; an inert reconstructor no longer doubles healing time, 481 → 208 s; the first-round budget comparison was inconclusive on one machine; adopted in AIP-7 except the first-round budget). Open: eligibility from the chain, the many-segment comparison on several machines, a stronger adaptive adversary, networks above 64 nodes (several machines), fork choice in the node (step 5, after PoC-2) |
| **PoC-5** | A minimal AIP-4 Data Domain: object registry, leases, retrieval challenges, publish challenges | a standalone pallet first, without the domains framework | L1 | 6–8 person-weeks | **steps 1–5 built** ([`aip-4-analysis/poc-5-design.md`](./aip-4-analysis/poc-5-design.md): 7–7.5 person-weeks); step 1 cryptography built (`crates/sp-data-domain`: a replica's opening 0.29 s per challenge, verification at most 10 ms natively); step 2 control plane built (`crates/pallet-data-domain`: `create` 51–67 µs from 10 to 2,000 operators and 20,000 objects); step 3 challenges on chain built (retrieval challenges with disputes, audits by volume, slashing, repair, publish challenges, exit migration; 19 tests); step 4 operator and client software built (`crates/data-domain-operator`, `crates/data-domain-client`: seven end-to-end scenarios with real cryptography; found a replacement bug in the pallet); follow-up: records checked by a Fiat–Shamir opening at ingestion and on reads, 11 ms instead of 306 ms per record (adopted in AIP-4); retrieval challenges on all-zero records fixed; step 5 on the test runtime (`crates/data-domain-l1`: all twelve L1 scenarios pass with signed extrinsics, fees and Wasm blocks; Wasm verification 9–55 ms per call, 4–8 times native, placeholder weights 14–24 times too low; three publish answers per block; adopted in AIP-4 Section 5a, Section 9 and Costs). Open: the cap on open publish challenges in the pallet, FRAME benchmarks |
| **PoC-6** | The Bitcoin side of AIP-5: stake output, slashing transaction, child-pays-for-parent, the Bitcoin-only statement (already measured) | Bitcoin signet and scripts; witness encryption mocked by an escrowed key | L0/L1 | 3–4 person-weeks | **consensus layer done** (`aip-5-analysis/btc_stake_poc/`: 12 checks with libbitcoinconsensus; AIP-5 Annex); mempool policy open (needs Bitcoin Core) |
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
| Plotting, existing benchmark | 0.264 s per record (0.258 s in an earlier run of the same benchmark, `aip-2-analysis/plotting`) |
| Reading one piece from a plot, existing benchmark | 1.36 s |
| Building a data segment from 128 commitments (every node) | 1.4 s per segment |
| Building it from bytes (writer) | 42 s per segment |
| Data-slot piece check | 0.86 ms; the live-set proof adds about 1.6 µs |
| Live set of 541,000 segments | built in 88 ms; proof 640 bytes, verified in 1.6 µs |
| Replacing 10%, 25%, 50%, 100% of a 200-record sector | 6.9, 16.1, 31.3, 62.2 s: **0.31 s per replaced record, the same as plotting with one table generator (0.307 s; the benchmark's 0.264 s uses more generators)**, plus about 0.5 s to extract and rewrite |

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
  - `Solution` carrying the data-slot witness: the version `v` and, for a version whose bitvector has been pruned, a live-set proof of about 560 bytes today (AIP-3 Section 7);
  - data-slot checks in block import and for votes;
  - farmer plotting with the `φ` split, per-slot versions, empty slots, and refills of dead slots;
  - `Plotted` and `Recoverable` counting with storage tickets, stage E1: tickets in blocks, the per-era ticket range, the replication floor, and per-segment counters (AIP-6 Section 5.4; see `aip-6-analysis/plotted_stats/` and `aip-6-analysis/tickets/`).
- **Environment:** building the full node and farmer needs more than the 4-vCPU cloud session. A Mac mini is available.
  - It is attached to the session as a Remote Control folder.
  - The first attempt failed: the computer listed its folders but did not offer them to cloud sessions. Updating the Claude desktop app, or keeping the folder outside hidden directories and `~/Library`, are the usual fixes.
  - The two machines differ in architecture, so measurements are compared only on the same machine.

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
- **Reward.** The first timestamp of an era pays the reward to the account named by the first Taproot output after the commitment in the Bitcoin transaction, as AIP-2 Section 6 specifies, so the proof submission cannot be front-run. A later replacement by a lower block pays nothing. The runtime pays from the treasury (a placeholder amount until governance sets the AI3 rate). Tests: the named recipient is paid, a Taproot output before the commitment is ignored, a replacement pays nothing, no Taproot output means no reward, and an unpayable reward is recorded as unpaid.
- **Pruning.** Only headers within 4,032 of the canonical tip are kept, with every branch at the pruned heights, at most 2,000 heights per submission. Stored headers carry their median-time and retarget context, so nothing older is needed. Tests: 100 headers relayed with 20 kept leave exactly the last 21 heights, branches at pruned heights are removed, a branch from a pruned header is refused, and a reorganization inside the kept window still works.
- **Not done:**
  - The relayer itself.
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
  - PoC 的顺序不等于部署顺序，部署顺序以总览第 6 节为准（先 AIP-2，再 AIP-4，受限的 AIP-5 MVP 可与 AIP-4 同时或在其后上线、但不早于 AIP-2，然后 AIP-3 + AIP-6、AIP-7，最后完整版 AIP-5）；
  - 主线优先，AIP-5 最后；
  - 分三级：库级、单节点开发链、多节点测试网；
  - 测量结果回填到 AIP 的成本表，并注明平台。
- **六个 PoC**：
  - PoC-1：AIP-3/6 核心（库级），已完成；
  - PoC-2：开发链上的数据段完整生命周期，进行中；
  - PoC-3：用 drand 加比特币锚点替换 PoT，先做影子模式，再做替换分支；**影子模式已完成**：真实数据验证了 Δ = 4 h 和 S 的取值，并据此在 AIP-2 中加入锚点确认数 k = 3、slot 从激活时刻起算；正式分支已完成代码级设计（`aip-2-analysis/poc-3-fork-design.md`，计入投票、domain bundle 和运行时区块头中继后约 11–13.5 人周），第 1 步（`sp-beacon` 和 `sp-bitcoin-anchor` 两个库）已实现：锚点规则与影子模式回放完全一致，单次验签 0.72 ms；第 2 步已实现：drand 客户端和信标 gossip（`sc-beacon`），比特币跟随器（`sc-bitcoin-follower`，2,067 个真实主网区块头和 10,337 个锚点全部一致，在主网实时跟随 30 分钟）；下一步第 3 步（墙钟 slot 出块），与 PoC-2 改同一处共识代码；
  - PoC-4：AIP-7 抽样；已完成详细设计（`aip-7-analysis/poc-4-design.md`，约 5–5.5 人周，前四步可与 PoC-2 并行）；第 1–4 步已实现（`subspace-das`、`sc-das`：16–64 节点的测试网中诚实数据全部判为可用、扣留全部被发现；重建者、换 era 交接、节点进出、选择性保管者，由此在 AIP-7 加入交接规则；第 3b 步消除了全部误报；第 4 步实现重建自动触发和重抽，所有诚实节点在 `Live` 区块后 141–334 秒、提前触发时在它之前恢复可用，已写入 AIP-7；之后实现重建者登记、重抽预算、触发确认和删除离开节点，抽样节点 12–16 秒内找到所有重建者，重抽负载约减半，女巫节点不再能逼出解码，已写入 AIP-7）；分叉选择事件模拟发现 AIP-7 原规则会分裂，加入重新接纳和归档保护后在 312,000 次中无一分裂，第二轮逐节点仿真发现归档保护须按分叉点判断，之后 52,800 次无一分裂；第四轮（多个争议区块、搜索出的攻击者、传播长尾）在时延 3 秒内无分裂，但 `H` = 12 秒时慢节点会被分出去，`H` 改为 48 秒，已写入 AIP-7；第 6 步实现登记准入（农民密钥签名）、"已开始"/"已恢复"通知和首轮抽样预算：40 个假重建者下诚实节点仍找到真重建者并在 561 秒治愈，无准入时一个也找不到；一个重建者不工作时治愈由 481 秒降到 208 秒；首轮预算对比在单机上无结论；已写入 AIP-7（首轮预算除外）；待解决：从链上取合格密钥、多机重测多段对比、更强的自适应攻击者、64 节点以上的网络（需多台机器）、节点内的分叉选择（第 5 步，在 PoC-2 之后）；
  - PoC-5：最小版 Data Domain；已完成详细设计（`aip-4-analysis/poc-5-design.md`，约 7–7.5 人周）；第 1–4 步已实现（密码学 `sp-data-domain`、链上控制面和挑战 `pallet-data-domain`、运营者和客户端软件，七个端到端场景用真实密码学跑通）；后续按 Fiat–Shamir 打开证明校验记录，每条 11 ms（原 306 ms），已写入 AIP-4；全零记录的检索挑战已修复；第 5 步已接入测试运行时，12 个 L1 场景用真实签名交易和 Wasm 出块全部通过，Wasm 校验每次 9–55 ms，占位权重低 14–24 倍，每块只能放 3 个公布应答；相应改动已写入 AIP-4（公布挑战数上限待在 pallet 中实现）；
  - PoC-6：AIP-5 的比特币侧，WE 用模拟；共识层已验证，mempool 策略待在 Bitcoin Core 上确认。
  - 另有一项估计量检验（已完成，只用数据）：用主网每 250 个区块抽一个的出块 solution 检验 AIP-6 绘图速率估计量。结论：原公式因时间平均少算约一半，改为按时间加权；窗口从起点那一段归档时算起，避免漏掉下一段归档前绘制的扇区；上线后空间净增长不能代表绘图量（矿工上下线）；三种测量一致，上线时每天约 1,000–1,800 万个扇区，2026 年底约 5,000–12,000 个。
  - 顺序：PoC-1 与 PoC-3 影子模式并行 → PoC-2（估计量检验已先完成）→ PoC-4 与 PoC-5 并行 → PoC-3 正式分支 → PoC-6。
- **PoC-1 结果**：
  - Q1–Q6 全部通过；
  - 记录替换每条 0.31 秒，与相同条件下的绘图相同（单个表生成器 0.307 秒）；数据槽验证 0.86 ms；54.1 万个段的活数据集合证明 640 字节；
  - 带来的设计修改都已写进 AIP：数据段使用独立的头链；取消强制刷新（原规则成本约为全网近期实际绘图量的 230 倍）；Plotted 只用 Live 之后填充的槽作证据；
  - PoC 代码的两处跟进已完成：数据槽的 PoS 种子同时绑定版本号和记录承诺（端到端测试确认，用原来按偏移推导的种子或其他版本的种子都无法通过验证），历史槽数量改为向下取整。
- **PoC-2**：在单节点开发链上跑通写入 → Pending → Live → 绘图 → 验证 → Plotted → Recoverable → 释放 → 硬过期 → 重填的全过程，并测量区块导入和投票验证的开销。需要用 Mac mini 编译整个节点，第一次接入没有成功，需要更新 Claude 桌面应用或调整文件夹位置后再试。
- **AIP 只在本仓库的 `aip/` 目录下编辑**，保持单一来源。
