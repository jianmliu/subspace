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
  - The network now plots only about 6,000–14,000 sectors a day, roughly one high-end GPU's work (`analysis/plot_throughput/`, from sampled block solutions). This is a low point, not a capacity: while space grew to 562.5 PiB in early 2025, it added about 1.4 × 10^7 sectors a day over 30 days ([`aip-6-analysis/space_history`](./aip-6-analysis/space_history/)). AIP-6 therefore ties its write quota to the measured rate.
  - Without a paid mechanism, newly written data would take more than a year to reach replication.

## Specification

### 1. Segment classes, header version, and piece-index namespaces

```text
enum SegmentHeader {
    V0 { segment_index, segment_commitment, prev_segment_header_hash, last_archived_block },  // unchanged
    V1 { segment_index, segment_commitment, prev_segment_header_hash, kind: SegmentKind },
}
enum SegmentKind {
    History { history_index: SegmentIndex, last_archived_block },
    Data { data_index: SegmentIndex, retention: RetentionPredicate, object: [u8; 32], owner_refund: AccountId },
}
```

- `V0` means `History` with `history_index = segment_index` and retention `Never`, so all existing history keeps its meaning.
- `segment_index` remains the global ordinal along the `SegmentHeader` hash chain; `history_index` and `data_index` count monotonically within each class.
- **Disjoint `PieceIndex` namespaces.** The high bit (`bit 63`) of the 64-bit `PieceIndex` selects the class: `0` for `history_index * 256 + position` (unchanged from today), and `1` for `(1 << 63) | (data_index * 256 + position)`. Without separate class indices, `derive_piece_index` modulo `history_size * 256` would map history slots onto data segments as soon as the first data segment was archived.
- A data segment archives no block.
- A segment never mixes the two classes, and a data segment holds one predicate instance. The archiver pads and closes a data segment when the next blob's predicate differs.
- Headers stay in the hash chain forever. Expired ones are only marked expired in runtime state.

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
- **Soft expiry:** happens at time `t_s` when the predicate fires. Escrow billing stops at `t_s` (locking the refundable remainder), and the segment's pieces still count for solutions until hard expiry.
- **Hard expiry:** happens after a grace period `G`, which must exceed the reorganization and archiving depth, and through the rate limiter. The segment then leaves the live set, and the locked refund is paid out.
- **Rate limit:** at most a fraction `x` of live data hard-expires per era of 2,016 blocks, first in, first out. Effective space then falls by at most `(1 − φ) · x` per era, which the solution-range adjustment absorbs.
- **Live-set versions:**
  - The live set changes only at era boundaries, as version `v`, with a commitment (a Merkle root over the ordered list of live data segments, alongside a paged rank-select bitvector in runtime storage) stored in runtime state.
  - Old roots and paged bitvectors are kept for as long as sectors may reference them.
  - Version `v` applies to verification from `D_v` blocks after its creation (`D_v ≥ 100`, the confirmation and archiving depth; proposed `100` blocks), ensuring `live_v` is final across all unarchived forks and giving farmers time to switch.

### 5. Plotting and piece selection

- **Separate counters.** `history_size` counts block-history segments (`history_index`) only; data segments never increase it. If they did, a single large write could expire every sector at once. A write of many times the current history (about 1,500 segments) would multiply `history_size` accordingly and force a whole-network replot.
  - Sector expiry (`derive_expiration_history_size`) and the recent-segment rule stay as today, on block history.
- **Split of each sector.** Offsets `piece_offset < ⌊φ · max_pieces_in_sector⌋` are **history slots**, drawn from block history via `derive_piece_index` with `history_size` (scaling the interleaved recent-history prefix to `⌊φ · max_pieces_in_sector⌋`). Offsets `piece_offset ≥ ⌊φ · max_pieces_in_sector⌋` are **data slots**.
- **Data slots.** Data slot `o` of sector `S`, at live-set version `v`, holds:

  ```text
  live_v[ hash(S, o, v) mod |live_v| ]   → a live data_index, then a piece within it by the same hash
  ```

  `v` is the version the slot was last filled at. It is stored per record in the sector's `RecordMetadata`.
- **Refresh rule.** A data slot whose version is more than `L` versions behind the current active version no longer counts for solutions. Farmers must therefore refresh data slots at least every `L` eras. Refreshing replicates newly written data and drops released data.

### 6. Record replacement and version-bound encoding

