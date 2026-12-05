# AIP-6: Blob Ingestion and Data Availability for Data Segments

| | |
|---|---|
| **AIP** | 6 (draft number) |
| **Title** | Blob ingestion and data availability for data segments |
| **Author** | Jianming Liu |
| **Status** | Draft |
| **Category** | Consensus, storage |
| **Requires** | AIP-3 (retention predicates and data segments). Stage 1 also requires AIP-4 (Data Domain). Stage 2 is AIP-7 (data availability sampling). Independent of AIP-1, AIP-2 and AIP-5 |
| **Created** | 2026-12-05 |
| **Research and data** | WE storage chain research proposal, Section 7.2; Durable gate analysis, Sections 3, 6; `analysis/blob_da/`, `analysis/plot_throughput/`, `analysis/poas_deletion/` |

## Abstract

AIP-3 adds data segments to Autonomys but leaves open how their bytes enter the network and how the network learns that they are available. AIP-6 specifies both.

**Writing.** A writer submits a **blob**: a byte string with a retention predicate. Blocks carry only the KZG commitments of the blob's source records. The bytes never enter blocks. The archiver derives parity commitments and builds the data segments' headers from commitments alone. The writer publishes the segments' pieces to the DSN.

**Availability.** A data segment moves `Pending → Live → Plotted`, and the roles are split:
- **`Pending → Live` detects withholding.** It is decided by a replaceable verifier: attestation by Data Domain operators in stage 1, and data availability sampling on the segment's native two-dimensional code in stage 2, which is specified separately in AIP-7.
- **`Live → Plotted` proves recoverability.** It is decided by solutions on the blob's pieces, which only farmers who obtained the pieces can produce.
- **Demotion.** A blob that is clearly under-replicated at its deadline leaves the live set, and its writer forfeits the storage escrow.

Plotters never wait for unavailable pieces: a data slot whose piece cannot be fetched stays empty until the farmer refills it. A per-era blob quota with a congestion price keeps writes within the network's plotting capacity.

## Motivation

- **AIP-3 needs a data path.** Data segments, predicates, and the live set exist only once bytes can be written and confirmed.
- **The goal is capacity.** Ingestion must not be limited by what one node can download. Full download by every node would allow 101–1,006 GiB a day at 10–100 Mbit/s; one TiB would take 1–10 days of a node's full bandwidth (`analysis/blob_da/`).
- **A withheld segment harms the network, not just the writer.** Plotting waits forever for a missing piece today (Durable gate analysis, Section 3.1). A segment marked `Live` while its data is withheld would stall plotters and map data slots to nothing.
- **Sampling alone does not make data recoverable.** A segment has 16.8 million cells. Reconstruction needs a quarter of them, and 1,000 nodes × 75 samples fetch 75,000. An adversary that answers samplers but withholds whole pieces from plotters defeats sampling, unless sampling is indistinguishable from fetching, which is costly (Rationale). Recoverability must therefore be proven by plotting.

## Specification

### 1. Blobs and bundles

- **Blob.** A byte string written under one AIP-3 predicate instance `(predicate, object, owner_refund)`.
- **Records.** The blob is split into source records of 1,015,808 bytes, the record payload of a Subspace piece, and the last is zero-padded.
- **Segments.** Records fill data segments of 128 source records (124 MiB) each. The last segment is padded with zero records. AIP-3 forbids mixing predicate instances in a segment, so a blob occupies whole segments.
- **Bundles.** Small writes waste most of a segment. Writers that share a predicate instance, for example through an aggregator that holds `OnRelease` rights, MAY combine their writes into one blob. Data below a few MiB without a natural predicate belongs in block history (`Never`) or in the Data Domain (AIP-4), not in data segments.
- **Size limits.** A blob holds 1 to `B_max` segments. Larger objects are written as several blobs with the same predicate instance.

### 2. Submission

A blob is written by these extrinsics:

```text
open_blob   { blob_id, predicate, object, owner_refund, segments: u32, length: u64, availability_stage }
add_records { blob_id, segment: u32, record_commitments: [KzgCommitment; 128] }   // one per segment
close_blob  { blob_id }
```

