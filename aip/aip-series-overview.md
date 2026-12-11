# AIP Series Overview: Storage with CRUD on Verifiable History

| | |
|---|---|
| **Covers** | AIP-1 to AIP-10 (draft numbers), and the scheme `aigg:staking:we-slash-btc:v1` |
| **Author** | Jianming Liu |
| **Status** | Draft |
| **Updated** | 2026-12-08 |

## 1. What the series does

The series extends Autonomys in one direction: **storage that can be written, released, and scaled, on a history that outsiders can verify succinctly.**

It is built so that every step is useful on its own. None of the main line depends on witness encryption (WE).

## 2. The role of witness encryption

- **WE is a tool here, not a primitive.** Defining WE as a base primitive of Autonomys would bet the design on WE becoming practical and widely used. The series does not make that bet.
- **Where WE is used, it is a concrete, practical scheme or an isolated bet:**
  - AIP-4's retrieval challenges use KZG witness encryption (Fleischhacker, Hall-Andersen and Simkin), a pairing-based scheme that is practical today. It could be replaced by ordinary challenge and response without changing the rest.
  - AIP-5 depends on general-purpose WE. It is the series' only bet on WE. Its fallback is BitVM-style verification, and nothing else in the series depends on it.
- **The main line keeps an option on WE without betting on it.** WE applications would need three things: succinctly verifiable history (AIP-2), storage for large ciphertexts that can be released when their condition is met (AIP-3), and scalable ingestion (AIP-6, AIP-7). The main line provides all three for its own reasons. If WE succeeds, independent applications can use them. If it does not, nothing is wasted.
- **A WE Bitcoin bridge is an independent application,** not an AIP of this series. It would use the main line's capabilities. AIP-5 can optionally use such a bridge to confiscate slashed BTC into insurance; by default it burns the stake and needs no bridge.

## 3. Principle: where stake may be used

| Layer | Security from | AIPs |
|---|---|---|
| Consensus and data | storage (PoAS), Bitcoin, and drand only; no stake and no slashing | AIP-2, AIP-3, AIP-6, AIP-7, AIP-8, AIP-9, AIP-10 |
| Services | slashable stake, AI3 or BTC, with the value it secures capped by the stake | AIP-4, AIP-5 |

A service secured by stake may serve the data layer only where its failure is bounded and detectable by the data layer itself. AIP-4's attestation for AIP-6 stage 1 is such a case: withholding is caught by the `Plotted` and `Recoverable` tests and by demotion. It is retired when AIP-7 ships.

For AIP-2, "drand and Bitcoin" means more than their honesty:
- **drand's liveness as well as its threshold's honesty.** During a drand outage the chain halts, as Filecoin does, and resumes with catch-up authoring as soon as drand does. Beacon changes follow a slot-keyed beacon schedule; an emergency change ships as a client release, and there is no automatic fallback. No League of Entropy mainnet halt has been recorded since 2020 ([`drand_outages.md`](./aip-2-analysis/drand_outages.md)).
- **Following valid Bitcoin, not just the most work.** Producers and full nodes follow Bitcoin through a validating Bitcoin node (a pruned one suffices). Consensus cannot observe this, so it is a client rule with an explicit opt-out. A contentious Bitcoin consensus split is detected, authoring halts before it can reach anchors, and governance chooses a branch by recording a Bitcoin checkpoint. Light clients may follow headers only and accept that risk.

## 4. The AIPs

### 4.1 Main line (no dependence on WE)

