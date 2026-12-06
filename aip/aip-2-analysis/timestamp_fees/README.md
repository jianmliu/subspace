# AIP-2 timestamp fees: relayer cost and the slack `S` under Bitcoin fee spikes

AIP-2 (Section 6) commits each Autonomys era to Bitcoin in an `OP_RETURN` transaction. Era `e` is *timely* if the commitment lands in a Bitcoin block `b` with `MTP(b) ≤ T(end of era e) + S`, with `S` = 6 h proposed. The shadow mode ([`../shadow`](../shadow/)) counted at least 24 inclusion chances per era at 6 h and 10 at 3 h, but did not model fees (Open questions 2 and 3). This directory prices each era's commitment on **real per-block fee data** from normal periods and the four largest fee spikes since 2017, for `S` = 1, 3, 6 and 12 h.

## Contents

| Script | What it computes | Data |
|---|---|---|
| `tx_vsize.py` | exact size of the timestamp transaction, by serializing it | none |
| `fetch_fee_blocks.py` | per-block fee-rate percentiles, timestamps and MTP; daily BTC/USD | mempool.space `/api/v1/blocks/{height}` (block `extras.feeRange` = min, 10th, 25th, 50th, 75th, 90th percentile, max), `/api/v1/historical-price`, `/api/v1/mining/blocks/fee-rates/all` |
| `fee_windows.py` | for every era window: the fee rate needed to be included by the deadline, for three relayer strategies; cost per commitment and per year; misses under fee caps; reward coverage; attacker cost | `data/blocks_*.json`, `data/price_*.json` |

```bash
python3 -I tx_vsize.py > tx_vsize_output.txt
python3 -I fetch_fee_blocks.py data              # about 37,000 blocks, ~55 min at 0.4 s per call; the committed copies are gzipped, and fee_windows.py reads either
python3 -I fee_windows.py data > fee_windows_output.txt
```

Standard library only. Downloads are cached in `data/` and resume.

### Periods

| Period | Heights | Blocks (days) | Block 10th-percentile fee rate: median, 90th pct, max (sat/vB) | BTC/USD used: range (median) |
|---|---|---|---|---|
| Dec 2017 peak (1 Dec 2017 – 19 Jan 2018) | 496,000–505,200 | 9,201 (56.4) | 190, 499, 1,351 | 8,252–16,218 (14,907), weekly |
| Apr–May 2021 peak | 677,000–685,600 | 8,601 (61.6) | 44, 129, 280 | 36,765–62,963 (54,886), weekly |
| May 2023 BRC-20 / ordinals | 786,500–792,100 | 5,601 (38.2) | 34, 132, 643 | 26,307–29,526 (27,589), daily |
| Apr 2024 halving | 838,000–843,600 | 5,601 (39.1) | 27, 133, 2,430 | 58,272–71,630 (63,834), daily |
| Last 60 days (to 5 Dec 2026) | 969,947–978,931 | 8,985 (61.7) | 0.14, 2.0, 20 | 45,429–86,501 (77,204), daily |

USD figures use the mempool.space price of each era's day (weekly points before 2023). "USD now" uses **$43,601** (mempool.space, 5 December 2026).

## Method

