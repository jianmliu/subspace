# AIP-7 sample assignment and custody: costs and recovery

Supports AIP-7 Sections 3a and 5 (sample assignment, row custody by stratum) and Section 7 of the [scale review](../../scale-review-100x.md).

```bash
python3 -I custody_capacity.py
```

Standard library only; no network access. Output: [`custody_capacity_output.txt`](./custody_capacity_output.txt).

What it shows:

- **Serving no longer grows with the number of samplers.** Before, the writer and piece caches served every sample: 33 times the source data per segment at 100,000 nodes. With samples routed to row custodians, each node serves, on average, as much as it samples.
- **Custody per node falls as nodes join.** Received and forwarded, per node per day:

  | Writes | 1,000 nodes | 10,000 nodes | 100,000 nodes |
  |---|---|---|---|
  | 0.13 TiB/day | 2.6 GiB | 0.26 GiB | 0.03 GiB |
  | 5 TiB/day | 100 GiB | 10 GiB | 1.0 GiB |
  | 130 TiB/day | 2,611 GiB | 261 GiB | 26 GiB |

- **Sampling grows with writes, not with nodes.** 41.6 KiB per segment, 0.03% of the write rate: 1.7 GiB a day at 5 TiB a day, 44 GiB a day at 130 TiB a day.
- **Recovery from honest custodians.** With `r_c` = 4 custodians per row, recovery fails only if all custodians of 129 of 256 rows are bad or offline: about `10^-84` with half the nodes bad, `10^-171` with a third.
- **Bursts.** Capping segments made `Pending` per block at `A_blk` keeps the worst sampling burst under 1 Mbit/s at 5 TiB a day, and about 17 Mbit/s at 130 TiB a day, for at most 100 blocks.
- **Finding custodians.** One lookup per topic per era, cached: about 16 per block per sampler at 100,000 nodes.

Assumptions:

- a custody unit is one record (1 MiB) with its proof set (192 KiB), 256 per segment;
- `r_c` = 4 custodians per row and stratum, `c_t` = 2 topics per node;
- each custody byte is received once and forwarded once;
- samples of 568 bytes, 75 per segment (AIP-7 Section 2; 664 bytes before samples dropped the row commitment and its witness);
- loads are averages over nodes and days; a node's load on a given segment is uneven.