- `open_blob` reserves quota (Section 6), charges the fees of Section 7, and fixes the predicate, object, and refund account. The blob is then `Open`.
- `add_records` carries the source record commitments of one segment, 128 × 48 = 6,144 bytes. Commitments are 0.0047% of the data they commit to. One TiB of source data needs about 52 MB of commitments over its 8,457 segments.
- `close_blob` checks that every segment has its commitments. After `close_blob` the blob's content is fixed. A blob not closed within `T_open` blocks is dropped, and its fees, minus the cost of the block space used, are refunded.

### 3. Data segments from commitments

At the next archiving point after `close_blob`, the archiver builds one data segment per segment of the blob:

- it extends the 128 source record commitments to 256 with `extend_commitments`, as for history segments;
- it computes the segment commitment over the 256 record commitments, as for history segments;
- it emits a `DataSegmentHeader { segment_index, segment_commitment, prev_segment_header_hash, retention, object, owner_refund }` in the data segment chain (AIP-3, Section 1), with status `Pending`.

No node needs the blob's bytes to archive it. Archiving is deterministic, and every node derives the same headers.

### 4. Publication

- **The writer publishes the pieces.** After `close_blob`, the writer computes the 128 parity records by erasure coding across records, as the archiver does for history segments. It builds the 256 pieces of each segment (record, record commitment, record witness) and publishes them to the DSN under the data segment's piece indices.
- **Sample proofs (stage 2).** For a blob opened with `availability_stage = 2`, the writer also computes and publishes a proof set per record for sampling, as specified in AIP-7: FK20 multi-proofs of 16-cell groups, 192 KiB per record, kept only while the blob is `Pending`.
- **Checking pieces.** Any node can check a piece against the segment header, as for history pieces today. Parity records that are inconsistent with the extended commitments fail this check.
- **DSN caching.** Piece caches treat `Pending` and `Live` data pieces like history pieces. Caches drop pieces of hard-expired segments (AIP-3, Section 4).

### 5. Availability

#### 5.1 States

```text
Open → Pending → Live → Plotted
         ↘          ↘
         Dropped     Demoted
```

- `Pending`: archived but not confirmed. **Not selectable for plotting** (AIP-3, Section 3).
- `Live`: confirmed by the stage's verifier. Selectable for data slots.
- `Plotted`: recoverability shown by solutions (5.4). Applications that rely on the data for value, such as WE ciphertexts or AIP-5 slashing ciphertexts, MUST wait for `Plotted`.
- `Dropped`: not confirmed within `T_live`. It never entered the live set. The storage escrow is refunded, and the replication charge is kept.
- `Demoted`: shown to be under-replicated at its deadline (5.5). It leaves the live set.

Status is tracked per blob. Every segment of a blob shares its status. Predicate expiry (AIP-3 `SoftExpired`, `HardExpired`) applies from `Live` onward.

#### 5.2 Stage 1: Data Domain attestation

- `open_blob` with `availability_stage = 1` names a Data Domain object. The writer creates it in the Data Domain as a Sealed object with the same record commitments, so no re-encoding is needed (AIP-4, Section 8).
- When the object is `Live` in the Data Domain, with `r` replicas each holding it and each having passed a retrieval challenge, the Data Domain sends a consensus-bound attestation naming the blob and the root of its record commitments.
- The attestation is accepted once the domain's execution receipt is final on the consensus chain. The blob becomes `Live`.
- **What it rests on.** Operators who attest to data they do not hold fail retrieval challenges and are slashed under AIP-4, or under AIP-5 for BTC stake. Withholding from the DSN while holding the data is caught by 5.4 and 5.5.
- **The Data Domain's caps do not apply** to the attestation, because a blob's value at risk is the network's capacity, not an application's value. The writer pays the Data Domain lease until `Plotted`, after which the Data Domain object MAY be released.

#### 5.3 Stage 2: sampling (AIP-7)

- Stage 2 replaces attestation with data availability sampling on the segment's native two-dimensional code. It is specified in **AIP-7**: the grid, sample format, sampling, the `mark_live` inherent, and fork choice.
- **Switching stages.** The verifier switches from stage 1 to stage 2 by a runtime upgrade. The data segment format does not change. During a transition, `availability_stage` selects the verifier per blob.

