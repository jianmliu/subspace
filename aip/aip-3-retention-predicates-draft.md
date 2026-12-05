# AIP-3: Retention Predicates: Deletion Conditions Fixed at Write Time

| | |
|---|---|
| **AIP** | 3 (draft number) |
| **Title** | Retention predicates: deletion conditions fixed at write time |
| **Author** | Jianming Liu |
| **Status** | Draft |
| **Category** | Consensus, storage |
| **Requires** | none (independent of AIP-1 and AIP-2) |
| **Created** | 2026-12-05 |
| **Research and data** | WE storage chain research proposal, Sections 7.3–7.4 and 9.3; `analysis/poas_deletion/`, `analysis/plot_throughput/`, `analysis/plotting/` |

## Abstract

Let data written to Autonomys declare, **at write time**, the condition under which the network may stop storing it. Today's permanent history becomes the special case `Never`.

The AIP introduces three things:
- a second class of archived segments, **data segments**, that carry a retention predicate in a new segment-header version;
- a **versioned live set** that removes released segments from plotting and verification, under a rate limit;
- **record replacement**, which lets farmers refill dead record slots with newly written data at a fraction of the cost of replotting a sector.

Writes into the data class pay a storage escrow that is refunded in part on release. They also pay a non-refundable replication charge that funds the replotting needed to replicate new data.

Block history, its archiving, and its sector expiry are unchanged.

## Motivation

- **Autonomys can only store forever.** Much valuable data has a natural end of life:
  - pegged-out transfer data (TBV);
  - witness-encryption ciphertexts after their condition is met;
  - rollup or domain data after its challenge period;
  - application data whose owner wants it gone.
  
  Storing it permanently wastes the network's space and overcharges its writers.
- **The network's capacity for such data is small and must be recycled.** Mainnet holds about 6.9 × 10^9 plotted pieces, about 6.4 PiB by the current solution range. Archived history is 1,508 segments (about 377 GiB), so each history piece is held about 17,800 times.
  - If half of each new sector served a data class at replication 25, the network could hold about **64 TiB of live source data** (`analysis/poas_deletion/`).
  - That is a small budget. Without deletion it fills once and stays full.
- **Deletion must be designed together with writing.** In PoAS a piece is replicated only by being plotted into sectors, and existing sectors never change.
  - The network now plots only about 6,000–14,000 sectors a day, roughly one high-end GPU's work (`analysis/plot_throughput/`, from sampled block solutions).
  - Without a paid mechanism, newly written data would take more than a year to reach replication.

## Specification

### 1. Segment classes and headers

Data segments form **their own header chain and index space**, separate from block history:

```text
// Block history: unchanged
enum SegmentHeader {
    V0 { segment_index, segment_commitment, prev_segment_header_hash, last_archived_block },
}

// Data segments: a separate chain
struct DataSegmentIndex(u64);
enum DataSegmentHeader {
    V0 {
        segment_index: DataSegmentIndex,
        segment_commitment,
        prev_segment_header_hash,          // previous data segment header
        retention: RetentionPredicate,
        object: [u8; 32],
        owner_refund: AccountId,
    },
}
```

- **Block history is untouched.** Its `SegmentHeader`, segment indices, piece indices, and `history_size` are unchanged, so every history path works as today. All existing history keeps retention `Never`.
- **Data pieces are addressed separately**, as `(DataSegmentIndex, position)`.
- A data segment archives no block.
- A segment never mixes the two classes, and a data segment holds one predicate instance. The archiver pads and closes a data segment when the next blob's predicate differs.
- Data segment headers stay in their hash chain forever. Expired ones are only marked expired in runtime state.
- **Why two chains rather than one.** A first draft added `kind: History | Data` to a `SegmentHeader::V1` in one chain. That would interleave data segments with history in one index space, so every history piece index would need a mapping from history ordinal to segment index. PoC-1 implemented the separate chain and found that it leaves every `SegmentHeader` user in the workspace unchanged (`subspace-data-segments` in `jianmliu/subspace`).

### 2. Retention predicates

```text
enum RetentionPredicate {
    Never,                                            // index 0
    OnRelease { source: SourceId, object: [u8; 32] }, // index 1
    AtHeight { height: u64 },                         // index 2
}
```

