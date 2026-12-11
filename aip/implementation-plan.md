# Implementation Plan and Proofs of Concept

| | |
|---|---|
| **Covers** | AIP-2 to AIP-10 (draft numbers); see the [series overview](./aip-series-overview.md) |
| **Author** | Jianming Liu |
| **Status** | Draft, 2026-12-07. PoC-1, its follow-ups, and the AIP-6 estimator check done; PoC-2 done (Sections 5.1–5.5: lifecycle, storage tickets and `Recoverable` on a development chain, wasm benchmarks, the per-block budget); PoC-3 shadow mode and fork steps 1–2 done; PoC-4 steps 1–4, two rounds of fork-choice simulation and fork choice in the node (with an availability stand-in) done; PoC-5 done (steps 1–5, the Fiat–Shamir ingestion check, the publish-challenge cap and benchmarked weights); PoC-6 consensus layer done |

## 1. Purpose

The proofs of concept (PoCs) **validate the designs and produce measurements for discussing the AIPs**. They are not production code. The AIPs will be posted for community discussion once PoC-1 and PoC-2 have produced data.

## 2. Principles

- **Ordered by risk.** Each PoC answers one question. The least certain question that is cheap to test comes first.
- **PoC order is not deployment order.** The PoCs test the riskiest designs first. The deployment order in the series overview (Section 6: AIP-2 first, then AIP-4, optionally with or followed by the capped AIP-5 MVP, which ships only after AIP-2, then AIP-3 with AIP-6, then AIP-7, then AIP-5 at full scale) is about how changes would ship.
- **The main line first, AIP-5 last.** This follows the overview: the main line does not depend on witness encryption, and AIP-5 is the series' only bet on it.
- **Three levels:**
  - **L0, library:** changes to existing crates, verified by unit tests and benchmarks; no node.
  - **L1, single-node development chain:** `subspace-node --dev` with one farmer.
  - **L2, multi-node test network:** only where network behaviour matters, such as sampling and reads.
- **Measurements go back into the AIPs.** Every PoC replaces estimates in the AIPs' cost tables with measurements, stating the platform.
- **Where the code lives.** PoC code is in this repository, in its own crate where possible, with changes to existing crates marked `PoC-n`.

## 3. The PoCs

