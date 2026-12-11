# PoC-4 design: data availability sampling (AIP-7)

| | |
|---|---|
| **Covers** | [AIP-7](../aip-7-data-availability-sampling-draft.md): the 16-cell group sample protocol, row custody by stratum, samples routed to custodians, writer-computed FK20 proof sets, and the pending-validity rule |
| **Plan** | [implementation plan](../implementation-plan.md), PoC-4: `subspace-networking`, fork choice, level L2, 4–6 person-weeks |
| **Status** | Design, 2026-12-05. Steps 1–3 built and measured (Sections 11a, 11b, 11d, 11e); automatic reconstruction (Section 11f); reconstructor discovery, re-sampling budget, confirmed trigger (b) and eviction (Section 11g); registry admission, notices and a first-round budget (Section 11h); fork-choice event simulation (Section 11c); fork choice in the node (Section 11j); ported to the hash commitments of the 2026-12-08 revision and measured again (Section 11k) |
| **Code base** | this repository at `6cb26d4c6` |

This document turns AIP-7 into a code-level plan for PoC-4: what the PoC answers, the crates and messages, how custody and sampling work on the existing DSN, a test network with adversaries, the fork-choice part, measurements, and tests. AIP-7's figures so far come from a CPU benchmark (FK20 and sample checks, `analysis/das_serving` in the research material) and a capacity model ([`custody/`](./custody/)). PoC-4 is the first test on a real network.

## 1. What PoC-4 must answer

1. **Does sampling work on the DSN?** Latency of a 75-sample round per segment, retries, and the share of samples served by the first custodian asked.
2. **Does custody place rows where samplers look for them?** Custodians decide for themselves that they are among the `r_c` closest nodes to a custody key; samplers find custodians by a DHT lookup. How often do the two views agree, and how does that change with churn?
3. **Is serving equal to sampling per node?** AIP-7's central scaling claim, measured on real traffic, not averaged in a model.
4. **Is withholding detected, and how does selective serving split views?** With a withholding writer, wrong proofs, and adversarial custodians.
5. **Does pending validity resolve within `T_retry` < `K`?** First in an event simulation, then in the node's fork choice.

## 2. Scope

| In | Out (and why) |
|---|---|
| The sample and row protocols on `subspace-networking`, real libp2p | relay-based privacy (AIP-7 Section 6, optional) |
| Synthetic data segments with real commitments, built by PoC-1's `subspace-data-segments` | real blobs from a chain (needs PoC-2) |
| A chain feed that announces `Pending` segments and eras to the test network | the runtime's `mark_live` inherent and `S_e` from `n̂_e` (step 5, after PoC-2) |
| Custody, sampling, serving, reconstruction, writer FK20 | GPU FK20 |
| Fork choice: event simulation first, then `sc-consensus-subspace` | light clients with a sampling share `f` (a parameter of the sampler only) |
| Adversarial writer, custodians, and churn | Sybil placement near custody keys (the same attack and defences as for piece caches) |

**Dependency on PoC-2.** Steps 1–4 use no chain and touch neither `pallet-subspace` nor block import, so they run in parallel with PoC-2. Step 5, the fork-choice integration, edits `sc-consensus-subspace`'s block import, which PoC-2 also edits, so it follows PoC-2.

## 3. Crates

| Crate | Contents |
|---|---|
| `subspace-das` (new) | grid types (`DataIndex`, row, group, coset); the `Sample` (568 bytes in AIP-7 since PoC-4 step 1); **verification** of a sample (multi-proof against `C_row` with `check_proof_multi`, and `C_row` against the segment commitment); **FK20 multi-proofs** for all 4,096 groups of a record and the 192 KiB proof-set format; **batched proof-set check** (random linear combination, as `verify_cell_kzg_proof_batch` in EIP-7594); row extension by FFT; custody keys and strata; the commitment-manifest consistency check (`extend_commitments` over the 128 source commitments) |
| `subspace-networking` | two request-response protocols (Section 4); no change to existing protocols |
| `sc-das` (new) | the node components: `CustodyManager`, `CustodyStore`, `Sampler`, `Server`, `Reconstructor`, and an availability cache per segment and blob; driven by a `PendingFeed` (a mock in steps 1–4, the chain in step 5) |
| `das-writer` (tool) | builds segments from bytes, computes proof sets, pushes rows to custodians; adversarial modes |
| `das-testnet` (harness) | runs many nodes, a writer, a chain feed, and adversaries; collects measurements |
| `sc-consensus-subspace` (step 5) | pending validity in block import and fork choice, and holding back archiving (Section 7) |

FK20 is taken from the CPU benchmark behind AIP-7's cost figures (rust-kzg-blst at the revision Subspace pins, with the 2^15 G1 powers embedded in `subspace-kzg`), which already checked every multi-proof against on-demand openings.

## 4. Protocols

Both follow `GenericRequest` (`crates/subspace-networking/src/protocols/request_response/handlers/generic_request_handler.rs`), like `CachedPieceByIndexRequest`.

**`/subspace/das-sample/0.1.0`.** Several samples of one row per request, because a sampler's draws on the same row go to the same custodians.

```rust
pub struct DasSampleRequest { pub data_index: u64, pub row: u8, pub groups: Vec<u16> }   // up to 16 groups
pub struct DasSampleResponse {
    pub row_commitment: [u8; 48],
    pub row_witness: [u8; 48],                  // C_row against the segment commitment
    pub cells: Vec<Option<([[u8; 32]; 16], [u8; 48])>>,   // per group: 16 cells and the multi-proof
}
```

One group costs 512 + 48 bytes plus the 8 index bytes: 568 bytes for a single group (AIP-7 Section 2). The row commitment comes from the manifest the sampler has already checked, so responses carry no commitment or witness; the `row_commitment` and `row_witness` fields below are dropped in step 2. A server answers from its custody store: it extends the row by FFT once per row (cached while hot) and looks up the proofs.

**`/subspace/das-row/0.1.0`.** For custody: the writer's push, replication among custodians, repair, and reconstruction.

```rust
pub struct DasRowRequest { pub data_index: u64, pub row: u8 }
pub struct DasRowResponse { pub record: Option<Vec<u8>>, pub proof_set: Option<Vec<u8>> }  // 1 MiB, 192 KiB
```

The writer's push uses the same protocol in the other direction (`DasRowOffer`: the custodian then requests the row), so a node never accepts unsolicited megabytes.

## 5. Custody

