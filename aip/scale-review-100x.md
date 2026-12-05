# Scale Review: Can the AIP Series Grow 100×?

| | |
|---|---|
| **Covers** | AIP-1 (revision draft, v0.2) and AIP-2 to AIP-7, as on `main` on 2026-12-05 |
| **Author** | Jianming Liu |
| **Status** | Review notes for the drafts |
| **Calculations** | [`scale-review/scale_check.py`](./scale-review/scale_check.py), output in [`scale_check_output.txt`](./scale-review/scale_check_output.txt) |

## 1. Question and method

The question is whether the designs still hold if the network grows by a factor of 100. "100×" is read along three axes, because they fail in different places:

- **Space:** pledged space and the number of farmers, from about 6.4 PiB to about 640 PiB. Mainnet was at 562.5 PiB in early 2025, so this is close to a size the network has already reached.
- **Data:** bytes written into and held in AIP-3 data segments and the AIP-4 Data Domain.
- **Participants:** sampling nodes (AIP-7), storage operators and their stakes (AIP-4, AIP-5), stakers (AIP-1).

All figures use the drafts' own parameters and the mainnet snapshot they quote. The script reproduces every number in this review.

## 2. Summary

**As a whole, the series does not scale 100× yet.** The blockers are few and specific, and most have a direct fix.

| AIP | Space ×100 | Data ×100 | Participants ×100 | Limit |
|---|---|---|---|---|
| 1 (vote rewards, v0.2) | on-chain cost fine; estimate degrades | — | fine | `V(p)` for small farmers; era settlement |
| 2 (beacon challenges) | fine (was: overflows; fixed, Section 4) | — | fine | — |
| 3 (retention predicates) | fine | **no** | fine | capacity bound (runtime work: fixed, Section 6) |
| 4 (Data Domain) | — | bounded by stake | conditional | per-object challenges; domain state |
| 5 (BTC stake) | — | — | **no** | ciphertexts fill the data class |
| 6 (blob ingestion) | fine (evidence: fixed, Section 3) | **no** | fine | capacity bound (commitments in history and evidence rate: fixed, Sections 3 and 5) |
| 7 (sampling) | fine | conditional (custody per node is `r_c × 2.4 × W / n`) | fine (serving: fixed, Section 7) | every node samples every segment: serving fixed with custody; sampling stays 0.04% of writes |

Recommended order of work:

1. ~~Change the AIP-2 fork-weight type (Section 4).~~ Done: AIP-2 now uses `(2^96 − 1) / max(solution_range, 1)`.
2. ~~Move AIP-6 record commitments out of block history (Section 5).~~ Done: blocks carry segment commitments only, with a consistency check and a fraud proof.
3. ~~Give AIP-6, and AIP-1's `V(p)`, a measurement channel whose rate grows with the data (Section 3).~~ Done for AIP-6 with storage tickets; AIP-1 keeps votes, with its window scaled to the network (Section 3).
4. ~~Add sample assignment and column custody to AIP-7 (Section 7).~~ Done: row custody by stratum, samples routed to custodians, full sampling kept for block authors.
5. ~~State how AIP-3 and AIP-6 spread their per-era work (Section 6).~~ Done: AIP-3 Section 4a and AIP-6 Section 5.7.

## 3. Solutions are a fixed-bandwidth measurement

**Status: fixed for AIP-6; not applicable to AIP-1.**
- **AIP-6.** Section 5.4 now adds storage tickets: the consensus audit at a wider range, set each era from the measured plotting rate and the live set, counted only for blobs not yet `Recoverable` (the per-segment milestone AIP-6 now has).
  - Each segment gets about 48 tickets, enough for the per-segment `Recoverable` bound, by the time it reaches two copies per piece, whatever the size of the network; the total is about 96 tickets per segment written, so it follows the write rate.
  - Stage E1 carries tickets in blocks, up to about 0.28 TiB a day of writes. Stage E2 keeps them off chain, at about 3.8 GiB a day per node at 10 TiB a day.
  - Tickets only promote; demotion still uses consensus solutions.
  - Figures: [`aip-6-analysis/tickets`](./aip-6-analysis/tickets/).
