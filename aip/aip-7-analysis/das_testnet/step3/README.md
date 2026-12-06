# DAS test network, step 3: reconstruction, era handover, churn, selective custodians, 64 and 128 nodes (PoC-4)

Step 3 of PoC-4 for [AIP-7](../../../aip-7-data-availability-sampling-draft.md). (Follow-up: [step 3b](../step3b/README.md) finds and fixes the causes of the churn false alarms and of the fast-failing requests at 128 nodes described below.) It takes the "Not done" list of [step 2](../README.md): the reconstructor (AIP-7 Section 5), custody under churn and the handover at an era change, selective custodians, and networks of 64 and 128 nodes. Design: [PoC-4 design](../../poc-4-design.md), Sections 5, 8 and 9. Same machine as step 2 (4-core cloud VM, 15 GiB), same cached segments (`target/das_testnet_cache`), same in-process network (real libp2p over TCP on localhost, Kademlia).

```bash
cargo build --release -p sc-das --examples
B=target/release/examples; O=aip/aip-7-analysis/das_testnet/step3
$B/das_step3 --scenario reconstruct --nodes 32 --out $O/reconstruct
$B/das_testnet --nodes 64 --segments 2 --strata 1,2,4 --no-previous-eras 2 --out $O/n64
$B/das_step3 --scenario selective --nodes 64 --eras 2 --out $O/selective
$B/das_step3 --scenario selective --nodes 64 --eras 2 --betas 0.125,0.25 --modes A,AR --force-captured 2 --seed 3 --out $O/selective-captured
$B/das_step3 --scenario churn --nodes 32 --out $O/churn
$B/das_testnet --nodes 128 --segments 2 --strata 1,2 --out $O/n128
cargo test --release -p sc-das          # unit tests, testnet.rs (step 2), reconstruction.rs, handover.rs
```

## Files

| Directory | Content |
|---|---|
| [`reconstruct/`](./reconstruct/) | `summary.md`, `reconstruct.csv`: writer pushes 160 (then 127) of 256 rows and leaves; reconstructor collects, decodes, computes proof sets, re-seeds |
| [`n64/`](./n64/), [`n128/`](./n128/) | `summary.md` and per-round CSVs as in step 2 (`*-sampling.csv`, `*-serving.csv`), plus `handover-*-refill.csv` (per row: time until the first and all new custodians held it) and `handover-*-during-sampling.csv` (sampling while custody is handed over) |
| [`selective/`](./selective/), [`selective-captured/`](./selective-captured/) | **for the fork-choice simulation**: `selective-nodes.csv` (one line per honest node, segment and trial: role, verdict, `verdict_ms`, failed rows, failed rows whose custodians are all adversarial, requests) and `selective-segments.csv` (one line per segment and trial: adversaries, captured rows, honest nodes convinced among favoured and unfavoured, `convinced_fraction`, `split`, median verdict times); `summary.md`; `reconstructor.txt` (the honest reconstructor of mode AR) |
| [`churn/`](./churn/) | `summary.md`, `churn-timeline.csv` (per second: live nodes, rows below `r_c` live holders, rows without a holder), `churn-episodes.csv` (each time a row fell below 4 live holders: start, end, fewest holders), `churn-sampling.csv` |

## What was built (all in `crates/sc-das`)