#### 5.4 Plotted

- **Counting hits.** The chain counts solutions, from blocks and votes, whose audited piece lies in a blob's segments. Solutions reveal the piece they audited, so the count is exact chain state.
- **Only slots filled after the blob became `Live` count as evidence.** Data slots count for as long as their segment counts, with no forced refresh (AIP-3, Section 5). A new blob therefore reaches plots only through newly plotted sectors and refilled dead slots, at whatever pace farmers replot. Comparing its hits with older data would mostly measure that pace. Instead, the chain uses only data-slot solutions whose version `v` is at or after the version `v_b` at which blob `b` became `Live`. Each solution carries its `v`.
- **Expected hits.** Slots map uniformly onto the live list of their version, so each such solution hits blob `b` with probability `n_b / |live_v|`, where `n_b` is the blob's number of segments. Summed over those solutions:

  ```text
  expected_b = Σ over data-slot solutions with v ≥ v_b of n_b / |live_v|
  relative replication ρ_b = observed hits / expected_b
  ```

  `ρ_b` is about 1 for an honestly available blob, however fast or slowly farmers replot. Slots left empty because pieces were withheld (Section 5.6) produce no solutions, so withholding lowers `ρ_b`.
- **How fast evidence accrues.** About 72,000 data-slot solutions a day occur at `φ` = 0.5. Only the share `f` of them from slots filled since `v_b` counts:

  ```text
  expected hits per day ≈ 72,000 × f × n_b / N
  ```

  `f` grows with plotting and refills paid for by the replication charge. At today's realized plotting rate (6,000–14,000 of 6.88 million sectors a day), `f` grows by only 0.1–0.2% a day. Evidence is then slow, which is one more reason AIP-6's quota ties writes to plotting capacity.

  | Live segments `N` | Per day, 64-segment blob (7.75 GiB), `f` = 1 | `f` = 0.1 | 1-segment blob, `f` = 1 |
  |---|---|---|---|
  | 10,000 | 461 | 46.1 | 7.2 |
  | 100,000 | 46.1 | 4.6 | 0.72 |
  | 541,000 (64 TiB, AIP-3 capacity at `φ` = 0.5) | 8.5 | 0.85 | 0.13 |

- **Rule.** A blob is `Plotted` when both hold:
  - the lower confidence bound (`1 − ε_P`) of `ρ_b` is at least `ρ_P`;
  - every segment of the blob has at least `h_seg` hits.

#### 5.5 Deadline and demotion

- **The deadline adapts to the evidence available.** Demotion requires evidence of under-replication, not merely missing evidence of replication:
  - At `T_min` after `Live`, and at every era thereafter, the chain tests the blob.
  - If the **upper** confidence bound (`1 − ε_D`) of `ρ_b` is below `ρ_D`, or that of any one segment is, the blob is `Demoted`.
  - Otherwise it stays `Live` until it is `Plotted` or the next test.
- **Why the upper bound.** Evidence accrues slowly for small blobs, for large live sets, and while few slots have been filled since `v_b`. A 1-segment blob at 541,000 live segments sees at most 0.13 hits a day. Demoting on missing evidence would penalise honest writers. Demoting only on positive evidence of under-replication does not.
- **Segment-level test.** Withholding part of a segment, for example 129 of its 256 pieces so that it cannot be reconstructed, roughly halves its hit rate. The per-segment test catches this once a segment's expected hits reach about 20.
- **Effects of demotion:**
  - the blob's segments leave the live set at the next version, counted against AIP-3's hard-expiry rate limit `x`;
  - the storage escrow is forfeited to the farmers' reward pool, and the replication charge is kept;
  - in stage 1, the Data Domain records a failed availability duty against the attesting operators, which AIP-4 treats as a failed challenge.

#### 5.6 Plotting timeouts

- **Bounded fetches.** A farmer filling a data slot fetches the piece from the DSN, reconstructing it from the segment if needed, for at most `T_fetch`.
- **Empty slots.** If the fetch fails, the slot stays **empty**: no record is written, and the slot cannot win until the farmer refills it at a later version (AIP-3, Section 6). The slot is not refilled from another segment, because a choice of replacement would let farmers grind which data they replicate.
- **Bounded loss.** A farmer loses only the empty slots' share of the sector's value, until it refills them.

