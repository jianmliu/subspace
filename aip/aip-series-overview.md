# AIP Series Overview: Storage with CRUD on Verifiable History

| | |
|---|---|
| **Covers** | AIP-1 to AIP-7 (draft numbers), and the scheme `aigg:staking:we-slash-btc:v1` |
| **Author** | Jianming Liu |
| **Status** | Draft |
| **Updated** | 2026-12-05 |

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
| Consensus and data | storage (PoAS), Bitcoin, and drand only; no stake and no slashing | AIP-2, AIP-3, AIP-6, AIP-7 |
| Services | slashable stake, AI3 or BTC, with the value it secures capped by the stake | AIP-4, AIP-5 |

A service secured by stake may serve the data layer only where its failure is bounded and detectable by the data layer itself. AIP-4's attestation for AIP-6 stage 1 is such a case: withholding is caught by the `Plotted` and `Recoverable` tests and by demotion. It is retired when AIP-7 ships.

## 4. The AIPs

### 4.1 Main line (no dependence on WE)

| AIP | Title | Requires | Useful on its own because |
|---|---|---|---|
| 2 | Beacon challenges: replacing proof of time with drand and Bitcoin timestamps | — | removes AES proof of time, which nodes must re-execute and light clients and SNARKs cannot verify; removes the hardware-parity assumption |
| 3 | Retention predicates: deletion conditions fixed at write time | — | data with an end of life no longer occupies the network's limited capacity forever; capacity is recycled |
| 6 | Blob ingestion and data availability for data segments | 3 (stage 1 also 4) | data enters without passing through blocks; withheld data is detected and demoted |
| 7 | Data availability sampling for data segments | 6 | availability without stake, at a fixed cost per segment per node, with custody spread over all nodes |
| 4 | Data Domain: stake-secured off-chain storage with CRUD | — | fast, cheap storage for large data before it needs PoAS; AIP-6's stage-1 availability |

### 4.2 The bet on WE

| AIP | Title | Requires |
|---|---|---|
| 5 | Native BTC stake for Data Domain operators, slashed by witness encryption | 3, 4, 6 (`Recoverable`), and verifiable WE; 2 only for the Autonomys slashing path; optionally an independent WE bridge |

The general scheme behind AIP-5, `aigg:staking:we-slash-btc:v1`, also defines a Bitcoin-only slashing path. With that path and the default burn, AIP-5 depends on Bitcoin and the WE scheme alone, and a capped early MVP can run on AIP-4 without AIP-3. It ships with or after AIP-4, but not before AIP-2, while cross-field verifiable WE is developed jointly with external cryptography teams.

### 4.3 Outside the series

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

There are no cycles. AIP-2 and AIP-3 require no other AIP. AIP-5 also requires AIP-3 directly, because its ciphertexts are stored in AIP-3 data segments; the diagram shows this edge only through AIP-6. The capped AIP-5 MVP does not need AIP-3, and it ships after AIP-2 (Section 6).

## 6. Deployment order

1. **AIP-2**, replacing proof of time, executed first as a standalone consensus hard fork decoupled from the storage changes below.
2. **AIP-4**, the Data Domain (no consensus hard fork), optionally accompanied, or followed, by a bounded **AIP-5** MVP, which ships only after AIP-2, on the Bitcoin-only slashing path (Annex A of `aigg:staking:we-slash-btc:v1`) and the default `Burn` disposition alongside joint R&D on verifiable WE.
3. **AIP-3** with **AIP-6** stage 1: retention predicates, data segments, and blobs confirmed by Data Domain attestation.
4. **AIP-7**, sampling, after which stage-1 attestation can be retired.
5. **AIP-5** at full scale (ciphertexts in `Recoverable` AIP-3 data segments, and the Autonomys slashing path on AIP-2), once verifiable WE is ready.

## 7. What limits scaling, and what is not yet covered

