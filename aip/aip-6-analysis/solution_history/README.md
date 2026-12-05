# Testing AIP-6's plotting-rate estimator on mainnet solutions

This supports AIP-6 Section 6, which sets the write quota from a measured plotting rate, and the estimator check in the [implementation plan](../../implementation-plan.md), Section 6.

## Data

| File | Content |
|---|---|
| `mainnet_solutions_every250.jsonl` | Every 250th mainnet block from 250 to 10,708,500, taken from the header pre-digest: the author's slot, public key, sector index and `Solution::history_size`. 42,834 samples, no errors. |
| `mainnet_segments_every2016.jsonl` | `Subspace.CounterForSegmentCommitment`, the number of archived segments, at every era boundary (every 2,016 blocks). 5,311 samples, no errors. |
| `fetch_solutions.py` | The fetcher. Needs `pip install substrate-interface`. |
| `analyze.py` | Runs the estimator variants and the age profile. Standard library only. |
| `analyze_output.txt` | The output of `analyze.py` on the files above. |

Both data files were read on 2026-12-05 from the archive node `wss://rpc-0.mainnet.autonomys.xyz/ws`. Time and space come from [`../space_history`](../space_history/).

```bash
python3 -I fetch_solutions.py segments 2016 mainnet_segments_every2016.jsonl 8
```

```bash
python3 -I fetch_solutions.py solutions 250 mainnet_solutions_every250.jsonl 12
```

```bash
python3 -I analyze.py mainnet_solutions_every250.jsonl mainnet_segments_every2016.jsonl ../space_history/mainnet_space_every20000.jsonl
```

## Findings

**1. The drafted estimator reads about half the rate.** The draft computes `f × S / days`, where `f` is the share of solutions in the window from sectors plotted after the window started.
- A sector plotted halfway through the window can only win in the second half. So at a steady rate, `f` sees on average half of what was plotted.
- The fix is to weight each solution by its time since the window's start: `R̂ = N / Σ τ_i / S_i`.
- On this data the weighted estimator (column `wtd`) matches twice the drafted one (`x2`): the median ratio is 1.00, and 80% of windows are within ±7%. The launch window from 2024-11-08 is left out, because space was near zero at its start.

**2. Sectors plotted before the next segment are missed.**
- Mainnet archived 1,506 segments in its first 10.7 million blocks.
  - After the first two months, it archived 57–178 segments per million blocks, which is one every 9–28 hours.
  - A sector plotted before the next segment carries the window's starting `history_size`, so the test `history_size > h0` does not count it.
- The fix:
  - start the window at the block that archived segment `h0`;
  - count `history_size ≥ h0`.
- Results with this fix (column `seg`), compared with `wtd`:
  - In the 59 windows where both are above zero, the median ratio is 0.96, and 80% lie between 0.86 and 2.0.
  - In 6 more windows, only `seg` is above zero.
  - In the launch weeks, `seg` is 1.3–1.6 times `wtd`.
- At this sampling, the fix shows no systematic shift. It is kept because by construction it removes a bias that grows as segments get slower.

**3. Net growth of space is not a check on plotting after launch.**
- **Space history:** space rises and falls with plots going online and offline, and with noise in the solution-range estimate. In the week from 2026-01-11, space rose by about 4 × 10^6 sectors a day.
- **Solutions:** in the same week, solutions show only about 3 × 10^4 sectors a day plotted.
- **What this changes:** the space-history README called net growth a lower bound on plotting. That holds only while nothing was plotted before, as in the launch months.

**4. Three independent measures agree.** They are the estimator, the age profile below, and the separate realized-rate analysis (`analysis/plot_throughput/`).

| Period | Estimator, `seg` (sectors a day) | Age profile, mean rate over L (sectors a day) | Other |
|---|---|---|---|
| Launch, windows from 2024-11-14 and 11-21 | 9.7 × 10^6, 1.4 × 10^7 | 1.8 × 10^7 (L = 7 d, from 2024-11-21) | net growth 1.6 × 10^7, 2.7 × 10^7 |
| To 2024-12-20 | — | 8.9 × 10^6 (L = 30 d) | net growth over the first 32 days, 1.4 × 10^7 |
| To 2025-03-28 | — | 2.7 × 10^6 (L = 90 d) | |
| September to November 2026 | 5,000–12,000 when not 0 | 4,900–11,000 (L = 7–365 d, 2026-10 and 2026-11) | realized rate 6,000–14,000 |

The age profile measures at the window's end. It takes the share of one week's solutions plotted at or after the history size of `L` days earlier, times `S`, divided by `L`. Anchoring the start in the past avoids the time-averaging bias of finding 1. On chain, it would need one week of solutions for each `L`.

## Limits of this test

- **Sampling resolution:** one block in 250, and no votes.
  - One sample per window is worth about 6,000 sectors a day at today's space (about 3,000 in the drafted formula), and about 4 × 10^5 in 2025. Windows at 0 are below that resolution.
  - The estimator on chain sees every block and every vote. At today's rate it would count about 330 new block solutions per window, with a standard error of about 5%, plus votes.
- **No exact ground truth on mainnet.** Plotting is known exactly only in the launch months, when every sector was new. There the estimator and the age profile agree with net growth within a factor of 2.
  - Growth was accelerating then, and both the solution range and the estimator lag.
  - An exact check needs a chain where plotting is known (PoC-2).
- **History anomalies:** four solutions in the first 8,000 blocks carry a `history_size` above the count at the previous era boundary. History grew faster than era sampling resolves during that time.