### 6. Quota and congestion price

- **Why a quota.** Writing needs plotting. At replication 25, one TiB of source data needs about 54 million record encodings: 1.08 million source records, doubled by parity, times 25. The network realizes 6,000–14,000 sectors, i.e. 6–14 million encodings, a day (`analysis/plot_throughput/`). One TiB therefore takes 4–9 days of all realized plotting.
- **Quota.** Each era admits blobs up to a quota `Q` of source bytes. The target is `Q/2`.
- **Congestion multiplier.** The replication charge `E` of AIP-3 is multiplied by a factor `μ`. After each era, `μ` rises by up to 12.5% if more than `Q/2` was admitted, falls by up to 12.5% if less, and never falls below 1, as in EIP-1559.
- **Updating `Q`.** `Q` is a governance parameter. It is reviewed against the measured plotting rate and against the AIP-3 capacity `(1 − φ) × space / replication`. Writes beyond the free capacity are refused, whatever `μ` is.

### 7. Fees

A blob pays, at `open_blob`:

| Part | Amount | Refund |
|---|---|---|
| Storage escrow `P` (AIP-3, Section 8) | per-byte storage fee × padded size | streamed to farmers; remainder refunded at hard expiry; refunded in full if `Dropped`; forfeited if `Demoted` |
| Replication charge `μ · E` (AIP-3, Section 8) | target replication × encoding cost × records × `μ` | never; funds the replotting pool |
| Block space | ordinary transaction fees for the commitments (6 KB per segment) | never |
| Stage 1 only: Data Domain lease | at the operators' prices until `Plotted` | per AIP-4 |

### 8. Parameters

| Parameter | Proposed | Note |
|---|---|---|
| `B_max` (segments per blob) | 4,096 (about 496 GiB) | larger objects use several blobs |
| `T_open` | one era | |
| `T_live` | 4 eras (stage 1); set by AIP-7 for stage 2 | |
| `ρ_P`, `ε_P` | 0.5, 10^-3 | relative replication for `Plotted` |
| `h_seg` | 1 | every segment seen in a plot |
| `ρ_D`, `ε_D` | 0.25, 10^-6 | demotion only on strong evidence |
| `T_min` | 2 eras after `Live` | then tested every era; evidence comes only from slots filled since `v_b` |
| `T_fetch` | 10 minutes | |
| `Q` | 0.1 TiB of source data per day, as a per-era share | at the target `Q/2`, 20–45% of today's realized plotting at replication 25 (0.11–0.26 TiB a day); the 64 TiB capacity would fill in about 3.5 years at the target |

## Rationale

- **Commitments on chain, bytes off chain.** The archiver needs only commitments to build segment headers, and pieces verify against them. Keeping bytes out of blocks is what lets ingestion scale beyond one node's bandwidth.
- **Detection and recoverability are different jobs.** Sampling cheaply detects withholding that would make a segment unrecoverable. It cannot ensure that plotters get whole pieces. Solutions can, because only a farmer that holds the piece can win with it. Splitting `Live` from `Plotted` gives each job to the mechanism that can do it.
- **Indistinguishable sampling was considered and set aside.** Samples (664 bytes in AIP-7) and plotting fetches (1 MiB pieces) differ in size and pattern. Hiding the difference needs either sampling whole pieces (about a quarter of all data, per node) or fetching pieces cell by cell through relays (4.25 times the plotting traffic), on top of an anonymity network. Demotion with fee forfeiture achieves the same deterrence without it.
- **Staged availability.** Stage 1 depends on stake, against the principle of AIP-2 and AIP-3. But the Data Domain is needed anyway, and stage 1 lets AIP-3 ship before a sampling network exists. The verifier is replaceable without changing the segment format, so AIP-7 can follow independently.
- **Empty slots, not substitutes.** Allowing a farmer to replace an unavailable piece with another of its choosing would let farmers steer replication. An empty slot costs the farmer a little and the network nothing.
- **Demote on evidence.** The Durable gate analysis treats `Plotted` as statistical. AIP-6 keeps it that way and makes demotion conservative, so that honest small blobs are never penalised for the network's size.
- **A quota tied to plotting.** In PoAS, writing costs encodings. The quota keeps admitted writes within what farmers can replicate, and `μ` prices contention.