- **Reconstructor** (`src/reconstructor.rs`). A node with `set_reconstructor(true)` custodies whole strata: it accepts every row offered and pulls the rows it lacks from custodians (`collect_segment`; every row checked as a custodian checks it). With at least 128 of 256 rows, `reconstruct_segment` recovers the others by erasure decoding over the record columns: for each of the 2^15 chunk positions, `ErasureCoding::recover` on the 256 values, exactly as the archiver's `PiecesReconstructor::reconstruct_shards` does (same `ErasureCoding` instance as the archiver's `extend_commitments`). The recovered rows get new proof sets by FK20 (`compute_proof_set`; proof sets of rows it holds are reused). With fewer than 128 rows it recovers nothing and reports `complete = false`. `reseed_segment` looks up the custodians of every row and sends each custodian one offer (`/subspace/das-row-offer/0.1.0`) with the rows it custodies; custodians that lack a row fetch it from the reconstructor, check it, and replicate it. Samplers already fell back to reconstructors; the reconstructor now serves recovered rows too.
- **Handover at an era change** (`CustodyManager::assign`, `DasNode::ensure_custody`, `DasNode::prune`). When the era changes, a node keeps the previous era's parameters and topics for an overlap (`DasConfig::handover_overlap`). A node pulls the rows it custodies in the new era and lacks: from the row's custodians of the **previous era** first (lookup of the previous era's key), then its other new custodians, then reconstructors; never from the writer. The old custodians keep their rows and serve samples and rows until the overlap ends; then `prune` drops rows a node no longer custodies. Samplers ask, after a row's new custodians, its previous-era custodians during the overlap (`DasConfig::sample_previous_custodians`, switchable per node). A sampler pulls its own missing custody rows while it samples, within the same `T_s` (AIP-7 Section 3: "holds every row it custodies"). Step 2's "stores cleared, writer pushes again" is gone: `das_testnet` pushes only in era 0, then the writer leaves and later eras hand custody over.
- **Churn** (`CustodyManager::refresh_from_lookups`, the same pull). A node that joins computes its topics and pulls its rows. Kademlia keeps departed peers in routing tables until dials fail, so a node does not learn from its routing table that it moved into the `r_c` closest after a departure; a lookup returns only peers that answered. Refresh within an era therefore adds the topics whose `r_c` closest found by lookup include the node. Rows are not dropped within an era.
- **Selective serving** (`ServePolicy`): an adversarial node answers sample requests only from a set of peers (others get "don't have") and row requests only from a set of peers.
- **Fixes from the runs** (below, "Problems found"): lookups that found no peer are no longer cached, and a sampler with no one to ask looks up again every round; previous-era lookups are dropped when the overlap ends; sample checks can have their own CPU permits (`DasConfig::verify_cpu`); the custody condition applies to the rows a node custodied when its sampling started.
- **Harness.** `examples/common/mod.rs` (shared by both examples: cached segments, network start with raised connection limits, joining and leaving nodes, statistics), `examples/das_testnet.rs` (honest network, adversarial rounds of step 2, handover rounds), `examples/das_step3.rs` (scenarios `reconstruct`, `churn`, `selective`). `testing::start_node_with` returns the runner's handle (aborting it makes the node leave) and raises the networking crate's limit of 100 connections each way.
- **Metrics**: requests to previous-era custodians, rows pulled (and from the previous era), rows pruned, rows reconstructed, decode and FK20 time, refused samples and rows, lookups that found no peer.

Nothing outside `crates/sc-das` changed (no change to `subspace-das` or `subspace-networking`). `sc-das` now also depends on `subspace-kzg` (for `Scalar`).

## Tests

| Test | What it checks | Time (release) |
|---|---|---|
| `reconstructor::tests::recovers_from_any_half_and_not_from_less` | a segment built with the archiver's `extend` (random in 64 chunk positions), 128 rows kept (127 parity + 1 source, so almost all source rows are missing): the 128 recovered records equal the originals byte for byte; with 127 rows, `recover_records` refuses | 8 s |
| `reconstructor::tests::zero_record_proof_set_is_identity` | the proof set of the zero record | – |
| `tests/reconstruction.rs` (8 nodes, writer, reconstructor) | 127 rows pushed, writer leaves: the reconstructor collects 127, recovers nothing, `complete = false`, every node finds the segment unavailable. 130 rows pushed (126 parity, 4 source), writer leaves: the reconstructor recovers 126 rows, re-seeds, every row ends with exactly 4 holders, no row rejected by the custodians' checks, every node finds it available without the reconstructor as fallback | 162 s |
| `tests/handover.rs` (8 nodes) | era 0 custody seeded; at era 1 every node samples while new custodians pull: all available, rows pulled from previous-era custodians, after the overlap every node holds only rows it custodies and every row has 4 holders. Era 2 with no overlap: nodes that custody a moved row find the segment unavailable (why the overlap is needed) | 71 s |
| `tests/testnet.rs` (step 2, unchanged) | custody push, sampling, re-lookup, silent nodes, withholding, wrong proof set | 137 s |

The network tests use the all-zero segment (identity proofs), so they need no FK20; decoding is tested on a real code in the unit test, and FK20 in `subspace-das`.

## Results

### 1. Reconstruction (32 nodes, real segments, writer offline)

| | Segment 0: 160 rows pushed | Segment 1: 127 rows pushed |
|---|---|---|
| Custody after the push (holders: rows) | 4: 160, 0: 96 | 4: 127, 0: 129 |
| Reconstructor collected (pull from custodians, each row checked) | 160 rows in 35 s (20 s of it waiting for the 96 missing) | 127 rows in 35 s |
| Erasure decoding (2^15 `recover` calls, 3 threads) | **96 rows recovered in 7.7 s** | refused (127 < 128), nothing claimed |
| FK20 proof sets of the recovered rows | 278 s wall on 3 permits, **8.7 s per row per core** | – |
| Re-seed: offers / rows accepted / custody refilled | 32 custodians offered, 371 rows accepted, all 256 rows at 4 holders after **48 s**, 0 rejected | – |
| Sampling afterwards (32 nodes, reconstructor as fallback) | 32 / 32 available, median 2.5 s, 0 requests to the reconstructor | 0 / 32 available at `T_s` (30.1 s), 32 requests per node to the reconstructor (it has nothing) |

- **Decoding is cheap, proof sets are not.** Recovering 96 records costs 7.7 s on 3 threads (about 23 core-seconds). Their proof sets cost 96 × 8.7 ≈ 835 core-seconds: FK20 is 97% of a reconstruction. Recovering the full 128 missing rows of a segment would take about 0.31 core-hours, about half the writer's 0.57 core-hours per segment.
- The proof sets could also be recovered without FK20, because a group's multi-proof is linear in the row polynomial and the parity rows are fixed linear combinations of the source rows: the 256 proofs of a group are a Reed–Solomon codeword in G1, like the record commitments that `extend_commitments` extends. Rough estimate from G1 operation costs (not measured): recovering by G1 FFTs costs about the same per group whatever the number of missing rows (about 1,000 core-seconds per segment with source rows missing, about 300 when only parity rows are missing), so it pays only when most rows are missing. Not implemented.

### 2. Networks of 64 and 128 nodes (honest, adversarial rounds as in step 2)

64 nodes, 2 segments, era 0 at `S_e` = 1; connection limit raised to 128 each way. Step 2's 32-node figures for comparison.

| | 32 nodes (step 2) | 64 nodes |
|---|---|---|
| Custody fill (writer push, 2,048 row checks on 3 permits) | 249 s | 253 s, every row 4 holders, 0 rejected |
| Topics per node: min / median / max (expected 16 at 64) | 18 / 30 / 59 | 8 / 16 / 30 |
| Self-assigned = true 4 closest | 100% | 100% (256 of 256 topics) |
| Lookups found the self-assigned custodians | 100% | 99.9% of 16,384 (756 ms per lookup, all nodes at once) |
| Honest sampling, all nodes at once: available, median time | 64 / 64, 4.99 s | **128 / 128, 10.6 s** (CPU queueing: 9,600 sample checks, 128 manifest checks) |
| One node alone, median | 0.15 s | 0.16 s |
| Requests per node and segment; failed | 56.5; 0 | 61; 0 |
| (served + own custody) / sampled: min / median / mean / max | 0.59 / 0.90 / 1.00 / 1.89 | 0.49 / 1.03 / 1.00 / 1.87 |
| Silent quarter (16 of 64), reconstructor as fallback: available, median time | 48 / 48, 7.9 s | 96 / 96, 11.0 s; 20.5 failed requests per node and segment; 74% answered by the first custodian |
| Withholding writer, 129 rows / 2,049 groups in 129 rows: nodes that found it available | 0 / 32, 0 / 32 | **0 / 64, 0 / 64** (verdict at 30.3 s) |
| False alarms in honest rounds | 0 | 0 of 128 + 64 + 64 (eras 0, 1, 2) and 0 of 16 one at a time |

The first silent round at 64 nodes (without reconstructor) took 25.6 s median with 60 failed requests per node: its custodians had to recompute 1,566 row extensions, because the harness dropped cached extensions before the adversarial rounds to bound memory, and each FFT blocks the one-at-a-time request handler. The second round (above) shows the steady state.

**128 nodes** (2 segments; era 0 at `S_e` = 1, then a handover to `S_e` = 2; connection limit 256 each way). It runs, but this machine is at its limit, and the adversarial rounds are no longer clean measurements.

| | 128 nodes |
|---|---|
| Network start; custody fill | 42 s; 270 s, every row 4 holders, 0 rejected |
| Topics per node: min / median / max (expected 8) | 0 / 8 / 24 |
| Self-assigned = true 4 closest | 100% (256 of 256) |
| Lookups found the self-assigned custodians | 98.8% of 32,768 (era 0), 98.6% of 65,535 (era 1); 3.1 s per lookup with all nodes looking up, 237 s and 473 s wall per era |
| Honest sampling, all at once (era 0, 2 segments) | **256 / 256 available**, median 27.5 s, max 29.6 s (just under `T_s` = 30 s); 31 failed requests per node and segment (20 of them timeouts); 72% answered by the first custodian |
| One node alone | 0.17 s median; 10.3 failed requests per node and segment, none of them timeouts; 87% answered by the first custodian |
| Honest sampling after the handover (era 1, 1 segment) | 128 / 128, median 12.9 s; 10.9 failed requests per node, no timeouts |
| (served + own custody) / sampled, era 0 | mean 1.29, max 4.29: 25% more groups served than verified, because servers answered requests whose sampler had already timed out |
| Silent quarter (32 of 128) | **0 / 192** available without the reconstructor fallback, **47 / 192** with it (verdicts at `T_s`). These are false alarms caused by overload (below), not by the protocol |
| Withholding writer (rows / groups) | 0 / 128 and 0 / 128 available |
| Handover era 1 (986 rows pulled, all from previous-era custodians, 0 failed, 0 rejected) | refill of all rows by 156 s; but the samples alone finished in **0 / 128** node-segments within `T_s` (7,279 of 14,821 requests failed) |

- **Two separate limits show at 128 nodes.**
  - **Fast failures even with no load** (10 per node and segment when one node samples alone, none of them timeouts). There were none at 64 nodes. The likely cause, not verified: the sampler finds a custodian by `get_closest_peers`, which returns peer IDs only. Then `send_generic_request(peer, vec![], …)` has no address to dial when the peer is not in the sampler's own routing table. With 128 nodes and Kademlia's 20-entry buckets, the routing table no longer holds every peer. The retry at another custodian succeeds.
  - **Overload when all 128 nodes sample at once** on 4 cores. There are 19,200 sample checks plus 256 manifest checks at 4.4 s each under load. Each node's request handler answers one request at a time from a queue of 50. Timeouts follow, and a quarter of silent nodes, or a concurrent handover, pushes the verdicts past `T_s`.
- **Recommendations for AIP-7 and the DSN.**
  - `get_closest_peers` should return the peers' addresses with their IDs (libp2p's query result has them), and the sampler should pass them to the request.
  - Servers need concurrent handling (step 2, Finding 4).
  - Measurements above about 64 nodes need several machines; the per-node figures are still in line with the smaller networks.