Required properties:
- **Immutable once archived.** Data others rely on cannot be deleted early.
- **Deterministic from consensus-chain state.**
- **Monotone:** once a segment is released, it is released forever.
- **Sources only on the consensus chain.** Domain state is final only after its challenge period, so it cannot authorize deletion.
- **Fail-safe toward retention:** an unknown predicate version or a removed source evaluates as `Never`.
- **Event-driven:** predicates fire on events, never by polling every segment.

Sources:
- **`Owner`:** a release signed by a key fixed at write time. This gives writers a Delete operation. Readers know from the header that the data is owner-deletable.
- **Allow-listed pallets,** for example a transfer pallet releasing pegged-out data, or a witness-encryption registry releasing a ciphertext after its condition is met. A `SourceId` is assigned only by runtime upgrade, since a source can delete data under its predicates.

`Any` and `All` combinators can be added later as new codec indices. Decoders that don't know an index treat it as `Never`.

### 3. Writing

- A blob-ingestion extrinsic carries:
  - the blob's length and the KZG commitments of its records;
  - its predicate, `object` identifier and refund account.
- The archiver builds data segments from blob bytes. Parity commitments are derived from source commitments, as `extend_commitments` does today.
- A data segment starts as `Pending`. It becomes `Live` once data availability is confirmed. A `Pending` segment is not selectable for plotting.
- The submission extrinsics, publication, and the availability mechanism (stage 1 Data Domain attestation, stage 2 sampling, `Plotted`, demotion) are specified in AIP-6.

### 4. Status, live set, and rate limit

- **Status:** each data segment moves `Pending → Live → SoftExpired → HardExpired`, only forward.
- **Soft expiry:** happens when the predicate fires. Billing stops, and the segment's pieces still count for solutions.
- **Hard expiry:** happens after a grace period `G`, which must exceed the reorganization and archiving depth, and through the rate limiter. The segment then leaves the live set.
- **Rate limit:** at most a fraction `x` of live data hard-expires per era of 2,016 blocks, first in, first out. Effective space then falls by at most `(1 − φ) · x` per era, which the solution-range adjustment absorbs.
- **Live-set versions:**
  - The live set changes only at era boundaries, as version `v`, with a commitment (a Merkle root over the ordered list of live data segments) stored in runtime state.
  - **Every version's root is kept**, because a data slot stays valid for as long as its segment counts, whatever version it was filled at (Section 5). That is 32 bytes per era, about 83 KB a year. Full nodes reconstruct any version's list from the history of status changes. The current list is a bitmap over data segment indices, 66 KB at 541,000 segments.
  - Version `v` applies to slots filled from a fixed number of blocks after its creation, giving farmers time to switch.

### 5. Plotting and piece selection

- **Separate counters.** `history_size` counts block-history segments only; data segments never increase it. If they did, a single large write could expire every sector at once. A write of many times the current history (about 1,500 segments) would multiply `history_size` accordingly and force a whole-network replot.
  - Sector expiry (`derive_expiration_history_size`) and the recent-segment rule stay as today, on block history.
- **Split of each sector.** A fixed share `φ` of a sector's piece offsets is drawn from block history exactly as today (`derive_piece_index` with `history_size`). The remaining offsets are **data slots**.
- **Data slots.** Data slot `o` of sector `S`, at live-set version `v`, holds:

  ```text
  live_v[ hash(S, o, v) mod |live_v| ]   → a live data segment, then a piece within it by the same hash
  ```

  `v` is the version the slot was last filled at. It is stored per record in the sector's record metadata.
- **A data slot counts while its segment counts.** A slot filled at version `v` counts for solutions as long as the segment it points to is `Live`, `Plotted`, or `SoftExpired`, however old `v` is. There is no forced refresh.
- **Dead slots.** A slot whose segment has hard-expired, been demoted (AIP-6), or which was left empty, stops counting. The farmer may **refill** it at the current version (Section 6), when the slot's expected rewards justify the encoding.
- **How new data is replicated.** New data reaches plots through newly plotted sectors, whose data slots use the current version, and through refilled dead slots. Both are paid for by the replication charge `E` (Section 8). Replication speed is thus bounded by the network's plotting capacity, which AIP-6's write quota reflects.
- **Why no forced refresh.** An earlier draft let a slot count only within `L` versions of the current one. Since a slot's piece depends on its version, every data slot would then be re-encoded every `L + 1` versions. PoC-1 measured 0.31 s per record on 4 vCPU, the same as plotting. At `L` = 8 this costs about 17 s per sector per era, about 230 times the network's realized plotting effort, and a whole-sector rewrite of about 1 GiB each time. That is about 8 TiB of writes a day for a farmer with 10 TiB of plots.