## Backward compatibility

- **Hard fork.** It adds new extrinsics, new archiver behaviour for data segments, and new farmer behaviour (timeouts, empty slots).
- **History segments, their pieces, and existing sectors are unchanged.**
- **Ships with or after AIP-3.** Stage 1 additionally needs AIP-4's consensus-bound attestation.

## Security considerations

- **Withholding before `Live`.**
  - In stage 1, the attesting operators are slashable.
  - In stage 2 (AIP-7), an unrecoverable segment, with at least a quarter of its cells withheld, passes a node's sampling with probability at most `4.3 × 10^-10`, and an honest node does not follow a chain that marks it `Live`.
- **Answering samplers while withholding from plotters.** Plotters time out and leave slots empty, so the blob's hits fall below expectation. It is demoted, and the withholder loses its storage escrow. Capacity lost meanwhile is bounded by the per-era quota and the hard-expiry rate limit.
- **Partial withholding of a segment.** The per-segment test catches hit rates well below expectation once evidence suffices. Below that, a partially withheld segment may stay `Live` longer, but it never becomes `Plotted`, so applications that wait for `Plotted` are unaffected.
- **Griefing honest writers.** Demotion needs strong statistical evidence (`ε_D` = 10^-6) of under-replication. Farmers cannot cause it cheaply: they would have to refuse to plot a blob's pieces, and then lose those slots' rewards.
- **Selective plotting by farmers.** Data slots are assigned by hash, and the only choice a farmer has is to leave a slot empty, which loses rewards.
- **Spam.** Every blob pays the storage escrow up front, plus `μ · E` and block space. The quota bounds admitted volume per era.
- **Sampler privacy (AIP-7).** Without anonymity, an adversary can serve only the nodes it knows to be samplers. That convinces those nodes but not plotters, and the blob is then demoted. Anonymous sampling would strengthen stage 2 but is not required.
- **DSN load.** Publication puts each piece into piece caches. Cache capacity for `Pending` and `Live` pieces must be sized from `Q`.

## Costs

| Item | Cost |
|---|---|
| Block space | 6 KB of commitments per 124 MiB segment (0.0047%) |
| Archiver | `extend_commitments` and a segment commitment per data segment, as for history segments |
| Writer | erasure coding and piece witnesses for its segments; DSN upload of 2 × its data; in stage 2, FK20 sample proofs, 0.57 core-hours per segment (31% of the CPU cost of plotting the data at replication 25), and 19% more upload while `Pending` (AIP-7) |
| Sampling (stage 2, AIP-7) | about 48.6 KiB per segment per sampling node: about 400 MiB per TiB of source data |
| Data Domain (stage 1) | `r` replicas until `Plotted`, at operators' prices |
| Farmers | fetching and encoding pieces for data slots (AIP-3 record replacement); bounded fetch time |
| Runtime state | per blob: status, hit counters per segment, quota accounting |

## Reference implementation (plan)

1. **`pallet-subspace` (or a new `pallet-blobs`):**
   - `open_blob`, `add_records`, `close_blob`;
   - blob status and per-segment hit counters;
   - the Plotted and demotion tests;
   - quota and `μ`;
   - the stage 1 attestation handler, and a verifier interface for AIP-7.
2. **`subspace-archiving`:** data segments from commitments alone.
3. **Node:** DSN publication and caching of data pieces.
4. **Farmer:** fetch timeouts, empty slots, refills.
5. **Writer tooling:** erasure coding, piece and witness generation, publication, Data Domain object creation for stage 1, and FK20 sample proofs for stage 2.
6. **Rollout:** stage 1 on a testnet with synthetic writers, including withholding writers; then an audit; then mainnet. Stage 2 follows with AIP-7.

## Open questions

