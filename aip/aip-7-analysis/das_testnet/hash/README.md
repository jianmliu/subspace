# DAS test network with hash commitments (PoC-4, after the 2026-12-08 revision)

The [revision of AIP-6 and AIP-7](../../../pq-analysis/hash_da/aip-6-7-revision-proposal.md) replaced KZG commitments and FK20 proof sets with hash commitments: record roots and a segment root (AIP-8), two random combinations `y_1, y_2`, a record check run by holders, and fraud proofs. It asked for PoC-4's custody intake, sampling and healing figures to be measured again, and for fraud-proof propagation to be measured on the PoC-4 test network under load (open question 4). This directory holds those runs.

```bash
cargo build --release -p sc-das --examples
RAYON_NUM_THREADS=1 cargo run --release -p subspace-das --example costs     # one core
target/release/examples/das_testnet --nodes 32 --segments 2 --strata 1,2,4 --out aip/aip-7-analysis/das_testnet/hash/n32
target/release/examples/das_step4 --nodes 64 --eras 2 --betas 0.25 --force-captured 2 --seed 3 \
    --runs H1,A1,A2,B1 --window 600 --out aip/aip-7-analysis/das_testnet/hash/step4-heal
cargo test --release -p subspace-archiving -p subspace-das -p sc-das
```

**Machine.** Apple M4 (10 cores, 4 performance and 6 efficiency), shared with other work that kept about 3 cores busy during the runs. The KZG runs were on a 4-core cloud VM (2.3 GHz Xeon), so the comparisons below show orders of magnitude, not exact ratios. The test network uses the same 3 shared CPU permits as before.

## What changed in the code