- **Transaction:** 237 vB (below) plus the 330-sat dust output, counted as a cost.
- **Era windows:** as in the shadow mode. The commitment is posted 10 minutes after the era ends. Candidate blocks arrive after posting and have `MTP ≤ T + S`. Arrival is the running maximum of block timestamps. Eras are sampled at four phases (every 50.4 min), giving 1,046–1,719 windows per period.
- **Inclusion threshold of a block:** its **10th-percentile** fee rate. A transaction paying at least that rate is taken to make it into the block. The block minimum is not used. It is usually a CPFP parent, a miner's own payout, or a transaction prioritised out of band (about one block a day in Dec 2017 has a 10th percentile of 0), and a public relayer cannot count on any of these. With the minimum, the "required" rate in Dec 2017 would be 1 sat/vB at the median, which is plainly wrong (shown as "optimistic" in the output). If the 10th percentile is below the relay floor of the period, the next percentile at or above it is used. Blocks with fewer than 50 transactions are not counted as chances.
- **Minimum relay fee `F`:** 1 sat/vB, the floor until 2025, for all periods. For the last 60 days the analysis is also run at 0.1 sat/vB, the floor since Bitcoin Core 29.1/30. 84% of recent blocks contain transactions below 1 sat/vB.
- **Strategies:**
  - **oracle:** the lowest threshold among the window's blocks. This is a lower bound that needs hindsight.
  - **patient:** deployable, and uses the slack. It bids the lowest threshold of the previous 144 blocks. After every block it raises the bid by RBF along a geometric ramp toward 1.2 × the median threshold of the last 6 blocks, reaching it at wall-clock `T + S` (about an hour of blocks before the MTP deadline). After that it bids at least the median of the last 6 blocks' median fee rates. It uses only past blocks.
  - **next:** makes no use of the slack. It pays the median fee rate of the first block after posting, which is what a "next block" wallet estimate pays.
- **Per year:** mean cost × 2,609 commitments (365.25 days × 86,400 s ÷ 12,096 s), as if the whole year were like the period.

## Results (5 December 2026)

### Transaction size (`tx_vsize_output.txt`)

| Part | Bytes | Weight units |
|---|---|---|
| version | 4 | 16 |
| input count + 1 input (outpoint 36, empty scriptSig 1, sequence 4) | 1 + 41 | 168 |
| output count | 1 | 4 |
| `OP_RETURN` output: value 8, script length 1, script 74 (`OP_RETURN`, push opcode `0x48`, 72 bytes) | 83 | 332 |
| P2TR change: value 8, length 1, `OP_1 <32>` 34 | 43 | 172 |
| P2TR dust (330 sats) | 43 | 172 |
| locktime | 4 | 16 |
| **non-witness total** | **220** | **880** |
| marker + flag | 2 | 2 |
| witness, P2TR key path: 1 item, 64-byte Schnorr signature | 66 | 66 |
| **P2TR input: weight 948, vsize 237 vB** | | |
| witness, P2WPKH: 2 items, 72-byte signature + 33-byte key | 108 | 108 |
| **P2WPKH input: weight 990, vsize 248 vB** (247.25 → 248 with a 71-byte low-R signature) | | |

The 74-byte `OP_RETURN` script fits the pre-v30 `-datacarriersize` default of 83 bytes, so the transaction is standard under old and new relay policy. **Without the dust output** (reward paid to the key of the change output), the transaction is **194 vB** and has no 330-sat dust. At 1 sat/vB that is 194 sats instead of 567: the dust costs more than the fee in normal times. Spending the dust later costs 57.5 vB, which is uneconomic above 5.7 sat/vB.

### Fee rate needed per commitment (`fee_windows_output.txt`)

Median / 99th percentile in sat/vB, `F` = 1 sat/vB. "(k miss)" counts windows in which the strategy was not included by the deadline. The oracle and next-block strategies never missed.