### 6. Record replacement

- A record's encoding depends only on its sector and offset, so a farmer can re-encode just the records it refills. Records that are kept are not touched.
- It then rewrites the sector file. The file is laid out by s-bucket, so every refill means about 1 GiB of sequential writing per sector, whatever the number of records refilled. Farmers should batch refills per sector.
- **Measured in PoC-1** (`subspace-farmer-components::replacement`, 4 vCPU):
  - 0.31 s per refilled record, the same as plotting;
  - about 0.5 s per 200-record sector to extract kept records and rewrite, in memory;
  - for a 1,000-record sector, refilling 10%, 25%, or 50% of its records costs about 34, 80, or 158 s, against about 270–310 s to plot it.
- Writing and deleting share this one operation: a dead slot is refilled with a newly written piece, so one encoding both reclaims space and adds a replica.

### 7. Verification

- A solution for a data slot carries the slot's version `v`.
- The verifier:
  - recomputes the piece from `(sector, offset, v)`, using version `v`'s live list;
  - checks that version `v`'s root is known and is not newer than the current version;
  - checks that the piece's segment is `Live`, `Plotted`, or `SoftExpired` at the block's height;
  - then verifies the record against that segment's commitment, as today.
- History slots verify exactly as today.
- **Where the checks run.**
  - The liveness check needs runtime state, so for blocks it runs in the stateful block import, not in the stateless verifier.
  - For votes it runs in `pallet-subspace`.
  - Light clients and SNARKs check liveness with Merkle proofs against the version roots.

### 8. Fees

A write into the data class pays two parts.

**1. Storage escrow `P`.** `P` is the current per-byte storage fee times the size, i.e. the permanent price, because the predicate might never fire.
- The escrow streams to farmers as a decaying perpetuity with annual discount factor `δ`. Between times `t1` and `t2` it pays `P · (δ^(t1−t0) − δ^(t2−t0))`.
- At hard expiry `t_r`, the remainder `P · δ^(t_r−t0)`, minus a minimum fee, is refunded to the refund account.
- Proposed `δ = 0.95` per year. Drive prices fell about 14.3% a year from 2009 to 2022 (Backblaze), and `δ = 0.95` leaves about ten points of margin below that trend.

**2. Replication charge `E`, non-refundable.** `E` is the target replication times the cost of encoding one record, times the number of records.
- `E` goes to a replotting pool. The pool pays farmers in proportion to their solutions from data slots filled at versions at or after the write.
- Without `E`, a write-then-release cycle would make the network re-encode at almost no cost to the writer: holding data for a month refunds about 99.6% of `P`.
- At replication 41, one TiB of source data needs about 88 million record encodings, 122–257 high-end GPU-hours.

The storage-fee formula uses live data size in place of total history size for the data class, so the price falls as data is released.

### 9. Parameters

| Parameter | Proposed | Note |
|---|---|---|
| `φ` (history share of a sector) | 0.5 | history replication stays above 8,900× today; data capacity about 64 TiB at replication 25 |
| `x` (hard-expiry rate) | 10% of live data per era | effective space falls at most 5% per era. It also caps how many data slots can die per era: refilling all of them at 10% would cost about 15 s per sector per era, so `x` should be lowered as live data approaches capacity. Refills are optional, and actual expiry is expected far below the cap |
| `G` (grace before hard expiry) | one era | above reorganization and archiving depth |
| Live-set version period | one era | |
| `δ` | 0.95 per year | escrow discount |
| Replication target for `E` | 25 | the storage fee's `MIN_REPLICATION_FACTOR` |

## Rationale

