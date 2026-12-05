# AIP-3 and AIP-6 runtime work at 100×

Supports AIP-3 Section 4a, AIP-6 Section 5.7 and Section 6 of the [scale review](../../scale-review-100x.md).

```bash
python3 -I runtime_work.py
```

Standard library only; no network access. Output: [`runtime_work_output.txt`](./runtime_work_output.txt).

What it shows, today and at 100 times the space (55 million live segments, 5 TiB a day of writes):

- **The live-set root has to be incremental.** Rebuilding it over the live list each era is about 0.6 s of hashing today and 55 s at 100×, in one block. A sum tree over 256-bit words of the live bitvector has depth 13 today and 19 at 100×, with proofs of `live_v[i]` of 560 and 800 bytes.
- **The hard-expiry cap needs spreading.** At 10% per era, 5.5 million segments may expire in one era at 100×, about 2,750 per block.
- **A per-block budget of 512 leaf updates** costs about 5,400 hashes (about 5 ms) and about 1,000 storage writes per block at 100×. Over an era it covers about 1 million leaf updates: 1.9% of the live set if every change is a one-segment blob, more for larger blobs.
- **Per-segment counters kept until `Recoverable`:** about 36 MiB at 100× with 55 days to `Recoverable`, against 850 MiB for every live segment.
- **A scan of every blob each era** would be about 7 million blobs, 3,400 per block, at 100× with 8-segment blobs. Threshold queues replace it.

Assumptions:

- capacity `(1 − φ) × space / (2 × 25)`, `φ` = 0.5; blobs of 8 segments on average;
- the `data_index` space includes two years of expired writes;
- about 1 µs per hash in the runtime; the cost of storage writes is not modelled and must be benchmarked;
- 40 bytes per tree node (hash and count); nodes grouped four levels per storage item.
