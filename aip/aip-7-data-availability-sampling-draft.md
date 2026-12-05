# AIP-7: Data Availability Sampling for Data Segments

| | |
|---|---|
| **AIP** | 7 (draft number) |
| **Title** | Data availability sampling for data segments |
| **Author** | Jianming Liu |
| **Status** | Draft |
| **Category** | Consensus, networking |
| **Requires** | AIP-6 (blob ingestion and availability), which requires AIP-3 |
| **Replaces** | AIP-6's stage 1 verifier (Data Domain attestation) as the default for `Pending → Live` |
| **Created** | 2026-12-05 |
| **Research and data** | WE storage chain research proposal, Section 7.2; `analysis/blob_da/`, `analysis/das_serving/` |

## Abstract

AIP-6 confirms blobs in two steps: `Pending → Live` detects withholding, and `Live → Plotted → Recoverable` shows replication and then, segment by segment, recoverability. It leaves the first step to a replaceable verifier, which in its stage 1 is attestation by stake-secured Data Domain operators. AIP-7 specifies **stage 2**: data availability sampling (DAS) on the two-dimensional erasure code that every Subspace segment already is.

- **Samples.** Each node samples random cell groups of every pending data segment. A cell group is a coset of 16 cells in a row. Each sample is checked with a KZG multi-proof against the record commitment, and the record commitment against the segment header.
- **Proofs from the writer.** The writer computes all coset proofs with FK20 and publishes them with the pieces, as in Ethereum's PeerDAS. Servers only look them up. Computing proofs on demand would cost a 2^15-point MSM per sample, which does not scale with the number of samplers (measured).
- **Fork choice.** A block that marks a blob `Live` is valid, for a given node, only once that node's own samples of the blob have succeeded. No on-chain attestation is needed, as in Ethereum's Danksharding.
- **Effect on trust.** After AIP-7, no stake is needed for availability. Availability then rests on storage (through AIP-6's `Recoverable`) and on honest samplers, in line with AIP-2 and AIP-3.

## Motivation

- **Stage 1 depends on stake.** Data Domain attestation bounds ingestion by the operators' bandwidth and makes availability depend on their bonds. AIP-2 and AIP-3 avoid that dependence for consensus.
- **Sampling scales.** A node's work per segment is fixed, about 49 KiB, whatever the network's total write volume. Ingestion is then limited by plotting (AIP-6, Section 6), not by node bandwidth.
- **The code is already there.** Across records, Subspace's archiver erasure-codes 128 source records to 256 and extends their KZG commitments homomorphically. Within a record, it extends 2^15 chunks to 2^16 positions, at which solutions already open chunks against the record commitment. Sampling needs no new encoding.

## Specification

### 1. The grid

- A data segment is a grid of **256 rows** (records: 128 source, 128 parity) by **65,536 columns** (chunk positions: 32,768 source, 32,768 extension), with 32-byte cells.
- Row `i` is the evaluation of the record polynomial `f_i` on the 2^16 domain. Its commitment `C_i` is the record commitment. Because Subspace's embedded KZG parameters (`subspace-kzg`) contain exactly `NUM_G1_POWERS = 32,768` (`2^15`) G1 powers and no higher powers exist in the SRS, any commitment `C_i` with valid openings automatically binds a polynomial of degree `< 2^15` with no separate degree-bound proof needed.
- Columns are consistent across rows because the parity rows' polynomials are the erasure-coding extension of the source rows' polynomials, and their commitments are the extension of the source commitments.
- The segment commitment commits to the 256 record commitments, as for history segments.
- **Cell groups.** Row `i`'s 65,536 cells are partitioned into `G = 65,536 / c` cosets of `c` cells: group `g` holds the cells at columns `g + j · G` for `j = 0 … c − 1`, which are the evaluations of `f_i` on the coset `ω^g · ⟨ω^G⟩`. The proposed `c` is 16, so `G` = 4,096.
- **Recoverability.** A segment can be reconstructed from any 128 of its 256 rows, and a row from any 32,768 of its 65,536 cells, hence from any half of its cell groups. If at least 3/4 of the cell groups are available, the segment can be reconstructed. An adversary that makes a segment unrecoverable must therefore withhold at least about 1/4 of them.

### 2. Samples

A sample request names `(data_index, row, group)`. The response is:

| Field | Size |
|---|---|
| the group's `c` cell values | `32 · c` B (512 B for `c` = 16) |
| KZG multi-proof of `C_row` on the group's coset | 48 B |
| `C_row` | 48 B |
| witness of `C_row` against the segment commitment | 48 B |
| index fields | 8 B |

The total is 664 bytes for `c` = 16. A sampler checks the multi-proof, which needs `[τ^c]_2`; Subspace's embedded parameters hold 65 G2 powers, so `c` ≤ 64. It also checks the record commitment's witness against the segment header from the chain.

### 3. Sampling

- **Which segments.** Every node that follows the chain with DAS enabled samples every segment of every blob in `Pending` status.
- **How many groups.** A node draws `k` cell groups per segment uniformly, from randomness it keeps secret until the samples have been requested. Rows and groups are drawn independently.
- **Retries.** Each request is sent to a random peer that advertises the segment (Section 5) and is retried at other peers for up to `T_s`.
- **Consistency.** A node also checks that each segment's commitment is a consistent erasure code, from the segment's 6 KiB commitment manifest (AIP-6, Section 5.1a). The writer, not the archiver, computes segment commitments, so without this check a writer could commit to parity rows that are not the extension of its source rows, and the 3/4 recovery bound below would not hold.
- **Outcome.** A segment is *available to the node* when all `k` samples have verified and the segment is consistent. A blob is available to the node when all its segments are.
- **Detection.** For an unrecoverable segment, each sampled group is available with probability at most 3/4. All `k` samples then succeed with probability at most `(3/4)^k`, which is `4.3 × 10^-10` for `k = 75`.

### 4. Fork choice

- **`mark_live`.** A blob may become `Live` through an inherent `mark_live(blob_id)` in a block at least `D_s` blocks after the archiving of its last segment, and before AIP-6's `T_live` expires.
- **Authors.** A block author SHOULD include `mark_live` only for blobs available to it.
- **Validity for a node.** A node treats a block containing `mark_live(blob_id)` as **pending validity** until the blob is available to it.
  - The node neither builds on such a block, nor counts its weight in fork choice, nor advances local irreversible archiving (`K = 100` blocks) past it until all `mark_live` blobs in its ancestry are available to the node.
  - `T_retry` MUST be strictly smaller than the confirmation/archiving depth `K = 100` (proposed `T_retry = 60` blocks), so a pending branch resolves before any convinced peer could irreversibly archive across it. If the blob does not become available to the node within `T_retry`, the node treats the block as invalid.
- **Light clients** that enable DAS apply the same rule to headers, and MUST verify that the segment commitment derives from `extend_commitments` over the 128 source record commitments (the 6 KiB manifest per segment, or a succinct validity proof thereof) so a malicious writer cannot commit to inconsistent parity rows; AIP-6's fraud proof removes such a blob if one is found later. Light clients that do not enable DAS trust the chain's weight as today, plus AIP-6's `Recoverable` for value-bearing data.
- **Dropped blobs.** A blob not marked `Live` by `T_live` becomes `Dropped` (AIP-6, Section 5.1).

### 5. Serving samples

- **The writer computes the proofs.** For a blob opened with `availability_stage = 2`, the writer computes, for every record, the multi-proofs of all `G` cell groups with FK20 (Feist and Khovratovich). It publishes them to the DSN with the pieces, as one **proof set** per record: `G` × 48 bytes, 192 KiB for `c` = 16, or 19% of the record.
- **Who serves.** Nodes that hold a segment's pieces and proof sets serve its samples: the writer, DSN piece caches, and, in stage-1 deployments, Data Domain operators. A server extends the row by FFT (about 21 ms per record on one core) and looks up the proof. It computes nothing expensive.
- **Wrong proofs hurt only the writer.** Samplers check every proof. A missing or wrong proof makes the group look unavailable, and the blob then fails sampling and is `Dropped`. Servers MAY compute a missing proof on demand, at the cost of one 2^15-point MSM, about 0.3 s on one core.
- **Proof sets are temporary.** Caches keep proof sets only while the blob is `Pending`, and MAY drop them once it is `Live` or `Dropped`.
- **Advertising.** The DSN advertises sample servers per segment, under a key derived from `data_index`, as it does for pieces.
- **Pending pieces are cached.** Piece caches MUST keep the pieces of `Pending` segments until their blobs are `Live` or `Dropped`. AIP-6's quota `Q` bounds the space needed.

### 6. Privacy (optional)

- **Without privacy.** An adversary that can tell samplers' requests apart can answer some nodes' samples and not others. A node that has received all its samples is convinced. AIP-6's `Recoverable` and demotion still protect plotters and value-bearing data, so privacy is not required.
- **With privacy.** Nodes MAY route sample requests through relays, so that one peer sees requests from many nodes for few cells each. This raises the number of samplers an adversary must serve before a blob looks available to the network.

### 7. Parameters

| Parameter | Proposed | Note |
|---|---|---|
| `c` (cells per group) | 16 | writer 0.57 core-hours per segment; 664-byte samples; at most 64 with the embedded parameters |
| `k` (groups sampled per segment per node) | 75 | false acceptance `4.3 × 10^-10` per node per segment |
| `D_s` (delay before `mark_live`) | 100 blocks | aligned with the archiving depth |
| `T_s` (per-request retry window) | 30 s | |
| `T_retry` (pending validity of a `mark_live` block) | 60 blocks | strictly `< K = 100` archiving depth; then the block is invalid for the node |
| `T_live` | `D_s` + one era | from AIP-6; `Dropped` afterwards |

## Rationale

- **Sampling only detects.** Sampling shows that a segment is recoverable from the network as a whole. It cannot show that plotters obtain whole pieces, because samples (664 bytes) and piece fetches (1 MiB) can be told apart. AIP-6's `Recoverable` and demotion cover that. AIP-7 therefore needs neither anonymity nor indistinguishable requests.
- **Fork choice, not attestation.** An attestation committee would reintroduce stake or a quorum. Making availability a condition of validity for each node is what Danksharding does. It costs each node a fixed amount of sampling.
- **The native code.** Reusing the archiver's two-dimensional code keeps the data segment format of AIP-3 and AIP-6 unchanged. The stage switch is then a runtime and client upgrade only.
- **The writer computes the proofs, not the servers.** An opening on demand is a full 2^15-point MSM: 292 ms on one core (measured with Subspace's KZG library). With 1,000 sampling nodes, that is 6.0 core-hours per segment and 106 busy cores at AIP-6's target rate, growing with the number of samplers. FK20 computed once by the writer costs a fixed amount per segment, whatever the number of samplers. It is cheaper above about 95 samplers.
- **Groups of 16 cells, not single cells.** Single-cell FK20 costs 5.4 core-hours per segment, three times the CPU cost of plotting the data at replication 25, and its proofs are three times the data's size. Groups of 16 cut the writer's cost to 0.57 core-hours per segment (31% of the CPU plotting cost) and the proofs to 19% of the data. Samples grow from 184 to 664 bytes. Groups of 64 would cut the writer's cost by another 30%, but triple the samplers' bandwidth (161 KiB per segment), which weighs on light clients.
- **Pending validity bounded below archiving depth.** Sampling can fail transiently. A window `T_retry = 60 < K = 100` combined with holding back local archiving on pending-validity blocks lets nodes converge on transient network noise without ever risking an irreversible archiving split.

## Backward compatibility

- **Client upgrade:** sampling, serving, and the fork-choice rule.
- **Runtime upgrade:** the `mark_live` inherent, and switching AIP-6's verifier for new blobs.
- **Unchanged:** data segment format and status flow.
- **Coexistence with stage 1.** Blobs opened with `availability_stage = 1` keep Data Domain attestation, and blobs opened with stage 2 use AIP-7. Stage 1 MAY be retired once AIP-7 has run on mainnet for a period set by governance.

## Security considerations

- **Unrecoverable segment marked `Live`.** Each honest sampling node detects it with probability `1 − 4.3 × 10^-10`. A block marking it `Live` stays pending for every such node, and then becomes invalid. The chain cannot advance with it among honest nodes.
- **Selective serving.** An adversary that serves enough samples to convince some nodes, but not all, splits nodes' views for up to `T_retry` (60 blocks, strictly below the 100-block archiving depth).
  - The nodes that saw the samples hold verified cells, but cannot by themselves reconstruct the segment and serve the rest.
  - Because `T_retry < K` and unconvinced nodes hold back local archiving across pending-validity blocks, no irreversible archiving split occurs; the split resolves when `T_retry` expires and the block is invalid for the unconvinced majority.
  - Block authors that include `mark_live` for such a blob risk orphaned blocks, which deters them.
  - AIP-6's `Recoverable` still gates value-bearing data.
- **Answering samplers, withholding pieces from plotters.** Not detectable by sampling. It is handled by AIP-6's demotion with fee forfeiture.
- **Denial of service on servers.** Serving is a lookup and an FFT, and servers MAY rate-limit per peer. Writers have an incentive to serve their own blobs, because an unsampleable blob is `Dropped`.
- **Wrong or missing proofs.** A writer that publishes wrong proofs, or none, only makes its own blob fail sampling. A server cannot forge a proof for a cell it does not hold.
- **Light clients without DAS.** They rely on the chain's weight for availability, as for any non-sampling client. Value-bearing data still waits for `Recoverable`.

## Costs

| Item | Cost |
|---|---|
| Writer: proofs | FK20 for 4,096 multi-proofs per record, 8.0 s on one core (2.7 s on four): 0.57 core-hours per segment, 4,829 per TiB of source data (31% of the CPU cost of plotting it at replication 25); 10 cores keep up with AIP-6's target rate at today's plotting (0.05 TiB a day) |
| Proof sets in caches | 192 KiB per record (19%), only while `Pending` |
| Sampling bandwidth per node | 75 × 664 B = 48.6 KiB per segment; about 20 MiB a day at AIP-6's target rate at today's plotting; about 401 MiB per TiB, so about 25 GiB a day (2.5 Mbit/s) at the target rate of early 2025's plotting (64 TiB a day) |
| Sample verification | a multi-proof check (1.55 ms on one core) and a record-witness check per sample: about 0.12 s per segment, under a minute a day at today's target rate, about 18 core-hours a day at early 2025's |
| Serving | an FFT of the row (21 ms per record) and a lookup per sample |
| Chain | one `mark_live` inherent per blob |

The daily costs above scale linearly with AIP-6's quota, which follows the network's measured plotting rate. At the rates of early 2025, per-node sampling bandwidth becomes the main cost for light clients (Open question 5).

## Reference implementation (plan)

1. **Sample protocol in `subspace-networking`:** request, response, and advertisement under `data_index`-derived keys.
2. **Sampler:** secret randomness, retries, and an availability cache per blob.
3. **Fork-choice and archiving integration in `sc-consensus-subspace`:** pending validity, holding back local archiving across pending-validity blocks, and the `T_retry = 60` (`< K = 100`) window.
4. **Writer and server:** FK20 multi-proofs and proof-set publication (writer); row extension, proof lookup, and rate limiting (server).
5. **Runtime:** the `mark_live` inherent and the AIP-6 verifier switch.
6. **Rollout:** testnet with withholding writers, wrong proofs, and selective servers; then an audit; then mainnet alongside stage 1.

## Open questions

1. **The cost of serving.** **Answered:** writer-side FK20 with 16-cell groups (`analysis/das_serving/`; measured on CPU). Open: GPU acceleration of FK20, and batched checking for samplers.
2. **Relay-based privacy:** its cost and whether it is worth adding.
3. **`T_retry` and fork choice** under adversarial selective serving: simulation within `< K = 100`.
4. **Custody of columns**, as in PeerDAS. Whether nodes should also store a subset of columns, so that the network can reconstruct segments without the writer.
5. **Light-client sampling budgets** on mobile connections.

## References

- AIP-3 (retention predicates), AIP-6 (blob ingestion and availability), drafts; research proposal Section 7.2.
- `autonomys/subspace` `main`: `subspace-archiving` (`erasure_coding.extend`, `extend_commitments`), `subspace-kzg`, solution chunk witnesses, read on 2026-12-05.
- M. Al-Bassam, A. Sonnino, V. Buterin, and I. Khoffi, Fraud and Data Availability Proofs, 2018.
- Ethereum Danksharding and PeerDAS (EIP-7594).
- D. Feist and D. Khovratovich, Fast amortized KZG proofs, Cryptology ePrint Archive 2023/033.

---

## 中文摘要

**AIP-7：数据段的数据可用性抽样（草案）**

- **定位**：原来 AIP-6 的二期单独成为提案。AIP-6 把 `Pending → Live` 交给一个可替换的验证方式，一期由 Data Domain 运营者证明。AIP-7 把它换成抽样，从此可用性不再需要质押，只依赖存储（AIP-6 的 Recoverable）和诚实的抽样节点。
- **网格**：
  - 数据段本来就是二维纠删码：256 行（128 条源记录 + 128 条校验记录）× 65,536 列（2^15 个 chunk 扩展到 2^16），每格 32 字节，每行有一个 KZG 承诺（内置 `subspace-kzg` SRS 仅含 `2^15` 个 G1 幂次，天然强制多项式次数 `< 2^15`）；
  - 每行再按陪集分成 4,096 组，每组 16 格，抽样以组为单位；
  - 至少 3/4 的组可用就能恢复，所以要让一个段无法恢复，至少得扣留约 1/4。
- **抽样**：
  - 每个节点对每个 Pending 段（按 `data_index` 寻址）随机抽 75 组，每组附带对行承诺的多点证明、行承诺对段承诺的见证，共 664 字节；
  - 段承诺由写入者计算，所以节点还要用每段 6 KiB 的承诺清单检查校验行确实是源行的扩展（AIP-6 第 5.1a 节），否则“取到 3/4 就能恢复”不成立；
  - 无法恢复的段骗过一个节点的概率不超过 (3/4)^75 = 4.3 × 10^-10。
- **分叉选择与归档深度安全边界**：
  - blob 由区块里的 `mark_live` 标为 Live；
  - 节点自己的抽样没通过之前，这个区块处于“有效性待定”，节点不在它之上出块、不计入它的权重，也不越过它推进本地不可逆归档（`K = 100` 块）；`T_retry` 设为 60 块（严格小于 `K = 100`），避免选择性投喂造成不可逆归档分叉；超过 `T_retry` 仍未通过就视为无效；
  - 启用 DAS 的轻客户端同样须校验 128 个源记录承诺（每段 6 KiB 的承诺清单）经 `extend_commitments` 导出的段承诺一致性，事后发现不一致可由 AIP-6 的欺诈证明移除；不需要链上可用性投票，做法与 Danksharding 相同。
- **证明由写入者预先计算**：
  - 写入者用 FK20 为每条记录算出全部 4,096 个组证明（单核 8.0 秒，每段 0.57 核时，约为按复制度 25 绘图所需 CPU 的 31%），随 piece 一起发布，每条记录 192 KiB，只在 Pending 期间保留；
  - 提供样本的节点只需对行做一次 FFT 再查表，不做昂贵计算；
  - 如果改由提供方临时计算，每个样本都要一次 2^15 点的 MSM（单核 292 ms），1,000 个抽样节点在目标写入速率下要占用 106 个核，而且随节点数增长；
  - 证明写错或缺失，只会让写入者自己的 blob 抽样失败、被丢弃；
  - Pending 段的 piece 必须一直缓存到 Live 或 Dropped。
- **隐私可选**：抽样只负责检测；“回应抽样但不给绘图者 piece”的攻击由 AIP-6 的 Recoverable 和降级处理，所以不需要匿名。
- **成本**：每个节点每段约 48.6 KiB，按 AIP-6 的目标写入速率约每天 20 MiB，校验 CPU 每天不到一分钟。
- **兼容**：数据段格式不变；一期和二期可以并存，由每个 blob 自己选择验证方式。
- **待定**：提供样本的成本已回答（写入者用 FK20、16 格一组），剩下 GPU 加速和批量校验；中继隐私；选择性提供样本时 `T_retry`（`< 100`）的仿真；是否像 PeerDAS 那样让节点托管部分列；轻客户端的抽样预算。