### 3. Handover at an era change (64 nodes, 1 segment, writer gone)

At each era change all 64 nodes compute their new topics, look up the new custodians, and, at the same moment, every node starts pulling its new rows and sampling the segment. The previous custodians keep their rows until the harness ends the overlap after the refill.

| | Era 1, `S_e` = 2, samplers ask previous custodians | Era 2, `S_e` = 4, samplers do not |
|---|---|---|
| Lookups of all topics by every node (512 or 1,024 each) | 104 s | 204 s |
| New custody rows to pull (of 1,024) / already held | 948 / 76 | 968 / 56 |
| Rows pulled; from previous-era custodians; failed; rejected | 948; **948**; 0; 0 | 968; **968**; 0; 0 |
| Refill (after the era change): first new custodian holds the row, median / p90 / max | 49 / 106 / 127 s | 51 / 105 / 124 s |
| All new custodians hold the row, median / p90 / max | 85 / 122 / **128 s** | 85 / 126 / **130 s** |
| Rows pulled per node: median / max; per-node work on its own core | 14 / 28; about 5 s of checks, 17 MiB | 16 / 24 |
| Sampling during the handover: all 75 samples verified | **64 / 64, by 18 s** | **0 / 64** |
| Sample requests to previous-era custodians; failed requests per node | 3,363 (53 per node); 15.7 | 0; 12.4 |
| Available (samples and own custody rows) | 60 / 64; 4 nodes still lacked custody rows at `T_s` | 0 / 64 |
| After the overlap: holders per row; rows dropped by old custodians | 4 for all 256; 948 | 4 for all 256; 968 |
| False alarms in the honest round after the overlap | 0 / 64 | 0 / 64 |

