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
| **Research and data** | WE storage chain research proposal, Section 7.2; `analysis/blob_da/` |

## Abstract

AIP-6 confirms blobs in two steps: `Pending → Live` detects withholding, and `Live → Plotted` proves recoverability. It leaves the first step to a replaceable verifier, which in its stage 1 is attestation by stake-secured Data Domain operators. AIP-7 specifies **stage 2**: data availability sampling (DAS) on the two-dimensional erasure code that every Subspace segment already is.

- **Samples.** Each node samples random cells of every pending data segment. Each sample is checked with KZG openings against the segment header.
- **Fork choice.** A block that marks a blob `Live` is valid, for a given node, only once that node's own samples of the blob have succeeded. No on-chain attestation is needed, as in Ethereum's Danksharding.
- **Effect on trust.** After AIP-7, no stake is needed for availability. Availability then rests on storage (through AIP-6's `Plotted`) and on honest samplers, in line with AIP-2 and AIP-3.

## Motivation

- **Stage 1 depends on stake.** Data Domain attestation bounds ingestion by the operators' bandwidth and makes availability depend on their bonds. AIP-2 and AIP-3 avoid that dependence for consensus.
- **Sampling scales.** A node's work per segment is fixed, about 10 KiB, whatever the network's total write volume. Ingestion is then limited by plotting (AIP-6, Section 6), not by node bandwidth.
- **The code is already there.** Across records, Subspace's archiver erasure-codes 128 source records to 256 and extends their KZG commitments homomorphically. Within a record, it extends 2^15 chunks to 2^16 positions, at which solutions already open chunks against the record commitment. Sampling needs no new encoding.

## Specification

### 1. The grid

- A data segment is a grid of **256 rows** (records: 128 source, 128 parity) by **65,536 columns** (chunk positions: 32,768 source, 32,768 extension), with 32-byte cells.
- Row `i` is the evaluation of the record polynomial `f_i` on the 2^16 domain. Its commitment `C_i` is the record commitment.
- Columns are consistent across rows because the parity rows' polynomials are the erasure-coding extension of the source rows' polynomials, and their commitments are the extension of the source commitments.
- The segment commitment commits to the 256 record commitments, as for history segments.
- **Recoverability.** A segment can be reconstructed from any 128 of its 256 rows, and a row from any 32,768 of its 65,536 cells. If at least 3/4 of the cells are available, the segment can be reconstructed. An adversary that makes a segment unrecoverable must therefore withhold at least about 1/4 of its cells.

### 2. Samples

A sample request names `(segment_index, row, column)`. The response is:

| Field | Size |
|---|---|
| cell value | 32 B |
| KZG opening of `C_row` at `ω^column` (the 2^16 domain) | 48 B |
| `C_row` | 48 B |
| witness of `C_row` against the segment commitment | 48 B |
| index fields | 8 B |

The total is about 184 bytes, or about 136 bytes without `C_row` when the sampler already holds it. A sampler verifies both openings against the segment header from the chain.

### 3. Sampling

- **Which segments.** Every node that follows the chain with DAS enabled samples every segment of every blob in `Pending` status.
- **How many cells.** A node draws `k` cells per segment uniformly, from randomness it keeps secret until the samples have been requested. Columns and rows are drawn independently.
- **Retries.** Each request is sent to a random peer that advertises the segment (Section 5) and is retried at other peers for up to `T_s`.
- **Outcome.** A segment is *available to the node* when all `k` samples have verified. A blob is available to the node when all its segments are.
- **Detection.** For an unrecoverable segment, each sample succeeds with probability at most 3/4. All `k` samples then succeed with probability at most `(3/4)^k`, which is `4.3 × 10^-10` for `k = 75`.

### 4. Fork choice

- **`mark_live`.** A blob may become `Live` through an inherent `mark_live(blob_id)` in a block at least `D_s` blocks after the archiving of its last segment, and before AIP-6's `T_live` expires.
- **Authors.** A block author SHOULD include `mark_live` only for blobs available to it.
- **Validity for a node.** A node treats a block containing `mark_live(blob_id)` as **pending validity** until the blob is available to it.
  - The node neither builds on such a block nor counts its weight in fork choice until then.
  - If the blob does not become available to the node within `T_retry`, the node treats the block as invalid.
- **Light clients** that enable DAS apply the same rule to headers. Light clients that do not, trust the chain's weight as today, plus AIP-6's `Plotted` for value-bearing data.
- **Dropped blobs.** A blob not marked `Live` by `T_live` becomes `Dropped` (AIP-6, Section 5.1).

### 5. Serving samples

- **Who serves.** Nodes that hold a segment's pieces serve its samples: the writer, DSN piece caches, and, in stage-1 deployments, Data Domain operators.
- **Computing a sample.** A server computes the row's extension and the opening on demand from the record. Servers MAY precompute all openings of a record by the method of Feist and Khovratovich (about 3 MiB per record).
- **Advertising.** The DSN advertises sample servers per segment, under a key derived from the segment index, as it does for pieces.
- **Pending pieces are cached.** Piece caches MUST keep the pieces of `Pending` segments until their blobs are `Live` or `Dropped`. AIP-6's quota `Q` bounds the space needed.

### 6. Privacy (optional)

- **Without privacy.** An adversary that can tell samplers' requests apart can answer some nodes' samples and not others. A node that has received all its samples is convinced. AIP-6's `Plotted` and demotion still protect plotters and value-bearing data, so privacy is not required.
- **With privacy.** Nodes MAY route sample requests through relays, so that one peer sees requests from many nodes for few cells each. This raises the number of samplers an adversary must serve before a blob looks available to the network.

### 7. Parameters

| Parameter | Proposed | Note |
|---|---|---|
| `k` (samples per segment per node) | 75 | false acceptance `4.3 × 10^-10` per node per segment |
| `D_s` (delay before `mark_live`) | 100 blocks | aligned with the archiving depth |
| `T_s` (per-request retry window) | 30 s | |
| `T_retry` (pending validity of a `mark_live` block) | 300 blocks | then the block is invalid for the node |
| `T_live` | `D_s` + one era | from AIP-6; `Dropped` afterwards |

## Rationale

- **Sampling only detects.** Sampling shows that a segment is recoverable from the network as a whole. It cannot show that plotters obtain whole pieces, because samples (136 bytes) and piece fetches (1 MiB) can be told apart. AIP-6's `Plotted` and demotion cover that. AIP-7 therefore needs neither anonymity nor indistinguishable requests.
- **Fork choice, not attestation.** An attestation committee would reintroduce stake or a quorum. Making availability a condition of validity for each node is what Danksharding does. It costs each node a fixed amount of sampling.
- **The native code.** Reusing the archiver's two-dimensional code keeps the data segment format of AIP-3 and AIP-6 unchanged. The stage switch is then a runtime and client upgrade only.
- **Pending validity rather than immediate rejection.** Sampling can fail transiently. A window `T_retry` lets nodes converge without permanently splitting on network noise.

## Backward compatibility

- **Client upgrade:** sampling, serving, and the fork-choice rule.
- **Runtime upgrade:** the `mark_live` inherent, and switching AIP-6's verifier for new blobs.
- **Unchanged:** data segment format and status flow.
- **Coexistence with stage 1.** Blobs opened with `availability_stage = 1` keep Data Domain attestation, and blobs opened with stage 2 use AIP-7. Stage 1 MAY be retired once AIP-7 has run on mainnet for a period set by governance.

## Security considerations

- **Unrecoverable segment marked `Live`.** Each honest sampling node detects it with probability `1 − 4.3 × 10^-10`. A block marking it `Live` stays pending for every such node, and then becomes invalid. The chain cannot advance with it among honest nodes.
- **Selective serving.** An adversary that serves enough samples to convince some nodes, but not all, splits nodes' views for up to `T_retry`.
  - The nodes that saw the samples hold verified cells, but cannot by themselves reconstruct the segment and serve the rest.
  - The split resolves when `T_retry` expires and the block is invalid for the unconvinced nodes.
  - Block authors that include `mark_live` for such a blob risk orphaned blocks, which deters them.
  - AIP-6's `Plotted` still gates value-bearing data.
- **Answering samplers, withholding pieces from plotters.** Not detectable by sampling. It is handled by AIP-6's demotion with fee forfeiture.
- **Denial of service on servers.** Requests are small, and servers MAY rate-limit per peer. Writers have an incentive to serve their own blobs, because an unsampleable blob is `Dropped`.
- **Light clients without DAS.** They rely on the chain's weight for availability, as for any non-sampling client. Value-bearing data still waits for `Plotted`.

## Costs

| Item | Cost |
|---|---|
| Sampling bandwidth per node | about 10 KiB per segment: 82 MiB per TiB of source data; at AIP-6's proposed quota (0.1 TiB a day), about 8 MiB a day |
| Sample verification | two KZG opening checks per sample: 150 per segment |
| Serving | an opening per sample, computed on demand from the record (not measured), or about 3 MiB of precomputed openings per record |
| Chain | one `mark_live` inherent per blob |

## Reference implementation (plan)

1. **Sample protocol in `subspace-networking`:** request, response, and advertisement under segment keys.
2. **Sampler:** secret randomness, retries, and an availability cache per blob.
3. **Fork-choice integration in `sc-consensus-subspace`:** pending validity and the `T_retry` window.
4. **Server:** on-demand openings, optional precomputation, rate limiting.
5. **Runtime:** the `mark_live` inherent and the AIP-6 verifier switch.
6. **Rollout:** testnet with withholding writers and selective servers; measure serving cost; then an audit; then mainnet alongside stage 1.

## Open questions

1. **The cost of serving.** On-demand openings against precomputed ones, and the load on writers and caches at `Q`.
2. **Relay-based privacy:** its cost and whether it is worth adding.
3. **`T_retry` and fork choice** under adversarial selective serving: simulation.
4. **Custody of columns**, as in PeerDAS. Whether nodes should also store a subset of columns, so that the network can reconstruct segments without the writer.
5. **Light-client sampling budgets** on mobile connections.

## References

- AIP-3 (retention predicates), AIP-6 (blob ingestion and availability), drafts; research proposal Section 7.2.
- `autonomys/subspace` `main`: `subspace-archiving` (`erasure_coding.extend`, `extend_commitments`), solution chunk witnesses, read on 2026-12-05.
- M. Al-Bassam, A. Sonnino, V. Buterin, and I. Khoffi, Fraud and Data Availability Proofs, 2018.
- Ethereum Danksharding and PeerDAS (EIP-7594).
- D. Feist and D. Khovratovich, Fast amortized KZG proofs, Cryptology ePrint Archive 2023/033.

---

## 中文摘要

**AIP-7：数据段的数据可用性抽样（草案）**

- **定位**：原来 AIP-6 的二期单独成为提案。AIP-6 把 `Pending → Live` 交给一个可替换的验证方式，一期由 Data Domain 运营者证明。AIP-7 把它换成抽样，从此可用性不再需要质押，只依赖存储（AIP-6 的 Plotted）和诚实的抽样节点。
- **网格**：
  - 数据段本来就是二维纠删码：256 行（128 条源记录 + 128 条校验记录）× 65,536 列（2^15 个 chunk 扩展到 2^16），每格 32 字节，每行有一个 KZG 承诺；
  - 至少 3/4 的格子可用就能恢复，所以要让一个段无法恢复，至少得扣留约 1/4。
- **抽样**：
  - 每个节点对每个 Pending 段随机抽 75 格，每格附带对行承诺的打开证明、行承诺对段承诺的见证，约 136–184 字节；
  - 无法恢复的段骗过一个节点的概率不超过 (3/4)^75 = 4.3 × 10^-10。
- **分叉选择**：
  - blob 由区块里的 `mark_live` 标为 Live；
  - 节点自己的抽样没通过之前，这个区块处于“有效性待定”，节点不在它之上出块，也不计入它的权重；超过 `T_retry` 仍未通过就视为无效；
  - 不需要链上证明，做法与 Danksharding 相同。
- **提供样本**：持有 piece 的节点（写入者、DSN 缓存）按需计算打开证明，也可以预先算好（每条记录约 3 MiB）；Pending 段的 piece 必须一直缓存到 Live 或 Dropped。
- **隐私可选**：抽样只负责检测；“回应抽样但不给绘图者 piece”的攻击由 AIP-6 的 Plotted 和降级处理，所以不需要匿名。
- **成本**：每个节点每段约 10 KiB，按 AIP-6 建议的配额约每天 8 MiB。
- **兼容**：数据段格式不变；一期和二期可以并存，由每个 blob 自己选择验证方式。
- **待定**：提供样本的成本；中继隐私；选择性提供样本时 `T_retry` 的取值；是否像 PeerDAS 那样让节点托管部分列；轻客户端的抽样预算。