- **AIP-1.** The same channel does not fit `V(p)`. Tickets are voluntary, and a farmer gains weight by reporting fewer of them, so they would be under-reported. AIP-1 keeps paid votes as its measure, and its EMA window and `V_min` must be set relative to network size.

The analysis below is kept as the reason for the change.

The chain produces about 157,000 solutions a day: 14,400 blocks, each with about 9.93 votes. About 72,000 of them come from data slots at `φ` = 0.5 (AIP-6 Section 5.4). That number is set by the block rate and the expected votes per block. It does not grow with space or with data. Every mechanism that measures something by counting solutions therefore gets 100 times less evidence per item when the measured set grows 100 times.

**AIP-6 `Plotted` and demotion.** Expected hits per day are `72,000 × f_b × n_b / N`:

| Live segments `N` | Hits per segment per day, `f_b` = 1 | `f_b` = 0.1 | Days to a first hit per segment (`f_b` = 1 / 0.1) |
|---|---|---|---|
| 541,000 (today's capacity) | 0.133 | 0.013 | 8 / 75 |
| 54,100,000 (100×) | 0.0013 | 0.00013 | 751 / 7,514 |

- `h_seg = 1` requires every segment to be hit at least once, so at 100× a blob of any size takes years to become `Plotted`.
- Demotion requires positive evidence of under-replication. With so few hits, the upper bound of `ρ_b` stays above `ρ_D`, and withholding goes undetected.
- The problem exists already at today's size: `f_b` grows only 0.1–0.2% a day at the current plotting rate, so most blobs sit near the `f_b` = 0.1 column for months.
- **AIP-5** counts a stake only once its ciphertext segments are `Recoverable`, so it inherits the delay, and worse: `Recoverable` needs per-segment evidence, which accumulates more slowly than blob-wide evidence.

**AIP-6 plotting-rate estimator.** Unaffected. If plotting grows with space, the share of solutions from fresh sectors stays the same, and so does the estimator's precision.

**AIP-1 `V(p)`.** A farmer with 1/20,000 of the space earns about 7 votes a day today. At 100× more farmers, a farmer in the same position earns about 0.07 a day. A multi-week EMA then holds one or two votes and mostly measures luck. If `V_min` is set to keep the EMA stable, it binds for more farmers, and those farmers need more stake per terabyte for full weight, which works against the density cap's purpose. The window `N` and `V_min` need to be set relative to network size.

**Fix.** Add a second evidence channel outside consensus:
- storage proofs at a lower difficulty than votes, carrying no fork weight;
- submitted in batches or aggregated;
- with a rate set from the hits each segment needs.

The evidence then grows with the data. Raising `EXPECTED_VOTES_PER_BLOCK` instead is limited by `CurrentBlockVoters`, a single storage value read and written in full on every vote, which costs quadratic work per block.

## 4. AIP-2: fork weight overflows `u128`

**Status: fixed in the AIP-2 draft.** Section 5 of AIP-2 now sets `weight = (2^96 − 1) / max(solution_range, 1)`, which needs at least 2^32 blocks to saturate the `u128` sum whatever the solution range ([`aip-2-analysis/fork_weight`](./aip-2-analysis/fork_weight/)). The analysis below is kept as the reason for the change.

AIP-2 sets each block's weight to `u128::MAX / u128::from(solution_range)`. `BlockForkWeight` is `u128`. Using `pieces_to_solution_range` with today's constants:

| Space | `solution_range` | Weight per block | Blocks until the sum exceeds `u128` |
|---|---|---|---|
| today, about 6.4 PiB | 2^29.7 | 2^98.3 | about 891 million (170 years) |
| 2025 peak, 562.5 PiB | 2^23.3 | 2^104.7 | about 10.2 million (1.9 years) |
| 100×, about 640 PiB | 2^23.1 | 2^104.9 | about 8.9 million (1.7 years) |

- This holds even when weight is summed from the hard-fork block rather than from genesis.
- If the sum saturates, every chain eventually has the same weight and fork choice stops working. If it wraps, a longer chain can look lighter.
- The network has already been at this size, so this is not a hypothetical case.

**Fix.** Use a 256-bit cumulative weight. Alternatively, scale before dividing, for example `(u128::MAX >> 32) / solution_range`; that keeps weight proportional to implied space and leaves about 2^32 times more headroom.

## 5. AIP-6: record commitments enter block history

**Status: fixed in the AIP-6 draft.** Blocks now carry one 48-byte segment commitment per segment (`add_segments`); record commitments stay in pieces and a DSN manifest; availability verifiers check that each segment commitment is a consistent erasure code, and a fraud proof removes inconsistent blobs later (AIP-6, Sections 2–4 and 5.1a). At 130 TiB a day this adds about 0.05 GiB a day to block history, a tenth of today's growth. The analysis below is kept as the reason for the change.

`add_records` carries 6,144 bytes of commitments per segment, in ordinary extrinsics. They are archived with the blocks, so they join permanent block history and raise `history_size`.

| Write rate | Commitments per day | Relative to today's history growth (0.50 GiB/day) | Per block |
|---|---|---|---|
| 0.1 TiB/day (today's quota) | 0.004 GiB | 0.01× | under 1 KiB |
| 10 TiB/day (100× today's quota) | 0.48 GiB | 0.98× | 35 KiB |
| 130 TiB/day (late 2024 plotting) | 6.29 GiB | 12.7× | 458 KiB |

- At 10 TiB a day, block history grows twice as fast as today; at 130 TiB a day, more than 13 times as fast.
- Sector expiry is measured in segments of block history (`min_sector_lifetime`, `derive_expiration_history_size`). Faster history growth makes every sector expire sooner and forces the network to replot.
- AIP-3 keeps data segments out of `history_size` precisely to avoid that. The commitments bring the effect back through a side door.

**Fix.** Put each blob's record commitments in its data segment chain or in the DSN, and keep only a root per blob in the block, checked by the same availability mechanism as the pieces.

## 6. AIP-3 and AIP-6: capacity and per-era work

**Capacity follows space.** Data capacity is `(1 − φ) × space / (2ρ)`:

| Space | Capacity (source data) | Live segments | Hard expiry at 10% per era |
|---|---|---|---|
| 6.4 PiB (today) | about 64 TiB | 541,000 | 54,000 segments |
| 562.5 PiB (2025 peak) | about 5,630 TiB | 47.6 million | 4.8 million segments |
| 640 PiB (100×) | about 6,400 TiB | 54.1 million | 5.4 million segments |

- All rows use the drafts' convention: 64 TiB of source data (541,000 segments) per 6.4 PiB of space, scaled with space (`scale_check.py`). The exact figure for 6.4 PiB, counting 1,015,808 source bytes per piece, is 63.5 TiB; the drafts round it.
- 100× data needs about 100× space, more than the network's peak.
- Raising `1 − φ` gains at most about 1.8×, and lowering `ρ` lowers the replication that makes the data safe.
- So 100× data depends on the network's space returning beyond its peak. No protocol change can provide it.

**Runtime work grows with the number of segments.** At tens of millions of segments, the drafts should state how each of these is spread or kept incremental:

- per-segment status and refund records;
- the live-set Merkle root, which should be maintained incrementally rather than rebuilt each era;
- the hard-expiry queue, up to 5.5 million segments per era at 100×;
- the `Plotted` and demotion tests over every `Live` blob each era;
- `μ_hits(b)`, which should be computed from a global prefix sum over versions, `μ_hits(b) = n_b × (G_now − G(v_b))` with `G` accumulating `1 / |live_v|` per data-slot solution. This is `O(1)` per solution; updating every blob on every solution would be `O(blobs)`.

The paged rank-select bitvector grows to about 6.8 MiB per version and live-set proofs to about 830 bytes at 54 million segments. Both are still acceptable.

**Status: runtime work fixed in AIP-3 (Section 4a) and AIP-6 (Section 5.7).** Nothing in either runtime now grows with the number of live segments or blobs:

- **Status per blob.** Verification reads one bit of the current version, so no per-segment status is needed.
- **The live set is a sum tree updated in place.** Its leaves are 256-bit words of the live bitvector, and its nodes carry counts, so `live_v[i]` is found and proved by descending (800 bytes at 100×). All-zero subtrees take no storage, and versions share nodes copy-on-write. Rebuilding the root each era would take about 55 s of hashing in one block at 100×.
- **Changes are queued and applied during the era.** Entries, demotions and hard expiries are applied at `B_live` = 512 leaf updates per block: about 5 ms of hashing and 1,000 storage writes at 100×. That covers 1.9% of the live set per era for one-segment blobs and about 15% for 8-segment blobs. The hard-expiry rate becomes `min(x, budget)`; waiting costs nothing, because billing stops at soft expiry.
- **Predicate firings are queued with their own `t_s`.** Up to `B_evt` blobs are processed per block, and billing uses the firing height. The replication pool pays a per-solution amount set each era, with no settlement per farmer.
- **Per-segment counters are kept only until `Recoverable`.** That is about 36 MiB at 5 TiB a day of writes, against 850 MiB for every live segment.
- **Tests are driven by events.** A per-segment rule reduces to the segment with the fewest tickets or hits, because all segments of a blob share an expectation. Promotion is tested only for blobs with new tickets, since without them the lower bounds can only fall. Demotion uses a priority queue of thresholds per entry version on the growing sum `S(v_b)` (the `μ_hits` prefix sum above, now a Fenwick tree over versions). The outcomes are the same as a full scan each era, so the measured error rates still hold.

Arithmetic: [`aip-3-analysis/runtime_work`](./aip-3-analysis/runtime_work/).

## 7. AIP-7: every node samples every segment

**Load per node grows with total writes.** Each node fetches 75 samples of 664 bytes, 48.6 KiB, from every pending segment:

| Write rate | Samples per node per day |
|---|---|
| 0.05 TiB/day (today's target) | 0.02 GiB |
| 5 TiB/day (100×) | 1.96 GiB |
| 64 TiB/day (late 2024 target) | 25.1 GiB |

**Load on servers grows with the number of samplers.** FK20 by the writer removed the compute cost of serving. The bandwidth cost remains, and the writer and piece caches carry it:

| Sampling nodes | Served per 124 MiB segment | Relative to the source data |
|---|---|---|
| 1,000 | 49.8 MB | 0.38× |
| 10,000 | 498 MB | 3.8× |
| 100,000 | 4.98 GB | 38× |

- With 100× more nodes, serving one segment's samples costs far more than publishing the segment.
- Every `mark_live` in a block must also be sampled by every node within `T_retry` (60 blocks), so write bursts become sampling bursts.

**Fix (proposed).** Before AIP-7 is final, assign each node a fixed subset of rows and columns, and have nodes custody the columns they sample, as PeerDAS does (AIP-7 Open question 4).

**Status: fixed in AIP-7 (Sections 3a and 5),** with rows in place of columns:

- **Custody by row and stratum.** Each segment is its own code, so no column crosses segments, and a row is a piece, which the DSN already caches by key. While a segment is `Pending`, each row is held by the `r_c` = 4 nodes closest to a key derived from the row, the segment's stratum and the era. The number of strata `S_e` grows with the number of farmers seen on chain, so every node custodies one to two topics.
- **Samples go to custodians.** Each node then serves, on average, what it samples, at any number of nodes. Before, the writer and caches served 38 times the source data per segment at 100,000 nodes.
- **Custody per node falls as nodes join.** It is about `r_c × 2.4 × W / n` received, and as much forwarded. At 5 TiB a day: 1.0 GiB a day per node with 100,000 nodes, 10 GiB with 10,000, and 100 GiB with 1,000. So 100 times the writes needs a larger network too.
- **Sampling still grows with writes, by design.** Full nodes keep sampling every segment: 0.04% of the write rate, 2.0 GiB a day at 5 TiB a day. Sharing segments among full nodes would turn fork choice into trusting other nodes' reports. Light clients may sample a share `f` and report availability at that confidence.
- **Bursts.** Sampling starts when a segment becomes `Pending`, and the runtime caps segments made `Pending` per block at `A_blk`, four times the quota's average rate.
- **Recovery without the writer.** A node treats a blob as available only once it holds its custody rows. Recovery from honest custodians fails only if all four custodians of 129 rows are bad or offline: below `10^-80` with half the nodes bad.

Arithmetic: [`aip-7-analysis/custody`](./aip-7-analysis/custody/).

## 8. AIP-4: Data Domain

- **Value is bounded by stake.** All domain operator stake on mainnet backs about $104,000 today. 100× more value needs 100× more bonded value, AI3 or BTC through AIP-5. The draft states this bound; it is economic, not a defect.
- **Challenges per object.** Every replica of every `Live` object is challenged at least once per era, so on-chain challenges grow with the number of objects, including small ones. Challenge per operator instead, sampling objects weighted by the bond reserved for them.
- **Domain state.** Commitments at 48 bytes per record are about 52 MB of domain state per TiB of objects. Store a root per object, with the commitments kept by operators and checked on dispute.
- **Repair time.** An operator holding 100 TiB needs about 10 days to be replaced at 1 Gbit/s. Holdings per operator, or the number of operators, have to be bounded as data grows.

## 9. AIP-5: ciphertexts fill the data class

Each party's ciphertext is about 7.88 GiB (Praxis at 100-bit security), with `n ≥ 3` parties, doubled when both slashing paths are registered:

| Configuration | Per stake | Stakes that fit in 64 TiB | Today's quota used per stake | 400 stakes (100× today's operators) |
|---|---|---|---|---|
| `n` = 3, one path | 23.6 GiB | 2,772 | 0.18–0.38 days | 71–154 days |
| `n` = 3, both paths | 47.3 GiB | 1,386 | 0.36–0.77 days | 142–308 days |

- Each renewal is a new stake with new ciphertexts, so this cost recurs every term.
- At 100× operators, AIP-5 alone would take the whole AIP-6 quota for months each term, and a large share of AIP-3's capacity.
- AIP-5's scale depends on ciphertext size. Smaller WE ciphertexts, sharing one ceremony across several stakes of the same operator, or the Bitcoin-only path for small stakes would each reduce it.

## 10. AIP-1 v0.2

- **On-chain cost does not grow with farmers.** Votes per block are fixed at 9, so per-block work is constant. This is the design's strength.
- **Era settlement.** An era has about 20,000 votes. Do not pay them all in the block that closes the era.
  - The `α` part is known when a vote is included: `pool_E = n_E × vote reward`, so `α × pool_E / n_E = α × vote reward`. It can be paid, or vested, at once.
  - For the `(1 − α)` part, keep a running weight sum per account and per era, and let accounts claim it after the era closes. Storage is then `O(accounts in the era)`, and no block carries the whole payout.
- **`V(p)` at 100× farmers.** See Section 3: the EMA window and `V_min` have to follow network size.
- **Fixed-point arithmetic.** The PoC (`02ea92b`) computes `pool.saturating_mul(weight) / total_weight` in `u128`. With a pool of about 3.8 AI3 (3.8 × 10^18 Shannon), the product saturates once a weight exceeds about 90 AI3. The reward then falls short for every voter but the last in key order, and the last voter receives the remainder. v0.2 should use `multiply_by_rational_with_rounding` or 256-bit intermediates, and test that rewards sum to the pool.

## 11. AIP-2 apart from fork weight

AIP-2 is otherwise independent of scale:
- one BLS check per block;
- a fixed drand and Bitcoin-header load;
- a fixed number of Bitcoin timestamps.

The cost of the precomputation attacks it discusses grows with the network, which works in its favour.

## 12. What this review does not cover

- The off-chain read path, which the series leaves to a later service protocol.
- Networking load of piece publication in AIP-6 beyond sampling.
- Light-client budgets, which AIP-7 lists as an open question.
- The economics of whether the space needed for 100× data would return.

---

## 中文摘要

**结论：作为整体，AIP 系列目前扩不到 100 倍；卡点集中在少数几处，多数有直接的修法。**“100 倍”分三个方向看：空间和农民、数据量、参与者（抽样节点、运营者、质押者）。所有数字都可以用 `scale-review/scale_check.py` 复现。

1. **出块解作为测量工具，带宽是固定的（AIP-6 已用“存储票据”修正：按 era 设定更宽的审计范围、只对未 Recoverable 的 blob 计数，每段证据量与网络规模无关，总量只随写入速率增长；票据只能促成 Plotted 和 Recoverable，降级仍看共识解。AIP-1 不适用：票据是自愿提交的，少报反而提高权重，所以 AIP-1 仍用有报酬的投票，窗口随网络规模调整）。** 全网每天约 15.7 万个解，其中数据槽约 7.2 万，不随空间或数据量增长。
   - AIP-6：活跃段数 ×100 后，每段平均要约 751 天（`f_b` = 1）才命中一次。Plotted 基本达不到，降级也查不出扣留。今天在 `f_b` 很低时就已经要几十天。
   - AIP-5 要等 Recoverable 才计入质押，同样被拖住，而且更慢：Recoverable 需要逐段证据，比整块证据积累得更慢。
   - AIP-1 的 `V(p)`：农民 ×100 后，小农民每天只有约 0.07 票，EMA 窗口和 `V_min` 要随网络规模调整。
   - 修法：在共识之外增加一条低难度、不计分叉权重、可批量提交的存储证明通道，让证据量随数据量增长。
2. **AIP-2 的分叉权重会溢出 u128（已在 AIP-2 草案中修正为 `(2^96 − 1) / max(solution_range, 1)`）。** 空间到 2025 年峰值或 ×100 时，每块权重约 2^105，从硬分叉起累加约 1.7–1.9 年就溢出。修法：用 256 位累计权重，或先整体缩放再相除。
3. **AIP-6 的记录承诺进了区块历史（已在 AIP-6 草案中修正：区块只放每段 48 字节的段承诺，记录承诺留在 piece 和 DSN 清单里，Live 前检查一致性，事后可提交欺诈证明）。** 每天写 10 TiB 时，区块历史增长速度翻倍；每天 130 TiB 时约为今天的 13.7 倍（新增 12.7 倍）。扇区随之更快过期、被迫重绘，这正是 AIP-3 想避免的。修法：承诺放到数据段链或 DSN，区块里只放每个 blob 的根。
4. **AIP-3/6 的容量由空间决定。** 数据 ×100 需要约 640 PiB 空间，高于历史峰值。到数千万段时，状态记录、活跃集合的根、硬过期队列（×100 时每 era 约 550 万段）和 Plotted 测试都要写明分摊或增量做法。`μ_hits` 用全局前缀和计算。**运行时工作已修复（AIP-3 第 4a 节、AIP-6 第 5.7 节）**：状态按 blob 存；活集合改为增量更新的计数和树（100 倍时重建一次根约需 55 秒）；变更排队，每块最多 512 次叶子更新；谓词触发按自己的高度记账；按段计数只保留到 Recoverable；升级只测有新票的 blob，降级用阈值优先队列，结果与逐个扫描相同。
5. **AIP-7 让每个节点抽样每一段。** 每个节点的负担随总写入量增长，服务方带宽随抽样节点数增长：10 万个节点时，每段要服务的数据约是数据本身的 38 倍。**已在 AIP-7 修复（第 3a、5 节）**：按层按行保管（行即 piece，每段是独立的码，没有跨段的列），抽样请求发给行的保管者，每个节点平均提供的量等于自己的抽样量；保管量约为 `r_c × 2.4 × W / n`，随节点增多而下降；全节点仍抽每一段（约为写入量的 0.04%），轻客户端可按比例抽样。
6. **AIP-4：**
   - 能承载的价值以质押为上限；
   - 挑战改为按运营者抽查对象；
   - 每 TiB 约 52 MB 的承诺状态改为每个对象只存根；
   - 单个运营者的修复时间要设上限。
7. **AIP-5：** 每笔质押有 24–47 GiB 密文。运营者 ×100（400 笔质押）时，每个质押期要占用全网 71–308 天的写入配额。
8. **AIP-1 v0.2：**
   - 每块票数固定，链上开销不随农民数增长，这是优点；
   - era 结算时，α 部分在投票被打包时就可以支付，(1−α) 部分按账户累计、事后领取；
   - PoC 里 u128 乘法在权重超过约 90 AI3 时就饱和，v0.2 要改用定比例乘法。

**建议顺序：** 修 AIP-2 的权重类型（已完成）→ 承诺移出区块历史（已完成）→ 可扩展的证据通道（AIP-6 已完成）→ AIP-7 的抽样分配和保管（已完成）→ 写明 AIP-3/6 每个 era 工作的分摊方式（已完成）。