- **New custodians fill entirely from old custodians**: every one of 1,916 pulled rows came from a previous-era custodian, none failed, none was rejected, and the writer was never asked. After the overlap every row has exactly 4 holders again.
- **The overlap is what keeps sampling working across the era change.** With samplers asking the previous custodians, all 64 nodes verified their 75 samples within 18 s. Without it, no node did within `T_s`: the new custodians did not yet hold the rows. The 8-node handover test shows the same with no overlap at all.
- **The refill time (130 s) is CPU-bound in this harness.** 950 row checks at 0.38 s share 3 cores. Per node the handover is small: a median of 14 rows (17 MiB) and about 5 s of checks on its own core. So a short overlap, a few `T_s`, would do on real machines. The overlap should still be defined in blocks, ending well after the slowest custodian's refill, for example `D_s`.
- **The custody condition at the era change needs a rule.** 4 nodes (era 1) were not yet holding all their new rows at `T_s`, so by AIP-7 Section 3 they could not yet find the segment available. Their samples had all verified. In this harness that is a CPU artefact; on real machines it would be a race with the pull. Suggested rule for AIP-7: during the overlap, a node's custody condition for a segment is satisfied by the rows it custodied in the era in which the segment became `Pending`, or by its new rows once pulled.
- **Lookups dominate the era change at larger `S_e`.** 64 nodes looking up 1,024 topics each took 204 s here. AIP-7's per-era lookup of all `256 · S_e` topics should be spread over the era. This does not change the handover, which only needs the topics of pending segments.