| Period | Strategy | `S` = 1 h | 3 h | **6 h** | 12 h |
|---|---|---|---|---|---|
| Dec 2017 | oracle | 118 / 687 | 100 / 495 | **55 / 365** | 13 / 192 |
| | patient | 351 / 1,096 (2 miss) | 223 / 1,060 | **164 / 1,055** | 107 / 806 |
| | next | 418 / 1,081 | 418 / 1,081 | 418 / 1,081 | 418 / 1,081 |
| Apr–May 2021 | oracle | 13 / 210 | 7 / 190 | **5 / 166** | 4 / 88 |
| | patient | 65 / 298 | 32 / 293 | **17 / 275** | 10 / 255 |
| | next | 87 / 280 | 87 / 280 | 87 / 280 | 87 / 280 |
| May 2023 | oracle | 21 / 395 | 17 / 233 | **12 / 177** | 5 / 156 |
| | patient | 44 / 636 (5 miss) | 35 / 531 (3 miss) | **26 / 417** | 20 / 337 |
| | next | 55 / 600 | 55 / 600 | 55 / 600 | 55 / 600 |
| Apr 2024 | oracle | 23 / 470 | 21 / 360 | **20 / 296** | 17 / 201 |
| | patient | 32 / 1,409 (4 miss) | 28 / 836 | **26 / 591** | 24 / 415 |
| | next | 35 / 1,075 | 35 / 1,075 | 35 / 1,075 | 35 / 1,075 |
| Last 60 days, `F` = 1 | oracle | 1 / 4 | 1 / 2 | **1 / 1** | 1 / 1 |
| | patient | 1 / 7.5 | 1 / 5.5 | **1 / 3.5** | 1 / 2.0 |
| | next | 2 / 10 | 2 / 10 | 2 / 10 | 2 / 10 |
| Last 60 days, `F` = 0.1 | oracle | 0.13 / 4 | 0.10 / 2 | **0.10 / 1** | 0.10 / 1 |
| | patient | 1.0 / 7.5 (1 miss) | 0.30 / 6.5 | **0.19 / 5.1** | 0.15 / 3.0 |

Maximum rates: the patient relayer at 6 h paid at most 1,182 sat/vB (Dec 2017) and 1,416 sat/vB (just after the halving in April 2024). The oracle needed at most 687 and 650 sat/vB.

### Cost per commitment and per year, patient relayer

Sats include the 330-sat dust. USD (then) uses the era-day price; USD (now) uses $43,601.

| Period | `S` | Sats: median, 99th pct, max | USD (then): 99th pct | Per year: BTC, USD (then), USD (now) |
|---|---|---|---|---|
| Dec 2017 | 3 h | 53,120, 251,597, 286,152 | 40.80 | 1.81, 27,147, 79,091 |
| | **6 h** | **39,259, 250,460, 280,442** | **40.62** | **1.44, 21,497, 62,636** |
| Apr–May 2021 | 3 h | 7,882, 69,724, 77,260 | 43.90 | 0.38, 20,699, 16,448 |
| | **6 h** | **4,363, 65,577, 77,260** | **41.29** | **0.28, 15,484, 12,227** |
| May 2023 | 3 h | 8,619, 121,594, 157,235 (3 miss) | 34.56 | 0.39, 10,996, 17,162 |
| | **6 h** | **6,529, 99,228, 140,539** | **28.24** | **0.31, 8,761, 13,669** |
| Apr 2024 | 3 h | 7,059, 198,466, 436,410 | 126.71 | 0.44, 28,688, 19,293 |
| | **6 h** | **6,569, 140,515, 335,811** | **89.71** | **0.39, 25,029, 16,827** |
| Last 60 days, `F` = 1 | 3 h | 567, 1,634, 3,565 | 1.00 | 0.016, 1,161, 698 |
| | **6 h** | **567, 1,152, 2,609** | **0.71** | **0.015, 1,123, 673** |
| Last 60 days, `F` = 0.1 | **6 h** | **375, 1,536, 3,467** | **1.01** | **0.012, 832, 503** |