- **Plotting throughput** bounds how fast data can be written. Writing needs re-encoding. The realized rate has ranged from about 1–1.8 × 10^7 sectors a day while the network grew to 562.5 PiB (late 2024, measured from solutions' `history_size`) to 6,000–14,000 a day at 5–7 PiB (December 2026). AIP-6's quota therefore follows the plotting rate measured on chain: about 0.1 TiB a day today, about 130 TiB a day at the rate of late 2024 (the fastest 30 days after launch).
- **Capacity** is bounded by the data share of sectors and the replication target: about 64 TiB at `φ` = 0.5 and replication 25 (AIP-3) at today's space, and about 5.6 PiB at the peak space of 562.5 PiB. It grows only with the network's space.
- **Reads are paid by readers, not by consensus.** A third party cannot verify that data was served, so serving cannot be rewarded at the consensus level. Readers pay per piece off chain; the recovery bounty guarantees reads of PoAS data; AIP-4's publish challenges guarantee reads from Data Domain replicas. Caches stay at 1%, so cold reads are served from plots at about 300 CPU core-hours per TiB, and their price reflects it. The off-chain service protocol is not yet specified (research proposal Section 7.5).

## 8. Relation to the research proposal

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
- **质押使用原则**：共识层和数据层只依赖存储、比特币和 drand，不用质押（AIP-2、3、6、7）；服务层可以用 AI3 或 BTC 质押，但担保的价值以质押为上限（AIP-4、5）。服务层为数据层提供服务时，失败必须能被数据层自己发现并限定损失，例如 AIP-6 一期的可用性证明由 Recoverable 和降级兜底，AIP-7 上线后退役。
- **组成**：
  - 主线：AIP-2（去掉 PoT）、AIP-3（保留谓词）、AIP-6（blob 写入，一期）、AIP-7（抽样，二期）、AIP-4（Data Domain）；
  - 押注项：AIP-5（WE 罚没的 BTC 质押）；
  - 体系外：AIP-1（投票奖励，单独的激励问题）、WE 比特币桥（独立应用）。
- **依赖**：没有循环；AIP-2 和 AIP-3 不依赖其他 AIP。AIP-5 直接依赖 AIP-3（密文存入 AIP-3 数据段），图中只画了经过 AIP-6 的那条边。AIP-5 的受限 MVP 不需要 AIP-3，但要在 AIP-2 之后上线。
- **部署顺序**：先单独执行 AIP-2 共识硬分叉（与存储改动解耦）→ AIP-4（无需共识硬分叉；可同步推进可验证 WE 联合攻关，并视条件与 AIP-4 同时或在其后，用纯比特币路径加默认销毁上线受限规模的 AIP-5 MVP，但不早于 AIP-2）→ AIP-3 + AIP-6 一期 → AIP-7（之后一期退役）→ 可验证 WE 成熟后切换至完整版 AIP-5（密文存入达 Recoverable 的 AIP-3 数据段并启用 Autonomys 路径）。
- **扩容的真正约束和未覆盖的部分**：绘图吞吐限制写入速度，而它随矿工数量变化很大（主网上线头几个月每天约 1,000–1,800 万个扇区，现在每天 6,000–14,000 个），所以 AIP-6 的配额按链上实测速率自动计算（现在约每天 0.1 TiB，按 2024 年底（上线后最快 30 天）的速率约每天 130 TiB）；容量现在约 64 TiB，按峰值空间约 5.6 PiB，只随全网空间增长；读取由读者付费而不是共识层奖励（服务无法被第三方验证）：链下按 piece 付费，恢复赏金和 AIP-4 的“公布或罚没”挑战保证必须读到的数据，冷读从 plot 解码约每 TiB 300 核时；链下服务协议尚未规范。
- **与研究提案的关系**：研究提案从 WE 出发，问 Autonomys 需要什么；AIP 系列是它的落地结果，保留能独立成立的部分，把依赖 WE 的部分隔离在 AIP-5。研究提案的出发点不代表本系列押注 WE。