### 4. Churn (32 nodes, 1 segment, writer gone)

After the writer's push, one random node leaves (its runner is aborted, its connections close) and a new node joins every 10 s for 300 s: 25 leaves and 25 joins, so 78% of the original nodes are replaced. Every node refreshes its custody every 20 s: its topics from its routing table plus those its lookups say it holds. It then pulls missing rows. A node that joins does the same at once. Every live node samples the segment every 45 s, and the run continues for 40 s without churn at the end.

| | |
|---|---|
| Live holders per row (polled about every 3 s): mean | 3.90 (target 4) |
| Rows below 4 live holders at a time: mean / max (of 256) | 76 / 150 |
| Rows with no live holder | **0 at every poll**; the fewest live holders seen was 1 |
| Episodes of a row falling below 4 live holders | 452: 369 down to 3, 72 to 2, 11 to 1 |
| Time to get back to 4 live holders: median / p90 / max | **41 s / 139 s / 369 s**; for dips to 2 or 1 holders, median 127 s |
| Rows still below 4 at the end; holders at the end | 0; 4: 136 rows, 5–8: 120 rows (nodes that stopped custodying a row keep it within the era) |
| Rows pulled by nodes that came to custody them; rejected | 1,036; 0 |
| Sampling verdicts by nodes that stayed until their verdict | **223 of 250 available**: rounds 1, 2, 4 and 5 all available; rounds 3, 6, 7 and 8 had 3, 6, 7 and 11 false alarms. The false alarms are sample failures (request timeouts), not missing custody rows. They come from 13 nodes, mostly ones that stayed for the whole run |

- **Custody survived 78% turnover without losing a row**, with 4 custodians and repair every 20 s. A departure is noticed only at the next refresh, through lookups, so the median repair takes about two refresh intervals. A row that lost several holders takes longer: its new custodians must first appear in other nodes' lookups.
- **Sampling under heavy churn produced false alarms (11%).** Their cause is not fully isolated. They are request timeouts at the same long-lived nodes in the later rounds, while every node runs 256 refresh lookups every 20 s through the same per-node request permits as its samples. Those nodes' routing tables are by then full of departed peers, so their lookups are slow. Likely remedies:
  - refresh only the topics near a node's ID, or react to disconnections;
  - keep lookups from starving sample requests;
  - a second re-lookup in the sampler.
  With churn this heavy, `T_s` = 30 s leaves little margin. Step 2 with a static network and the honest rounds here had no false alarms.


### 5. Selective custodians (64 nodes, honest custody, writer gone)

Adversaries are a share β of the nodes. They answer sample requests only from a random half of the honest nodes ("favoured") and row requests from no honest node. Every honest node samples two segments (the same custody with `S_e` = 1, independent draws). Trials: 2 eras (new custody keys each), 3 values of β, and 3 modes:

- **A**: every row was given to all its custodians. Views can split only on rows whose 4 custodians are all adversarial ("captured").
- **AR**: as A, plus one honest reconstructor. It collects what custodians give it (adversaries refuse), recovers the captured rows from the others, and serves as a fallback.
- **B**: a colluding writer gave 129 rows, chosen among those with the most adversarial custodians, only to adversarial custodians. The segment is unrecoverable from honest nodes.

`selective-captured` places adversaries on all custodians of 2 rows' custodian sets, a Sybil placement near custody keys, then fills up at random to β. This yields many captured rows at small β.

Per (β, mode), over 2 eras × 2 segments. Verdict times are from the start of sampling, and all honest nodes sample at once on 4 cores.

