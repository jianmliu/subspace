# Mainnet space history and the AIP-6 write quota

Supports AIP-6 Section 6 (a write quota that follows the measured plotting rate) and the related figures in AIP-3, AIP-7, and the series overview.

## Data

| File | Content |
|---|---|
| `mainnet_space_every20000.jsonl` | `Subspace.SolutionRanges.current` and `Timestamp.Now` at every 20,000th mainnet block, from 20,000 (2024-11-08) to 10,707,393 (2026-12-05), with the space each implies; 536 samples, no errors. Read on 2026-12-05 from the archive node `wss://rpc-0.mainnet.autonomys.xyz/ws` by `fetch_space.py` |
| `fetch_space.py` | Fetcher (`pip install substrate-interface`) |
| `analyze.py` | Peak, fastest growth, and the AIP-6 quota it implies (standard library only) |
| `analyze_output.txt` | Its output on the file above |

```bash
python3 -I fetch_space.py 20000 mainnet_space_every20000.jsonl
```

```bash
python3 -I analyze.py mainnet_space_every20000.jsonl
```

Space is the protocol's own estimate: `pieces = MAX / 6 / 2^15 × 2^16 / solution_range`, inverting `pieces_to_solution_range`, at 1 MiB per piece and 1,000 pieces per sector (as in `aip-2-analysis/plotting/network_space.py`).

## Results

| Date | Space |
|---|---|
| 2024-11-08 | about 0 (launch) |
| 2024-11-25 | half of peak, 17 days after launch |
| 2025-02-09 | **562.5 PiB, the peak** |
| 2025-03 to 2025-08 | 440–535 PiB |
| 2025-09 | about 255 PiB |
| 2026-01-22 | about 35 PiB |
| 2026-08 to 2026-12 | 5–7.5 PiB (5.1 PiB at 2026-12-05) |

Fastest net growth. In these launch months every sector was new, so net growth is close to plotting. Afterwards it is not, because plots go online and offline (see [`../solution_history`](../solution_history/), which measures plotting from solutions' `history_size`). `W` converts it into TiB of source data a day that its data slots (`1 − φ` = half of each sector) could bring to replication 25 (`e(25)` = 5.41 × 10^7 record encodings per TiB):

| Window | Sectors a day | `W`, TiB a day | AIP-6 `Q = 2β·W`, `β` = 0.5 |
|---|---|---|---|
| fastest 7 days (2024-11-17 to 11-25) | 2.96 × 10^7 | 273 | 273 |
| fastest 30 days (2024-11-09 to 12-10) | 1.38 × 10^7 | 127 | 127 |
| first 90 days (2024-11-11 to 2025-02-09) | 6.71 × 10^6 | 62 | 62 |
| today's realized rate (`analysis/plot_throughput/`) | 6,000–14,000 | 0.055–0.13 | 0.055–0.13 |

AIP-3 data-class capacity, `(1 − φ) × space / (2ρ)` at `φ` = 0.5 and `ρ` = 25: about 52 TiB at 5.1 PiB (64 TiB at the 6.4 PiB used in the drafts), and 5.6 PiB at the peak.

## Limitations

- Space is estimated from the solution range, not measured; the solution range adjusts once per era, so short-term figures are noisy.
- Net growth is not plotting outside the launch months. Re-plots and replacements of departing farmers are not visible in it, and plots going online or offline show up as growth or loss. [`../solution_history`](../solution_history/) measures plotting from solutions instead.
- The causes of the drops in September 2025 and January 2026 were not investigated.