- **Keys.** For row `r` of a segment in stratum `t = H(data_index) mod S_e`, the key is `H("aip7-custody" ‖ r ‖ t ‖ era)`. In steps 1–4 `S_e` and `era` come from the harness; step 5 reads them from the runtime.
- **Who custodies.** At each era change, a node computes the `256 · S_e` keys and, for each, whether it is among the `r_c` closest peers to the key in its own routing table. That is a local computation over the Kademlia buckets, no network traffic.
- **How samplers find custodians.** `get_closest_peers(key)` (`crates/subspace-networking/src/node.rs:186`) once per topic per era, cached.
- **Measuring agreement.** The two views can differ: a custodian's routing table is not the global truth. The harness records, per topic, the set of nodes that consider themselves custodians and the set samplers find, and reports the overlap. A sampler that reaches a non-custodian gets an empty response and tries the next; the cost is counted.
- **Filling custody.** When a segment becomes `Pending`, the writer pushes each row once to one custodian it found. Custodians of the same topic find one another by the same lookup and replicate. Custodians check the record against `C_row` (one commitment, a 2^15-point MSM, about 0.3 s), `C_row` against the segment header, and the proof set by one batched check. They keep both until the blob is `Live` or `Dropped`, then keep the record as a piece-cache entry until `Recoverable` and drop the proof set.
- **Churn.** At an era change, or when a custodian sees a closer peer join, it hands rows over with the row protocol; a joining custodian pulls the rows of its topics from the others. The harness kills and starts nodes at a set rate and measures rows that fall below `r_c` holders and time to recover.
- **Reconstructors.** Nodes configured as reconstructors custody whole strata. One that holds 128 rows of a segment extends it to 256 and re-seeds custodians that lack rows. Samples whose custodians all fail may go to them.

## 6. Sampling

- For each `Pending` segment the sampler draws `k` = 75 (row, group) pairs from a secret seed, groups them by row, and sends each row's request to a random custodian of the row, retrying the others for up to `T_s`, then reconstructors.
- It verifies every returned group (1.55 ms each on one core, measured) and the row commitment's witness, and checks the segment's commitment manifest once.
- A segment is available to the node when all 75 samples verified, the manifest is consistent, and the node holds the rows it custodies in that segment. A blob is available when all its segments are. The result goes to an availability cache that block import reads in step 5.

## 7. Fork choice (step 5, after PoC-2)

- **Event simulation first** (in `das-testnet`, no chain): nodes, blocks containing `mark_live`, per-node availability from the sampling results, the pending-validity rule (no building on, no weight for, no archiving past a pending block), and `T_retry` = 60 against `K` = 100. Adversaries serve selectively so that a chosen share of nodes is convinced. The simulation measures how long views stay split and confirms that no node archives across a pending block (AIP-7 open question 3).
- **Then in the node.** In `sc-consensus-subspace` block import:
  - a block whose body contains `mark_live` for a blob that is not yet available to the node is imported with `ForkChoiceStrategy::Custom(false)` and marked pending in aux storage;
  - when the blob becomes available, the block's weight is counted and fork choice is re-run for its descendants;
  - after `T_retry` blocks it is treated as invalid;
  - the archiver does not archive past a pending block (the archiving point waits);
  - the slot worker does not author on a pending block.

## 8. Adversaries in the test network

| Adversary | Behaviour | Expected |
|---|---|---|
| Withholding writer | pushes fewer than 3/4 of the groups (withholds whole rows from custodians, or groups within rows) | every honest sampler finds the segment unavailable with probability `1 − (3/4)^75`; the blob is not marked `Live` |
| Wrong proofs | proof sets with wrong multi-proofs for some groups | custodians' batched check rejects the row; samplers see those groups as unavailable |
| Inconsistent parity | parity rows that are not the extension of the source rows | the manifest check rejects the segment |
| Selective custodians | adversarial custodians answer only chosen samplers | views split; the split lasts at most `T_retry` (simulation, Section 7) |
| Silent custodians | adversarial custodians answer nobody | samplers retry other custodians; the extra latency and fallback rate are measured |
| Churn | nodes leave and join at a set rate | custody recovers; sampling succeeds |

## 9. Measurements

| Quantity | Compared with |
|---|---|
| Time for a node to finish one segment's 75 samples; requests per segment; retries | `T_s` = 30 s; `D_s` = 100 blocks |
| Bytes sampled and bytes served per node, per segment and over the run | AIP-7: equal on average; 41.6 KiB sampled per segment |
| Custody bytes received and forwarded per node | [`custody/`](./custody/) model |
| Agreement between self-assigned custodians and those found by lookup | — |
| Detection rate of withholding, false alarms for available segments | `(3/4)^75`; zero |
| Writer: FK20 proof sets per segment, wall time on N cores | 0.57 core-hours per segment |
| Server: FFT and lookup time per request | 21 ms per record extension |
| Pending-validity split duration under selective serving | `T_retry` = 60 < `K` = 100 |

**Scale.** A four-core cloud machine runs about 32–64 nodes in one process; the Mac mini or several machines are needed for a few hundred. At these sizes AIP-7's formula gives `S_e` = 1, so strata are tested by setting `S_e` above the formula (2, 4 and 8 with 64 nodes), which raises each node's custody share accordingly; the measurements are reported per topic so they extrapolate.

## 10. Tests

- **L0 (`subspace-das`):** a sample from a real segment verifies and every corrupted field fails; FK20 proof sets match on-demand openings at random groups; the batched proof-set check rejects a set with one wrong proof; custody keys and strata are deterministic; the manifest check rejects an inconsistent parity row.
- **L0 (`sc-das`):** sampler, custody manager, and server against an in-memory network: retries, fallback, availability cache, era change and handover.
- **L2 (`das-testnet`):** the scenarios of Section 8, each with honest controls; then the fork-choice simulation; then, in step 5, a small network of dev nodes with pending validity in block import.

## 11a. Step 1 results

[`crates/subspace-das`](../../crates/subspace-das) implements the grid (columns in natural order: even columns are the record's chunks, odd ones the erasure-coding extension, as farmers' s-buckets), row extension, FK20 proof sets in natural group order, the 664-byte sample and its verification, the batched proof-set check, custody keys and strata, and the manifest check. Tests pin the ordering against the archiver and farmer code, compare FK20 with on-demand proofs, and reject every corrupted sample field and every single-bit flip of an encoded sample. On one core ([`das_costs/`](./das_costs/)): FK20 7.88 s per record (0.56 core-hours per segment; AIP-7 cites 8.0 s); a sample's multi-proof check 1.49 ms, and 2.5–2.8 ms with decoding and the row witness; the **batched check of a row's 4,096 proofs 113 ms**, against about 6.1 s one by one; a custodian's full check of a row about 0.6 s; the manifest check about 0.1 s.