| β | mode | captured rows (era 1, era 2) | honest convinced: favoured / unfavoured | split segments | verdict median, convinced / unconvinced |
|---|---|---|---|---|---|
| 0.125 | A | 0, 0 | 112/112 / 112/112 | 0 / 4 | 9.4 s / – |
| 0.125 | AR | 0, 0 | 112/112 / 112/112 | 0 / 4 | 9.2 s / – |
| 0.125 | B | 0, 0 | 8/112 / 0/112 | 2 / 4 | 7.1 s / 30.0 s |
| 0.25 | A | 12, 0 | 96/96 / 48/96 | 2 / 4 | 8.1 s / 30.0 s |
| 0.25 | AR | 12, 0 | 96/96 / 96/96 | 0 / 4 | 7.9 s / – |
| 0.25 | B | 12, 0 | 24/96 / 0/96 | 4 / 4 | 6.8 s / 30.0 s |
| 0.5 | A | 3, 2 | 64/64 / 40/64 | 4 / 4 | 5.3 s / 30.0 s |
| 0.5 | AR | 3, 2 | 64/64 / 64/64 | 0 / 4 | 5.3 s / – |
| 0.5 | B | 3, 2 | 18/64 / 0/64 | 4 / 4 | 4.8 s / 30.0 s |
| 0.125, 2 sets placed | A | 19, 11 | 112/112 / 5/112 | 4 / 4 | 9.0 s / 30.0 s |
| 0.125, 2 sets placed | AR | 19, 11 | 112/112 / 112/112 | 0 / 4 | 9.6 s / – |
| 0.25, 2 sets placed | A | 45, 9 | 96/96 / 1/96 | 4 / 4 | 7.5 s / 30.0 s |
| 0.25, 2 sets placed | AR | 45, 9 | 96/96 / 96/96 | 0 / 4 | 8.1 s / – |

Mode B, split by whether the honest node custodies a withheld row (2 eras × 2 segments):

| β | favoured, custodies no withheld row: samples verified / available | favoured, custodies a withheld row | unfavoured |
|---|---|---|---|
| 0.125 | 8 / 8 of 24 | 12 / 0 of 88 | 0 / 0 of 112 |
| 0.25 | 24 / 24 of 24 | 72 / 0 of 72 | 0 / 0 of 96 |
| 0.5 | 18 / 18 of 18 | 46 / 0 of 46 | 0 / 0 of 64 |

- **Views split only where all `r_c` custodians of a row are adversarial (mode A).**
  - Segments without captured rows never split: β = 0.125 in both eras, and β = 0.25 in era 2.
  - With captured rows, unfavoured nodes fail when their 75 draws hit a captured row. The probability is `1 − (1 − c/256)^75`: 97% for c = 12 and 58% for c = 2–3, as measured (0/48 and 40/64).
  - Captured rows come in clusters: 64 nodes form only 62–68 distinct custodian sets over 256 rows, so one captured set covers about 4 rows. At random placement, captured rows were 0, 0, 12, 0, 3 and 2 in the six trials. With 2 sets placed they were 9–45, and almost every unfavoured node failed (6 of 208 convinced).
  - Favoured nodes were always convinced, so the minority share of a split segment is up to 1/2 of the honest nodes, the size of the unfavoured set.
- **An honest reconstructor removes the split in mode A.** In every AR trial all honest nodes were convinced. Adversaries refused it their rows, but it held 211–254 rows from honest custodians and recovered the 2–45 captured rows in 46–155 s: checks of the collected rows plus FK20 of the recovered ones (`reconstructor.txt`). Unfavoured samplers then got the captured rows' samples from it. The AR verdicts above were measured after the reconstruction had finished. A sampler that starts before it finishes would wait for it within `T_s`, or fail, so a reconstructor must recover within about `T_s` of a segment becoming `Pending` for this to hold on the first attempt.
- **Custody stops the colluding-writer attack (mode B) for most honest nodes.**
  - Every honest custodian of a withheld row lacks it, so by AIP-7's custody condition it finds the segment unavailable, even when all its samples verified: 130 of 206 favoured verdicts.
  - Only favoured nodes that custody none of the 129 withheld rows were convinced: 4%, 12% and 14% of honest verdicts at β = 0.125, 0.25 and 0.5. With `n` larger than `256 · r_c / 129` ≈ 8 times a node's topics, more nodes custody no withheld row, so this share grows with the network. Custody alone does not bound it.
  - At β = 0.125 some withheld rows had no adversarial custodian, so even favoured nodes failed whenever they drew one.
  - Unfavoured nodes were never convinced.