- **`subspace-archiving::hash_da`** (shared with the chain): `γ_l` and `y_digest`, the segment manifest (256 record roots and `y_1, y_2`, 16 KiB) checked against `segment_root` and `y_digest`, the record check (the record's root over its row extension against the manifest, then both combinations), group samples, fraud proofs, and the writer.
- **`subspace-das`**: groups are 16 consecutive cells, a subtree of the record tree, instead of cosets; samples are 1,192 bytes on the wire (1,184 without index fields). The reference string, FK20 and the commitment manifest are gone.
- **`subspace-networking`**: `/subspace/das-sample/0.2.0` and `/subspace/das-row/0.2.0` (no proof sets); `/subspace/das-fraud-proof/0.1.0`, offer then send; a per-protocol request size limit.
- **`sc-das`**: custodians run the record check and keep the record tree to serve samples; reconstructors re-encode recovered rows and check them against their committed roots instead of computing FK20; fraud proofs are made, offered, verified, passed on once per (segment, record), and make a segment unavailable for good.

## Costs on one core ([`costs-1core.txt`](./costs-1core.txt))

| Item | Hash commitments (M4) | KZG (cloud VM) |
|---|---|---|
| Writer, one segment | 7.3 s | FK20 0.57 core-hours, plus record commitments |
| Manifest check | 8.6 ms (16 KiB) | 0.10 s (6 KiB) |
| Custodian's check of a row | 23.6 ms (22.8 of it the row extension and tree) | 0.36 s, plus a 192 KiB proof set per row |
| Sample check | 5.6 µs, 1,192 B | 1.52 ms, 568 B |
| Fraud proof | 28 ms to verify; 1.06 MB (failing combination) or 2.11 MB (full record) | — |

`das-hybrid-bench` (pq-das-bench, 10 threads), with the derivation of `γ_l` and the order of the record check now as in `hash_da`, still accepts every honest record and catches both dishonest writers: a parity record of other data fails a combination, and a committed record with one chunk changed fails the row code.

## 32 nodes, three eras ([`n32/summary.md`](./n32/summary.md))

| | Hash commitments | KZG ([`../n32`](../n32/summary.md), [`../step3`](../step3/README.md)) |
|---|---|---|
| Custody filled, 2 segments (2,048 row checks on 3 permits) | **25 s**, 34 ms per row (wall, with queueing) | 249 s, 0.36 s per row |
| Writer upload per segment | 256 MiB (2.0 × source) | 304 MiB (2.4 ×) |
| Sampling, all 32 nodes × 2 segments at once | 0.65 s median | 4.99 s |
| Same, one node at a time | 0.01 s | 0.15 s |
| Bytes sampled per node and segment | 87.3 KiB | 41.6 KiB |
| Served / sampled per node (mean) | 1.00 | 1.00 |
| 8 of 32 nodes silent | all available; 6.2 s median, 17 failed requests per node and segment (second round, caches warm) | all available; 7.9 s median, 18.5 failed requests |
| Withholding (129 rows, or 25.2% of groups) | 0 / 32 available, at `T_s` | 0 / 32 |
| Handover at `S_e` = 2 and 4: rows pulled, time | 870 and 903 rows in 10.8 and 11.6 s; 0 false alarms | CPU-bound, minutes |

In the first silent round (19.4 s median) the harness had just cleared every node's record-tree cache, so honest custodians rebuilt 1,445 trees (40 ms each) on the 3 permits shared by all 32 nodes; their queue, not the silent nodes, caused most of the 48 timeouts per node and segment.

Sampling is no longer limited by CPU: with KZG, 64 manifest checks and 4,800 multi-proof checks queued for the shared cores; now a sample check takes microseconds and the round takes as long as the requests. Samples are about twice as large, so sampling traffic doubles (87.3 KiB per node and segment), but custody traffic falls since there are no proof sets.

## Fraud proofs (open question 4)

An inconsistent writer: parity row 3 of a segment replaced by unrelated data and committed as it is. It passes the root check and fails a combination; the other 255 rows pass. The writer pushes all 256 rows; the custodians of row 3 make a proof.

| 32 nodes | Quiet | While all 32 nodes sample 2 segments |
|---|---|---|
| First proof made after the push started | 0.12 s | 0.49 s |
| All 32 nodes hold a valid proof, after the push started | **4.9 s** (median 3.1 s) | **11.3 s** (median 6.6 s) |
| Offers / proofs sent / invalid | 263 / 26 / 0 | 956 / 32 / 0 |
| Proof bytes on the wire | 27 MB (about one proof per node) | 34 MB |
| Verification per proof | 38 ms | 42 ms |

The first version pushed the whole proof to every connected peer: 191 MB on the quiet network and 926 MB under load, 6–28 MiB per node, and 8.0 s and 10.8 s until every node held one ([`n32-push-all/summary.md`](./n32-push-all/summary.md)). Offering first (the receiver asks only if it has no proof for that segment and record and is not fetching one) cut the traffic 7–27 times without slowing it.

AIP-7 Section 4 needs the proof to reach every node before a block marking the blob `Live` reaches archiving depth, at least `D_s` + `K` blocks after the segment became `Pending` (about 600 s plus 100 blocks). Seconds leave a wide margin on a localhost network; real latency and larger networks add hops, not orders of magnitude.

## Healing (64 nodes, selective serving)

[`step4-heal/summary.md`](./step4-heal/summary.md): 64 nodes, 16 adversarial (`β` = 0.25) serving only half of the honest nodes, `c` captured rows (all 4 custodians adversarial), `mark_live` at the verdict point; same runs as step 4 ([`../step4`](../step4/README.md)).

| Run | Hash commitments, `c` = 18 (era 1) | `c` = 24 (era 2) | KZG, step 4 (`c` = 40 / 8) |
|---|---|---|---|
| `H1` honest: trigger, requests after the verdict | never, 0 | never, 0 | never, 0 |
| Honest nodes convinced at the verdict | 24 / 48 | 24 / 48 | 24 / 48, 25–28 / 48 |
| `A1`, one reconstructor: all 48 honest available after `mark_live` | **75 s** | **76 s** | 334 s / 141 s |
| `A2`, two reconstructors (rendezvous split) | 76 s | 76 s | 239–240 s |
| Reconstructor CPU per attempt: checks / decode / re-encode | 6 / 13 / 1–2 core-s | | FK20 alone 8.7 s per row and core |
| `B1`, unrecoverable (colluding writer): reconstructor | 3 attempts, 127 rows, gave up; 5 / 48 convinced at the verdict, 5 and 12 / 48 at the end | | same; 10 / 48 and 0 / 48 |

Healing no longer grows with the number of captured rows: the reconstructor's attempt is the 30 s collection window plus about 15 core-seconds (decoding 13), and the recovered rows are checked against their roots in about 30 ms each. It was 141–334 s with KZG, almost all FK20. The 75 s from `mark_live` is collection, decoding, re-seeding and the honest nodes' next re-sampling round. In `B1` some honest nodes become convinced later by fresh draws that miss the withheld rows, as with KZG; nothing is recovered.

## A gap: records that are not row codewords

Custodians receive a record's source half (the piece's record) and recompute its parity half. A writer that commits a record whose committed chunks are not a row codeword (for example one parity chunk changed) is caught by the record check, but only as "not committed": the recomputed root differs from the committed one, which a corrupt transfer would also cause. Such a record cannot be proven from its source half, and a reconstructor cannot re-serve the row either, while samples of the committed chunks still verify. AIP-6 Section 5.1a now says so: a proof for it needs all `2^16` committed chunks (`FraudEvidence::NotRowCodeword`, 2.1 MB, implemented and tested in `hash_da`), which holders of the source half do not have. Closing it needs either custodians that receive the full extended record (twice the custody traffic) or the column fraud proof that the revision lists as open.