| AIP | Title | Requires | Useful on its own because |
|---|---|---|---|
| 2 | Beacon challenges: replacing proof of time with drand and Bitcoin timestamps | — | removes AES proof of time, which nodes must re-execute and light clients and SNARKs cannot verify; removes the hardware-parity assumption; a block's beacon costs one BLS check (0.72 ms measured) |
| 3 | Retention predicates: deletion conditions fixed at write time | — | data with an end of life no longer occupies the network's limited capacity forever; capacity is recycled |
| 6 | Blob ingestion and data availability for data segments | 3 (stage 1 also 4) | data enters without passing through blocks; withheld data is detected and demoted |
| 7 | Data availability sampling for data segments | 6 | availability without stake, at a fixed cost per segment per node, with custody spread over all nodes |
| 4 | Data Domain: stake-secured off-chain storage with CRUD | — | fast, cheap storage for large data before it needs PoAS; AIP-6's stage-1 availability |

### 4.2 The bet on WE

| AIP | Title | Requires |
|---|---|---|
| 5 | Native BTC stake for Data Domain operators, slashed by witness encryption | 3, 4, 6 (`Recoverable`), and verifiable WE; 2 only for the Autonomys slashing path; optionally an independent WE bridge |

The general scheme behind AIP-5, `aigg:staking:we-slash-btc:v1`, also defines a Bitcoin-only slashing path. With that path and the default burn, AIP-5 depends on Bitcoin and the WE scheme alone, and a capped early MVP can run on AIP-4 without AIP-3. It ships with or after AIP-4, but not before AIP-2, while cross-field verifiable WE is developed jointly with external cryptography teams.

### 4.3 Post-quantum (across the series)

| AIP | Title | Requires | Useful on its own because |
|---|---|---|---|
| 8 | Hash commitments to archived history, ahead of quantum attacks | — | history committed today stays verifiable after elliptic curves break; KZG-based PoAS can later switch to Merkle proofs without re-archiving or re-plotting |
| 9 | Post-quantum backup keys for accounts and farmers, registered ahead of need | — (pairs with 8) | gives every account and farmer a way to keep control after sr25519 breaks, which can only be set up while it is still sound |
| 10 | Merkle proofs of archival storage, switched ahead of quantum attacks | 8 | PoAS for history no longer rests on elliptic curves; Merkle proofs are larger (832 bytes) but verify about 500 times faster; plots unchanged |

AIP-8 and AIP-9 are cheap now and impossible to do well after a break; AIP-10 builds on AIP-8 and removes elliptic curves from PoAS before anyone can break them. The analysis, including what breaks and the reference to the Bitcoin cryptography-upgrade design, is in [`pq-analysis`](./pq-analysis/README.md).

### 4.4 Outside the series

- **AIP-1, stake-weighted vote rewards.** It addresses the distribution of voting rewards, a separate incentive question. It is a revision reply to an existing forum proposal, and it neither depends on nor supports the main line.
- **A WE Bitcoin bridge.** An independent application (Section 2).

## 5. Dependencies

```text
AIP-2 ─────────────────────────────────────────────┐ (Autonomys slashing path only)
                                                   ▼
AIP-3 ──► AIP-6 (stage 1) ──► AIP-7             AIP-5 ◄── verifiable WE
            ▲         │ (Recoverable)              ▲
AIP-4 ──────┘         └────────────────────────────┤
  └────────────────────────────────────────────────┘
```

There are no cycles. AIP-2 and AIP-3 require no other AIP. AIP-5 also requires AIP-3 directly, because its ciphertexts are stored in AIP-3 data segments; the diagram shows this edge only through AIP-6. The capped AIP-5 MVP does not need AIP-3, and it ships after AIP-2 (Section 6). AIP-8, AIP-9 and AIP-10 are not drawn: AIP-8 and AIP-9 require no other AIP, and AIP-10 requires only AIP-8. AIP-8 covers history, AIP-9 keys and AIP-10 proofs of storage, against the same quantum threat. Hash roots for AIP-3 and AIP-6 data segments are one of AIP-8's open questions.

## 6. Deployment order