- **Version- and commitment-bound `PosSeed`.** For history slots, `derive_evaluation_seed(sector_id, piece_offset)` is unchanged. For data slots, the proof-of-space seed binds the live-set version and record commitment:

  ```text
  pos_seed_data = blake3("autonomys-data-slot-v1" ‖ sector_id ‖ piece_offset ‖ v ‖ record_commitment)
  ```

  Because Subspace masks chunks by XOR (`chunk ⊕ H(pos_proof)`), leaving `pos_seed` independent of `v` and `record_commitment` would let a farmer plot pure PoSpace masks once onto disks, hold a single unencoded copy of the live data set on fast storage, XOR on the fly at audit time without ever replotting, collect replotting rewards without encoding, and fake `Plotted` replicas.
- **Single-record locality.** Each data slot's `pos_seed_data` still depends only on that slot's `(S, o, v, record_commitment)`, so a farmer re-encodes just the records it refreshes (`WgpuDevice` on GPU already takes a per-record `PosSeed` without shader changes).
- **Crash-safe sector rewrite.** After re-encoding the refreshed records, the farmer writes the updated s-bucket layout to a spare staging sector slot (copy-on-write, about 1 GiB sequential write) before atomically swapping metadata.
- Measured with Subspace's plotting benchmark on 4 vCPU (0.258 s per piece), refreshing 10–50% of a sector's data slots costs 13–64 s of CPU, against 258 s to replot the whole sector.
- Writing and deleting share this one operation: a dead slot is refilled with a newly written piece, so one encoding both reclaims space and adds a replica.

### 7. Verification

- A solution for a data slot carries the slot's version `v`.
- The verifier:
  - checks that `v` is active and within `L` versions of the current active version;
  - recomputes `(data_index, position)` from `(sector, offset, v)` using version `v`'s live list;
  - checks that `data_index` is `Live` or `SoftExpired` at the block's height;
  - verifies the proof of space against `pos_seed_data` (which uses `v` and `solution.record_commitment`, adding zero extra inputs to `verify_solution`);
  - then verifies the record against that segment's commitment, as today.
- History slots verify exactly as today.
- **Where the checks run.**
  - Because `D_v ≥ 100`, recent `live_v` lists are finalized and cached in the client's auxiliary store; liveness at the block's height runs in stateful block import.
  - For votes it runs in `pallet-subspace` using two storage reads against version `v`'s paged rank-select bitvector (4 KiB bit pages plus a 2 KiB superblock prefix-sum index).
  - Light clients and SNARKs check liveness and index selection with Merkle proofs against the version roots.

### 8. Fees

A write into the data class pays two parts.

**1. Storage escrow `P`.** `P` is the current data-class per-byte storage fee times the padded size, i.e. the permanent price, because the predicate might never fire.
- The escrow streams to farmers as a decaying perpetuity with annual discount factor `δ` (tracked in `O(1)` runtime work via share units `P / δ^t0`). Between times `t1` and `t2` before soft expiry it pays `P · (δ^(t1−t0) − δ^(t2−t0))`.
- Billing stops at soft expiry `t_s`, locking the remainder `P · δ^(t_s−t0)` (minus a minimum fee) so a congested hard-expiry rate-limit queue cannot overcharge released data; the locked remainder is refunded to the refund account when the segment reaches hard expiry.
- Proposed `δ = 0.95` per year. Drive prices fell about 14.3% a year from 2009 to 2022 (Backblaze), and `δ = 0.95` leaves about ten points of margin below that trend.

**2. Replication charge `E`, non-refundable.** `E` is the target replication times the cost of encoding one record, times the number of records.
- `E` goes to a replotting pool and streams uniformly over the next `L` eras, paying farmers in proportion to their solutions from data slots filled at versions at or after the write.
- Without `E`, a write-then-release cycle would make the network re-encode at almost no cost to the writer: holding data for a month refunds about 99.6% of `P`.
- At replication 25, one TiB of source data needs about 54 million record encodings (about 75–156 high-end GPU-hours; 88 million at replication 41).

**Fee split in `pallet-transaction-fees`.** `TotalSpacePledged` is partitioned into `φ · TotalSpacePledged` for block history and `(1 − φ) · TotalSpacePledged` for the data class (with live data size in place of `history_size`), so neither class double-counts pledged space and data prices fall as data is released.

### 9. Parameters

| Parameter | Proposed | Note |
|---|---|---|
| `φ` (history share of a sector) | 0.5 | history replication stays above 8,900× today; data capacity about 64 TiB at replication 25 |
| `x` (hard-expiry rate) | 10% of live data per era | effective space falls at most 5% per era |
| `G` (grace before hard expiry) | one era | above reorganization and archiving depth |
| Live-set version period | one era | |
| `D_v` (version activation delay) | 100 blocks | matches confirmation and archiving depth |
| `L` (refresh lag) | 8 versions | about 27 hours; trades refresh work against how fast new data is replicated |
| `δ` | 0.95 per year | escrow discount; stops accruing at soft expiry |
| Replication target for `E` | 25 | the storage fee's `MIN_REPLICATION_FACTOR`; streamed over `L` eras |

