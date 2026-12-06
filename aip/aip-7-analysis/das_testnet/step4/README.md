# DAS test network, step 4: automatic reconstruction and how fast selective-serving splits heal (PoC-4)

Step 4 of PoC-4 for [AIP-7](../../../aip-7-data-availability-sampling-draft.md). Step 3 ([`../step3/`](../step3/README.md)) healed selective-serving splits with a reconstructor that the harness started by hand. This step moves the decision into the node: every node runs its own availability loop, reconstructors start on their own when the chain marks a blob `Live`, several reconstructors share the FK20 work, and nodes that were not convinced re-sample until the data reaches them. It measures the time from the verdict until every honest node finds the segment available. That time is `τ` in the [fork-choice simulation](../../fork_choice/README.md): under the archiving guard, unconvinced nodes stall finality until the data reaches them.

Same machine as steps 3 and 3b (4-core cloud VM, 15 GiB, shared with another agent's work, so CPU times are noisy), same cached segment (`target/das_testnet_cache`), same in-process network (real libp2p over TCP on localhost, Kademlia), 64 nodes.

```bash
cargo build --release -p sc-das --examples
B=target/release/examples; O=aip/aip-7-analysis/das_testnet/step4
$B/das_step4 --nodes 64 --eras 2 --betas 0.25 --force-captured 2 --seed 3 \
    --runs H1,A0,A1,A2,AF1,AP1,B1,B2 --window 600 --window-a0 300 --out $O/heal
$B/das_step4 --nodes 64 --eras 1 --betas 0.25 --force-captured 2 --seed 3 \
    --runs E1,E2 --window 600 --out $O/heal-early
$B/das_step4 --nodes 64 --eras 2 --betas 0.25 --force-captured 2 --seed 3 \
    --runs A1,A2,E2 --window 600 --out $O/heal-split
cargo test --release -p sc-das
```

## Results in brief

`c` is the number of captured rows (rows whose 4 custodians are all adversarial). Times are from `mark_live`, which the harness gives at the verdict point (`T_s` = 30 s after the segment became `Pending`), except in the early-start runs. 48 honest nodes, half of them favoured by the adversaries.

| Run (64 nodes, `β` = 0.25) | `c` = 40 (era 1) | `c` = 8 (era 2) |
|---|---|---|
| `H1` honest network: trigger fired; requests after the verdict | never; 0 | never; 0 |
| Honest nodes convinced at the verdict (mode A) | 24 / 48 | 25–28 / 48 |
| `A0`, no reconstructor: honest available 300 s after `mark_live` | 24 / 48 (none of the 24 unconvinced) | 33 / 48 (6 of 21 by lucky fresh draws) |
| `A1`, one reconstructor, trigger at `mark_live`: **time until all 48 honest available** | **334 s** | **141 s** |
| `A2`, two reconstructors (split by custody-key closeness) | 239 s | 143 s |
| `AF1`, adversaries serve the reconstructor, so only failing samplers' requests trigger it | 335 s | 137 s |
| `AP1`, reconstructor collects at its own failed verdict, decodes at `mark_live` | 334 s | 142 s |
| `B1`, `B2`, unrecoverable (colluding writer) | 3 attempts per reconstructor, 127 rows held, nothing decoded, gave up about 320 s after `mark_live`; 10 / 48 honest convinced at the verdict and still 10 / 48 at the end | same; 0 / 48 and 0 / 48 |

With the rendezvous split ([`heal-split/`](./heal-split/), a separate process, so other placements):

| Run | `c` = 30 (era 1) | `c` = 33 (era 2) |
|---|---|---|
| `A1`: time until all 48 honest available | 324 s | 315 s |
| `A2` (rendezvous split; rows per reconstructor): time until all 48 honest available | **239 s** (12 + 18) | **240 s** (16 + 17) |
| `E2` (early start, `mark_live` at 600 s): all 48 available after the verdict point | 234 s (9 + 21) | 234 s (17 + 16) |

Early start (`mark_live` at 600 s = `D_s`): with reconstructors starting as soon as the trigger's conditions held, every honest node was convinced **139–234 s** after the verdict point (`E1` at `c` = 14: 230 s; `E2`: 139 s at `c` = 14, 234 s at `c` = 30 and at `c` = 33), that is, 336–431 s **before** the block marking the blob `Live` could exist. The unconvinced nodes then never see a pending `mark_live` block: `τ` = 0 for fork choice.

**For the fork-choice simulation (`τ`):** with the trigger as AIP-7 states it (at `mark_live`), `τ` was 137–335 s with one or two reconstructors of 2 cores each, and grows with `c` (FK20 is 8.7 s per row and core). Without a reconstructor, `τ` = ∞ except for nodes whose fresh draws miss every captured row (likely only for small `c`). With the early start, `τ` = 0 whenever reconstruction finishes within `D_s` − `T_s` ≈ 570 s. The simulation's earlier grid (`τ` = 60, 300, 1,200 s, ∞) brackets the measured values; no run stalled in it when the data arrived within 20 minutes.

## The trigger rule (as proposed for AIP-7, Section 5, *Reconstructors*)

Proposed wording for AIP-7 Section 5 (*Reconstructors*), replacing the current trigger sentence. The parameter values are the ones used in the runs below.

> **Trigger.** A reconstructor SHOULD reconstruct a segment when either (a) its own sampling of the segment failed and it has not found the segment available since, or (b) at least 2 distinct peers asked it for samples of rows of the segment that it does not hold. Samplers ask reconstructors only after all custodians of a row failed, so (b) is evidence that others cannot sample the segment even when the adversary serves the reconstructor itself; it needs no new message. It SHOULD start as soon as (a) or (b) holds, without waiting for `mark_live`: a block marks the blob `Live` at least `D_s` (100 blocks, about 600 s) after the segment became `Pending`, while verdicts come within `T_s`, and a reconstruction that finishes in between leaves no unconvinced node to stall. It MUST start no later than a block marking the blob `Live`.
>
> **Attempt.** It pulls the rows it lacks from their custodians and other reconstructors, in passes, while a pass still yields rows (every row it misses costs an FK20 proof set, about 24 times a row check). With at least 128 rows it decodes the segment, computes the proof sets of its share of the missing rows, re-seeds custodians, counts the segment as available to itself, and serves the recovered rows' samples and rows. With fewer than 128 rows it keeps what it collected, tries again after 60 s and then 120 s, and gives up after 3 attempts. It bounds the reconstructions it runs at once (one in PoC-4).
>
> **Several reconstructors.** A row's proof set is computed by the reconstructor with the highest `H("aip7-reconstruct" ‖ data_index ‖ row ‖ peer_id)` among the reconstructors it knows (rendezvous hashing). Not by closeness to the custody key: captured rows share their custodians, so their keys cluster, and closeness gives a whole cluster to one reconstructor. After twice the time the other shares should take, a reconstructor pulls those rows from the others and computes any still missing.
>
> **Re-sampling.** A node that found a segment unavailable samples it again, with fresh draws, after 10 s, doubling to at most 60 s, while the segment is `Pending` or a block marking its blob `Live` is pending validity for the node. Samplers send a row's samples to reconstructors when its custodians fail, including when they answer without the groups.

## What was built (all in `crates/sc-das`)

- **Availability loop** (`src/availability.rs`, `DasNode::start_driver`). Every 250 ms a node looks at the chain feed. It samples every `Pending` segment it has not found available. After a failed verdict it samples again after 10 s, doubling up to 60 s, with ±20% jitter, and with fresh secret draws in every round (`DasConfig::resample_backoff`, `resample_backoff_max`). It keeps doing so while the segment is in the feed. Before this step nothing re-sampled: `sample_segment` returned a report and the harness decided what to do. `DasNode::segment_status` exposes per segment: first verdict, when and how the node found it available (`Sampling` or `Reconstruction`), rounds, requests, and the reconstruction state.
- **Chain feed.** `PendingFeed::mark_live(d)` and `live_since(d)`. A segment stays in the feed after `mark_live`, since a node that has not found it available still treats the block as pending validity and keeps sampling.
- **Reconstructor trigger** (same loop, only at nodes with `set_reconstructor(true)`). Conditions, attempt, back-off, give-up and concurrency as in the rule above (`ReconstructPolicy`: `collect_window` 30 s, `collect_passes` 4, `backoff` 60 s doubling, `max_attempts` 3, `max_concurrent` 1, `evidence_peers` 2, `split` on, `cover_after` 30 s, `fk20_row_estimate` 10 s, `threads`). The evidence of trigger (b) is counted in the sample handler: a reconstructor records the peers that ask it for samples of a row it does not hold (`fallback_evidence`). No new message.
- **Several reconstructors** (`DasNode::reconstruction_share`, `reconstruct_rows`). Decoding recovers all missing records (it is cheap: 21–23 core-s per segment here); FK20 runs only for the missing rows in the node's share. The other decoded records are dropped. After the cover wait, the node pulls the other recovered rows from the other reconstructors (which also checks them) and runs FK20 only for rows still missing.
- **Optional early start** (`ReconstructPolicy::early`, `EarlyStart::{No, Collect, Reconstruct}`, switchable per node): collect rows, or reconstruct, as soon as the node's own sampling fails, without waiting for `mark_live`. Default `No`, as AIP-7 is written.
- **Reconstructor addresses.** Reconstructors are Kademlia clients, which lookups never return, so a node could not dial one unless a connection happened to be open. `DasNode::set_reconstructors_with_addresses` lets nodes keep their addresses (`CustodyManager::remember_addresses`), as reconstructors would advertise them.
- **Metrics**: re-sampling rounds, fallback misses at reconstructors, attempts, short attempts (< 128 rows), give-ups, completed reconstructions, decoding in core-seconds.
- **Harness** `examples/das_step4.rs`. It places adversaries as step 3 did (`--force-captured 2`: all custodians of 2 rows' custodian sets, then random up to `β` = 0.25, 16 of 64 nodes), seeds custody directly (rows with the extension a custodian's check leaves), sets the selective policies, starts the loops of the 48 honest nodes and of the active reconstructors, announces the segment, and calls `mark_live` 30 s later (the verdict point, `T_s`). It never calls the reconstructor. Runs are named mode + number of reconstructors:
  - `A0`, `A1`, `A2`: recoverable data, adversarial custodians answer samples only from a favoured half of the honest nodes, and rows to no honest node. Views split on rows whose 4 custodians are all adversarial ("captured").
  - `AF1`: as `A1`, but the adversaries also serve the reconstructor's own samples, so only trigger (b) can start it.
  - `AP1`: as `A1`, with `EarlyStart::Collect`.
  - `E1`, `E2`: as `A1` and `A2`, with `EarlyStart::Reconstruct` and `mark_live` at 600 s (`D_s` = 100 blocks) after the announcement.
  - `B1`, `B2`: a colluding writer gave 129 rows only to adversarial custodians (unrecoverable).
  - `H1`: no adversarial behaviour.
- Each reconstructor has its own 2 CPU permits (`--recon-cpu`), standing for its own machine; all other nodes share 3 permits for row checks and extensions and 3 for sample checks, as in step 3. `das_step3`'s two seeding helpers moved to `examples/common/mod.rs`, unchanged.

## Results

All runs: 64 nodes in Kademlia server mode, 16 adversaries (`β` = 0.25, two custodian sets placed, then random), 48 honest nodes (24 favoured), one segment per trial, `S_e` = 1. Each trial reseeds custody. Requests are sample requests of the 48 honest nodes after the verdict point.

### 1. Recoverable data served selectively (mode A): time to heal

Era 1 (`c` = 40), [`heal/`](./heal/):

| run | reconstructors | convinced at verdict | all 48 available after `mark_live` | median for the 24 unconvinced | reconstructor done (own share) after `mark_live` | reconstructor CPU, core-s: row checks / decoding / FK20 | rows recovered (distinct) | honest requests |
|---|---|---|---|---|---|---|---|---|
| A0 | 0 | 24 | not within 300 s (24 / 48) | – | – | – | 0 | 20,566 (300 s) |
| A1 | 1 | 24 | 334 s | 315 s | 292 s | 82 / 22 / 386 | 40 | 26,795 |
| A2 | 2 | 24 | 239 s | 221 s | 183 s, 199 s | 105 / 23 / 157; 103 / 23 / 189 | 18 + 22 = 40 | 24,758 |
| AF1 | 1, own sampling served | 24 | 335 s | 314 s | 271 s (trigger (b)) | 90 / 22 / 340 | 40 | 26,747 |
| AP1 | 1, collects at own failure | 24 | 334 s | 307 s | 268 s | 83 / 22 / 337 | 40 | 26,702 |

Era 2 (`c` = 8):

| run | reconstructors | convinced at verdict | all 48 available after `mark_live` | median for the unconvinced | reconstructor done after `mark_live` | CPU, core-s | rows recovered | honest requests |
|---|---|---|---|---|---|---|---|---|
| A0 | 0 | 27 | not within 300 s (33 / 48) | 6 of 21 healed, at 210 s median | – | – | 0 | 11,158 |
| A1 | 1 | 28 | 141 s | 130 s | 122 s | 94 / 21 / 67 | 8 | 8,393 |
| A2 | 2 | 25 | 143 s | 129 s | 100 s, 116 s | 103 / 21 / 17; 101 / 21 / 50 | 2 + 6 = 8 | 10,457 |
| AF1 | 1, own sampling served | 24 | 137 s | 128 s | 123 s (trigger (b)) | 95 / 21 / 68 | 8 | 9,121 |
| AP1 | 1, collects at own failure | 25 | 142 s | 130 s | 124 s | 97 / 21 / 68 | 8 | 9,007 |

With the rendezvous split ([`heal-split/`](./heal-split/)):

| era, `c` | run | all 48 available after `mark_live` (`E2`: after the verdict point) | median for the 24 unconvinced | reconstructors done | CPU, core-s: checks / decode / FK20 | rows recovered (distinct) | honest requests |
|---|---|---|---|---|---|---|---|
| 1, 30 | A1 | 324 s | 304 s | 240 s | 82 / 20 / 289 | 30 | 25,403 |
| 1, 30 | A2 | 239 s | 220 s | 148 s, 172 s | 95 / 22 / 101; 93 / 22 / 150 | 12 + 18 = 30 | 24,463 |
| 1, 30 | E2 | 234 s | 220 s | 113 s, 162 s | 100 / 23 / 75; 96 / 24 / 171 | 9 + 21 = 30 | 23,523 |
| 2, 33 | A1 | 315 s | 264 s | 233 s | 80 / 20 / 266 | 33 | 24,291 |
| 2, 33 | A2 | 240 s | 219 s | 174 s, 183 s | 99 / 22 / 148; 99 / 21 / 158 | 16 + 17 = 33 | 23,976 |
| 2, 33 | E2 | 234 s | 219 s | 154 s, 146 s | 104 / 24 / 151; 103 / 24 / 143 | 17 + 16 = 33 | 24,415 |

With the rendezvous split, two reconstructors healed 75–85 s sooner than one (239–240 s against 315–324 s) at `c` = 30–33, with the same total FK20 work (251 and 306 core-s against 289 and 266) and no row computed twice. The cover phase never had to compute a row (0 covered in every run): each reconstructor pulled the other's share from it.

- **The trigger fires within one driver tick** (0.03–0.24 s after `mark_live`) when the reconstructor's own sampling failed, and on the fallback requests of failing samplers when the adversary serves the reconstructor (`AF1`: same heal times as `A1`). Over the `AF1` trials, the reconstructor received 488 (`c` = 8) and 3,704 (`c` = 40) sample requests for rows it did not hold.
- **Where the time goes** (`A1`, `c` = 40, 2 cores): collection about 75–90 s (216 row checks at about 0.4 core-s each, plus a 30 s window in which the refused captured rows are retried, and a second pass, since refusal and absence look the same), decoding 11 s, FK20 193 s (40 rows × 9.6 core-s ÷ 2), then 8–42 s until the last unconvinced node's next round. Unconvinced nodes heal in a burst after the reconstructor finishes ([`heal/heal-timeline.csv`](./heal/heal-timeline.csv)): from 24 to 48 between 300 s and 334 s.
- **The healing goes through the reconstructor's fallback service, not through re-seeding.** Captured rows' custodians are adversarial and already hold the rows, so re-seeding was accepted 0 times in mode A. Unconvinced nodes became available because their next round asked the reconstructor after the custodians answered without the groups (3,957 sample requests served by the reconstructor in `A1`, `c` = 40). Re-seeding matters when honest custodians lack rows, as in the test below (96 rows re-seeded to custodians).
- **Two reconstructors** split FK20 without overlap (distinct rows recovered = sum of the shares, in every run), and cut the time by 95 s at `c` = 40. At `c` = 8 they did not help: collection and decoding (about 125 core-s per reconstructor) are done by both, and the closeness split gave 2 and 6 rows (and 0 and 14 in `E2`, section 2), which is why the split was changed to rendezvous hashing (table above).
- **Collecting at the own failed verdict (`AP1`) saved nothing here,** because in this harness `mark_live` comes at the verdict point. It matters when `mark_live` comes `D_s` later, which the early-start runs show directly.
- **Without a reconstructor** the split persists. Fresh draws per round heal a node when its 75 draws miss every captured row, with probability `(1 − c/256)^75`: 9% per round at `c` = 8 (6 of 21 nodes healed within 300 s), 2 × 10^-6 at `c` = 40 (none).
- **Re-sampling cost.** A round that verifies costs about 62 sample requests; a failing round 108–187 (retries over 4 custodians and the reconstructors for every captured row drawn). Unconvinced nodes ran 4–6 rounds in the 2–6 minutes before they healed, about 1,100 requests each at `c` = 40.

### 2. Early start: reconstruct at the failed verdict, `mark_live` at `D_s` ([`heal-early/`](./heal-early/), `c` = 14)

| run | reconstructors | convinced at verdict | all 48 available after the verdict point | `mark_live` | reconstructor done after the verdict point | CPU, core-s: checks / decode / FK20 | honest requests |
|---|---|---|---|---|---|---|---|
| E1 | 1 | 24 | 230 s | 600 s after the announcement (570 s after the verdict point) | 146 s | 96 / 21 / 168 | 16,405 |
| E2 | 2 (closeness split: 0 + 14 rows) | 24 | 139 s | same | 71 s (empty share), 132 s | 114 / 27 / 0; 109 / 27 / 118 | 15,464 |

`E2` with the rendezvous split at `c` = 30 and 33 is in the table above (234 s both times).

- Every honest node was convinced long before any block could mark the blob `Live`. Under AIP-7's fork choice, no node would then have a `mark_live` block pending, and the archiving guard would never hold anyone's finality.
- Both reconstructors were triggered by (b), the fallback requests of failing samplers, before their own first round ended.
- `E1` took 84 s from the reconstructor's finish to the last unconvinced node, longer than in the `A` runs (8–42 s): by then the nodes had backed off to 60 s between rounds. A reconstructor could shorten this by telling the nodes that asked it (it knows them from (b)); not done.

### 3. Unrecoverable data (mode B): reconstructors give up, nobody is convinced

| | era 1, `B1` | era 1, `B2` | era 2, `B1` | era 2, `B2` |
|---|---|---|---|---|
| withheld rows (given only to adversarial custodians) | 129 | 129 | 129 | 129 |
| honest convinced at the verdict / at the end of the run (about 350 s after `mark_live`) | 10 / 10 | 10 / 10 | 0 / 0 | 0 / 0 |
| reconstructor attempts; rows held at each; recovered | 3; 127; 0 | 3 + 3; 127; 0 | 3; 127; 0 | 3 + 3; 127; 0 |
| attempts ended (after `mark_live`) | about 80 s, 170 s and 320 s, then gave up | same | same | same |
| reconstructor CPU per reconstructor, core-s: checks / decode / FK20 | 48 / 0 / 0 | 51 / 0 / 0; 50 / 0 / 0 | 48 / 0 / 0 | 49 / 0 / 0 (each) |
| row requests per reconstructor (each refused row asked again in each pass and attempt) | 3,074 | 3,846; 3,858 | 3,175 | 3,947; 3,935 |
| honest requests after the verdict | 30,411 | 35,545 | 49,986 | 56,995 |

- The 10 nodes convinced in era 1 are the favoured nodes that custody none of the 129 withheld rows, as in step 3. No other honest node was convinced by re-sampling or by a reconstructor: reconstructors never decoded, never claimed the segment, and served "don't have" for withheld rows.
- The cost is bounded: each reconstructor checked the 127 obtainable rows once (later attempts pull nothing new), sent about 3,000–4,000 refused row requests, and then stopped. Honest nodes keep re-sampling about once every 90 s (60 s back-off and a 30 s round) while the segment is `Pending`, as AIP-7 requires ("keeps sampling the blob"), at about 170 requests per round.

### 4. Honest network (`H1`, both eras)

All 48 honest nodes convinced in their first round (4.4 s). The reconstructor's own sampling succeeded, no node asked it for samples, so neither condition held: 0 attempts, 0 CPU, 0 re-sampling rounds, 0 requests after the verdict.

### 5. Automatic trigger test (`tests/trigger.rs`, 8 nodes, all-zero segment)

The writer pushes 160 rows of one segment, 127 rows of another and all 256 of a third, then leaves. Every node and the reconstructor run their loops; the test only calls `mark_live` after every node's first verdict.
- 160 rows: no node convinced at first. The reconstructor triggers on its own failed sampling (one attempt), recovers 96 rows, re-seeds them; every node then finds the segment available by sampling, after at least two rounds, and every row has 4 holders.
- 127 rows: exactly 2 attempts (`max_attempts` in the test), 127 rows held, nothing recovered, and no further attempt 15 s after giving up; no node available.
- 256 rows: every node available in its first round; the trigger never fires and no node re-samples.

## Tests

| Command | Result |
|---|---|
| `cargo test --release -p sc-das` | all pass, 11 min 5 s: unit tests (3, including the new `availability::tests::share_owner_splits_rows_evenly`), `handover.rs` 73 s, `reconstruction.rs` 166 s, `testnet.rs` 135 s, and the new `trigger.rs` 264 s |
| `cargo fmt -p sc-das --check` | clean |
| `cargo clippy --release -p sc-das --all-targets` | no warnings in `sc-das`. The one warning (`manual_is_multiple_of` in `subspace-data-segments`) predates this step |

`tests/support/mod.rs` gained short waits for the loop (re-sampling 3–10 s, reconstruction back-off 5 s, 2 attempts); the earlier tests do not start the loop and are unchanged.

## Deviations and simplifications

- **`mark_live` at the verdict point.** In `A`, `AF`, `AP`, `B` and `H` the harness marks the blob `Live` 30 s after the announcement, not `D_s` (100 blocks) later, so that the measured heal time is the stall the unconvinced nodes would see if a block marked the blob as soon as possible. Only `E` uses 600 s.
- **CPU.** Each reconstructor has 2 CPU permits of its own on a 4-core machine shared with 64 nodes and another agent's work. FK20 measured 8.6–9.6 s per row and core. A reconstructor with more cores would finish FK20 proportionally faster; collection is bound by row checks (about 0.4 core-s per row) and the custodians' serving.
- **Placement differs between processes.** Peer IDs are random per process, so `heal/` (`c` = 40 and 8), `heal-early/` (`c` = 14) and `heal-split/` have different captured rows. Within one era of one process, all runs share the placement.
- **The first two 64-node runs used the closeness split** that this step then replaced. `heal/` and `heal-early/` keep it; `heal-split/` reruns `A1`, `A2` and `E2` with rendezvous hashing. `heal/heal-trials.csv` comes from the binary before the column rename: its `honest_requests_after_live` equals `honest_requests_after_verdict` there, and its `heal_all_ms` equals `heal_all_from_verdict_ms`, since `mark_live` came at the verdict point.
- **Custody is seeded directly** (rows with their extensions), as in step 3. Adversaries refuse rows to every honest node, including reconstructors, and answer samples from the favoured half (and, in `AF1`, the reconstructor).
- **Reconstructors' addresses** are given to every node by the harness (`set_reconstructors_with_addresses`). AIP-7 does not say how samplers learn reconstructors.
- **The segment stays in the feed after `mark_live`,** and custodians keep its proof sets. AIP-7 lets custodians drop proof sets once the blob is `Live` (see Open issues).
- **One segment per trial,** so the concurrency bound (`max_concurrent` = 1) was never reached in the 64-node runs. It holds the second of two simultaneous reconstructions back until the first finishes.
- **Observation windows**: 300 s after `mark_live` for `A0`, 600 s otherwise; `B` runs end 30 s after the last reconstructor gave up.

## Open issues

1. **Start before `mark_live`.** As AIP-7 is written, a reconstructor waits for `mark_live`, which comes at least `D_s` (about 600 s) after the verdicts. Starting at the failed verdict healed every node 139–230 s after the verdict, so no `mark_live` block was ever pending for an unconvinced node. The cost is FK20 for recoverable segments that some nodes cannot sample and that are later `Dropped`; unrecoverable segments cost only the collection (about 50 core-s, measured). The rule above proposes the early start.
2. **Proof sets after `Live`.** AIP-7 Section 5 lets custodians drop proof sets once the blob is `Live`. Unconvinced nodes still sample after `mark_live` (the block is pending validity for them), and reconstructors re-seed proof sets. Custodians should keep proof sets until the block marking the blob `Live` is archived (`K` deep) at the node, or the blob is `Recoverable`.
3. **Fallback to reconstructors when custodians answer without the groups.** AIP-7 says samples MAY go to reconstructors when all custodians are "unreachable". In mode A the custodians are reachable and answer "don't have", and healing depended entirely on samplers then asking the reconstructor (re-seeding could not help: the custodians are the adversary). The sampler already does this; AIP-7's wording should say so.
4. **How samplers find reconstructors.** Reconstructors are DHT clients; samplers need their peer IDs and addresses. Not specified in AIP-7 (provider records, or a registry, would do).
5. **Re-sampling load.** An unrecoverable `Pending` segment keeps every node that found it unavailable re-sampling about every 90 s until `T_live`, at about 170 requests per round. With many such segments at once, a node may need a budget across segments.
6. **Abuse of trigger (b).** Two Sybil peers can make a reconstructor collect and decode any `Live` segment (about 120 core-s), but only once per segment, and FK20 runs only for rows that are actually missing. Bounded by `max_concurrent`.
7. **A second reconstructor repeats collection and decoding** (about 125 core-s each). It pays off when FK20 dominates (`c` above about 15 at 2 cores).
8. **Collection waits for refused rows.** A custodian's "don't have" looks like absence, so each pass retries captured rows for its whole 30 s window, and a pass that got any row is followed by another. About 30–60 s of the heal time; a shorter window for later passes would cut it.
9. **Catch-up after the reconstructor finishes** takes up to the 60 s back-off plus a round (84 s in `E1`). A reconstructor could notify the peers whose fallback requests it could not answer.
10. Not done: G1 erasure decoding of proof sets (would remove most of the FK20 cost, step 3), several segments at once (the concurrency bound), reconstructors leaving mid-reconstruction (the cover phase is meant for that, and is exercised only when one reconstructor's share was empty), and networks on several machines.

## Files

| Directory | Content |
|---|---|
| [`heal/`](./heal/) | Main run, 64 nodes, 2 eras × `H1, A0, A1, A2, AF1, AP1, B1, B2` (closeness split). `summary.md`; `heal-trials.csv` (one line per trial: captured and withheld rows, honest convinced at the verdict, at `mark_live` and at the end, time until all honest available, reconstructor trigger, attempts, rows held, recovered and covered, done time, give-up, CPU by phase, row fetches, fallback misses, samples served); `heal-nodes.csv` (one line per honest node and trial: role, custodian of a withheld row, first verdict time and outcome, time available, heal time after `mark_live`, how it became available, rounds, requests, failed requests, requests to reconstructors); `heal-timeline.csv` (per second after `mark_live`: honest nodes available); `reconstructor.txt` (the reconstructors' log lines) |
| [`heal-early/`](./heal-early/) | `E1`, `E2`: early start, `mark_live` at 600 s, 1 era; same files |
| [`heal-split/`](./heal-split/) | `A1`, `A2`, `E2` with the rendezvous split, 2 eras; same files |

Times in the CSVs are in ms: `first_verdict_ms` and `available_ms` from the announcement; `heal_ms`, `heal_all_ms` from `mark_live`; `heal_all_from_verdict_ms`, `recon_trigger_ms` and `recon_done_ms` from the verdict point. Columns with one value per reconstructor separate them with `;`.

## Code changes

- `crates/sc-das/src/availability.rs` (new): the availability loop, re-sampling, the trigger, the rendezvous split (`share_owner`), cover phase, early start, status types; unit test.
- `crates/sc-das/src/node.rs`: `DasConfig::{resample_backoff, resample_backoff_max, driver_tick, reconstruct}`, `ReconstructPolicy`, `EarlyStart`; per-segment status and fallback evidence; `set_reconstructors_with_addresses`, `set_early_start`.
- `crates/sc-das/src/reconstructor.rs`: `reconstruct_rows` (FK20 only for a share; `reconstruct_segment` unchanged in behaviour); `ReconstructionReport::{decoded, skipped, rows}`.
- `crates/sc-das/src/segments.rs`: `PendingFeed::mark_live`, `live_since`.
- `crates/sc-das/src/custody.rs`: `remember_addresses`.
- `crates/sc-das/src/metrics.rs`: `decode_core_micros`, `resample_rounds`, `fallback_misses`, `reconstruction_attempts`, `reconstruction_short`, `reconstructions_given_up`, `reconstructions_done`.
- `crates/sc-das/examples/das_step4.rs` (new); `examples/common/mod.rs` gained `seed_filtered` and `extend_all` from `das_step3.rs` (moved, unchanged).
- `crates/sc-das/tests/trigger.rs` (new); `tests/support/mod.rs`: loop parameters for tests.

Nothing outside `crates/sc-das` changed.

---

## 中文摘要

**PoC-4 第四步：自动重建触发，以及选择性服务造成的分裂多快愈合**

- **实现**（仅改 `crates/sc-das`）：
  - 每个节点运行自己的可用性循环：对每个 `Pending` 数据段抽样；判为不可用后，以 10 秒起、翻倍、最多 60 秒的退避重新抽样，每轮重新秘密抽取样本。此前抽样失败后没有任何重抽。
  - 链数据源新增 `mark_live`。
  - 重建节点的触发条件：区块标记 `Live`，且 (a) 自己的抽样失败，或 (b) 至少 2 个不同节点向它请求它没有的行的样本（抽样者只有在托管者都失败后才会问重建节点，所以这是“别人抽不到”的证据，无需新消息）。
  - 一次尝试：从托管者和其他重建节点收集行，只要还能收到行就继续；不少于 128 行时解码、为自己负责的缺失行计算 FK20 证明集、补种托管者、自认可用并提供样本；不足 128 行时保留已收集的行，60 秒、120 秒后重试，3 次后放弃。每个节点同时只做一个重建。
  - 多个重建节点：按 `(段, 行, 节点 ID)` 的哈希做 rendezvous 分配，各自只算自己那份 FK20；之后若他人份额仍缺，再补算。原先按托管键距离分配是错的：被俘获的行共享同一组托管者，键在空间上聚集，会整簇分给同一个重建节点（实测 14/14、6/8）。
  - 可选的“提前开始”：自己的抽样一失败就收集或重建，不等 `mark_live`。
- **结果**（64 节点，16 个对手只向一半诚实节点提供样本）：
  - 诚实网络：触发从未发生，无重抽，无额外请求。
  - 可恢复数据，无重建节点：分裂不愈合（40 个被俘获行时 24 个未被说服的节点一个也没恢复；8 行时 21 个中有 6 个靠新抽样碰巧避开被俘获行而恢复）。
  - 一个重建节点、在 `mark_live` 时触发：从 `mark_live` 到 48 个诚实节点全部可用为 334 秒（40 行）、315–324 秒（30–33 行）、141 秒（8 行）；两个重建节点（rendezvous 分配）在 30–33 行时为 239–240 秒，总 FK20 工作量不变，没有一行被重复计算。时间主要花在 FK20（每行每核约 9 秒）和收集上。愈合靠重建节点作为后备提供样本，而不是补种：被俘获行的托管者本身就是对手。
  - 对手专门向重建节点提供样本时，条件 (b) 照样触发，时间相同。
  - 提前开始（`mark_live` 按 `D_s` 在 600 秒）：所有诚实节点在判定后 139–234 秒就已可用，早于任何能标记 `Live` 的区块，`τ` = 0。
  - 不可恢复数据（共谋写入者）：每个重建节点恰好尝试 3 次，每次只有 127 行，从不解码，约 320 秒后放弃，CPU 约 50 核·秒；没有额外的诚实节点被说服。
- **供分叉选择模拟使用的 `τ`**：按 AIP-7 现文（`mark_live` 触发）为 137–335 秒（每个重建节点 2 核），随被俘获行数增长；无重建节点为 ∞；提前开始则为 0（只要重建在约 570 秒内完成）。
- **测试**：新增 `tests/trigger.rs`（160 行自动恢复并补种、127 行两次尝试后放弃、诚实段从不触发，测试中不调用重建节点）和 rendezvous 分配单元测试；原有测试全部通过；fmt、clippy 无警告。
- **建议与未解决问题**：重建应在抽样失败时就开始；`Live` 之后托管者仍需保留证明集；AIP-7 应写明托管者回答“没有”时也可转问重建节点，以及抽样者如何找到重建节点；不可恢复段会让节点每约 90 秒重抽一次，直到 `T_live`；条件 (b) 可被女巫节点利用，但每段只触发一次且有并发上限。