- **Verdict times** (for the fork-choice simulation): convinced nodes decided in 5–10 s (CPU-bound, all nodes at once). Unconvinced nodes decided at `T_s` = 30 s; a missing sample cannot be told from a slow custodian. Per-node values are in `selective-nodes.csv` (`verdict_ms`). Splits last until `T_retry` in AIP-7's rule; the CSVs give the initial split per segment.

## Problems found and fixed

1. **A failed lookup made a sampler give up on a row at once (a false alarm).** In the first 64-node run, 2 of 128 honest node-segments were found unavailable after 11 s, not after `T_s`. A DHT lookup had timed out under load (64 nodes × 4 parallel lookups). The custody manager cached the result, a custodian set holding only the node itself. The sampler then had no one to ask for that row and gave up without a request. Fixed: a lookup that found no peer is not cached, and a sampler with no one to ask looks up again every round. In the reruns there were no false alarms in any honest round: 672 node-segments at 64 and 128 nodes.
2. **Custody intake starved sample checks.** During the handover, hundreds of row checks queued on the same CPU permits as sample checks. In the first run only 985 of 4,800 samples were checked within `T_s`, so all 64 nodes raised false alarms, and in the first version of the handover test all 8. Fixed in the harness and the test: sample checks get their own permits (`DasConfig::verify_cpu`), and the handover test pulls at most 2 rows at a time per node. On a real node, custody intake should likewise not delay sampling (lower priority, or bounded parallelism).
3. **Direct seeding without cached extensions overloads custodians.** In the first selective run, custodians had to extend every row on its first sample request. That is 2,048 FFTs on 3 permits. Requests then timed out and were dropped from the one-at-a-time handler's queue of 50, and every honest node failed. The harness now seeds the extension that a custodian's check would have left in its cache. Step 2's adversarial rounds, which seed directly, had the same effect on a smaller scale. A server must keep the extension (AIP-7 Section 5 "Server capacity"); this run shows what happens when it does not.
4. **Self-agreement looked like 66.6% after an era change.** This was an accounting error. The cached lookups still held the previous era's keys, which were compared with the new era's topics. They are now dropped at the end of the overlap; the rerun shows 100% and 99.9%.
5. **The custody condition raced with topic refreshes.** In the first churn run, nodes were found unavailable when a refresh during their sampling gave them a new topic whose row they had not yet pulled. The condition now applies to the rows the node custodied when its sampling started. The next refresh pulls the new rows.
6. **A sampler that left during churn** got failed requests within a second and an "unavailable" verdict. The churn harness now marks samplers that left before their verdict and leaves them out.

## Deviations and simplifications

- **Overlap** is a duration in the harness, set long (1,800 s) and ended explicitly by the harness once refill is measured. AIP-7 defines no overlap. A proposal is in Result 3.
- **Handover pulls** retry until a deadline, and each row is tried at least once even after the deadline. A sampler's custody pull may therefore end after `T_s` (handover verdicts of up to 128 s, CPU-bound).
- **Reconstructors custody all strata.** They pull rows from custodians: the writer's push does not offer rows to reconstructors, because they are not among the `r_c` closest. The writer and the reconstructor are Kademlia clients, so they never custody by placement. The harness starts the reconstructor's work explicitly (collect, reconstruct, re-seed); there is no trigger on a timer or on failed samples.
- **Proof sets of recovered rows by FK20.** The cheaper G1 erasure decoding of proofs is described, not implemented. The zero record's proof set is returned without FK20 (used by the tests).
- **Churn refresh** uses lookups every 20 s at every node: 256 lookups per node per refresh at `S_e` = 1. This is costly at scale. A node should rather react to connection events, or refresh only topics near its own ID.
- **Selective adversaries** refuse rows to every honest node, and answer samples from favoured nodes and from each other. Custody for the selective trials is seeded directly into the self-assigned custodians: rows with the extension a custodian's check would leave, and no checks. In mode B the colluding writer's choice of 129 rows uses its knowledge of all nodes' custody.
- **Separate CPU permits for sample checks** (3 + 3 on 4 cores) in `das_testnet` and `das_step3`. Step 2 used one pool of 3. Honest-round times at 64 nodes therefore compare only roughly with step 2's.
- **Handover runs keep one pending segment** (`--handover-segments 1`) after era 0, to bound memory: two eras' custody of two segments, with extensions, would need about 13 GiB. The writer's store is emptied after era 0, so the writer has left.
- **Extensions are dropped before step 2's adversarial rounds** at era 0, to bound memory. The first silent round then pays the FFTs (Result 2).
- **Code versions of the runs.**
  - `reconstruct/` ran before fixes 1–5 below "Problems found"; none of them touches its path, and it had no false alarm.
  - `n64/`, `n128/` and `selective*` ran with fixes 1–4.
  - `churn/` ran with all fixes.
  - Earlier runs that exposed the problems are not kept.