## Rationale

- **Write-time predicates, not deletion transactions.** Data that others rely on stays safe, and data meant to expire cannot be kept at the network's expense. Permanence remains the default, as `Never`.
- **Segment granularity.** Erasure-coded parity spans a whole segment, so expiring part of one breaks its coding. Large objects waste little to padding: an 8 GiB object wastes under 1.5%. Small objects should use `Never` or be batched under one predicate instance.
- **Separate counters and a fixed `φ`.** These keep block history's replication and sector expiry independent of how much data is written. They also prevent the expiration storm described in Specification 5.
- **Versioned live set with a refresh lag.** Plots change only when farmers replot. A lag after which stale data slots stop counting is the only way, without forced expiry, to bring new data into plots and to drop released data from them.
- **A non-refundable replication charge.** It prices the real cost of writing in PoAS, the encodings, and removes the cheap write-then-release cycle.

## Backward compatibility

- **Hard fork:** both the runtime and the client change.
- **Existing segments** are `V0`, which means `History` with `Never`. Existing sectors hold only history pieces and stay valid until they expire as today.
- **New sectors** after activation use the `φ` split. Farmers who plot no data slots lose only the data share of their sectors' value.
- **Farmers** must upgrade to plot data slots and to replace records. The node keeps live-set roots and version history.

## Security considerations

- **Capacity.** Live data is bounded by `(1 − φ)` × network space / replication target. The storage fee rises as free capacity shrinks, as it does today.
- **Expiration storm.** Avoided by the separate counters and disjoint `PieceIndex` namespaces (Specification 1 and 5).
- **Mask reuse and lazy XOR.** Excluded by binding `(v, record_commitment)` into `pos_seed_data` (Specification 6): a farmer cannot precompute PoSpace masks once and XOR them at audit time against a single unencoded copy of the live data set.
- **Space drops.** Bounded by the rate limit `x`, plus the grace period `G`. The firing of a predicate is chain state and can be reverted by a reorganization; hard expiry waits until it cannot be, while billing stops at soft expiry so rate-limiter queues never overcharge writers.
- **Known expiry schedules.** `AtHeight` predicates are public, and an attacker knows when its own `OnRelease` objects will fire.
  - It can choose sector identities, without plotting, whose data slots avoid soon-expiring segments.
  - The edge is at most the data share times the fraction expiring over a sector's life.
  - Honest farmers can use public schedules too, so the asymmetry is limited to an attacker's own objects.
- **Data availability.** A withheld blob would create segments that no farmer can plot. Segments therefore stay `Pending`, unselectable, until availability is confirmed. The confirmation mechanism is specified in AIP-6.
- **Deletion is not erasure.** Released data may persist in farmers' plots and caches until replaced. The protocol stops requiring and rewarding its storage; it does not guarantee it is gone. Data that must become unreadable must be encrypted with keys managed off chain.

## Costs

| Item | Cost |
|---|---|
| Runtime state | status per data segment; per active version (`L` + buffer): a Merkle root plus a paged rank-select bitvector (~68 KiB at 541,000 segments, 2 storage reads per vote check) |
| Verification | one liveness lookup and one version check per data-slot solution (`pos_seed_data` adds zero extra inputs); Merkle proofs for light clients |
| Farmers | record replacement: re-encoding refreshed records (0.258 s per record on 4 vCPU, about 5–10 ms on a high-end GPU, no GPU shader changes) plus a copy-on-write sequential sector rewrite |
| Writers | storage escrow `P` (billing stops at soft expiry; remainder refunded at hard expiry) plus replication charge `E` (non-refundable) |

## Reference implementation (plan)

1. **`subspace-core-primitives`:**
   - `SegmentHeader::V1`, `SegmentKind` (`history_index` / `data_index`), `RetentionPredicate`, disjoint `PieceIndex` high-bit namespace;
   - data-slot piece derivation and `pos_seed_data`;
   - the refresh check.
2. **`subspace-archiving`:**
   - data segments built from blobs;
   - padding by predicate instance and crash-safe recovery across mixed segment classes.
3. **`pallet-subspace`:**
   - segment status;
   - live-set versions, roots, `D_v` activation delay, and paged rank-select bitvectors;
   - the rate limiter and grace period;
   - liveness checks for votes;
   - release sources (`Owner`, plus an interface for allow-listed pallets).
4. **`pallet-transaction-fees`:**
   - share-unit escrow with `δ` streaming, soft-expiry lock, and hard-expiry refund;
   - the replication charge and `L`-era streaming replotting pool;
   - `φ` / `(1 − φ)` pledged-space split and live-size fee formula.