- **Write-time predicates, not deletion transactions.** Data that others rely on stays safe, and data meant to expire cannot be kept at the network's expense. Permanence remains the default, as `Never`.
- **Segment granularity.** Erasure-coded parity spans a whole segment, so expiring part of one breaks its coding. Large objects waste little to padding: an 8 GiB object wastes under 1.5%. Small objects should use `Never` or be batched under one predicate instance.
- **Separate counters and a fixed `φ`.** These keep block history's replication and sector expiry independent of how much data is written. They also prevent the expiration storm described in Specification 5.
- **Versioned live set without forced refresh.** Plots change only when farmers replot. Released data drops out of plots when its segment hard-expires and the slot stops counting. New data enters through new sectors and refilled dead slots, paid for by `E`. Forcing every slot to be refreshed within a lag was measured to cost far more than the network's plotting capacity (Section 5).
- **A non-refundable replication charge.** It prices the real cost of writing in PoAS, the encodings, and removes the cheap write-then-release cycle.

## Backward compatibility

- **Hard fork:** both the runtime and the client change.
- **Existing segments** are `V0`, which means `History` with `Never`. Existing sectors hold only history pieces and stay valid until they expire as today.
- **New sectors** after activation use the `φ` split. Farmers who plot no data slots lose only the data share of their sectors' value.
- **Farmers** must upgrade to plot data slots and to replace records. The node keeps live-set roots and version history.

## Security considerations

- **Capacity.** Live data is bounded by `(1 − φ)` × network space / replication target. The storage fee rises as free capacity shrinks, as it does today.
- **Expiration storm.** Avoided by the separate counters (Specification 5).
- **Space drops.** Bounded by the rate limit `x`, plus the grace period `G`. The firing of a predicate is chain state and can be reverted by a reorganization; hard expiry waits until it cannot be.
- **Known expiry schedules.** `AtHeight` predicates are public, and an attacker knows when its own `OnRelease` objects will fire.
  - It can choose sector identities, without plotting, whose data slots avoid soon-expiring segments.
  - The edge is at most the data share times the fraction expiring over a sector's life.
  - Honest farmers can use public schedules too, so the asymmetry is limited to an attacker's own objects.
- **Data availability.** A withheld blob would create segments that no farmer can plot. Segments therefore stay `Pending`, unselectable, until availability is confirmed. The confirmation mechanism is specified in AIP-6.
- **Deletion is not erasure.** Released data may persist in farmers' plots and caches until replaced. The protocol stops requiring and rewarding its storage; it does not guarantee it is gone. Data that must become unreadable must be encrypted with keys managed off chain.

## Costs

| Item | Cost |
|---|---|
| Runtime state | status per data segment; a live-set root per era; a bitmap of 541,000 segments (64 TiB) is about 66 KB |
| Verification | one liveness lookup and one version check per data-slot solution; Merkle proofs for light clients |
| Farmers | refilling dead slots: 0.31 s per record on 4 vCPU (PoC-1; about 5–10 ms on a high-end GPU) plus a whole-sector rewrite of about 1 GiB, batched per sector |
| Runtime | one live-set root per era (32 bytes, kept forever); a bitmap of data segment status |
| Writers | storage escrow `P` (mostly refundable on release) plus replication charge `E` (non-refundable) |

## Reference implementation (plan)

1. **`subspace-core-primitives`:**
   - `DataSegmentHeader`, `DataSegmentIndex`, `RetentionPredicate` (prototyped in PoC-1 as `subspace-data-segments`);
   - data-slot piece derivation;
   - the data-slot check (prototyped in PoC-1).
2. **`subspace-archiving`:**
   - data segments built from blobs;
   - padding by predicate instance.
3. **`pallet-subspace`:**
   - segment status;
   - live-set versions and roots;
   - the rate limiter and grace period;
   - liveness checks for votes;
   - release sources (`Owner`, plus an interface for allow-listed pallets).
4. **`pallet-transaction-fees`:**
   - escrow with `δ` streaming and refund;
   - the replication charge and replotting pool;
   - live-size fee formula.
5. **`sc-consensus-subspace`:** liveness and version checks in block import.
6. **Farmer:**
   - data slots in plotting;
   - record metadata with versions;
   - record replacement and sector rewrite;
   - caches dropping released pieces.
7. **Rollout:** local testnet with synthetic writes and releases (rate limit, refills, capacity), then a public testnet, an audit, and mainnet activation.

## Open questions