| PoC | Question | Code | Level | Rough effort | Status |
|---|---|---|---|---|---|
| **PoC-1** | Are the cores of AIP-3 and AIP-6 sound? Data segments from commitments alone, the `φ` split, data-slot verification, record replacement, and live-set costs | `subspace-core-primitives`, `subspace-archiving`, `subspace-verification`, `subspace-farmer-components`; new crate `subspace-data-segments` | L0 | 3–4 person-weeks | **done** (Section 4) |
| **PoC-2** | Does the full data segment lifecycle run on chain? Blob write, `Pending`, `Live` (by sudo in place of attestation), farmers plotting data slots, block verification, `Plotted` and `Recoverable` counting, owner release, hard expiry, refill | `pallet-subspace`, `sc-consensus-subspace` (liveness in block import), farmer | L1 | 6–8 person-weeks | **done** (Sections 5.1–5.5): the lifecycle, storage tickets and `Recoverable` run end to end on a development chain; runtime work benchmarked in wasm and bounded by a shared per-block budget (worst case 665 ms of 2 s); the designs that changed are in AIP-3 Section 4a and AIP-6 Sections 5.4, 5.7, 6 and 8 |
| **PoC-3** | Can drand challenges with Bitcoin anchors replace proof of time (AIP-2)? | `sc-proof-of-time`, `subspace-proof-of-time`, `sp-consensus-subspace`, `pallet-subspace` | first a shadow mode: nodes keep proof of time and compute beacon challenges in parallel, comparing timing and availability (2–3 person-weeks); then a fork that replaces it (8–12 person-weeks) | see left | **shadow mode done** (`aip-2-analysis/shadow/`): real-data results confirm `Δ` = 4 h and `S`, and led to anchor confirmations `k` = 3 and slots anchored at activation (AIP-2 Sections 1–3, 6); **fork designed** ([`aip-2-analysis/poc-3-fork-design.md`](./aip-2-analysis/poc-3-fork-design.md): 11–13.5 person-weeks once votes, domain bundles and the runtime header relay are counted), step 1 built (`crates/sp-beacon`, `crates/sp-bitcoin-anchor`: the anchor rule reproduces the shadow replay exactly; one BLS check 0.72 ms); step 2 built: drand client and gossip `crates/sc-beacon` (600 of 600 live rounds verified within 0.55 s; gossip reached all 6 test nodes from one relay) and Bitcoin follower `crates/sc-bitcoin-follower` (2,067 real mainnet headers and 10,337 anchors match; 30 minutes live on mainnet). Next: step 3, blocks on wall-clock slots, which edits the same consensus code as PoC-2 |
| **PoC-4** | AIP-7 sampling: the 16-cell group sample protocol, row custody by stratum with samples routed to custodians, publishing and looking up FK20 proof sets, and the pending-validity window | `subspace-networking`, fork choice | L2 | 4–6 person-weeks | **steps 1–4, the step 5 network rules and fork choice in the node built** ([`aip-7-analysis/poc-4-design.md`](./aip-7-analysis/poc-4-design.md): 5–5.5 person-weeks; steps 1–4 can run alongside PoC-2); step 1 built (`crates/subspace-das`: FK20 7.88 s per record, batched check of a row's proofs 113 ms); step 2 built (`crates/sc-das`, 568-byte samples: 16- and 32-node test networks find every honest segment available and every withheld one unavailable, no false alarms); step 3 built (reconstructor, era handover, churn, selective custodians, 64 and 128 nodes; led to AIP-7's handover rule); step 3b fixed every false alarm (0 of 254 verdicts under heavy churn; 0 failed requests at 128 nodes with lookup addresses); step 4 built the automatic reconstruction trigger and re-sampling (all honest nodes healed 141–334 s after the `Live` block, or before it with an early start; adopted in AIP-7 Sections 3 and 5); the reconstructor registry, a re-sampling budget, a confirmed request trigger and eviction of departed peers (samplers find all reconstructors in 12–16 s, re-sampling load about halved, Sybil peers can no longer force a decode; adopted in AIP-7 Sections 3 and 5); fork-choice event simulation ([`aip-7-analysis/fork_choice`](./aip-7-analysis/fork_choice/): AIP-7 as first written split in up to 59% of runs, the re-admission and archiving guard in none of 312,000; a second, per-node round with three contested blocks showed the guard must be keyed to the fork point, then none of 52,800; a fourth round with several contested blocks and a searched adversary found no split with delays within 3 s, but slow honest nodes split off at `H` = 12 s, so `H` became 48 s; adopted in AIP-7 Sections 4 and 7); step 6 built registry admission by farmer-key signature, "started" and "recovered" notices and a first-round budget (with 40 fake reconstructors every honest node still found the real ones and healed in 561 s, none without admission; an inert reconstructor no longer doubles healing time, 481 → 208 s; the first-round budget comparison was inconclusive on one machine; adopted in AIP-7 except the first-round budget); design step 5 put AIP-7 fork choice in the node behind `--das-fork-choice-availability-delay`, with availability as a stand-in (pending blocks, re-admission, the archiving guard and hold, approach A for segment headers; on a development chain a block marking a blob `Live` was held 30 s, re-admitted, and archiving resumed after the 48 s hold; the chain's `K` = 5 required `m` and `T_retry` below `K`; design Section 11j). Ported to the hash commitments of the 2026-12-08 revision (design Section 11k, [`das_testnet/hash`](./aip-7-analysis/das_testnet/hash/README.md)): custodian check 24 ms per row instead of 0.36 s, custody of 2 segments at 32 nodes in 25 s instead of 249 s, samples 1,192 bytes checked in microseconds, healing at 64 nodes 75–76 s after `mark_live` instead of 141–334 s; a fraud proof from an inconsistent writer reached all 32 nodes in 5–11 s, about one 1 MiB proof per node once proofs were offered before being sent. Open: eligibility from the chain, the many-segment comparison on several machines, a stronger adaptive adversary, networks above 64 nodes (several machines), wiring `sc-das` into the node in place of the availability stand-in, a pool that leaves out `mark_live` for unavailable blobs |
| **PoC-5** | A minimal AIP-4 Data Domain: object registry, leases, retrieval challenges, publish challenges | a standalone pallet first, without the domains framework | L1 | 6–8 person-weeks | **done** ([`aip-4-analysis/poc-5-design.md`](./aip-4-analysis/poc-5-design.md): 7–7.5 person-weeks); step 1 cryptography built (`crates/sp-data-domain`: a replica's opening 0.29 s per challenge, verification at most 10 ms natively); step 2 control plane built (`crates/pallet-data-domain`: `create` 51–67 µs from 10 to 2,000 operators and 20,000 objects); step 3 challenges on chain built (retrieval challenges with disputes, audits by volume, slashing, repair, publish challenges, exit migration; 19 tests); step 4 operator and client software built (`crates/data-domain-operator`, `crates/data-domain-client`: seven end-to-end scenarios with real cryptography; found a replacement bug in the pallet); follow-up: records checked by a Fiat–Shamir opening at ingestion and on reads, 11 ms instead of 306 ms per record (adopted in AIP-4); retrieval challenges on all-zero records fixed; step 5 on the test runtime (`crates/data-domain-l1`: all twelve L1 scenarios pass with signed extrinsics, fees and Wasm blocks; Wasm verification 9–55 ms per call, 4–8 times native, placeholder weights 14–24 times too low; three publish answers per block; adopted in AIP-4 Section 5a, Section 9 and Costs). finishing ([`aip-4-analysis/poc5_weights/`](./aip-4-analysis/poc5_weights/)): the cap on open publish challenges (`3 · T_pub / 2`) is in the pallet, and FRAME benchmarks of all 21 calls in the test runtime's Wasm replace the placeholder weights, which were too low by 1.3 to 58 times (a publish answer 31.8 ms, D1 7.0 ms, D2 8.2 ms per constraint on an M4); the L1 scenarios pass with them. Not done: benchmarks on reference hardware, step 3's simplifications (audit assignment by the beacon, penalties for skipped audits) |
| **PoC-6** | The Bitcoin side of AIP-5: stake output, slashing transaction, child-pays-for-parent, the Bitcoin-only statement (already measured) | Bitcoin signet and scripts; witness encryption mocked by an escrowed key | L0/L1 | 3–4 person-weeks | **consensus layer done** (`aip-5-analysis/btc_stake_poc/`: 12 checks with libbitcoinconsensus; AIP-5 Annex); mempool policy open (needs Bitcoin Core) |
| **PoC-7** | AIP-8, AIP-9 and AIP-10, post-quantum: can history be committed with a hash next to KZG, activated mid-chain, and the legacy roots recomputed and recorded? | `subspace-archiving` (`hash_commitments`), `subspace-core-primitives` (`SegmentHeader::V1`), `sc-consensus-subspace`, `pallet-subspace`, `crates/subspace-history-roots` | L1 | — | **AIP-8 Sections 1–3 built** and tested on a development chain: activation at block 105 gave V0 segments 0–2 and V1 segments 3–5; V1 roots equal roots recomputed from KZG-checked DSN pieces; legacy roots recomputed twice, recorded; re-archiving reproduced every header; CI passes ([`pq-analysis`](./pq-analysis/README.md)). **Paused** 2026-12-08: AIP-8's two rules, its KZG tripwire, record-root lists, all of AIP-9, and AIP-10 (Merkle PoAS ahead of a threat) are specified, not built |
| **Estimator check** | Does AIP-6's plotting-rate estimator (Section 6) track real plotting? Tested on mainnet's recorded block solutions | `aip/aip-6-analysis/solution_history/` (scripts reading an archive node; no node changes) | data only | 2–3 person-days | **done** (Section 6) |
| (optional) Tier-1 reads | Pay-per-piece delivery off chain | extending `subspace-gateway` | L2 | to be decided | — |

Effort estimates assume one engineer familiar with Substrate and Subspace. They are for ordering, not commitments.

**Sequence:**

```text
step 1   PoC-1 (library, AIP-3/6 core)          ∥  PoC-3 shadow mode (AIP-2)
step 2   PoC-2 (data segment lifecycle on a development chain)   [AIP-6 estimator check on mainnet data: done]
step 3   PoC-4 (sampling)                       ∥  PoC-5 (minimal Data Domain)
step 4   PoC-3 fork (replacing proof of time)
last     PoC-6 (AIP-5, Bitcoin side; WE mocked)
```

**Each PoC delivers:**
- code in this repository, with tests that include negative cases;
- a measurement report whose figures go into the cost tables of the AIPs concerned;
- a conclusion stating which designs must change.

## 4. PoC-1 results (done)

Code: crate `crates/subspace-data-segments` and module `crates/subspace-farmer-components/src/replacement.rs`. Platform: x86-64, Intel Xeon @ 2.30 GHz, 4 vCPU.

**Questions, all passed** (12 new tests including every planned negative case; the 35 existing tests of the touched crates still pass):

| # | Result |
|---|---|
| Q1 | A data segment built from its 128 source record commitments equals the one built from 124 MiB of bytes. Parity commitments derived homomorphically equal commitments to the parity records' bytes, so the segment is the consistent two-dimensional code that AIP-7 samples. |
| Q2 | Data segment headers form their own chain; `SegmentHeader` is unchanged. |
| Q3 | Recent-history interleaving keeps its 10% share within history slots. Data slots are uniform over the live list and over piece positions (χ² tests). |
| Q4 | Data-slot pieces verify; every planned negative case is rejected with its own error. |
| Q5 | After replacing the data slots of a plotted sector with data-segment pieces, every slot reads back correctly. Audit and proving produce solutions from both history and data slots that pass `verify_solution` and the slot's piece check. |
| Q6 | Live-set proofs verify, and fail when tampered with. |

**Measurements:**

| What | Result |
|---|---|
| Plotting, existing benchmark | 0.264 s per record (0.258 s in an earlier run of the same benchmark, `aip-2-analysis/plotting`) |
| Reading one piece from a plot, existing benchmark | 1.36 s |
| Building a data segment from 128 commitments (every node) | 1.4 s per segment |
| Building it from bytes (writer) | 42 s per segment |
| Data-slot piece check | 0.86 ms; the live-set proof adds about 1.6 µs |
| Live set of 541,000 segments | built in 88 ms; proof 640 bytes, verified in 1.6 µs |
| Replacing 10%, 25%, 50%, 100% of a 200-record sector | 6.9, 16.1, 31.3, 62.2 s: **0.31 s per replaced record, the same as plotting with one table generator (0.307 s; the benchmark's 0.264 s uses more generators)**, plus about 0.5 s to extract and rewrite |

**Design changes it caused, now in the AIPs:**
1. **Data segments in their own header chain** (AIP-3 Section 1). This leaves every existing `SegmentHeader` user unchanged.
2. **No forced refresh** (AIP-3 Section 5).
   - Requiring every data slot to be refreshed within `L` versions would re-encode every data slot every `L + 1` versions. At `L` = 8 that is about 230 times the plotting the network realized at its recent low, and a whole-sector rewrite each time.
   - Slots now count while their segment counts; every version's root is kept; dead slots are refilled at the farmer's choice.
3. **AIP-6 evidence for `Plotted`** now uses only solutions from slots filled after a blob became `Live` (AIP-6 Section 5.4), so it does not depend on how fast farmers replot.

**Follow-ups for the PoC code** (done):
- Each data slot's proof-of-space seed is bound to its version and record commitment (`pos_seed_data`, AIP-3 Section 6). Replacement encodes with it, and reading and verification accept it through `read_piece_with_pos_seed` and `verify_solution_with_pos_seed`; the existing functions delegate with today's seed. The end-to-end test checks that a data-slot proof of space fails under the per-offset seed and under another version's seed.
- History slots are counted as `⌊φ · M⌋`, as AIP-3 specifies.

## 5. PoC-2 (done)

- **Goal:** run the data segment lifecycle end to end on a single-node development chain, and measure block import and vote verification with data slots.
- **Scope:**
  - blob extrinsics (AIP-6 Section 2), with `Live` set by sudo in place of attestation;
  - data segment status per blob, live-set versions as a copy-on-write sum tree with queued changes under `B_live`, the rate limiter, and the grace period in `pallet-subspace`, with the storage-write cost per block benchmarked (AIP-3 Section 4a);
  - `Solution` carrying the data-slot witness: the version `v` and, for a version whose bitvector has been pruned, a live-set proof of about 560 bytes today (AIP-3 Section 7);
  - data-slot checks in block import and for votes;
  - farmer plotting with the `φ` split, per-slot versions, empty slots, and refills of dead slots;
  - `Plotted` and `Recoverable` counting with storage tickets, stage E1: tickets in blocks, the per-era ticket range, the replication floor, and per-segment counters (AIP-6 Section 5.4; see `aip-6-analysis/plotted_stats/` and `aip-6-analysis/tickets/`).
- **Environment:** building the full node and farmer needs more than the 4-vCPU cloud session. A Mac mini is available.
  - It is attached to the session as a Remote Control folder.
  - The first attempt failed: the computer listed its folders but did not offer them to cloud sessions. Updating the Claude desktop app, or keeping the folder outside hidden directories and `~/Library`, are the usual fixes.
  - The two machines differ in architecture, so measurements are compared only on the same machine.

### 5.1 `B_live` storage cost (measured)

The live-set sum tree of AIP-3 Section 4a is implemented in `pallet-subspace` (`live_sum_tree.rs`), with tests against a directly computed root and `select`. `tests_live_sum_tree.rs::live_sum_tree_cost` measures one block of `B_live` random leaf updates on a state holding the whole tree:

```bash
SKIP_WASM_BUILD=1 cargo test -p pallet-subspace --release live_sum_tree_cost -- --ignored --nocapture
```

The test reports storage reads and writes, hashes, overlay time, state-root time and commit time, and the weight under `ParityDbWeight` (8 µs per read, 50 µs per write), the database weight of `subspace-runtime`. Results are averaged over 20 blocks, on the 4-vCPU cloud session, native, with an in-memory trie. At 100× the index space is 86 million entries (337,000 leaves, 22,500 storage items):

| Leaf updates per block | Reads / writes | Hashes | Native time (apply + root + commit) | Weight (`ParityDbWeight`) | Share of normal dispatch (1.5 s) |
|---|---|---|---|---|---|
| 64 | 178 | 3,663 | 2.5 ms | 10 ms | 0.7% |
| 512 (`B_live`) | 1,022 | 23,396 | 15.9 ms (6.7 + 7.4 + 1.8) | 59 ms | 4.0% |
| 1,024 | 1,804 | 43,026 | 32.8 ms | 105 ms | 7.0% |
| 2,752 (10% cap, one-segment blobs) | 3,826 | 98,612 | 73.8 ms | 222 ms | 14.8% |

Today's index space (5,300 leaves) costs 1.1% of normal dispatch at 512 updates.

- **`B_live` = 512 is cheap.** It costs 4% of a block's normal dispatch by the runtime's own weight model. Natively it costs about a quarter of that.
- **The hard-expiry cap fits even in the worst case.** 2,752 updates a block, which honours `x` = 10% at 100× even if every change is a one-segment blob, costs 15% of normal dispatch. `B_live` can therefore be raised if expiry queues grow.
- **The weight model is conservative.** A plain overwrite of a 512-byte item costs 9.1 µs at 100× state (root plus commit) in memory, against the 50 µs `ParityDbWeight` charges.
- **PoC-2's earlier live set did not scale, and has been replaced.** It rebuilt the root over the whole live list at each version and kept the list in one storage item. That was 0.86 s natively at 5.5 million segments, so about 9 s at 55 million, and a single item of 423 MiB.
  - The live set is now the sum tree. The version commitment is the tree's root, and `live_v[i]` is the `i`-th live segment in increasing order.
  - A data-slot witness carries the leaf word and the sibling nodes, 32 + 40 bytes per level: 832 bytes at 100×.
  - Status changes are queued and applied in `on_initialize` under `B_live`. The PoC's root call `advance_live_set_version` stands for the era boundary: it applies up to 128 queued leaves and 4,096 queued changes and seals the working tree; what is left is applied by `on_initialize` and sealed into the next version. The queue holds at most 16,384 changes; a status change that would overflow it fails (`LiveSetChangesFull`). `on_initialize` and the seal are weighed by the reads, writes and deletes they actually do (stage 3 review).
  - Tree items are copied on write once per version, so every sealed version stays readable without copying the tree (next bullet but one).
  - `SubspaceApi::live_set_memberships(version, indexes)` returns each index's segment and proof by reading one path of the tree. The RPCs `subspace_liveSetMembership` and `subspace_liveSetMemberships` use it in one runtime call per request, at most 1,024 indexes, so they no longer fetch the whole list and are no longer unsafe. `subspace_liveSet` still returns the whole list and stays unsafe.
  - Rerun on this version, the cost is the same: 1,022 reads and writes per block at 512 updates, 59 ms of weight, 4% of normal dispatch.
- **Superseded items are now deleted.** Before this they were kept forever: about 0.6 MB a block at a saturated `B_live`.
  - Items are keyed by their position and their *birth*, the version they were written for. A node item also stores its entries' births.
  - Within a version, a changed item is overwritten in place, so the many updates between two seals leave nothing behind.
  - The first change to an item after a seal writes a new item. The old item is recorded as retired at the last version that holds it.
  - Equal subtrees at different positions are separate items, so no reference counts are needed: each item has one position and one lifetime.
  - Each block, `on_initialize` deletes up to 512 retired items of versions before the kept window: the active version and the one before it, plus every newer version.
  - Older versions keep their root and length, so slots filled at them stay valid (AIP-3 Section 5). Their memberships are no longer served, so a farmer keeps the proof of each slot from when it filled it.
  - Tests check that storage holds exactly the items of the kept versions and the working tree, both before and after pruning, and that the kept versions' proofs still verify.

| Block at 100× | Reads | Writes | Deletes | Weight | Share of normal dispatch |
|---|---|---|---|---|---|
| 512 updates, same version as the last block | 1,023 | 1,022 | 0 | 59 ms | 4.0% |
| 512 updates, first block after a seal | 1,022 | 2,041 | 0 | 110 ms | 7.3% |
| 2,742 updates, first block after a seal | 3,824 | 7,645 | 0 | 413 ms | 27.5% |
| Pruning 512 retired items | 513 | 1 | 1,023 | 55 ms | 3.7% |

- Each delete is charged as a write. The "after seal" rows seal before every block, so they are the worst case.
  - Over one version, the extra writes are at most one retirement per item of the tree. At 100× the tree has 22,473 items, about 1.1 s of weight per version, and pruning those items takes 44 blocks.
  - Right after a seal, `B_live` costs up to twice as much. A production runtime should either budget for that or apply fewer leaves in the first blocks of a version.
- **Not measured:**
  - Wasm execution, which slows hashing.
  - ParityDb itself.
  - A larger surrounding state.
  - The tree recomputes all 15 inner nodes of a changed item, so the hash count is about four times the minimum. It is still under 7 ms.

### 5.2 The lifecycle on a development chain

This run used the earlier live set: a list per version and a Merkle root over it (commits up to `c2ca834fb`, kept on branch `claude/poc2-stage3-old-liveset`). Section 5.1 replaced that live set with the sum tree; the farmer and the tools are being ported to it, and the lifecycle is to be rerun on it. The verification and import results below do not depend on how the live set is stored; the `LiveSetTree` row measures the earlier list.

Code: branch `claude/poc2-data-segment-lifecycle` (stages 0 to 3: verifier, `pallet-subspace`, block import, farmer RPC, `subspace-farmer-components`, `subspace-farmer`, and the new crate `subspace-poc2-tools` with the blob writer, lifecycle driver and benchmarks). Raw logs and CSVs: [`poc2-results/`](./poc2-results/). Platform: Mac mini M4 (4 performance and 6 efficiency cores, 32 GB), release builds, run directly on the Mac mini; code at `c2ca834fb` (see `poc2-results/README.md`).

**Setup.** A single-node `--dev` chain built with the runtime feature `poc2-dev-params` (era 20 blocks, `D_v` 10, `G` 10, `T_open` 100; default builds unchanged), one farmer with 2 GiB (2 sectors, `M` = 1,000, `H` = 500), and one blob of one data segment (124 MiB) written with `poc2-tools`. `Live` is set by sudo in place of attestation.

**The lifecycle ran end to end** (`poc2-results/lifecycle.log`):

| Block | Time | Step |
|---|---|---|
| #16 | 33 s | blob written: `open_blob`, `add_records` (commitment computed on chain), `close_blob`: **Pending** |
| #17 | 35 s | `set_blob_live`: **Live** |
| #18 | 36 s | live-set version 1 lists the segment |
| #27 | 75 s | version 1 **active** (`D_v` = 10); the farmer refills its 1,000 data slots from the writer's pieces |
| #51 | 339 s | first data-slot block solution, verified in block import and counted |
| #125 | 733 s | **Plotted** after 36 hits (the Chernoff test needs about 36 with one blob in the live set) |
| #126 | 737 s | owner release: **SoftExpired** |
| #140 | 786 s | **HardExpired** (`G`, then the era boundary) |
| #141–#150 | 788–844 s | version 2 without the segment, then active |

A second blob (version 3) then showed the last step: **dead slots refilled with new data**. The farmer rewrote 1,000 data slots that pointed at the hard-expired segment (`dead=500` per sector) in one pass. Writing and deleting are one operation, as AIP-3 Section 6 intends.

**The chain rejected exactly what it should.** The node rejected 4 solutions in the run, each with its own error (`poc2-results/node1-invalid-solutions.log`):
- **2 × `History piece at data-slot offset`.** A bootstrap farmer had plotted with `H = M` before `H` was set, so its offsets 500–999 held history pieces. This is the attack the slot-kind check closes. It also shows, on a running chain, that setting `H` mid-chain invalidates the upper half of every existing sector.
- **2 × `Data segment status HardExpired does not count`.** These came 1.7 s and 5.6 s after block #140 (hard expiry) was imported, within the farmer's status refresh interval (`DATA_SLOTS_REFRESH_INTERVAL`, 6 s), before it stopped building witnesses for that segment.

**Measurements**

| What | Result |
|---|---|
| `verify_solution` with the full piece check, history slot / data slot | 1.14 ms / 1.13 ms |
| `verify_solution` without a piece check, history slot / data slot | 0.565 ms / 0.563 ms |
| Data-slot witness check alone (version, live-set membership, segment status) | 1.3–2.8 µs |
| Live-set membership proof check at 541,000 segments (depth 20) | 1.2–2.7 µs |
| Earlier live list: `LiveSetTree` build / root at 541,000 segments | 55–92 ms / 55–83 ms (two runs); one proof 0.1 µs |
| Block import on a syncing node, history-slot / data-slot block solution (median of 74 / 46 blocks) | 78.8 / 67.2 ms, of which the verifier 75.9 / 64.5 ms |
| Import minus verifier (`import_block`: full piece check and block execution), history / data | median 2.62 / 2.56 ms, mean 3.84 / 3.86 ms |
| Refill of 500 data slots per sector while farming | 235–267 s: **0.47–0.53 s per record** |
| First sector plotted (CPU, release) | about 2.5 min |

- `verify_solution` times are the minimum over 1,000 iterations, in two runs. Medians were bimodal (about 1.14 ms, or 2.2–2.6 ms) and swapped between the two kinds from one run to the next. The cause is scheduling across performance and efficiency cores, not the slot kind.
- **A data-slot solution costs the same as a history-slot one, to within the witness check of a few microseconds.** At block level, import time does not differ by solution kind. Import is dominated by the verifier (about 95%), which runs no piece check; it checks the header, the proof of space and the proof-of-time checkpoints, none of which PoC-2 changes. The split within the verifier was not profiled.
- Refill ran at about 1.6 times PoC-1's isolated 0.31 s per record (4 vCPU), because it shared the CPU with farming and the node.
- No votes were produced on the development chain, so vote verification is covered only by the `verify_solution` benchmark, which votes use as well.

**Design consequences and open items**
1. **`H` must be fixed at genesis, or bound to each sector** (review finding, now observed). Setting it later invalidates existing sectors. It also forces an awkward bootstrap: `set_history_slots` needs blocks, blocks need a farmer, and that farmer must not have plotted yet. The run used a throwaway bootstrap farmer.
2. **`Plotted` follows the earlier AIP-6 Section 5.4** (blob-wide, consensus solutions only). In the revised AIP-6, a blob with one unrecoverable segment can become `Plotted`, so storage tickets and the per-segment `Recoverable` milestone (stage E1 above) replace this counting. That is the next PoC-2 stage. The gap is the one the Monte Carlo in [`aip-6-analysis/plotted_stats/`](./aip-6-analysis/plotted_stats/) found: a blob with one unrecoverable segment became `Plotted` in every trial at 8 and 64 segments.
3. **Refill competes with farming.** During refills, and in some later periods, solutions reached the node after their slot (about 7 a minute right after the first refill, none after the third). The cause is not yet separated from CPU load; the next stage instruments data-slot proving.
4. **Not covered:** vote solutions on chain, GPU plotting with data slots (implemented, not run), cluster mode (data slots stay empty; the whole list exceeds NATS's default 2 MB payload at full scale), a crash-safe refill (sectors are rewritten in place), DSN publication of data pieces (the farmer reads a local directory), fees and escrow, and demotion.
5. **Negative paths not exercised on the chain** (only in unit tests): a bad witness or proof, a wrong or inactive version, a blob dropped after `T_open`, an `add_records` commitment mismatch, a double release.
6. **Not measured:** weights (`add_records` is charged a flat 20 ms, `on_initialize` was charged nothing until the review fixes; the stage 3 review asks for benchmarks), `on_initialize` in wasm, `SoftExpiryAt` processing, hit counting, and the per-piece check on its own. From the full and the piece-check-free `verify_solution`, the history- or data-piece check costs about 0.57 ms, about 0.29 s per 500 refilled pieces.
7. **Trust and compatibility.**
   - The farmer takes data segment commitments and statuses from its own node; the live-set root commits to indices only.
   - The PoC changes `Solution`, `LiveSetProof`, `DataSlotWitness` and the `SubspaceApi` (now with `live_set_memberships`, `live_set_version_info` and `data_segment_count`) without version bumps or migrations, and `spec_version` is unchanged: every PoC chain needs a fresh genesis.
   - `poc2-dev-params` changes no runtime identifier, and Cargo feature unification can switch it on for the node through `subspace-poc2-tools/poc2-dev-params`. Its 20-block era is also the solution-range adjustment interval and what `chain_constants` reports as the era duration.

### 5.3 Rerun on the sum tree, with the stage 3 review fixes

The lifecycle was run again on the sum-tree live set (Section 5.1) with the review fixes, the runtime in wasm: commit `0dae1eccf`, release, `poc2-dev-params`, same platform and setup as Section 5.2 (`H` = 500, 2 sectors, one-segment blobs). The syncing node ran from the start, so every block reached it live. Raw data: [`poc2-results/run2-sum-tree/`](./poc2-results/run2-sum-tree/).

| Block | Time | Step |
|---|---|---|
| #28 | 42 s | blob written: **Pending** |
| #29 | 43 s | **Live** |
| #30 | 44 s | version 1 sealed, listing the segment |
| #39 | 60 s | version 1 active; the farmer saves its checked list (`poc2-live-sets/1.bin`) and refills its 1,000 data slots |
| #52 | 167 s | first data-slot hit |
| #124 | 393 s | **Plotted** after 36 hits |
| #125 | 396 s | **SoftExpired** (release) |
| #140 | 435 s | **HardExpired** |
| #141 | 440 s | version 2 sealed, empty |
| #150 | 476 s | version 2 active |

A second blob (version 3, from #164) then had its pieces refilled into all 1,000 dead slots. The farmer pruned its kept list of version 1, which no slot used any more, and kept versions 2 and 3: the node's own window.

| What | First run (Section 5.2) | Rerun |
|---|---|---|
| Lifecycle, write to the next version active | 844 s | 476 s |
| Refill of 500 data slots while farming | 235–267 s (0.47–0.53 s per record) | 89–100 s (**0.18–0.20 s per record**) |
| Import median, history / data-slot blocks | 78.8 / 67.2 ms (74 / 46 blocks) | 64.5 / 64.2 ms (250 / 150 blocks, none skipped) |
| Import minus verifier, history / data-slot blocks (median) | 2.62 / 2.56 ms | 2.32 / 2.40 ms |
| Solutions reaching the node after their slot | 115 | 30 (over 434 blocks) |
| Solutions rejected | 2 history pieces at data-slot offsets, 2 for a hard-expired segment | 3 for a hard-expired segment |

- **The sum tree changes nothing a farmer or verifier pays.** Data-slot and history-slot blocks import in the same time, as in the first run but with three times the data-slot samples.
- **Refill is about 2.5 times faster.** The review moved data-piece reads and KZG checks off the async executor (32 pieces at a time, checks on the rayon pool). On the same machine with the same work, that is the only change between the runs that touches refill, so the earlier 0.5 s came mostly from those checks running inline on the executor, not from encoding. (PoC-1's isolated 0.31 s per record was measured on a different machine, 4 vCPU, and is not directly comparable.) Fewer late solutions are consistent with the same cause.
- **Live-set work in `on_initialize`, in wasm, is small at this scale.** Blocks that apply a status change or seal a version (#29, #30, #125, #140, #141, #163, #164) show import minus verifier of 2.3–2.5 ms, except the first seal at 13.7 ms, within the 13–15 ms that unrelated blocks also show. The node logged no block whose execution exceeded its weight-based reference time. One segment means a handful of leaf updates; the `B_live` worst case still needs the runtime benchmarks in wasm.
- **`add_records` could not be isolated.** In its two blocks (#27, #161) the total import time was normal (65.8 and 65.3 ms), but the verifier took 0.6–0.8 ms and `import_block` about 65 ms, against about 62 and 2.4 ms in other blocks. The cost of the on-chain segment commitment (charged a flat 20 ms) needs a direct benchmark of the host function.
- **The hard-expiry rejections** came 1.6, 2.1 and 6.9 s after #140 was imported: within one cycle of the farmer's status refresh, which sleeps 6 s after its own RPC work.
- Still open after the rerun: the runtime queues left unbounded (`HardExpiryQueue`, `SoftExpiryAt`, the version loop in `expected_blob_hits`), and storage tickets with `Recoverable`. The re-review's farmer items (a cluster chunk loop that could not end, kept files deleted while the node lags, a data-segment bound that only grew, the lock order) were fixed after the rerun and are covered by unit tests, not by this run.

### 5.4 Storage tickets and `Recoverable` (stage E1)

Storage tickets (AIP-6 Section 5.4) and the plotting-rate estimator (AIP-6 Section 6) were implemented and run on the development chain: branch `claude/poc2-storage-tickets`, commits `bafc7d4ed` (interface) to `06691c28f`, release, `poc2-dev-params`, same platform and setup as Section 5.3 (`H` = 500, one farmer with 2 sectors, one-segment blobs). Raw data: [`poc2-results/run3-tickets/`](./poc2-results/run3-tickets/) (ticket range at least 16 times the voting range), [`poc2-results/run4-tickets-x3/`](./poc2-results/run4-tickets-x3/) (at least 3 times) and [`poc2-results/run5-tickets-fixed/`](./poc2-results/run5-tickets-fixed/) (3 times, after the fixes below, commit `71e21ab06`).

**What was built.**
- **Runtime** (`pallet-subspace`): a `ticket` unsigned call, verified like a vote at the era's ticket range `r_t`; the per-era `r_t` and `q_t` from `R̂`; `μ_tickets` in a Fenwick tree over live-set versions; per-segment counters and a per-blob histogram; the replication floor `R̄_b`; `Plotted` and `Recoverable` decided at era boundaries by an exact integer Poisson lower bound (Garwood, checked against 40-digit values for k = 1 to 100,000); status changes spread over blocks; counters deleted on `Recoverable` and on soft expiry. It replaces the consensus-hit counting of Sections 5.2–5.3.
- **Estimator:** `R̂ = N / Σ(τ_i/S_i)` over the last 48 eras, in sectors per day, fixed point, counting only solutions whose reward survived the equivocation checks.
- **Farmer:** a second audit of data slots at `r_t`, on slots that have a block, for candidate segments only; tickets signed with the farm's key and sent through `subspace_submitTicket`; at most 4 per slot; on its own thread, with panics caught and plot locks held one batch at a time.

**Runs.**

| | `r_t` ≥ 16 × voting range | `r_t` ≥ 3 × voting range | 3 ×, after the fixes |
|---|---|---|---|
| First ticket counted | #27 (254 s) | #39 (259 s) | #40 (299 s) |
| **Plotted** | #342 after 446 tickets | #382 after 419 tickets | **#62 after 19 tickets** |
| **Recoverable** | not within 400 blocks; released at #419 | **#382**, in the same test | **#62**, in the same test |
| SoftExpired / HardExpired / next version active | #419 / #440 / #450 | #383 / #400 / #410 | #63 / #80 / #90 (471 s in all) |
| `r_t` at the end; `R̂` | 9.8 × 10¹⁶; 84 sectors a day | 3.5 × 10¹⁶; 75 sectors a day | 1.8 × 10¹⁶ (the floor); none (window not full) |
| Farmer ticket passes; mean / max time | 127; 6.6 / 13.3 s | 154; 5.2 s mean | 79; 0.96 s mean, 15 tickets submitted (9 included, 6 rejected as `Stale`) |
| Consensus solutions too late for their slot | 16 (5 in the minute ticket proving began) | 18 | 8 |

**Findings.**
- **The lifecycle runs end to end with tickets.** Tickets submitted by the farmer are verified and counted; the blob reaches `Plotted` and `Recoverable`; after release the counters read 0, the farmer stops after 3 rejected tickets (one 6-second status refresh), and solutions on the hard-expired segment are rejected.
- **The run found two bugs that unit tests missed.** The wasm build failed on a missing `no_std` import, and the ticket RPC called the runtime without registering the offchain transaction pool, so the first real ticket stopped the node (fixed in `6900a0b20`, the vote path's pattern).
- **Proving a ticket costs about 3 s on the farmer** (Mac mini M4, a 2-thread pool for tickets): the ticket passes averaged 5–7 s for 1–4 proofs; each proof includes generating the sector's proof-of-space table. At 16 times the voting range one farmer handled about 40% of block slots, and the chain, which assumes every ticket is submitted, read replication too low. Together with the `R̂` transient below, `Plotted` came late and `Recoverable` not within 400 blocks. AIP-6 states a verifier cost per ticket but not the prover's; the prover cost bounds how wide `r_t` can be per farm.
- **Ticket proving and consensus proving share the farmer's CPU.** Late consensus solutions clustered when ticket proving began in this run, but a later control run without tickets had about as many (see below): no difference was detected, in single runs on one machine.
- **Far more tickets than `E_P` were needed, and the binding rule was the replication floor `R̄_b`, not `Recoverable`.** A model of the runtime's arithmetic, fitted to the logs, reproduces both the failing test at #361 (392 counted, 334 needed for the floor) and the passing one at #381 (419, 359). Two causes, neither a counting bug:
  - **`R̂` is wrong on a young chain, and early eras dominate `Σ q_t`.** The estimator gives a value after one era and reads the space plotted at genesis as freshly plotted, so `R̂` falls about as 1/age (75 sectors a day at era 20, about 1,500 at era 1). `r_t` follows it: in era 1 it was about 109 times the voting range, at the end 5.7 times (3.5 × 10¹⁶; the floor was 1.8 × 10¹⁶). `Σ q_t` since `Live` is then about 340 tickets' worth, against about 86 had `r_t` been constant. The farmer's log shows the same fall: 3.0 tickets per audit in eras 2–3 (capped), 0.8 in eras 17–18.
  - **The farmer reported about 43% of the tickets that existed** (about 975 at 3.9 replicas per piece; 419 counted, 243 of them tickets). It audited 154 of about 343 block slots, hit its cap of 4 per slot 22 times early, and dropped chunks inside the voting range, which on this chain equals the block range, so no votes exist to count them (about 17% of late tickets).
  - About 85 of the 340 accrued between `Live` (#9) and the end of the refill (#39), when no ticket could exist. The measured replication ratio was then 1.16–1.22 against a floor of 1, where the 99.9% bound needs hundreds of tickets.
- **For AIP-6:** `R̂` must not be used before its `K_R` window is full (or must be bounded), or `r_t` and `q_t` are wrong exactly when a chain or a measurement starts; `R̄_b` should count `q_t` from when the blob's version becomes active, not from `Live`; the chain reads tickets a farmer cannot or will not prove as low replication, which is safe but makes `Plotted` depend on prover capacity, so AIP-6 should state the prover cost per ticket and the farmer should not drop voting-range chunks when no vote will carry them.

**After the fixes** (commits `7ec34b870`, `71e21ab06`): `R̂` is not used until its window holds all `K_R` eras, so `r_t` stays at its floor; `R̄_b` counts `q_t` from the first block at which the blob's version is active, recorded once per version in `on_initialize`; the farmer keeps voting-range chunks when no vote can carry them. The blob became `Plotted` and `Recoverable` 22 blocks after its first ticket, with 19 tickets (10 data-slot block solutions and 9 ticket extrinsics), fewer than `E_P` because one farm held about 3.9 copies of each piece, well above `R_min`. The farmer proved 15 tickets in 79 passes (0.96 s per pass on average) and stayed within its capacity; late consensus solutions fell to 8. The first version of the `R̄_b` fix queued a test per blob inside the per-entry listing loop; that raised `advance_live_set_version`'s declared worst case above the block limit, which every pallet test (with zero database weights) missed and the chain rejected. A runtime test now asserts that the declared bounds fit the block.

**After the review fixes** (commits `a65f1074e`–`80708f567`, with the per-block budget of Section 5.5; raw data [`poc2-results/run6-positions-budget/`](./poc2-results/run6-positions-budget/)). A review found that `Recoverable` counted tickets per segment, not distinct positions, so a party could over-ticket the 127 available positions of a segment with 129 withheld. `Recoverable` now also needs 128 distinct positions in every segment (a 256-bit map per segment until `Recoverable`). The same commits made pool rejections reach the farmer (error code 9002 with the reason), put tickets below every signed transaction in the pool (64-block longevity, at most 64 pooled tickets per key), gave tickets their own signing context, and rotated the farmer's ticket scan so that high sector indices are audited as often as low ones.

| | Before (`71e21ab06`) | After |
|---|---|---|
| First ticket | #40 | #37 |
| **Plotted** | #62, 19 tickets | #62, 18 tickets |
| **Recoverable** | #62, 19 tickets | **#362, 213 tickets** |
| Lifecycle, write to the next version active | 471 s | 1,166 s |
| Farmer: passes; mean time; tickets submitted / rejected | 79; 0.96 s; 15 / — | 93; 6.8 s; 56 / 71 |
| Consensus solutions too late for their slot | 8 | 29 |

- **Distinct positions dominate the time to `Recoverable`.** Covering 128 of 256 positions at random needs about 177 tickets per segment (213 counted here, consensus solutions included), against about 19–48 for the replication bound alone. For honest small blobs this is up to about 4 times `E_P`; AIP-6 should calibrate `r_t` for the position rule (Section 5.4.1) or relax it (for example, distinct positions at the confidence the per-segment bound already gives).
- **70 of 71 rejections were `Duplicate`.** With no votes on this chain the farmer now tickets voting-range chunks too, and re-proved the audit that had already won the block; the runtime rejected it, as designed, but each cost a proof (about 3 s here). Fixed in `bf17fc115`: the farm records the solutions it sends and skips those audits before proving.

**Control run and the duplicate fix** (commits `bf17fc115`, `a64e6e288` with the benchmarks rerun; raw data [`poc2-results/run7-control-no-tickets/`](./poc2-results/run7-control-no-tickets/) and [`poc2-results/run8-dedup/`](./poc2-results/run8-dedup/)).

| | Tickets off (control) | Before the fix (above) | After the fix |
|---|---|---|---|
| **Plotted** | #82, 21 (consensus solutions only) | #62, 18 tickets | #82, 31 tickets |
| **Recoverable** | not within 340 blocks | #362, 213 tickets | **#302, 210 tickets** |
| Tickets rejected | — | 71 (70 `Duplicate`) | 3 (`NotCandidate`, after `Recoverable`) |
| Duplicates skipped before proving | — | — | 35 |
| Farmer: passes; mean time; tickets submitted | — | 93; 6.8 s; 56 | 55; 6.3 s; 64 |
| Consensus solutions too late for their slot | **24 in 390 blocks (6.2%)** | 29 in 393 (7.4%) | 17 in 330 (5.2%) |

- **No effect of tickets on late consensus solutions was detected.** The control run, with tickets off, had about as many (6.2% of blocks) as the runs with tickets (5.2–7.4%). These are single runs on one machine, so they show no difference at this scale, not the absence of one; the earlier reading in this section, that ticket proving delayed consensus proving, is not supported. Late solutions occur without tickets as well, with refills and the node and farmer sharing the CPU.
- **The fix removed the duplicates** and the blob reached `Recoverable` 60 blocks sooner with the same number of tickets.
- **Without tickets a blob does not become `Recoverable`:** consensus solutions alone reached `Plotted` (on a chain where one farm authors every block) but not 128 distinct positions within 340 blocks.
- **The per-block budget held on the chain:** the version was sealed at #9 (the call that exceeded the block in the run before the budget) and the release and expiry ran as before.

**Notes on the logs.**
- A ticket pass is one block slot audited for tickets: one `PoC-2: storage tickets slot=…` line in the farmer log. The tables' pass counts were taken while each run was in progress (the 16-times run at about #369); the saved logs continue to the end of each run and hold more lines (180, 176 and 80 for the three runs).
- The 6 `Stale` rejections in the run after the fixes came before `Recoverable`. The pool reported only `Stale`, which covers `Duplicate`, `NotCandidate` and `OutsideWindow`; with the same farmer code the next run showed the cause, duplicates of the block's own audit, since fixed. Rejections now reach the farmer with their reason.
- The one `History piece at data-slot offset 901` rejection in the 3-times run came at slot 475 from the bootstrap farmer, which plotted every offset as a history slot before `H` was set (Section 5.2).

**Limits of these runs and what is not implemented.**
- **Scale:** one farmer with 2 sectors, one data segment per blob, one node. Not exercised: several farmers or Sybil keys, forged or replayed tickets arriving from the network, sectors plotted after the fact within `W_t`, the ticket scan on a large farm, and the cluster farmer's ticket path end to end (unit tests only).
- **Not implemented:** the ticket reward `p_t` and its fees; the stage E1 cap of the write quota at ticket capacity (AIP-6 5.4.4); the quota and congestion price of AIP-6 Section 6 (`R̂` sets only `r_t`); demotion (5.5); stage E2. The floor of `r_t` is the voting range, where AIP-6 says the consensus range; the voting range is the wider of the two.
- **Upgrades:** a blob that was `Live` or `Plotted` before the ticket code had no ticket state and would never be tested; the PoC starts from genesis. `SlotInfo` now carries `proof_of_time`, which changes its encoding for older cluster components. `SubspaceApi` v3 changed in place.
- **Storage kept for good:** one entry per live-set version in `TicketRateAtActivation` and `DataSlotSolutionsPerVersion`, and the Fenwick tree's nodes, each a few bytes per version; small, but never pruned.
- **Parameters after these runs:** `E_P` = 200 and `T_blk` = 32 (AIP-6 5.4.3–5.4.4), from the distinct-position rule; the development chain uses the floor of `r_t` and is unaffected.

**Deviations from AIP-6, to carry into the AIP.**
- **Tickets only at slots that have a block.** The runtime cannot recompute proof of time for old slots, so it records each block's PoT output (with the history size and active version) for `W_t` eras, and a ticket must match a recorded slot. `q_t` is per block, and `r_t` widens to compensate. A block author can withhold a slot it dislikes, bounded by its share of blocks.
- **The per-segment count cap of `2 E_P` (Section 5.7) was too low at `E_P` = 48** (96): the weakest of many segments needs about 83 tickets for 8 segments, 117 for 64, 171 for 4,096. The PoC uses 256, and reads the exact minimum from the per-segment counters when the cap is reached. With `E_P` = 200 the AIP now states the cap as 256 directly.
- **Tickets can still be made after the fact within `W_t`.** A ticket is rejected if its sector's history size or witness version is newer than at its slot, but a sector plotted later at an old history size can prove every recorded slot of the window. Only a short `W_t` closes this.
- **Tickets share the block and vote signing context.** A production version should use its own.

### 5.5 Runtime benchmarks and the per-block budget

PoC-2's runtime work was benchmarked with FRAME's benchmarking in wasm through the node (compiled execution, 20 steps, 10 repeats, Mac mini M4, `ParityDbWeight`), and the measured weights replaced the estimates: commit `d29479b8f`, rerun in `a64e6e288` after the per-segment position map was added. The table gives the rerun's weights (from `crates/subspace-runtime/src/weights/pallet_subspace.rs`, 8 µs per read and 50 µs per write); the M4 is not reference hardware, and the raw JSON is not committed. The unbounded queues were bounded in the same commit, and a shared per-block budget followed in `7a379c920`. Rerun: build the node with `--features runtime-benchmarks`, copy it and the runtime wasm to `target/poc2-bench/`, and run [`scripts/poc2-runtime-benchmark.sh`](../scripts/poc2-runtime-benchmark.sh) (about 8.5 minutes; instructions at the top of the script).

| Work (worst case) | Estimate | Measured |
|---|---|---|
| `add_records`, segment commitment on chain | flat 20 ms | **61.7 ms** |
| `close_blob` / `set_blob_live` / `release_blob`, 4,096 segments | 238 / 475 / 713 ms | **640** / 490 / **892** ms; they now declare the 4,096-segment case and refund |
| `advance_live_set_version`, 128 leaves, deepest tree | about 1,000 ms | 683 ms with 4,096 queued entries; 300 ms with the 1,024 of the final code |
| Live-set changes in `on_initialize`, 512 leaves and 4,096 additions, deepest tree | about 1,590 ms | 1,176 ms |
| Ticket verification (extension) / dispatch | about 2.0 / 0.36 ms | 1.29 / 0.38 ms |
| Data-slot vote verification | 1.93 ms | 1.37 ms |
| Poisson bound | 50 µs + 2 µs per term | 2.2 µs + 0.2 µs per term (1.6 ms at 8,192 terms) |
| One blob test, 4,096 segments | 82.5 ms | 45.7 ms |
| Promotions, 256 segments | about 104 ms | 43 ms |
| Soft expiry of one 4,096-segment blob / hard expiry of 1,024 segments | — | 890 / 127 ms (soft expiry now spread over blocks by the budget) |

- **The worst cases of `on_initialize` did not fit a block together.** Expiry (1.6 s declared, 0.84 s measured), live-set changes (1.2 s), blob tests (0.25 s) and the rest added up to 3.1 s against 2 s; lowering the live-set changes per block from 4,096 to 1,024 left 2.8 s, because the 512 leaf updates on the deepest tree dominate. Each part fitted alone, and every pallet test passed: their database weights are zero.
- **Fix: one budget.** PoC-2's mandatory work now shares 25% of the block (500 ms), consumed in order: ticket work, soft then hard expiry, live-set changes, tree pruning. Each part checks an item's bound (benchmarked or counted, whichever is larger) against what remains and resumes later from its queue or cursor; each lower part keeps a minimum (one soft-expiry segment, one hard expiry, 64 live-set changes, one pruning unit). The worst case is 665 ms, asserted by a runtime test. A blob's soft release now spans blocks (about 3 blocks for 4,096 segments when idle, up to 7 under load), and its event comes with its last segment.
- **`B_live` in practice** (AIP-3 Section 4a, deepest tree): 262 leaf updates a block under normal load, 101 with ticket work at its worst, 64 guaranteed. A backlog of large releases slows live-set updates but cannot stop them.
- **Queues bounded:** soft expiry is a map by height and position with a cursor (at most 8 heights and 64 blobs a block); hard expiry is a first-in, first-out map spent at most 1,024 a block within the era's budget; the active-version lookup bisects, at most 34 reads.
- **Not covered:** the benchmarks verify proof of space with a stand-in table, so the Chia proof-of-space check is not in the vote and ticket weights; live-set changes were not benchmarked at a realistic tree depth, only the deepest; the fixtures use a random key and are not reproducible byte for byte. The old vote fixture no longer decoded after PoC-2 changed `Solution`, so the existing vote benchmarks had been failing; it was regenerated.

## 6. AIP-6 estimator check (done)

- **Question:** AIP-6 sets its write quota from a plotting rate it measures on chain. Does the estimate follow real plotting?
- **Data:** read from a mainnet archive node, from launch (2024-11) to 2026-12 ([`aip-6-analysis/solution_history`](./aip-6-analysis/solution_history/)):
  - the author's solution in every 250th block, 42,834 samples;
  - the archived segment count at every era boundary;
  - the space history.
- **Results:**

| # | Finding | Change to AIP-6 Section 6 |
|---|---|---|
| 1 | The drafted `f × S / days` read about half the rate. A sector plotted during the window can win only after it is plotted. Weighting each solution by its time since the window's start matched twice the drafted estimate (median ratio 1.00, 80% of windows within ±7%). | `R̂ = N / Σ τ_i / S_i` |
| 2 | Mainnet archives a segment only every 9–29 hours. A sector plotted before the next segment kept the starting `history_size` and was missed. At this sampling the fix shows no systematic shift (median 0.96), but it changes single windows by up to 2 times. | the window starts when segment `h0` was archived; count `history_size ≥ h0` |
| 3 | Net growth of space is no check on plotting after launch, because plots go online and offline. In one week of January 2026, space rose by 4 × 10^6 sectors a day while about 3 × 10^4 a day were plotted. | the space history is used only for the launch months |
| 4 | The estimator, an age profile of `history_size`, and the separate realized-rate analysis agree: about 1–1.8 × 10^7 sectors a day at launch, and 5,000–12,000 in late 2026. | figures in AIP-6 and the overview |

- **Limits:** this check sampled one block in 250, with no votes. Below about 6,000 sectors a day at today's space, a window reads 0. On chain every block and vote counts, for a standard error of about 5% at today's rate.
- **Left to PoC-2:** an exact check, on a development chain where plotting is known, of farmer lag and of sectors plotted with an older `history_size`.

## 7. PoC-3 fork: Bitcoin timestamps (`pallet-bitcoin-timestamps`)

The runtime side of AIP-2 Section 6, wired into `subspace-runtime` at pallet index 15. The Bitcoin rules (header checks, retargeting, work, transaction parsing, Merkle branches, the commitment format) are in `sp-bitcoin-anchor`, shared with the node's anchor code; the pallet has no Bitcoin code of its own.

- **Header relay.** Starting from a trusted checkpoint of at least 11 headers, anyone relays Bitcoin headers in an unsigned extrinsic. Each header is checked as a Bitcoin node checks it:
  - the link to its parent and its proof of work;
  - the retarget every 2,016 blocks, recomputed exactly as Bitcoin Core does, including the 4× clamp;
  - a timestamp above the median time past and at most 2 h ahead of the chain's clock;
  - version 4 or more on mainnet.
  
  The canonical chain is the one with the most work, and reorganizations rewrite it back to the common ancestor. A reorganization that would replace more than 144 canonical blocks (a day; the deepest on record is 53, in 2010) is refused, in the transaction pool too, so a block that deep is final for the relay.
- **Era ends.** `frame_system` keeps only 250 block hashes, but a commitment arrives hours after its era. So the pallet records each era's last block (number, hash, time) and the latest archived segment header hash at the start of the next block. `pallet-subspace` now keeps that segment header hash.
- **Timestamps.** Anyone submits, unsigned, a Bitcoin transaction with the 72-byte commitment, its Merkle branch, and a Bitcoin block on the canonical chain with at least 6 confirmations.
  - The runtime checks the genesis prefix, the era's recorded end, and the segment header prefix.
  - It records whether the era is timely: the block's median time past is at most the era's end plus `S` = 6 h.
  - A proof in a lower Bitcoin block replaces a recorded one.
  - Transactions may carry witnesses. The txid is computed without them.
  - A transaction that is 64 bytes without witnesses is refused, because it could be an inner Merkle node.
- **Tested on real mainnet data** (`crates/pallet-bitcoin-timestamps/testdata/`, fetched by `fetch.py` from mempool.space and checked against the block hashes it reports):
  - 2,067 headers, heights 975,734 to 977,800. The checkpoint ends at the retarget height 975,744. The relay crosses the retarget at 977,760, where the bits change from `0x17021673` to `0x1701f0a3`, and recomputes them exactly.
  - Tampered headers are rejected: old bits at the retarget, a changed nonce, gaps, out-of-order headers, and timestamps too far ahead.
  - Merkle branches of four real transactions of block 977,780 (4,872 transactions) reach its Merkle root: the coinbase, a segwit transaction, an `OP_RETURN` transaction, and the last one. Through the pallet they pass every inclusion check and stop only at the missing AIP-2 commitment. A wrong index, a changed sibling, or a truncated transaction is refused.
  - No AIP-2 commitment is on mainnet yet, so the commitment path runs on regtest chains mined in the tests. Those tests cover recording, timely and untimely eras, replacement by a lower block, wrong genesis, era, hash and segment header, too few confirmations, a commitment on a branch that lost a reorganization, and the 64-byte case.
- **Reward.** The first timestamp of an era pays the reward to the account named by the first Taproot output after the commitment in the Bitcoin transaction, as AIP-2 Section 6 specifies, so the proof submission cannot be front-run. A later replacement by a lower block pays nothing. The runtime pays from the treasury (a placeholder amount until governance sets the AI3 rate). Tests: the named recipient is paid, a Taproot output before the commitment is ignored, a replacement pays nothing, no Taproot output means no reward, and an unpayable reward is recorded as unpaid.
- **Reorganized timestamps.** Records are indexed by the height of their Bitcoin block, at most 16 per block. When a reorganization replaces or removes that block, the record is removed with a `TimestampReverted` event, and the era can be timestamped again, typically by the same transaction mined on the new branch. The reward is not paid again: the first record settled it. Tests: a record reverted by a longer branch, its old proof refused, and the same transaction recorded again on the new branch without a second reward; with the tests' limits of 15 blocks and 4 timestamps, a reorganization replacing 17 blocks is refused (in the pool too) while one replacing 15 is followed, and a fifth timestamp in one block is refused.
- **Pruning.** Only headers within 4,032 of the canonical tip are kept, with every branch at the pruned heights, at most 100 heights per submission. Stored headers carry their median-time and retarget context, so nothing older is needed. Tests: 100 headers relayed with 20 kept leave exactly the last 21 heights, branches at pruned heights are removed, a branch from a pruned header is refused, and a reorganization inside the kept window still works.
- **Weights** are benchmarked (`benchmarking.rs`, generated into `crates/subspace-runtime/src/weights/pallet_bitcoin_timestamps.rs`): header submission, reorganization by depth with full blocks of timestamps, pruning, timestamp proofs by transaction size and Merkle depth, and the era-end hook. A header submission is charged for the deepest reorganization and the most pruning, and refunded what it did not use.
  Measured on a cloud VM (Intel Xeon, wasm compiled; reference times, before database weights):
  - a header: 9.5 µs;
  - a timestamp proof: 49 µs, plus 5.6 ns per transaction byte and 1.0 µs per Merkle level;
  - a reorganization: 107 µs per replaced block, with 16 timestamps in each;
  - pruning: 22 µs per height;
  - initialization: 2.1 µs per checkpoint header;
  - the era-end hook: 7.3 µs.

  In the runtime the database weights dominate. A replaced block costs 19 reads and 18 writes, so the 144-block limit and 100 pruned heights are what a submission is charged for in advance: with 1,000 headers, about 0.36 s of the 1.5 s a 2-second block allows normal extrinsics (ParityDb weights).
- **Relayer** built (`crates/aip2-relayer`; fork design Section 8.3). It relays headers, posts each era's commitment with a Bitcoin Core wallet (replace-by-fee bumps up to 1,500 sat/vB), and submits the proof after 6 confirmations. It proves again after a Bitcoin reorganization and keeps its posts across restarts.
  - Tested against the farmerless development chain (`subspace-test-runtime` now has the pallet), with an in-memory regtest node and with Bitcoin Core 29.0 in regtest: posting, a fee bump, proof, and a reorganization.
  - Every transaction is checked before broadcast to name the reward account: Core's wallet places change at random, and a Taproot change output could take the reward.
  - The reward goes to a 330-sat Taproot output keyed by the reward account, not to the change output's key: no Autonomys account can spend a reward sent to a wallet's change key (fork design Section 8.2).

## 8. When the AIPs go to the forum

After PoC-1 (done) and PoC-2 have produced data. The AIP drafts are edited in this repository's `aip/` directory only, so that there is one source.

---

## 中文摘要

**实施计划与 PoC**

- **目的**：PoC 用来验证设计、为 AIP 讨论提供实测数据，不是生产代码；等 PoC-1 和 PoC-2 拿到数据后，再把 AIP 发到论坛讨论。
- **原则**：
  - 按风险排序，每个 PoC 只回答一个问题；
  - PoC 的顺序不等于部署顺序，部署顺序以总览第 6 节为准（先 AIP-2，再 AIP-4，受限的 AIP-5 MVP 可与 AIP-4 同时或在其后上线、但不早于 AIP-2，然后 AIP-3 + AIP-6、AIP-7，最后完整版 AIP-5）；
  - 主线优先，AIP-5 最后；
  - 分三级：库级、单节点开发链、多节点测试网；
  - 测量结果回填到 AIP 的成本表，并注明平台。
- **七个 PoC**：
  - PoC-1：AIP-3/6 核心（库级），已完成；
  - PoC-2：开发链上的数据段完整生命周期已跑通（第 5.2 节，用的是求和树之前的 live list）：写入 → Pending → Live → 激活 → 数据槽出块 → Plotted → 释放 → 软过期 → 硬过期 → 死槽重填。数据槽的解校验开销与历史槽相同（多出的 witness 检查只有几微秒），区块导入耗时不受影响；重填在 farmer 同时出块时约 0.5 秒/记录。H 必须在创世时确定或与扇区绑定。改用求和树（第 5.1 节）并修复审查问题后重跑（第 5.3 节）：生命周期 476 秒跑完，数据槽与历史槽区块导入耗时相同（中位数 64.2 / 64.5 ms），重填降到 0.18–0.20 秒/记录，wasm 中 on_initialize 的 live set 工作在此规模下可忽略；add_records 的成本仍需单独 benchmark。运行时工作已在 wasm 中 benchmark（第 5.5 节）：add_records 实测 61.7 ms（原估 20 ms）；过期、live-set 更新、ticket 检验的最坏情况叠加会超出区块（3.1 秒对 2 秒），改为共用每块 25% 的预算后最坏 0.665 秒，B_live 实际为最深树上正常负载 262 次、至少 64 次；无界队列都已加上限。storage ticket 与 Recoverable 也已在开发链上跑通（第 5.4 节；修正 R̂ 窗口和 R̄_b 起点后，blob 在第一个 ticket 之后 22 个区块、共 19 个 ticket 时同时到达 Plotted 和 Recoverable，整个生命周期 471 秒；按审查要求 Recoverable 再加“每段至少 128 个不同位置”后，需要约 210 个 ticket 才到达；不能改用对位置数的置信界（farmer 可以只提交落在新位置上的 ticket），所以保留硬阈值，E_P 改为 200（覆盖 128 个位置的 99% 分位），T_blk 改为 32 以保持一期容量；farmer 不再重复证明自己已出块的审计；不带 ticket 的对照运行中共识解迟到的比例与带 ticket 时相近，单次运行看不出差别）：farmer 提交的 ticket 被验证和计数，blob 到达 Plotted 和 Recoverable，释放后计数器清除。发现：farmer 证明一个 ticket 约 3 秒，跟不上时链上读出的复制度偏低；R̂ 在新链上随链龄约按 1/age 下降，早期 r_t 过宽，使复制度下限 R̄_b 需要数百个 ticket 才能通过；AIP-6 的段计数上限 96 太低（PoC 用 256）；ticket 只能用有区块的 slot；W_t 内仍可事后补交 ticket；
  - PoC-3：用 drand 加比特币锚点替换 PoT，先做影子模式，再做替换分支；**影子模式已完成**：真实数据验证了 Δ = 4 h 和 S 的取值，并据此在 AIP-2 中加入锚点确认数 k = 3、slot 从激活时刻起算；正式分支已完成代码级设计（`aip-2-analysis/poc-3-fork-design.md`，计入投票、domain bundle 和运行时区块头中继后约 11–13.5 人周），第 1 步（`sp-beacon` 和 `sp-bitcoin-anchor` 两个库）已实现：锚点规则与影子模式回放完全一致，单次验签 0.72 ms；第 2 步已实现：drand 客户端和信标 gossip（`sc-beacon`），比特币跟随器（`sc-bitcoin-follower`，2,067 个真实主网区块头和 10,337 个锚点全部一致，在主网实时跟随 30 分钟）；下一步第 3 步（墙钟 slot 出块），与 PoC-2 改同一处共识代码；
  - PoC-4：AIP-7 抽样；已完成详细设计（`aip-7-analysis/poc-4-design.md`，约 5–5.5 人周，前四步可与 PoC-2 并行）；第 1–4 步已实现（`subspace-das`、`sc-das`：16–64 节点的测试网中诚实数据全部判为可用、扣留全部被发现；重建者、换 era 交接、节点进出、选择性保管者，由此在 AIP-7 加入交接规则；第 3b 步消除了全部误报；第 4 步实现重建自动触发和重抽，所有诚实节点在 `Live` 区块后 141–334 秒、提前触发时在它之前恢复可用，已写入 AIP-7；之后实现重建者登记、重抽预算、触发确认和删除离开节点，抽样节点 12–16 秒内找到所有重建者，重抽负载约减半，女巫节点不再能逼出解码，已写入 AIP-7）；分叉选择事件模拟发现 AIP-7 原规则会分裂，加入重新接纳和归档保护后在 312,000 次中无一分裂，第二轮逐节点仿真发现归档保护须按分叉点判断，之后 52,800 次无一分裂；第四轮（多个争议区块、搜索出的攻击者、传播长尾）在时延 3 秒内无分裂，但 `H` = 12 秒时慢节点会被分出去，`H` 改为 48 秒，已写入 AIP-7；第 6 步实现登记准入（农民密钥签名）、"已开始"/"已恢复"通知和首轮抽样预算：40 个假重建者下诚实节点仍找到真重建者并在 561 秒治愈，无准入时一个也找不到；一个重建者不工作时治愈由 481 秒降到 208 秒；首轮预算对比在单机上无结论；已写入 AIP-7（首轮预算除外）；设计第 5 步把 AIP-7 分叉选择放进节点（`--das-fork-choice-availability-delay`，可用性暂用替身）：待定区块、重新接纳、归档保护和保持、段头延后核对（方案 A）；开发链上标记 `Live` 的区块待定 30 秒后被接纳，48 秒保持后归档恢复；链的 `K` = 5 要求 `m` 和 `T_retry` 小于 `K`（设计第 11j 节）；待解决：从链上取合格密钥、多机重测多段对比、更强的自适应攻击者、64 节点以上的网络（需多台机器）、用 `sc-das` 替换节点里的可用性替身、交易池不打包不可用 blob 的 `mark_live`；已按 12-08 修订改用哈希承诺（设计第 11k 节）：托管校验每行 24 ms（原 0.36 秒），32 节点下两个段的托管 25 秒填满（原 249 秒），样本 1,192 字节、校验只需微秒，64 节点治愈时间 75–76 秒（原 141–334 秒）；不一致写入者的欺诈证明 5–11 秒传到全部 32 个节点，先通告再发送后每个节点约只收一份 1 MiB 的证明；
  - PoC-5：最小版 Data Domain；已完成详细设计（`aip-4-analysis/poc-5-design.md`，约 7–7.5 人周）；第 1–4 步已实现（密码学 `sp-data-domain`、链上控制面和挑战 `pallet-data-domain`、运营者和客户端软件，七个端到端场景用真实密码学跑通）；后续按 Fiat–Shamir 打开证明校验记录，每条 11 ms（原 306 ms），已写入 AIP-4；全零记录的检索挑战已修复；第 5 步已接入测试运行时，12 个 L1 场景用真实签名交易和 Wasm 出块全部通过，Wasm 校验每次 9–55 ms，占位权重低 14–24 倍，每块只能放 3 个公布应答；相应改动已写入 AIP-4；收尾已完成：pallet 限制同时打开的公布挑战不超过 `3 · T_pub / 2`，21 个调用有 FRAME 基准（在 test runtime 的 Wasm 中运行），替换了低 1.3–58 倍的占位权重，12 个 L1 场景在新权重下通过（`aip-4-analysis/poc5_weights/`）；未做：参考硬件上的基准、第 3 步的简化；
  - PoC-6：AIP-5 的比特币侧，WE 用模拟；共识层已验证，mempool 策略待在 Bitcoin Core 上确认。
  - 另有一项估计量检验（已完成，只用数据）：用主网每 250 个区块抽一个的出块 solution 检验 AIP-6 绘图速率估计量。结论：原公式因时间平均少算约一半，改为按时间加权；窗口从起点那一段归档时算起，避免漏掉下一段归档前绘制的扇区；上线后空间净增长不能代表绘图量（矿工上下线）；三种测量一致，上线时每天约 1,000–1,800 万个扇区，2026 年底约 5,000–12,000 个。
  - PoC-7：AIP-8/9/10 抗量子；AIP-8 第 1–3 节已实现并在开发链上测试（中途激活、V1 段根与独立重算一致、旧段根写入、重新归档复现全部段头），CI 通过；其余（两条补充规则、KZG 绊线、记录根列表、AIP-9、AIP-10 提前把 PoAS 换成 Merkle 证明）已写成规则，实现暂停（2026-12-08）。
  - 顺序：PoC-1 与 PoC-3 影子模式并行 → PoC-2（估计量检验已先完成）→ PoC-4 与 PoC-5 并行 → PoC-3 正式分支 → PoC-6。
- **PoC-1 结果**：
  - Q1–Q6 全部通过；
  - 记录替换每条 0.31 秒，与相同条件下的绘图相同（单个表生成器 0.307 秒）；数据槽验证 0.86 ms；54.1 万个段的活数据集合证明 640 字节；
  - 带来的设计修改都已写进 AIP：数据段使用独立的头链；取消强制刷新（原规则成本约为全网近期实际绘图量的 230 倍）；Plotted 只用 Live 之后填充的槽作证据；
  - PoC 代码的两处跟进已完成：数据槽的 PoS 种子同时绑定版本号和记录承诺（端到端测试确认，用原来按偏移推导的种子或其他版本的种子都无法通过验证），历史槽数量改为向下取整。
- **`B_live` 存储写成本（已实测，第 5.1 节）**：计数和树已在 `pallet-subspace` 实现并测试；100 倍规模下每块 512 次叶子更新约 1,000 次读写，按运行时自己的 `ParityDbWeight` 计约 59 ms，占普通交易预算 4%（原生内存测量 15.9 ms）；按 10% 上限、全是单段 blob 的最坏情况每块 2,752 次也只占 15%；PoC-2 现有的“每版本重建整表根、整表存一个存储项”在 5,500 万段时约 9 秒、单项 423 MiB，不可行。未测：wasm 执行、ParityDb 实盘、写时复制版本。
- **PoC-2（已完成，第 5.1–5.5 节）**：在单节点开发链上跑通写入 → Pending → Live → 绘图 → 验证 → Plotted → Recoverable → 释放 → 硬过期 → 重填的全过程，测量了区块导入、投票验证和运行时工作（wasm benchmark，各项共用每块 25% 的预算）。
- **AIP 只在本仓库的 `aip/` 目录下编辑**，保持单一来源。