5. **`sc-consensus-subspace`:** auxiliary-store cache of finalized `live_v` lists and liveness/version checks in block import.
6. **Farmer:**
   - data slots in plotting;
   - record metadata with versions;
   - copy-on-write record replacement and sector rewrite;
   - caches dropping released pieces.
7. **Rollout:** shipped together with AIP-6 as a storage hard fork after AIP-2; local testnet with synthetic writes and releases (rate limit, refresh, capacity), then a public testnet, an audit, and mainnet activation.

## Open questions

1. **Data availability** of blobs before `Live`: addressed by AIP-6 (Data Domain attestation, then sampling; `Plotted` by solutions; demotion).
2. **`φ`:** history replication against data capacity. Should it adjust with demand?
3. **`L` and the replotting pool:** refresh work against replication latency, and fine-tuning the streaming schedule of `E`.
4. **The network's plotting capacity,** as opposed to its realized rate. It decides how fast `E` can buy replication. History shows a realized rate of up to about 3 × 10^7 sectors a day in late 2024 (AIP-6 analysis); AIP-6 measures the rate on chain rather than assuming it.
5. **Escrow pricing scale and AI3 price exposure** (research proposal Section 7.3.7): using the full `CreditSupply` in `pallet-transaction-fees` over 64 TiB prices `P` at about 15,250 AI3 per GiB upfront, so the data class may warrant its own numerator scale.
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
  - 新增“数据段”类别，删除条件写进新的段头版本 `SegmentHeader::V1`；历史段与数据段各自维护独立的类内序号（`history_index` / `data_index`），并在 64 位 `PieceIndex` 最高位区分命名空间，避免历史槽位抽中数据段。
  - 新增“带版本的活数据集合”，每个 era 更新一次（延迟 `D_v = 100` 块确认后激活），带 Merkle 根与分页位图索引，并对硬过期限速。
  - 新增“绑定版本与承诺的单条记录替换”，让 farmer 只重编码需要刷新的记录并以写时复制方式安全落盘。
  - 区块历史的归档和扇区过期都不变。
- **为什么**：
  - 很多数据有自然的终点：已 peg-out 的数据、条件已满足的 WE 密文、过了挑战期的数据、所有者想删除的数据。
  - 网络能容纳的这类数据很少：按当前约 6.4 PiB 的规模，复制 25 倍时约 64 TiB。
  - PoAS 里只有绘图才能复制数据，而全网现在每天只绘约 6,000–14,000 个扇区（这是低谷，不是上限：2024 年底空间增长期最快每天约 3,000 万个），没有付费机制，新数据要一年以上才能复制到位。
- **关键规则**：
  - 数据段不计入 `history_size`，否则一次大写入会让全部扇区同时过期。
  - 每个扇区前 `⌊φ · max_pieces_in_sector⌋`（建议 φ = 0.5）的槽位取自区块历史，其余是数据槽位，映射到当时版本的活数据集合。
  - 数据槽位的 PoSpace 种子绑定 `(sector_id, piece_offset, v, record_commitment)`，防止攻击者在机械盘存一次性纯掩码、单块 SSD 存明文实时异或来逃避重绘并伪造 `Plotted`；GPU 端无需修改着色器即可支持。
  - 数据槽位落后超过 L 个版本（建议 8）就不再计入，迫使 farmer 刷新。刷新时只重编码这些记录：10–50% 的槽位需 13–64 秒 CPU，而整扇区重绘要 258 秒。写入和删除共用这一个操作。
  - 验证时检查数据段是否仍然存活、版本是否在范围内；区块在区块导入时检查，投票在 runtime 里通过分页 rank-select 位图（2 次存储读）检查。
- **费用**：
  - 存储托管 P：按 δ = 0.95/年（份额记账 `O(1)` 结算）逐步付给 farmer，**软过期时刻立即停止计费**并锁定退款额，硬过期移出集合时退还，防止限速队列拥堵多扣费；`TotalSpacePledged` 按 φ 与 `1 − φ` 分别计入历史类与数据类费率公式；
  - 复制费 E = 目标复制倍数 × 编码成本，不退款，在随后 L 个 era 内均匀释放进重绘奖励池。没有 E，“写入后再释放”几乎不花成本就能让全网重编码。
- **兼容性**：硬分叉（建议与 AIP-6 合并在 AIP-2 之后实施）。现有段视为 `History` / `Never`；现有扇区照常有效，直到按现有规则过期。
- **待定**：写入数据在变成 Live 之前如何确认可用（见 AIP-6）；φ 和 L 的取值；全网实际的绘图能力；数据类押金分子系数校准及计价币种。