For comparison, a **next-block relayer**, whose cost does not depend on `S`, pays per year: 2.62 BTC (Dec 2017), 0.62 (2021), 0.59 (2023), 0.55 (2024), and 0.023 BTC (last 60 days, $985 at today's price). Its 99th percentile per commitment is 256,527, 66,690, 142,530, 255,105 and 2,700 sats.

- **The slack pays for itself in spikes.** With `S` = 6 h, the patient relayer spends 45%, 55%, 46% and 29% less than a next-block relayer in the four spikes. Its spend is 13–26% below what it pays at `S` = 3 h. The oracle bound shows the remaining room: a relayer that could see the next 6 h would pay another 2.6–3.2 times less in 2017 and 2021.
- **In normal times `S` hardly matters.** A commitment costs about 570 sats ($0.25 now) at 1 sat/vB, mostly the dust. At the 0.1 sat/vB floor it costs about 375 sats. A year of commitments costs 0.012–0.016 BTC ($500–700).
- **The worst single commitment** in any period was 280,442 sats (2017) or 335,811 sats (the April 2024 halving block) at 6 h. That is about $120–150 at today's price.

### Does `S` survive fee spikes? Misses under a fee cap

A relayer with a maximum fee rate (cap) misses an era if no candidate block's threshold is at or below the cap (oracle), or if its capped RBF ramp never reaches one (patient). Table entries are eras missed, oracle / patient.

| Cap | `S` | Dec 2017 (1,566) | 2021 (1,716) | 2023 (1,046) | 2024 (1,071) | Last 60 days (1,719) |
|---|---|---|---|---|---|---|
| 50 sat/vB | 3 h | 1,051 / 1,125 | 287 / 416 | 136 / 195 | 211 / 238 | 0 / 0 |
| | 6 h | 820 / 911 | 160 / 264 | 78 / 137 | 179 / 219 | 0 / 0 |
| 200 sat/vB | 3 h | 190 / 421 | 14 / 34 | 19 / 36 | 35 / 43 | 0 / 0 |
| | 6 h | 74 / 281 | 3 / 24 | 7 / 25 | 26 / 30 | 0 / 0 |
| | 12 h | 15 / 117 | 0 / 14 | 0 / 14 | 12 / 16 | 0 / 0 |
| 1,000 sat/vB | 3 h | 0 / 0 | 0 / 0 | 0 / 3 | 1 / 3 | 0 / 0 |
| | 6 h | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 2 | 0 / 0 |
| none | 3 h | 0 / 0 | 0 / 0 | 0 / 3 | 0 / 0 | 0 / 0 |
| | 6 h | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 0 |

The longest stretch without a single block whose threshold was at or below the cap:

| Cap | Dec 2017 | 2021 | 2023 | 2024 | Last 60 days |
|---|---|---|---|---|---|
| 50 sat/vB | 58.4 h | 21.2 h | 25.4 h | 84.1 h | 1.6 h |
| 200 sat/vB | 19.8 h | 8.9 h | 10.8 h | 20.7 h | 1.6 h |
| 1,000 sat/vB | 1.8 h | 2.0 h | 1.7 h | 4.3 h | 1.6 h |

- **Fee caps, not `S`, decide survival.** Spikes above 200 sat/vB lasted up to about 20 h, and above 50 sat/vB up to 3.5 days. No `S` of a few hours lets a relayer capped at 200 sat/vB ride out 2017 or 2024: even a relayer with perfect timing would have missed 4.7% of eras in Dec 2017 at `S` = 6 h. Relayer software must therefore be willing to pay up to about **1,500 sat/vB**, about 360,000 sats or $155 now per commitment.
- **Uncapped, `S` = 6 h never missed.** The deployable relayer was included in every window of every period. At `S` = 3 h it missed 3 of 1,046 windows in May 2023, because fees rose faster than its ramp. At 1 h it missed in four of the five periods (the last 60 days only at the 0.1 sat/vB floor). The oracle and next-block strategies never missed at any `S`. So 3 h is enough for a relayer that pays near next-block rates, but leaves little room for a patient one.
- **Fee starvation by an attacker** means keeping every block in the window above the relayer's bid, about 1 MvB per block over about `S` + 1 h of blocks. Against a relayer bidding up to 1,000 sat/vB, that costs about 240 BTC per delayed era at `S` = 3 h and 420 BTC at 6 h ($10–18 M now). At a 200 sat/vB bid it costs 48 or 84 BTC. Censorship by a majority of miners is not priced here and no fee defeats it.

### Reward coverage (patient relayer, `S` = 6 h)

Share of eras whose commitment cost at most `R` sats:

| `R` (sats) | 5,000 | 20,000 | 50,000 | 100,000 | 250,000 | 400,000 |
|---|---|---|---|---|---|---|
| Dec 2017 | 10.2% | 26.9% | 59.4% | 81.6% | 99.0% | 100% |
| Apr–May 2021 | 53.7% | 82.7% | 96.5% | 100% | 100% | 100% |
| May 2023 | 36.1% | 86.0% | 96.2% | 99.0% | 100% | 100% |
| Apr 2024 | 35.6% | 81.3% | 95.5% | 98.2% | 99.6% | 100% |
| Last 60 days | 100% | 100% | 100% | 100% | 100% | 100% |

Mean cost per commitment at 6 h is 55,063 sats (2017), 10,749 (2021), 12,017 (2023), 14,792 (2024) and 591 (last 60 days).

### Long-run context

mempool.space's all-history aggregate has about one point per day: the average of each block's 10th percentile. Since 2017, that average exceeded 50 sat/vB on 16.7% of points and 200 sat/vB on 2.3%. The last point above 50 sat/vB was 8 June 2024, and the last above 10 sat/vB was 7 December 2024. The highest were 22 December 2017 (781) and 20 April 2024 (751). The aggregate matches the per-block data on overlapping days. So the four spike periods are the worst on record, and the last two years have been quiet.

## Findings and recommendations

1. **Keep `S` = 6 h.** Uncapped, a deployable relayer never missed at 6 h in any period, including the blocks right after the halving, with 10th percentiles up to 2,430 sat/vB. Compared with 3 h, 6 h cuts spike-period spending by 13–26% and cuts misses at a 200 sat/vB cap by 26–79%. It also leaves a margin for relayer downtime, which this analysis does not model. At 12 h, spikes cost another 17–35% less, but a forger's head start doubles.
2. **`S` could be lowered to 3 h only with an aggressive relayer.** A relayer that pays next-block rates never missed at 3 h, and a hindsight-optimal one never missed either. A patient relayer missed 3 of 1,046 windows in May 2023 and paid 15–35% more than at 6 h. Section 6 rejects a history if any single era is untimely, so the 6 h margin is worth more than the 3 h saving in head start. `S` = 1 h is too short: the deployable relayer missed in four of the five periods.
3. **Fee caps must be high.** Spikes above 200 sat/vB lasted up to about 20 h, longer than any `S` considered. The reference relayer should use an RBF ramp like the patient strategy, with a ceiling of at least about 1,500 sat/vB. Consider adding to AIP-2 (Section 6 or Security considerations) that relayer software must not cap fees below this level.
4. **Relayer reward: about 20,000 sats-equivalent per era.** The reward would be paid in AI3 at a governance-set conversion, about $9 now, or about 0.52 BTC ($23 k) a year from the treasury.
   - It covers more than 4 times the most expensive commitment of the last 60 days under any strategy (4,833 sats) and 35 times the median.
   - It covers 81–86% of eras in the 2021, 2023 and 2024 spikes, and exceeds the mean cost in each, so a relayer posting every era stays profitable on average through them.
   - Only a Dec 2017–like period costs more on average (55 k sats per era, about 0.14 BTC over 8 weeks). Roughly three months of normal-time surplus covers that.
   - A fixed reward covering the 99th percentile of every spike outright would have to be about 300,000 sats ($130). That is about 8 BTC ($340 k) a year, 500 times the normal cost.
   - Liveness should not depend on the reward. An operator-run backstop relayer, with no cap below 1,500 sat/vB, should post whenever no commitment has landed by `T + S/2`.
   - An alternative is to reimburse the actual fee, which requires a proof of the funding transaction for the input values. A miner-relayer could inflate the fee and pay it to itself, so the reimbursement needs a cap. That cap bounds the treasury's exposure at the same level as a high fixed reward.
5. **Drop the dust output.** Name the key of the change output (or of the first P2TR output after the `OP_RETURN`) as the reward recipient. The proof cannot be front-run either way, because the key is in the transaction. This saves 43 vB and 330 sats, which is 66% of the normal-time cost (567 → 194 sats at 1 sat/vB).
6. **Specify what happens to an untimely era.** Every period here shows that an untimely era is avoidable at a bounded cost. But Section 6 makes a single untimely era fatal for fresh nodes, and Bitcoin censorship by a majority of miners cannot be priced away. AIP-2 should say whether a governance checkpoint, or something else, re-anchors history after a missed era.

## Limitations

- **Inclusion is proxied by each block's 10th-percentile fee rate.** No historical mempool snapshots are used. A transaction slightly below that rate may have been included, and one at that rate may not have been if it arrived late in the block interval. The thresholds are approximate per window, but the distributions and the comparison between `S` values are robust to this.
- **The patient strategy estimates fees from past blocks** (and mempool.space's `medianFee` is rounded to whole sat/vB). A relayer reading its own mempool would estimate better, so the patient costs are an upper bound for a reasonable implementation. It assumes RBF, which is full-RBF by default since Bitcoin Core 28, and ignores the incremental relay fee of each bump: at most about 237 sats each.
- **One relayer per era.** If several relayers post each era, only the first is paid and the others' fees are wasted. Relayer competition, or coordination by posting only when no commitment is in the mempool, is not modelled.
- **Periods were chosen around spikes.** The per-year figures assume a whole year like the period, which overstates spike-year cost. Era windows overlap (four phases per era), so the 99th percentiles rest on 10–17 windows per period.
- **Block arrival times** are approximated by the running maximum of block timestamps, as in the shadow mode.
- **BTC/USD prices** from mempool.space are weekly before 2023. In the data, today's price ($43,601) is about half the median of the last 60 days ($77,204), so sats are the stable unit to read.
- **The 0.1 sat/vB floor** depends on miners accepting such transactions. 84% of recent blocks contained them, but it is pool policy, not consensus.

## 中文摘要

本目录用真实的逐块手续费数据（mempool.space；2017 年 12 月、2021 年 4–5 月、2023 年 5 月 BRC-20、2024 年 4 月减半四次费用高峰，以及最近 60 天）评估 AIP-2 比特币时间戳的中继成本，以及宽限 `S` 能否扛住费用高峰。

时间戳交易（1 个 P2TR 输入、72 字节 `OP_RETURN`、P2TR 找零、330 sats 的 P2TR 粉尘输出）为 **237 vB**，P2WPKH 输入时为 248 vB。去掉粉尘输出、改由找零输出的公钥接收奖励后为 194 vB。

可部署的"耐心"中继策略：从低价起投，逐块用 RBF 加价。`S` = 6 h 时，每次承诺的成本中位数和 99 分位如下：

- 2017 年：39,259 / 250,460 sats；
- 2021 年：4,363 / 65,577 sats；
- 2023 年：6,529 / 99,228 sats；
- 2024 年：6,569 / 140,515 sats；
- 最近 60 天：567 / 1,152 sats，约每年 0.015 BTC。

在四次高峰中，耐心策略比"下一块"费率省 29–55%，比 `S` = 3 h 省 13–26%。不设费用上限时，`S` = 6 h 在所有时期没有漏掉任何 era。`S` = 3 h 在 2023 年漏了 3/1,046 个窗口，`S` = 1 h 在五个时期中有四个出现漏块。决定能否扛住高峰的是费用上限，而不是 `S`：费率高于 200 sat/vB 的时段最长持续约 20 小时，所以中继软件应愿意出价到约 1,500 sat/vB（每次约 36 万 sats）。

建议：

- **保持 `S` = 6 h。** 只有中继按接近下一块的费率出价时才可降到 3 h。
- **奖励约为每个 era 2 万 sats 等值的 AI3。** 每年约 0.52 BTC。该奖励超过近期最贵承诺的 4 倍，并覆盖 2021、2023、2024 高峰的平均成本。
- **另设由运营方运行、不设低上限的兜底中继。**
- **去掉粉尘输出。**
- **在 AIP-2 中规定 era 未及时被时间戳时的恢复办法。**