Two findings, adopted in AIP-7 Section 2: the sample's 8 index bytes carry a 40-bit `data_index`; and since a sampler that has checked the manifest already knows every record commitment, samples drop the row commitment and its witness (568 bytes, about 1.5 ms per check). Step 2 switched `subspace-das` to the 568-byte form.

## 11b. Step 2 results

`subspace-das` now encodes 568-byte samples and takes `C_row` from a `CheckedManifest` (a full sample check: 1.52 ms on one core). `subspace-networking` gained `/subspace/das-sample/0.1.0`, `/subspace/das-row/0.1.0` and `/subspace/das-row-offer/0.1.0` (the writer's push) and a DHT key type for custody keys. The new crate [`crates/sc-das`](../../crates/sc-das) holds custody, the sampler, the writer push and an in-process test network (`examples/das_testnet.rs`); full results in [`das_testnet/`](./das_testnet/).

In networks of 16 and 32 nodes (2 segments, r_c = 4, S_e up to 4):

- **Custody:** every row got exactly 4 holders; self-assigned custodians matched the true 4 closest for 100% of topics, and lookups matched them for 100% of up to 32,768 lookups (static network, complete routing tables). Filling custody took about 250 s per era, bound by 0.36 s per custodian row check on 3 shared cores; the writer uploads 2.4 times the source.
- **Honest sampling:** every node found every segment available, with no failed requests; 75 groups (41.6 KiB) per node per segment. One node alone: median 0.15 s per segment, of which 0.10 s is the manifest check. All nodes at once: 2.4–5 s, bound by the shared CPU.
- **Serving vs sampling:** the mean is 1.00 (an accounting identity), but per node it ranges from about 0.5 to 2.2, tracking the uneven number of custody topics XOR placement gives a node (correlation 0.97).
- **Silent custodians** (a quarter of nodes): still available everywhere through retries; median about 8 s per segment.
- **Withholding writer** (129 whole rows, or half the groups of 129 rows): 0 nodes found it available; the verdict comes at the timeout T_s ≈ 31 s. No false alarms in 400 honest node-segments.

Fixed during the runs: `GenericRequestHandler` serves one request at a time and drops beyond a queue of 50, which caused 3 false alarms at 16 nodes. Custodians now keep the extension their check computed, and samplers retry in rounds with back-off and doubling timeouts. About 0.1% of lookups missed custodians in one era; samplers now look up once more after a failed round. Deviation: a custodian's check skips the record-commitment MSM, since the batched proof-set check already binds the record to `C_row`, which brings it from 0.6 s to 0.36 s (to revisit in AIP-7 Section 5). Not done: reconstructors, churn and handover at era change, selective custodians and fork choice, networks above 32 nodes, real bandwidth limits.

## 11c. Fork-choice event simulation (step 4, first part)

[`fork_choice/`](./fork_choice/) simulates one contested `mark_live` block under selective availability: an adversary's share `α`, a convinced share `q` of honest power, and a time `τ` at which the blob reaches the unconvinced nodes. It ran 1,000 runs per cell over a grid of these.

- **AIP-7 as written is not safe.** `T_retry < K` does not prevent an irreversible archiving split. When the side with the data is about as heavy as the rest, convinced and unconvinced nodes archive conflicting chains: 12% of runs with no adversary and `q` = 0.5, 59% with `q` = 0.6, and 42% with `α` = 0.25 and `q` = 0.4. Changing `T_retry` from 20 to 300 blocks does not change this.
- **Proposed fix:** re-admit `B` when the blob becomes available after `T_retry`, and add an archiving guard. A node never archives past `h(B)` on a branch without `B` if it has seen the chain through `B` at archiving depth while that chain was not lighter by more than 6 blocks. It had no split in 312,000 runs, including 3 s propagation delays.
- **Cost of the fix:** unconvinced nodes stall finality, but only when the convinced side was competitive and the data never arrives. This happens in at most 0.7% of runs when the adversary acts almost alone, and the stall ends when the data arrives.
- **Fast verdicts are harmless:** with the verdict times measured in step 2 (8 s and 31 s), no rule ever split.

**Second round** ([`fork_choice/sim2.py`](./fork_choice/sim2.py)): each of 64 honest nodes on its own (delay 0.5–3 s, verdict time, archiving), the convinced shares and verdict times measured in step 3, an adversary that times its releases per node to keep the sides balanced, and three contested blocks stacked or on separate branches.
- **One contested block** (84,000 runs): the guard never split; without it, 23–83% of runs split once half of honest nodes were convinced and the data took 20 minutes or more, and 5% at the unrecoverable case's 17% with a third of block production adversarial. With the data within 20 minutes nothing stalled; with the data never arriving, 25–87% of runs left some nodes not finalizing.
- **Three contested blocks** (32,400 runs): the guard as worded, "never archive past `h(B)` on a branch without `B`", split in 333 of 10,800 runs. With several contested blocks, a branch can conflict with the chain through `B` below `h(B)`. Keyed to the fork point with that chain, the guard never split, and stalled in exactly the same runs. Adopted in AIP-7 Section 4.
- **Liveness rests on reconstruction:** a stall ends only when the data arrives, so AIP-7 Section 5 now asks reconstructors to start when a block marks a blob `Live` and their own sampling fails.
- The simple balancing adversary was weaker than the static one; a stronger adaptive strategy is not ruled out.

## 11d. Step 3 results

Reconstruction, era handover, churn, selective custodians, and networks of 64 and 128 nodes, all in [`crates/sc-das`](../../crates/sc-das); full results in [`das_testnet/step3/`](./das_testnet/step3/).

- **Reconstructor.** It collects the rows it can, and with at least 128 of 256 recovers the rest by erasure decoding (the archiver's `ErasureCoding::recover` per chunk position), computes the missing proof sets by FK20, and re-seeds custodians. With 160 rows pushed in a 32-node network, decoding the 96 missing rows took 7.7 s on 3 threads; FK20 took 8.7 s per row per core, 97% of the cost (about 0.31 core-hours for half a segment). All 256 rows were back with 4 holders within 48 s, and all 32 nodes then found the segment available. With 127 rows it recovers nothing, and every node finds the segment unavailable.
- **64 nodes.** Custody fill 253 s; self-assignment 100% correct, lookups 99.9%. Honest sampling: 128 of 128 available, median 10.6 s with all nodes at once (0.16 s alone). Serving over sampling per node: mean 1.00, range 0.49–1.87. Both withholding patterns found available by 0 of 64 nodes; no false alarms in honest rounds.
- **Era handover** (64 nodes). New custodians pull from the previous era's custodians, which keep serving during an overlap; the writer is not needed. All 1,916 pulled rows came from previous-era custodians, with none failed or rejected. With samplers also asking previous-era custodians, all 64 nodes verified their samples within 18 s; without that, none did. 4 of 64 nodes did not yet hold their own new rows at `T_s`, so **AIP-7 needs an overlap rule**: the custody condition should apply to the previous era's rows until the overlap ends.
- **Churn** (32 nodes; one leaves and one joins every 10 s for 300 s, 78% replaced). No row lost all its holders (fewest 1); a row below 4 holders returned to 4 after a median of 41 s (p90 139 s). 27 of 250 verdicts (11%) were false alarms from request timeouts, likely refresh lookups competing with sample requests; not fully isolated.
- **Selective custodians** (64 nodes). Views split only on rows whose 4 custodians are all adversarial. Placing adversaries on 2 custodian sets captured 9–45 rows, and 6 of 208 unfavoured honest verdicts were convinced; with 12 captured rows every unfavoured node failed. An honest reconstructor healed every split. With recoverable data served to a favoured half, 50–88% of honest nodes were convinced, the band where AIP-7 as first written split. With a colluding writer (unrecoverable), honest custodians of withheld rows refuse the segment even when their samples verify, so only 0–17% of honest verdicts were convinced. Convinced nodes decide in 3.4–9.8 s, unconvinced ones at 30 s. These are the inputs of the second fork-choice simulation (Section 11c).
- **128 nodes** is this machine's limit: honest sampling 256 of 256 available but with a median of 27.5 s, just under `T_s`, and adversarial and handover rounds gave false alarms from overload. About 10 requests per segment fail fast even for one node alone, possibly because `get_closest_peers` returns peers without addresses (unverified). Larger networks need several machines.

Fixed during the runs: timed-out lookups were cached as a custodian set of only the node itself (now not cached, and retried each round); custodian row checks starved sample checks during the handover (samples now have their own CPU permits); stale previous-era lookups are dropped when the overlap ends; the custody condition now applies to the rows custodied when sampling started. Deviations: the overlap is a harness duration; the reconstructor is started by the harness, not by a trigger; recovered proof sets are recomputed by FK20, not decoded over G1. Not done: an automatic reconstructor trigger and several reconstructors, G1 decoding of proof sets, churn during an era change, and multi-machine runs.

## 11e. Step 3b: false alarms under churn and at 128 nodes

Both remaining false-alarm causes of step 3 were found by instrumentation and fixed ([`das_testnet/step3b/`](./das_testnet/step3b/)).

- **Churn.** A node has 13 outgoing-request permits shared by DHT lookups and sample requests, and a lookup holds its permit until it ends. Custody refreshes (256 lookups each, started every 20 s, taking a median of 75 s) piled up to 15 at once; 79% of failed requests timed out still waiting for a permit, and unavailable verdicts tracked the number of refreshes running (43 of 44 with 6 or more). Departed peers were not the cause: dials to them failed in 0.2 s. A second cause: each refresh first cleared all cached lookups. Fixes in `sc-das`: one refresh at a time; a budget for background lookups (`background_lookups`, 4 of the 13 permits); the sampler's own lookups stop at `T_s`; refreshes replace cached results as they arrive. Churn (32 nodes, 78% replaced in 300 s): **0 of 254** verdicts unavailable (step 3: 27 of 250), median sample time 4.3 s (11.2 s), rows back to 4 holders after a median of 28 s (41 s).
- **128 nodes.** Every failed request was a fast dial failure to a custodian missing from the sampler's routing table: Kademlia gives addresses only from the routing table and from queries in progress. `subspace-networking` gained `Node::get_closest_peers_with_addresses`, which passes on the addresses the query result carries; `sc-das` dials with them. At 128 nodes, failed requests per node fell from 7.4 to 0 (one node at a time) and from 24.0 to 0 (all at once), and the median time from 18.0 s to 13.4 s. `PieceProvider` uses the same lookup-then-request pattern and may benefit too.
- **No regression at 64 nodes:** honest sampling 128 of 128 with no failed request; both withholding patterns found unavailable by every node. The cold-cache silent-quarter round sits at the `T_s` edge under machine load (step 3's code gave 62 of 96 under the same load).
- **Not resolved:** departed peers stay in cached custodian sets (about 2 fast dial failures per verdict here, possibly dial timeouts on a real network); 128 nodes remains at this machine's CPU limit. The in-process network tests of `sc-das` failed at varying points under machine load, as on CI runners, and were `#[ignore]`d for a while; Section 11i gives the causes and fixes, and they run in CI again.

Adopted in AIP-7 Section 5 (*Finding custodians*).

## 11f. Step 4: automatic reconstruction and healing times

Step 3's stalls end only when data arrives, so reconstruction now starts on its own ([`das_testnet/step4/`](./das_testnet/step4/)). Runs used 64 nodes (16 adversaries, 48 honest, 24 favoured); `c` is the number of captured rows, those whose 4 custodians are all adversarial.

- **Trigger.** A reconstructor reconstructs a segment when (a) its own sampling failed and it has not found the segment available since, or (b) at least 2 distinct peers asked it for samples of rows it does not hold. Samplers fall back to reconstructors only after every custodian of a row failed, so (b) costs no new message and also covers an adversary that serves the reconstructor itself. An attempt collects rows in passes; with ≥ 128 rows it decodes, computes FK20 for its share, re-seeds custodians and serves the recovered rows; with fewer it backs off (60 s, 120 s) and gives up after 3 attempts. One reconstruction at a time per node. Several reconstructors split the missing rows by rendezvous hashing over (segment, row, peer); a split by closeness to the custody key failed, because captured rows share custodians and their keys cluster.
- **Re-sampling.** Every node re-samples a segment it found unavailable, with fresh draws, after 10 s, doubling to 60 s. Before this step nothing re-sampled.
- **Healing time** (all 48 honest nodes available). With the trigger at `mark_live`: one reconstructor 141 s at `c` = 8, 315–334 s at `c` = 30–40; two reconstructors 239–240 s at `c` = 30–33, with no row computed twice; trigger (b) alone gives the same times. Without a reconstructor: not healed in 300 s at `c` = 40. Starting as soon as (a) or (b) holds, without waiting for `mark_live`: healed 139–234 s after the verdict, before any `mark_live` block can exist (≥ 600 s), so **τ = 0** for the fork-choice simulation. In one run at `c` = 40 FK20 took about 193 s of the time and 386 of 490 reconstructor core-s; healing came through the reconstructor serving samples, since re-seeding to adversarial custodians is refused.
- **Honest network:** the trigger never fired and nobody re-sampled. **Unrecoverable data** (colluding writer): each reconstructor held 127 rows in each of 3 attempts, spent about 50 core-s, gave up, and convinced no extra node.
- **For AIP-7.** Start reconstruction on (a) or (b) and no later than `mark_live`, rather than at `mark_live`; custodians keep proof sets until the `mark_live` block is archived; samplers fall back to reconstructors when custodians answer "don't have", not only when unreachable; AIP-7 does not yet say how samplers find reconstructors and their addresses.
- **Not resolved:** cost of re-sampling many unrecoverable segments; two Sybil peers can force one collect-and-decode (about 120 core-s) per Live segment; reconstructors leaving mid-way and the concurrency cap untested.

Adopted in AIP-7 Section 3 (*Where*, *Re-sampling*), Section 5 (*Reconstructors*, *Proof sets are temporary*), Security considerations, Costs and Open question 3.

## 11g. Step 5: finding reconstructors, a re-sampling budget, a confirmed trigger (b), eviction

Step 4 left open how samplers find reconstructors, the cost of re-sampling many unrecoverable segments, Sybil-forced decodes, and departed peers in cached custodian sets ([`das_testnet/step5/`](./das_testnet/step5/)). Runs used 64 nodes (32 for churn), β = 0.25, `mark_live` at the verdict point. The machine was shared with other simulations (load average 4–14), so CPU times are noisy and several runs were repeated.

- **Discovery.** Reconstructors are DHT clients, which lookups do not return, so each announces itself with its addresses to the `r_c` DHT servers closest to `K_rec(e,t) = H("aip7-reconstructors" ‖ e ‖ t)` (protocol `/subspace/das-reconstructors/0.1.0`), at the start of the era and every 60 s; servers keep an entry 180 s, at most 32 per key. Samplers look up `K_rec` once per era and re-ask the servers after as long as they have known reconstructors (10–120 s), every 10 s while they know none. With no list from the harness every sampler knew all reconstructors 12.1–15.6 s after the start, and all 48 honest nodes were available 305–316 s after `mark_live` at `c` = 23 (231 s at `c` = 10), in line with step 4. Cost: 1 lookup per era plus 4 small requests per query. Adversarial registry nodes answering empty did not hide reconstructors. A first rule (re-ask every 120 s once one is known) left half the samplers knowing only one of two reconstructors after 120 s.
- **Re-sampling budget.** Apart from first rounds, at most 4 segments re-sampled at a time and 600 sample requests per minute (token bucket), due rounds ordered by: held back ≥ 120 s, `Live`, smallest share of failed rows (in eighths), newest. With 12 unrecoverable segments plus one recoverable: steady load 1,105–1,179 requests per node and minute without the budget, 490–590 with it; the recoverable segment healed for all 48 nodes in 382–492 s without and 593 s with it. The first budget run starved the recoverable segment (hence the 120 s rule) and showed one reconstructor waiting on another that never started on the segment (hence a cover check, not exercised in the later runs). First rounds are unbudgeted and overloaded the network at the start.
- **Trigger (b) with confirmation.** Before (b) counts, the reconstructor pulls up to 8 of the asked-for rows at random from custodians and other reconstructors for 10 s; if it gets them all it serves them and needs 2 new peers, at least 15 s later. Two Sybils asking about an available segment for 120 s: step 4's rule decoded once (93 core-s), the new rule confirmed 8 times, dismissed all, and pulled 63 rows (23 core-s). Adversaries serving the reconstructor its own samples still triggered it 10.2 s after `mark_live`; healed in 311 s.
- **Eviction.** A node that cannot dial a peer removes it from every cached custodian set and looks those up again on next use. Under churn (32 nodes): repeated dial failures to departed peers 271 → 43, failed sample requests per verdict 2.48 → 1.60, no sampling false alarms either way; cost about 115 extra lookups per node in 5 minutes.
- **`PieceProvider`.** Its random walk now dials with the addresses its lookup returned (step 3b's fix for DAS, applied there); a new test passes, not measured at 128 nodes.
- **Not resolved:** registry admission (anyone can announce and push out honest entries; servers do not check they are responsible for the key); a known reconstructor that never starts delays the split until the cover check; the budget adds about 2 minutes of catch-up (a notice from the reconstructor to samplers that asked would cut it); unbudgeted first rounds; requester /16 filters, several strata and reconstructors leaving mid-way untested.

Adopted in AIP-7 Section 3 (*Re-sampling budget*), Section 5 (*Trigger*, *Several reconstructors*, *Finding reconstructors*, *Churn*), Security considerations, Costs and Open question 3.

## 11h. Step 6: registry admission, "started" and "recovered" notices, a first-round budget

Step 5's open issues 1–4 ([`das_testnet/step6/`](./das_testnet/step6/)); 64 nodes, β = 0.25, on a shared machine (load average median 9.8), one trial per arm.

- **Admission.** Announcements are signed by the farmer key (protocol `/subspace/das-reconstructors/0.2.0`); a registry node keeps only keys that signed a block or vote in the previous era (given by the harness here), only for `K_rec` keys it is responsible for, one entry per key, and refuses new keys when full; samplers re-verify. With 40 fake reconstructors flooding announcements (`c` = 30): without admission 0 / 48 honest nodes knew both real reconstructors, the fakes absorbed 155,556 requests, both reconstructors computed all rows and the segment was not healed for all within 600 s; with admission 48 / 48 knew both, only the 2 fakes with eligible keys got in, the split held and all were available 561 s after `mark_live`.
- **Notices** (`/subspace/das-reconstruction/0.1.0`). `Started` restricts the rendezvous split to reconstructors that said they started: with one of two reconstructors inert, healing took 208 s instead of 481 s. `Recovered` goes to the peers that asked the reconstructor for rows it lacked; they re-sample at once (23 nodes did).
- **Fallback ordering.** Samplers try fallback reconstructors by (hits − misses).
- **First-round budget** (4 first rounds at a time; re-sampling waits behind them unless notified or held back 120 s). Inconclusive: with 12 unrecoverable segments plus one recoverable no arm healed all nodes within 1,500 s, because one reconstruction took 9–23 minutes on this machine; 0–3 of 48 nodes were convinced at the verdict in every arm.
- **Not resolved:** eligibility from the chain (needs the node), eligible but malicious reconstructors, the many-segment comparison on several machines, the cause of failed first verdicts under many segments.

Adopted in AIP-7 Section 3 (*Re-sampling budget*: notified rounds first), Section 5 (*Several reconstructors*, *Finding reconstructors*, *Admission*, *Recovered notice*), Security considerations, Costs and Open question 3; the first-round budget was not adopted.

## 11i. The `sc-das` network tests under machine load

The in-process network tests of `sc-das` (`testnet`, `reconstruction`, `handover`, `trigger`; 8–10 nodes in one process on 4 worker threads) failed at varying assertions on a Windows CI runner and on a loaded Mac. Under load on the Mac (5 of 10 cores busy) `testnet`, `reconstruction` and `trigger` failed 3 of 3 runs, `handover` passed 3 of 3 and step 5's `discovery` failed 1 of 3. Four causes, all fixed:

- **Dials to live peers failed on macOS and Windows (the main cause).** `libp2p-tcp` dials from the listening port, so re-dialling a peer whose previous connection (closed after the networking crate's 3 s idle timeout) is still in `TIME_WAIT` reuses the address 4-tuple. Linux fails that connect with `AddrNotAvailable`, which `libp2p-tcp` retries from a new port; macOS and Windows fail it with `AddrInUse`, which it reports as a dial failure. In one `testnet` run 8,319 of 8,323 outgoing connection errors were this. `subspace-networking`'s transport now retries such a dial from a new port (2 errors left in the same run, 203 dials recovered, no failed request); test `redial_after_idle_close`. Measurements of Sections 11b–11g ran on macOS and include such failures, counted as dial failures (for example step 5's repeated dial failures); they were not re-measured.
- **Evicted peers left custody sets empty.** Each such failure evicted a live custodian from every cached set (Section 11g), and only the sampler looked a set up again. Replication, the writer's push and custody pulls used sets shrunk to the node itself, so rows stayed with one holder. `CustodyManager::custodians` now looks up a set that lost a peer again for every caller (the sampler still does it in the background).
- **A row nobody serves blocked the others.** `pull_rows` retried each row with back-off until its deadline while it held one of the `parallel` slots, so a few withheld rows stalled the collection of the rest: a reconstructor collected 72–128 of 130 rows in its window, and 115–121 of 127. It now tries all missing rows in passes, with the back-off and the second lookup between passes, and starts no lookup or fetch after its deadline (the first round used to run past it: 34.8 s for a 4 s window on the CI runner). A fetch in progress at the deadline still finishes: under CPU load most of it is the row check, and cutting it off left collection windows with no row at all.
- **Replication had no retry.** A custodian that accepted a row fetched it once; a request dropped by a busy peer (the 50-request queue of Section 11b) left the row short of a custodian. It now fetches up to 4 times with back-off (1, 2, 4 s, ±20%), and re-sends a replication offer that got no answer.

In the test harness, the reconstructor (a Kademlia client) was assigned custody from its own routing table, which counts itself, so it "custodied" about 40 rows nobody pushed to it and had to pull them within `T_s`: in a debug build on a CI runner `trigger` found the honest segment unavailable there. It now only takes the era's parameters, as in the step 4 and 5 harnesses. The `reconstruction` test collects while a pass still gets rows (at most 240 s), since a debug build checked about 22 rows per 4 s pass on CI. After the fixes each test, including step 6's `signed_admission`, passed 10 runs in a row with 5 of 10 cores busy (release build), and the debug builds CI runs passed under load too.

## 11j. Fork choice in the node (design step 5)

AIP-7 Section 4 in `sc-consensus-subspace`, enabled by `subspace-node run --das-fork-choice-availability-delay <seconds|never>` (off by default; with it off nothing changes). `sc-das` is not wired into the node yet, so availability is a stand-in: a data segment counts as available a fixed delay after the node first asks about it, or never.

- **Rules** (`das_fork_choice.rs`): rule R5h of the fourth simulation round over an abstract block tree, taking the time as an argument; 17 tests: 12 port the simulated cases (pending blocks without weight, re-admission, pending blocks holding archiving at their fork point before `T_retry`, guards for one and for both sides, the guard keyed to the fork point with several contested blocks, the hold `H` and its restart on a reorganization, invalid blocks), and 5 cover the node: a held node still authoring on a chain with a small `K`, the defaults kept on a deep chain, pending children, segments known only after the block executes, and the carried segment-header lists. Differences from the simulation: sides are compared by fork-choice weight, with `m` blocks converted at the best block's weight; `T_retry` counts blocks; a hold continues while the best chain extends the chain it held for.
- **Parameters**: `m` and `T_retry` must be below `K`. A held node authors at most `K` blocks past its archiving point, so with `m >= K` its chain can never become `m` blocks heavier than the contested side and it stops for good. `DasForkChoiceParams::for_depth(K)` caps both at `K - 1` (the dev chain has `K = 5`; on a chain with a large `K` the defaults are kept).
- **`mark_live`**: in the PoC a blob becomes `Live` through the sudo call `set_blob_live`; the runtime APIs `extract_blob_live_marks` and `blob_data_segments` let block import find it and the blob's segments.
- **Block import**: a block that marks a blob `Live` whose segments are not all available, and every block above it, is imported with `Custom(false)`; its weight is stored as usual. The segments are read in the parent's state; a blob closed in the same block has none there, so the block is pending and its segments are read from its own state once imported (a mark whose call failed leaves none and is accepted).
- **Re-admission**: a task re-checks availability every second and moves the head (`mark_head`) to the best acceptable block when it is heavier, or when the current head became invalid. A block becomes a leaf of the rules' tree only once it is in the database (after the inner import), since the head can only move to a block the client has; a block whose import fails is forgotten.
- **Block production**: authors on the best acceptable block (a wrapped `SelectChain`; `LongestChain` alone returns the longest leaf above the best block, which may be pending), and not while archiving is held. As a stand-in it also does not author on a parent that has a pending child: otherwise the same `mark_live` stays in the pool and goes into every sibling it builds, and Substrate refuses more than 32 siblings at one height. The real fix is a pool that leaves out `mark_live` for unavailable blobs (below).
- **Archiver**: archives up to the limit the rules give, counting `K` from the block being imported, and after a hold archives the held blocks in order instead of treating them as a gap. A held node imports no blocks, so with the rules on the archiver also wakes every second without one and re-checks the limit; otherwise a hold that ends by time is never seen.
- **Archiving is consensus in Subspace (approach A).** The simulation treated archiving as local, and AIP-7 said a node holding its archiving point keeps producing blocks. Here the block at height `last archived + 1 + K` must carry the new segment headers (`store_segment_headers`, checked in block import), so a node whose archiving is held would reject every honest block at those heights. While held, the node takes the segment headers a block carries and records the whole list, even an empty one. Once it has archived far enough to know the list that block had to carry (the one block production uses), it compares the two; a block that left out a header, carried another, or carried one that differs in any field (the AIP-8 segment root included) is marked invalid with its descendants. Recording only the commitments a block carried, as a first version did, missed omitted headers and fields other than the commitment. It does not author while held, since it does not know the headers to include.
- **Development chain** (one node and one farmer, `K = 5`, a one-segment blob marked `Live` at about block 20; availability delay 30 s, or never):
  - Rules off: the blob is `Live` since the `set_blob_live` block, as before.
  - First run, delay 30 s: the node stopped for good. Its chain was `m = 6` blocks past the fork point but at most `K = 5` heavier than the pending side, so archiving stayed at the fork point and it would not author past `K`. This led to `for_depth` and the archiver's one-second re-check.
  - Second run: blocks were re-admitted but the head did not move. They had been dropped from the leaves, because they were noted before they were in the database. This led to taking leaves after import.
  - Never available: the same `mark_live` went into a new sibling every slot, until Substrate refused the 33rd at that height. This led to the stand-in in block production.
  - With the fixes, after rebasing (delay 30 s): one pending block, #24; re-admitted 30.6 s later, with the head moved to it and #25 built on it; archiving held at #29 for 47.5 s (`H` = 48 s), then resumed and kept `K` behind; the blob is `Live` since #24; chain to #87; no errors.
  - With the fixes, never available: one pending block, #28; best stays at #27 and archiving at #23, and the node does not author. On one node the pending `mark_live` stays in the pool, so it is the stand-in that stops the chain; the pool filter would let it continue without it.
  - The PoC tool's `set-live` reports "extrinsic invalid" even when the call is included and its block becomes best: the transaction watcher does not see inclusion when the head moves by `mark_head`.
- **Not done**: the rules' state is in memory (guards and holds restart empty after a restart); blocks imported without a body (some sync modes) are not recognised as contested; the proposer does not leave out `mark_live` for blobs it lacks (the pending-child stand-in takes its place); wiring `sc-das` and eligibility from the chain.

## 11k. Hash commitments (after the 2026-12-08 revision)

The [revision of AIP-6 and AIP-7](../pq-analysis/hash_da/aip-6-7-revision-proposal.md) replaced KZG and FK20 with hash commitments. PoC-4 was ported and the custody, sampling and healing figures measured again; results in [`das_testnet/hash/`](./das_testnet/hash/README.md).

- **Code.**
  - `subspace-archiving::hash_da`, shared with the chain: the writer (`segment_root`, `y_1, y_2`, `y_digest`), the 16 KiB segment manifest, the record check (root over the row extension, then both combinations), samples and fraud proofs.
  - `subspace-das` keeps the grid, custody and the wire sample (1,192 bytes; groups are now 16 consecutive cells, a subtree of the record tree).
  - `sc-das`: custodians run the record check and keep the record tree to serve samples; reconstructors re-encode recovered rows and check them against their roots; fraud proofs are made, offered, verified and passed on once per (segment, record), and a segment with a valid proof is unavailable for good.
  - Protocols: `das-sample/0.2.0` and `das-row/0.2.0` without proof sets; `das-fraud-proof/0.1.0`.
- **Costs** (one core): custodian check 24 ms per row instead of 0.36 s; sample check 5.6 µs instead of 1.52 ms; writer 7.3 s per segment instead of 0.57 core-hours of FK20; fraud proof verified in 28 ms.
- **32 nodes.** Custody of 2 segments filled in 25 s instead of 249 s; all nodes sample 2 segments in 0.65 s instead of 5 s (no longer CPU-bound); samples cost 87.3 KiB per node and segment instead of 41.6 KiB; serving still equals sampling on average; withholding is still caught by every node; handovers complete in about 11 s with no false alarms.
- **Fraud proofs** (open question 4 of the revision). An inconsistent writer (one parity record of unrelated data, committed as it is) was caught by the custodians of that row, and every one of 32 nodes held a valid proof 4.9 s after the push started on a quiet network and 11.3 s while all nodes sampled. Pushing the 1 MiB proof to every peer sent 6–28 MiB per node; offering first and sending only to peers that ask brought it to about one proof per node.
- **Healing** (64 nodes, selective serving, `mark_live` at the verdict): all 48 honest nodes available 75–76 s after `mark_live` with one or two reconstructors, instead of 141–334 s; it no longer grows with the number of captured rows, since FK20 is gone (decoding 13 core-seconds, re-encoding and checking the recovered rows 1–2).
- **Specification changes.**
  - AIP-6 Section 2 pins how `γ_l` is read from BLAKE3 (the bench used a different derivation and is aligned).
  - AIP-6 Section 5.1a: a fraud proof's membership check comes first (the bench checked the row code first, which would accept a proof about a record never committed), and a record whose committed chunks are not a row codeword needs all `2^16` chunks as evidence.
  - Gap: holders receive only the source half, so they cannot prove such a record; they treat it as missing, and reconstruction cannot re-serve the row while samples of it still verify. Closing it needs custodians that receive the full extended record, or the column fraud proof.
- **Not done:** `sc-das` is still not wired into the node; `prove_inconsistent` on chain and its Wasm weight; the column fraud proof.

## 11. Work breakdown

| Step | Content | Effort (person-weeks) |
|---|---|---|
| 1 | `subspace-das`: grid, samples, verification, FK20 port, batched proof-set check, manifest check; L0 tests | 1 |
| 2 | The two protocols in `subspace-networking`; `sc-das` custody, sampler, server, reconstructor | 1.5 |
| 3 | `das-writer`, `das-testnet`, adversaries, churn | 1 |
| 4 | Measurements and the fork-choice event simulation; report | 0.5–1 |
| 5 | Fork choice and archiving in `sc-consensus-subspace` (after PoC-2) | 1 |
| | **Total** | **5–5.5** |

Steps 1–4 (4–4.5 person-weeks) answer questions 1–4 and the simulated half of question 5, and can run in parallel with PoC-2.

---

## 中文摘要

**PoC-4 详细设计：数据可用性抽样（AIP-7）**

- **要回答的问题**：
  - 抽样在真实的 DSN 上能否跑通，一轮 75 个样本要多久、要重试多少次；
  - 托管节点自己判断“我是离托管键最近的 r_c 个节点之一”，抽样节点靠 DHT 查找托管节点，两种视图有多一致，节点进出时如何变化；
  - 每个节点的服务量是否真的等于抽样量（AIP-7 的核心扩展性论断，此前只有模型）；
  - 写入者扣留数据、错误证明、对抗性托管节点下能否检测，选择性服务造成的视图分裂多久收敛；
  - 待定有效性在 T_retry = 60 < K = 100 内能否收敛。
- **范围**：
  - 用真实 libp2p 实现抽样和整行两个请求响应协议；
  - 用 PoC-1 的 `subspace-data-segments` 生成带真实承诺的合成数据段，用模拟的链来源通知 Pending 段和 era；
  - 不做中继隐私、真实链上的 blob（要等 PoC-2）、GPU FK20 和女巫攻击。
- **代码**：
  - 新 crate `subspace-das`：网格、样本（AIP-7 现为 568 字节）、校验、从 CPU 基准移植的 FK20 证明集、证明集批量校验、清单一致性检查；
  - `subspace-networking` 新增 `/subspace/das-sample/0.1.0`（同一行可一次请求多组）和 `/subspace/das-row/0.1.0`（托管推送、复制、修复）；
  - 新 crate `sc-das`：托管、抽样、服务、重建；
  - 写入工具和测试网络框架。
- **与 PoC-2 的关系**：前四步不碰 `pallet-subspace` 和区块导入，可以和 PoC-2 并行；第五步把待定有效性接入 `sc-consensus-subspace` 的区块导入，与 PoC-2 改同一处，放在 PoC-2 之后。
- **分叉选择**：
  - 先在测试框架里做事件模拟；
  - 再接进节点：含 `mark_live` 而本节点尚未确认可用的区块按待定导入，不计权重、不在其上出块、不越过它归档，可用后补算权重，T_retry 后视为无效。
- **对抗场景**：扣留数据的写入者、错误证明、不一致的校验行、选择性托管节点、沉默托管节点、节点进出。
- **规模**：4 核云主机单进程约 32–64 个节点，几百个节点要用 Mac mini 或多台机器。这个规模下公式给出 S_e = 1，分层通过人为调高 S_e 来测，结果按主题报告以便外推。
- **第 3 步结果**：重建者在拿到 ≥ 128 行时恢复其余行（32 节点下解码 7.7 秒，FK20 每行每核 8.7 秒、占 97%），48 秒内所有行恢复 4 个持有者；127 行时不恢复，所有节点判为不可用。64 节点：诚实抽样 128/128 可用，中位 10.6 秒，扣留全部被发现，无误报。era 交接：新托管者全部从上一 era 托管者拉行；抽样节点也问上一 era 托管者时全部 64 个节点 18 秒内通过，否则全部失败；4/64 个节点到 T_s 时尚未拿到自己的新行，AIP-7 需要交接期规则。节点进出（300 秒换掉 78%）：没有行丢失全部持有者，起初有 11% 的误报；第 3b 步查明是保管刷新堆积占满出站请求名额，修复后 254 次判定无一误报；128 节点时查找到的保管者因缺地址无法拨号，改为沿用查找结果的地址后失败请求归零。选择性托管：只有 4 个托管者全是对手的行才会分裂视图，诚实重建者能修复所有分裂；数据可恢复但只服务一半诚实节点时被说服的比例为 50–88%，与写入者合谋时为 0–17%。第二轮分叉选择仿真（逐节点、实测输入、三个争议区块）发现归档保护须按分叉点而不是 `h(B)` 判断，否则三个争议区块时 10,800 次中分叉 333 次；按分叉点则从不分叉。停顿只能靠数据到达结束，所以重建应自动触发。第 4 步实现了自动触发：重建者在自己抽样失败、或至少 2 个对等节点向它要自己没有的行的样本时开始重建，多个重建者按 rendezvous 哈希分行；不可用时所有节点每 10–60 秒用新样本重抽。在 `mark_live` 时触发，一个重建者 141–334 秒治愈（随被俘行数增长），两个 239–240 秒；不等 `mark_live` 提前开始则在裁决后 139–234 秒治愈，早于任何 `mark_live` 区块，即 τ = 0。数据不可恢复时重建者尝试 3 次后放弃，不说服任何额外节点。128 节点已到单机上限，更大规模需要多台机器。第 5 步：重建者向 DHT 登记（每 era 一个键），抽样节点查找后 12–16 秒内知道所有重建者，治愈时间与第 4 步相同（305–316 秒）；重抽预算（同时最多 4 个段、每分钟 600 个请求）把 12 个不可恢复段时的负载从约 1,150 降到约 540 个请求每分钟，代价是可恢复段晚约 2 分钟治愈；触发 (b) 先抽查最多 8 行确认，两个 Sybil 不再能逼出解码（CPU 93 → 23 核秒）；拨不通的节点从缓存的托管者集合中删除，重复拨号失败 271 → 43。已写入 AIP-7；登记准入、首轮不限额等仍待解决。第 6 步：重建者公告用农民密钥签名、只接受上一 era 签过区块或投票的密钥，40 个假重建者刷公告时诚实节点仍全部知道真重建者（无准入时 0/48），561 秒全部治愈；"已开始"通知使一个重建者不工作时治愈时间由 481 秒降到 208 秒；"已恢复"通知让要过行的节点立即重抽；首轮抽样预算的对比因本机一次重建需 9–23 分钟而无结论。准入和通知已写入 AIP-7，首轮预算未写入。网络测试在机器负载下不稳定的原因：macOS 和 Windows 上从监听端口重拨处于 `TIME_WAIT` 的连接会报 `AddrInUse`，`libp2p-tcp` 只对 Linux 的 `AddrNotAvailable` 换端口重拨，导致拨不通在线节点、托管者被误删出缓存集合；另有拉行时无人提供的行占住并发名额、复制取行不重试。均已修复，四个测试在空闲和半数核心满载时各连续通过 10 次。
- **改用哈希承诺（12-08 修订，第 11k 节）**：托管校验每行 24 ms（原 0.36 秒），样本 1,192 字节、校验 5.6 微秒，写入者每段 7.3 秒（原 FK20 0.57 核时）；32 节点下两个段的托管 25 秒填满（原 249 秒），抽样不再受 CPU 限制；64 节点选择性服务下 `mark_live` 后 75–76 秒全部诚实节点恢复可用（原 141–334 秒，主要是 FK20）；不一致写入者的欺诈证明在安静网络 4.9 秒、抽样负载下 11.3 秒传到全部 32 个节点，先通告再发送后流量从每节点 6–28 MiB 降到约一份证明。发现的缺口：托管者只收到记录的源数据半部，无法证明“已承诺的块不是行码字”，需要托管完整扩展记录或列欺诈证明。
- **工作量**：约 5–5.5 人周；前四步 4–4.5 人周，可与 PoC-2 并行。