1. **AIP-2**, replacing proof of time, executed first as a standalone consensus hard fork decoupled from the storage changes below. A runtime upgrade fixes, well in advance, the last proof-of-time block `N` and the activation time `t_fork`; wall-clock slots continue from `s_fork = slot(N) + 1`, so slot numbers stay continuous. Existing plots stay valid, and timekeepers retire.
2. **AIP-4**, the Data Domain (no consensus hard fork), optionally accompanied, or followed, by a bounded **AIP-5** MVP, which ships only after AIP-2, on the Bitcoin-only slashing path (Annex A of `aigg:staking:we-slash-btc:v1`) and the default `Burn` disposition alongside joint R&D on verifiable WE.
3. **AIP-3** with **AIP-6** stage 1: retention predicates, data segments, and blobs confirmed by Data Domain attestation.
4. **AIP-7**, sampling, after which stage-1 attestation can be retired.
5. **AIP-5** at full scale (ciphertexts in `Recoverable` AIP-3 data segments, and the Autonomys slashing path on AIP-2), once verifiable WE is ready.

**AIP-8** is independent of this order. Nodes and the runtime are upgraded before its activation; segments archived after it carry hash roots, and the roots of earlier history are recomputed by several parties and recorded by a second upgrade. The earlier it activates, the less history needs that recomputation (about 84 core-seconds per segment per party, about 35 core-hours for today's 1,500 segments). Its timing relative to the other upgrades is open (AIP-8, open question 2).

**AIP-9** is independent of this order too: one runtime upgrade for registrations, the tripwire and emergency mode, and client support for post-quantum block, vote and reward signatures. A backup protects only if it was registered before a break, and AIP-9 asks wallets to register one by default.

## 7. What limits scaling, and what is not yet covered

- **Plotting throughput** bounds how fast data can be written. Writing needs re-encoding. The realized rate has ranged from about 1–1.8 × 10^7 sectors a day while the network grew to 562.5 PiB (November 2024 to February 2025; measured in late 2024 from solutions' `history_size`) to 6,000–14,000 a day at 5–7 PiB (December 2026). AIP-6's quota therefore follows the plotting rate measured on chain: about 0.1 TiB a day today, about 130 TiB a day at the rate of late 2024 (the fastest 30 days after launch).
- **Capacity** is bounded by the data share of sectors and the replication target: about 64 TiB at `φ` = 0.5 and replication 25 (AIP-3) at today's space, and about 5.5 PiB at the peak space of 562.5 PiB. It grows only with the network's space.
- **Reads are paid by readers, not by consensus.** A third party cannot verify that data was served, so serving cannot be rewarded at the consensus level. Readers pay per piece off chain; the recovery bounty guarantees reads of PoAS data; AIP-4's publish challenges guarantee reads from Data Domain replicas. Caches stay at 1%, so cold reads are served from plots at about 300 CPU core-hours per TiB, and their price reflects it. The off-chain service protocol is not yet specified (research proposal Section 7.5).

## 8. Implementation status

Proofs of concept (PoCs) validate the designs and replace estimates in the AIPs with measurements. They are not production code. The [implementation plan](./implementation-plan.md) is the detailed source; as of 2026-12-08:

| PoC | AIP | Status |
|---|---|---|
| PoC-1, data segment core | 3, 6 | **done** (library level; the design changes it caused are in the AIPs) |
| AIP-6 estimator check | 6 | **done** (on mainnet solutions) |
| PoC-2, data segment lifecycle on a development chain | 3, 6 | **done**: the lifecycle, storage tickets and `Recoverable` run end to end on a development chain; runtime work is benchmarked in wasm and bounded by a shared per-block budget (worst case 665 ms of 2 s); the design changes are in AIP-3 Section 4a and AIP-6 Sections 5.4, 5.7, 6 and 8 |
| PoC-3, beacon challenges | 2 | **shadow mode done** on real drand, Bitcoin and mainnet data; **fork designed** ([`poc-3-fork-design.md`](./aip-2-analysis/poc-3-fork-design.md), 11–13.5 person-weeks); steps 1–2 built (`sp-beacon`, `sp-bitcoin-anchor`, the drand client and gossip `sc-beacon`, the Bitcoin follower `sc-bitcoin-follower`); the runtime side of Bitcoin timestamps built (`pallet-bitcoin-timestamps`: header relay, timestamps and rewards, tested on real mainnet headers, benchmarked). and the relayer (`aip2-relayer`: relays headers, posts each era's commitment and proves it, tested with Bitcoin Core in regtest). Not done: step 3, blocks on wall-clock slots |
| PoC-4, sampling | 7 | **steps 1–6 built** ([`poc-4-design.md`](./aip-7-analysis/poc-4-design.md)): FK20 proofs, sampling, reconstruction and its automatic trigger, the reconstructor registry with signed admission, on test networks of 16–128 nodes; fork choice simulated in four rounds, which changed AIP-7's rules, then built into the node behind a flag (pending blocks, re-admission, the archiving guard), with availability still a stand-in. Not done: wiring `sc-das` into the node in place of that stand-in, eligibility from the chain, networks above 64 nodes on several machines, a stronger adaptive adversary |
| PoC-5, minimal Data Domain | 4 | **done** ([`poc-5-design.md`](./aip-4-analysis/poc-5-design.md)): cryptography, the pallet with retrieval and publish challenges, operator and client software, the twelve L1 scenarios on the test runtime, and FRAME benchmarks of all 21 calls ([`poc5_weights`](./aip-4-analysis/poc5_weights/)). Not done: benchmarks on reference hardware, two simplifications of the challenges (audit assignment by the beacon, penalties for skipped audits) |
| PoC-7, post-quantum | 8, 9 | **AIP-8 Sections 1–3 built and tested on a development chain**, then **paused** ([`pq-analysis`](./pq-analysis/README.md)): the hash trees, `SegmentHeader::V1` and mid-chain activation (V1 roots equal roots recomputed from KZG-checked pieces; re-archiving from genesis reproduces every header), and the recomputation tool `history-roots` (two independent runs agree; about 40 s per segment on 4 cores). Specified, not built: keeping and serving record-root lists and their request protocol, the two activation rules found on the development chain, the KZG tripwire. AIP-9 designed, nothing built; signature sizes in emergency mode are taken from the Bitcoin design, not measured |
| PoC-6, Bitcoin side of AIP-5 | 5 | **consensus layer done** ([`btc_stake_poc`](./aip-5-analysis/btc_stake_poc/): stake output, slashing transaction, CPFP child and timelock path checked with libbitcoinconsensus, witness encryption mocked); mempool policy on a Bitcoin node still open |

The AIPs go to the forum once PoC-1 and PoC-2 have produced data; both now have.

## 9. Relation to the research proposal

The research proposal (*AI3 WE storage chain*) starts from WE and asks what Autonomys would need to serve it. The AIP series is its practical result. It keeps the parts that stand on their own, and isolates the one part that depends on WE as AIP-5. The proposal's framing does not imply that the series bets on WE.

---

## 中文摘要

**AIP 系列总览：在可验证历史上实现可写、可删、可扩容的存储**

- **方向**：整个系列只做一件事——在外部可以简洁验证的历史上，提供可写入、可释放、可扩容的存储。每一步本身都有用，主线不依赖 WE。
- **WE 的定位**：
  - 在这里 WE 是工具，不是原语；把 WE 定义成原语就等于押注 WE，本系列不做这个押注；
  - AIP-4 用的 KZG-WE 是今天已经实用的配对方案，也可以换成普通的挑战应答；
  - AIP-5 依赖通用 WE，是整个系列中唯一的押注项，后备是 BitVM 类验证，其他 AIP 都不依赖它；
  - 主线顺带提供了 WE 应用需要的三样东西（可验证历史、可按条件释放的大密文存储、可扩展的写入），WE 成功了独立应用可以直接用，不成功也不浪费；
  - WE 比特币桥是独立应用，不属于本系列；AIP-5 默认销毁罚没的 BTC，只有存在这样的桥时才可选择没收进保险。
- **质押使用原则**：共识层和数据层只依赖存储、比特币和 drand，不用质押（AIP-2、3、6、7、8、9、10）；服务层可以用 AI3 或 BTC 质押，但担保的价值以质押为上限（AIP-4、5）。服务层为数据层提供服务时，失败必须能被数据层自己发现并限定损失，例如 AIP-6 一期的可用性证明由 Recoverable 和降级兜底，AIP-7 上线后退役。对 AIP-2 而言，依赖 drand 和比特币不只是依赖其诚实：
  - 还依赖 drand 持续出值：停摆期间链停止出块，恢复后按顺序补出过去的 slot；信标参数按 slot 编排进计划表，紧急更换走客户端发布，不设自动回退；
  - 还依赖跟随**有效的**比特币链：出块节点和全节点通过完整验证的比特币节点跟随比特币，这是客户端规则（共识无法观察），可显式关闭；有争议的比特币共识分裂会被发现，在影响锚点之前停止出块，由治理记录比特币检查点选边；轻客户端可以只跟区块头，自担风险。
- **组成**：
  - 主线：AIP-2（去掉 PoT）、AIP-3（保留谓词）、AIP-6（blob 写入，一期）、AIP-7（抽样，二期）、AIP-4（Data Domain）；
  - 抗量子（横跨整个系列）：AIP-8（归档历史的哈希承诺）、AIP-9（账户和农民的抗量子备份密钥，提前登记）、AIP-10（PoAS 换成 Merkle 证明）；
  - 押注项：AIP-5（WE 罚没的 BTC 质押）；
  - 体系外：AIP-1（投票奖励，单独的激励问题）、WE 比特币桥（独立应用）。
- **依赖**：没有循环；AIP-2 和 AIP-3 不依赖其他 AIP。AIP-5 直接依赖 AIP-3（密文存入 AIP-3 数据段），图中只画了经过 AIP-6 的那条边。AIP-5 的受限 MVP 不需要 AIP-3，但要在 AIP-2 之后上线。AIP-8、AIP-9 和 AIP-10 没有画进图：AIP-8 和 AIP-9 不依赖其他 AIP，AIP-10 只依赖 AIP-8（AIP-8 管历史、AIP-9 管密钥、AIP-10 管存储证明，应对同一个量子威胁）；数据段（AIP-3、AIP-6）的哈希根是 AIP-8 的待定问题之一。
- **部署顺序**：先单独执行 AIP-2 共识硬分叉（与存储改动解耦；运行时升级提前设定最后一个 PoT 区块 N 和激活时刻 t_fork，墙钟 slot 从 s_fork = slot(N) + 1 接续，编号保持连续；现有 plot 继续有效，计时者退役）→ AIP-4（无需共识硬分叉；可同步推进可验证 WE 联合攻关，并视条件与 AIP-4 同时或在其后，用纯比特币路径加默认销毁上线受限规模的 AIP-5 MVP，但不早于 AIP-2）→ AIP-3 + AIP-6 一期 → AIP-7（之后一期退役）→ 可验证 WE 成熟后切换至完整版 AIP-5（密文存入达 Recoverable 的 AIP-3 数据段并启用 Autonomys 路径）。AIP-8 不在这个顺序里：先升级节点和运行时，激活后归档的段带哈希根，之前历史的根由多方重算、经第二次升级写入链上；激活越早，需要重算的历史越少（每方每段约 84 核秒，现有约 1,500 段约 35 核时）；与其他升级的先后待定。AIP-9 也不在这个顺序里：一次运行时升级（登记、绊线、紧急模式），客户端支持抗量子的出块、投票和奖励签名；备份只有在破解前登记才有效，所以 AIP-9 要求钱包默认登记。
- **扩容的真正约束和未覆盖的部分**：绘图吞吐限制写入速度，而它随矿工数量变化很大（主网上线头几个月每天约 1,000–1,800 万个扇区，现在每天 6,000–14,000 个），所以 AIP-6 的配额按链上实测速率自动计算（现在约每天 0.1 TiB，按 2024 年底（上线后最快 30 天）的速率约每天 130 TiB）；容量现在约 64 TiB，按峰值空间约 5.5 PiB，只随全网空间增长；读取由读者付费而不是共识层奖励（服务无法被第三方验证）：链下按 piece 付费，恢复赏金和 AIP-4 的“公布或罚没”挑战保证必须读到的数据，冷读从 plot 解码约每 TiB 300 核时；链下服务协议尚未规范。
- **实施进度**（截至 2026-12-08，详见[实施计划](./implementation-plan.md)）：
  - 已完成：PoC-1（AIP-3/6 核心，库级）、AIP-6 估计量检验、PoC-2（开发链上的数据段完整生命周期，运行时工作有 wasm 基准，最坏 665 ms / 2 s）和 PoC-5（最小版 Data Domain：密码学、pallet、运营者和客户端、测试运行时上 12 个 L1 场景、21 个调用的 FRAME 基准；未做参考硬件上的基准和挑战的两处简化）；
  - PoC-3（AIP-2）：影子模式已完成；正式分支已完成设计（`aip-2-analysis/poc-3-fork-design.md`，约 11–13.5 人周）；第 1–2 步已实现（`sp-beacon`、`sp-bitcoin-anchor`、`sc-beacon`、`sc-bitcoin-follower`），运行时一侧的 `pallet-bitcoin-timestamps` 已实现（主网真实区块头测试、已做基准）；中继器 `aip2-relayer` 已实现（中继区块头、发布每个 era 的承诺并提交证明，用 regtest 的 Bitcoin Core 测试）；未做：第 3 步（按墙钟 slot 出块）；
  - PoC-4（AIP-7 抽样）：第 1–6 步已实现（16–128 节点测试网），分叉选择做了四轮模拟并据此修改了 AIP-7；节点内的分叉选择（第 5 步）已实现（开关控制：待定区块、重新接纳、归档保护），可用性暂用替身；未做：把 `sc-das` 接入节点替换替身、从链上取合格密钥、多机 64 节点以上、更强的自适应攻击者；
  - PoC-7（AIP-8/9 抗量子）：AIP-8 第 1–3 节（哈希树、V1 段头和中途激活、重算工具 `history-roots`）已实现并在开发链上测试（V1 段根与从 KZG 校验过的 piece 独立重算的结果一致，从创世块重新归档得到相同段头，两次独立重算一致，每段约 40 秒），之后实现暂停；已写成规则但未实现：记录根列表的保存、提供及其请求协议，开发链上发现的两条激活规则，KZG 绊线；AIP-9 已设计，尚未实现，紧急模式下的签名大小取自比特币设计，未实测；
  - PoC-6（AIP-5 的比特币侧）：共识层已验证（libbitcoinconsensus，WE 用模拟），交易池规则还需在比特币节点上验证；
  - PoC-1 和 PoC-2 拿到数据后，AIP 再发到论坛讨论；现在两者都已有数据。
- **抗量子（AIP-8、AIP-9、AIP-10）**：横跨整个系列。AIP-8 给归档历史加哈希承诺，AIP-9 让账户和农民事先登记抗量子备份密钥，AIP-10 不等威胁出现就把 PoAS 换成 Merkle 证明；两者现在做都很便宜，攻破之后就无法可信地补做。分析见 `pq-analysis`。
- **与研究提案的关系**：研究提案从 WE 出发，问 Autonomys 需要什么；AIP 系列是它的落地结果，保留能独立成立的部分，把依赖 WE 的部分隔离在 AIP-5。研究提案的出发点不代表本系列押注 WE。