- Unchanged from step 2: one machine, all nodes in one process, the mock chain feed, era parameters set by the harness, byte counts as encoded sizes.

## Not done

- A reconstructor trigger, such as reconstructing when a segment's samples fail or when custody repair fails, and more than one reconstructor.
- G1 erasure decoding of proof sets (estimate only).
- The fork-choice event simulation itself (step 4); the selective CSVs are its input.
- Relay privacy, wrong proofs and inconsistent parity in the harness (as in step 2), piece-cache entries after `Live`.
- Real bandwidth limits and latency, and networks on several machines.
- Churn during an era change (handover and churn are measured separately), and departures of reconstructors.

---

## 中文摘要

**PoC-4 第三步：重建、era 交接、节点流动、选择性托管、64/128 节点**

- **实现**（仅改 `crates/sc-das`）：
  - 重建节点：从托管者拉取行，持有不少于 128 行时，按归档器 `PiecesReconstructor` 的做法，对每个 chunk 位置调用 `ErasureCoding::recover`，恢复缺失记录；为恢复的行用 FK20 重算证明集；再按托管者分组发送 row-offer，补齐托管。不足 128 行时不恢复，也不宣称成功。
  - era 交接：新托管者从上一 era 的托管者拉取行，不找写入者；旧托管者在重叠期内继续保存和服务；抽样者在重叠期内也询问旧托管者；重叠期结束后删除不再托管的行。去掉了第二步“清空存储、写入者重推”的简化。
  - 节点流动：新节点拉取自己的行；节点定期用查找结果刷新托管主题。
  - 选择性服务策略，以及若干修复。
- **测试**：解码单元测试（128 行恢复逐字节一致，127 行拒绝）；8 节点重建测试（127 行失败，130 行恢复并补齐为每行 4 份）；8 节点交接测试；第二步的测试仍然通过。
- **结果**：
  - 重建：真实数据段，写入者只推送 160 行后离线。纠删解码 96 行用 7.7 秒，FK20 每行 8.7 秒（占重建成本 97%）；补种后每行 4 份；32 个节点全部判为可用。只推送 127 行时，重建节点不恢复，所有节点判为不可用。
  - 64 节点：托管与第二步一致，自我判断 100% 正确；诚实抽样 128/128 可用；扣留数据被所有节点发现；修复后没有误报。
  - era 交接（64 节点）：1,916 行全部从旧托管者拉取，没有失败；有旧托管者兜底时，64/64 节点在 18 秒内完成全部样本校验，没有兜底时 0/64。补齐用时约 130 秒，原因是所有节点共享 3 核做校验；单个节点实际只需拉取约 14 行，约 5 秒。
  - 选择性托管：只有当某行 4 个托管者全是对手时，视图才会分裂；被歧视的节点在 30 秒时判为不可用，被优待的节点 5–10 秒就判为可用。一个诚实的重建节点即可消除分裂。共谋写入者的攻击中，托管了被扣留行的诚实节点都判为不可用，只有 4–14% 的诚实节点被骗。
  - 节点流动（32 节点，5 分钟内替换 78% 的节点）：没有任何一行失去全部持有者（任何时刻至少 1 个），平均每行 3.9 个持有者，跌到 4 个以下后中位 41 秒恢复。抽样有 11% 的误报，都是请求超时，集中在少数长期在线的节点上；可能原因是刷新查找与抽样请求争用请求许可，尚未完全查清。
  - 128 节点：可以运行，诚实抽样 256/256 可用，但中位 27.5 秒，已接近 `T_s`。单机负载下，沉默节点场景和交接场景都出现误报。另外，查找只返回节点 ID、不带地址，导致部分请求拨号失败。这是推测，尚未验证。所以 64 个节点以上需要多台机器。
- **发现并修复**：
  - 查找超时后，“只有自己”的托管者集合被缓存，导致误报；
  - 托管行校验挤占样本校验的 CPU；
  - 直接放入数据时没有缓存行扩展，导致服务过载；
  - 一致率统计有误。
- **建议**：重叠期按区块定义（例如 `D_s`）；交接期间的托管条件按段进入 Pending 时的 era 判断；校验托管行不应拖慢抽样；每个 era 的全部查找应分散进行。