1. **Data availability** of blobs before `Live`: addressed by AIP-6 (Data Domain attestation, then sampling; `Plotted` by solutions; demotion).
2. **`φ`:** history replication against data capacity. Should it adjust with demand?
3. **The replotting pool:** how to attribute replotting rewards robustly to new sectors and refilled slots, and how fast `E` can buy replication given plotting capacity.
4. **The network's plotting capacity,** as opposed to its realized rate. It decides how fast `E` can buy replication.
5. **Escrow currency and AI3 price exposure** (research proposal Section 7.3.7).
6. **Composition of predicates** (`Any`, `All`), and the governance of source allow-listing.

## References

- Code facts from `autonomys/subspace` `main` (`derive_piece_index`, `derive_expiration_history_size`, `verify_solution`, `write_sector`, `pallet-transaction-fees`, runtime constants), read on 2026-12-05.
- Mainnet data read on 2026-12-05 through `rpc-0.mainnet.autonomys.xyz`: solution range, segment headers, block solutions.
- EthStorage, [storage-contracts-v1](https://github.com/ethstorage/storage-contracts-v1): storage priced as a discounted perpetuity.
- Backblaze, hard-drive cost per gigabyte, 2009–2022.

---

## 中文摘要

**AIP-3：保留谓词——写入时约定删除条件（草案）**

- **改什么**：
  - 写入 Autonomys 的数据可以在写入时声明“何时可以不再保存”：`Never`、`OnRelease`（由数据所有者或白名单 pallet 释放）、`AtHeight`。现在的永久历史就是 `Never` 这个特例。
  - 新增“数据段”类别，有独立的头链和编号（`DataSegmentHeader`），删除条件写在数据段头里；区块历史的段头、编号和 piece 编号完全不变（PoC-1 已验证）。
  - 新增“带版本的活数据集合”，每个 era 更新一次，带 Merkle 根，并对硬过期限速。
  - 新增“单条记录替换”，让 farmer 只重编码需要重填的记录。
  - 区块历史的归档和扇区过期都不变。
- **为什么**：
  - 很多数据有自然的终点：已 peg-out 的数据、条件已满足的 WE 密文、过了挑战期的数据、所有者想删除的数据。
  - 网络能容纳的这类数据很少：按当前约 6.4 PiB 的规模，复制 25 倍时约 64 TiB。
  - PoAS 里只有绘图才能复制数据，而全网现在每天只绘约 6,000–14,000 个扇区，没有付费机制，新数据要一年以上才能复制到位。
- **关键规则**：
  - 数据段不计入 `history_size`，否则一次大写入会让全部扇区同时过期。
  - 每个扇区固定 φ（建议 0.5）的槽位取自区块历史，其余是数据槽位，映射到当时版本的活数据集合。
  - 数据槽只要所指的段还计分（Live、Plotted、SoftExpired）就一直有效，**不强制刷新**；段硬过期、被降级或槽为空时才失效，由 farmer 自行决定是否重填。原来的“落后 L 个版本就失效”的规则被 PoC-1 实测否定：它等于每个数据槽每 L+1 个版本重编码一次，成本约为全网实际绘图量的 230 倍。
  - 重填只重编码这些记录（实测每条 0.31 秒，与绘图相同），但每次都要重写整个扇区（约 1 GiB），所以应按扇区批量进行。写入和删除共用这一个操作。
  - 新数据通过新绘制的扇区和重填的死槽获得复制，由复制费 E 支付，速度受全网绘图能力限制。
  - 运行时保留每个 era 的活数据集合根（每年约 83 KB）。
  - 验证时检查该版本的根是否已知、数据段是否仍然计分；区块在区块导入时检查，投票在 runtime 里检查。
- **费用**：
  - 存储托管 P：按 δ = 0.95/年 逐步付给 farmer，释放时退还剩余部分；
  - 复制费 E = 目标复制倍数 × 编码成本，不退款，进入重绘奖励池。没有 E，“写入后再释放”几乎不花成本就能让全网重编码。
- **兼容性**：硬分叉。现有段视为 `History` / `Never`；现有扇区照常有效，直到按现有规则过期。
- **待定**：写入数据在变成 Live 之前如何确认可用；φ 的取值；硬过期限速 x 与重填能力的关系；重绘奖励如何稳妥地归属；全网实际的绘图能力；托管用什么币种计价。
