# Storage tickets: rates, volume and cost

Supports AIP-6 Section 5.4 (storage tickets for `Plotted` and `Recoverable`) and Section 3 of the [scale review](../../scale-review-100x.md).

```bash
python3 -I ticket_capacity.py
```

Standard library only; no network access. Output: [`ticket_capacity_output.txt`](./ticket_capacity_output.txt).

What it shows:

- **Consensus solutions alone fall short.** A segment reaches two copies per piece after about 55 days at today's plotting rate with a full live set (541,000 segments). In that time it receives about 4 consensus hits, and about 0.04 at 100 times that network.
- **Tickets keep the evidence per segment constant.** With the ticket range set each era, each segment collects about 48 tickets by the same point, at any network size. The range is about 150 times the consensus rate per piece today, and about 15,000 times at 100 times the network.
- **Volume follows the write rate.** About 96 tickets per segment written:

  | Write rate | Tickets per day | Per block |
  |---|---|---|
  | 0.1 TiB/day | 81,000 | 5.6 |
  | 10 TiB/day | 8.1 million | 564 |

- **Stage E1, tickets in blocks.** At 16 tickets per block, tickets add about 0.11 GiB a day to block history and support about 0.28 TiB a day of writes.
- **Stage E2, tickets off chain.** At 10 TiB a day, each node handles about 3.8 GiB a day and 1–7 core-hours of verification. At 130 TiB a day it would be about 49 GiB a day, which needs sampled verification or aggregated proofs.

Assumptions:

- 1,000 pieces per sector;
- `φ` = 0.5;
- about 500 bytes per ticket;
- 0.5 ms per ticket with batched KZG checks, or 3 ms unbatched;
- `E_P` = 48 and `R_min` = 2, as in AIP-6;
- 2 `E_P` tickets per segment before it becomes `Recoverable`.

The simulation of the `Plotted` and `Recoverable` tests with consensus hits alone is in [`../plotted_stats`](../plotted_stats/).