1. **Sampling network.** Moved to AIP-7.
2. **Plotted and demotion statistics.** Simulate `ρ_P`, `ρ_D`, `ε_P`, `ε_D`, `h_seg`, and `T_min` against farmer churn and the rate at which slots are filled after a blob becomes `Live`.
3. **Partial-segment withholding.** Whether a cell-level sampling target per segment, rather than per blob, should gate `Live` for value-bearing blobs.
4. **`Q` and `μ`.** Calibrate against the network's plotting capacity rather than its realized rate (AIP-3, Open question 4).
5. **Retrieval.** Addressed in research proposal Section 7.5: consensus cannot reward serving, so readers pay per piece off chain; the recovery bounty guarantees reads of PoAS data; caches stay at 1%, and cold reads from plots cost about 300 CPU core-hours per TiB. Open: the off-chain service protocol.
6. **Bundling.** An aggregator protocol for small writers that share a predicate instance.

## References

- Research proposal Section 7.2 (blob availability) and Section 7.4 (measured constraints on writing and deletion); Durable gate analysis Sections 3 (Available) and 6 (Plotted).
- AIP-3 (retention predicates), AIP-4 (Data Domain), drafts.
- `autonomys/subspace` `main`: `subspace-archiving` (`erasure_coding.extend`, `extend_commitments`), piece verification, read on 2026-12-05.
- Ethereum, [EIP-4844](https://eips.ethereum.org/EIPS/eip-4844) (blob transactions and their fee market) and Danksharding data availability sampling.
- EIP-1559, base fee adjustment.

---

## 中文摘要

**AIP-6：数据段的 blob 写入与数据可用性（草案）**

- **定位**：AIP-3 定义了数据段，但没有规定数据怎么写进来、网络怎么确认它可用。AIP-6 补上这两件事。依赖 AIP-3；一期还依赖 AIP-4；二期见 AIP-7。不依赖 AIP-2 和 AIP-5。
- **写入**：
  - blob 是一段带保留谓词的字节，切成 1,015,808 字节的记录，每 128 条组成一个数据段，一个 blob 占用整数个数据段；
  - 区块里只放源记录的 KZG 承诺（每段 6 KB，占数据量的 0.0047%），字节本身不上链；
  - 归档器只用承诺就能扩展出校验承诺、生成段头；
  - 写入者自己做纠删编码，把 256 个 piece 发布到 DSN；
  - 小数据应当打包成同一谓词的 bundle，或者放进区块历史或 Data Domain。
- **可用性**（检测扣留与证明可恢复分开）：
  - `Pending → Live` 负责检测扣留，验证方式可以替换：一期由 Data Domain 运营者证明；二期是在原生二维编码上抽样，已单独写成 AIP-7；
  - `Live → Plotted` 负责证明可恢复：统计各 blob 的 piece 被 solution 命中的次数。因为数据槽不再强制刷新，新 blob 只能通过新扇区和重填的槽进入 plot，所以只拿“在 blob 变成 Live 之后填充的数据槽”产生的 solution 作证据：按每个 solution 的版本算出期望命中数，与实际命中数相比得到相对复制度，这样与 farmer 重绘的快慢无关。置信下界达标、并且每个段都被命中过，才算 Plotted；承担价值的数据必须等到 Plotted；
  - 降级只看证据：只有在置信上界显示复制度明显不足（ε = 10^-6）时才降级，所以诚实的小 blob 不会因为网络规模大、证据积累慢而被罚；被降级的 blob 移出活数据集合，存储押金被没收；
  - 绘图者取不到 piece 时，等待不超过 10 分钟，该槽位就留空，直到 farmer 重填，不允许拿别的数据替代，以免 farmer 挑选复制哪些数据。
- **配额与拥堵价格**：
  - 写入要靠重绘，复制度 25 时 1 TiB 约需 5,400 万次编码，相当于现在全网 4–9 天的绘图量；
  - 每个 era 有写入配额 Q（建议每天 0.1 TiB，目标用量为一半，约占现在实际绘图量的 20–45%），复制费 E 再乘以按 EIP-1559 方式调整的系数 μ。
- **费用**：存储押金 P（Dropped 时全额退还，Demoted 时没收）、复制费 μ·E、承诺占用的区块空间，一期另加 Data Domain 租约。
- **待定**：抽样网络；Plotted 和降级的统计参数；段内部分扣留；Q 和 μ 的校准；取回激励；小数据打包。
