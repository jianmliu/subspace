# DAS test network, step 5: finding reconstructors, a re-sampling budget, a confirmed trigger (b), and evicting departed peers (PoC-4)

Step 5 of PoC-4 for [AIP-7](../../../aip-7-data-availability-sampling-draft.md), following [step 4](../step4/README.md) and its open issues 4, 5 and 6, and step 3b's last open item (departed peers in cached custodian sets). Same machine (4-core cloud VM, 15 GiB), same cached segment, same in-process network (real libp2p over TCP on localhost, Kademlia), 64 nodes (32 for churn). The machine was shared with another agent's simulations during all runs (load average 4–14, logged), so CPU times are noisy and some runs had to be repeated (see *Deviations*).

```bash
cargo build --release -p sc-das --examples
B=target/release/examples; O=aip/aip-7-analysis/das_testnet/step5
$B/das_step5 --nodes 64 --runs A1,A2,AF1,SY1,SN1 --out $O/heal          # discovery, trigger (b)
$B/das_step5 --nodes 64 --runs A2,M2,MN2 --many 12 --out $O/budget       # first budget run (found two problems)
$B/das_step5 --nodes 64 --runs M2,MN2 --many 12 --out $O/budget-2        # after the fixes
$B/das_step5 --nodes 64 --runs M2 --many 12 --many-window 720 --out $O/budget-3
$B/das_step3 --scenario churn --nodes 32 --out $O/churn-evict-2
$B/das_step3 --scenario churn --nodes 32 --no-evict --out $O/churn-no-evict-2
cargo test --release -p sc-das
cargo test --release -p subspace-networking
```

## Results in brief

| Goal | Result (64 nodes unless noted) |
|---|---|
| 1. Reconstructor discovery | Reconstructors announce themselves to a registry kept by the 4 DHT servers closest to `H("aip7-reconstructors" ‖ era ‖ stratum)`; nodes look it up. With **no reconstructor list from the harness**, `A1`, `A2` and `AF1` healed all 48 honest nodes in **231–316 s** after `mark_live` (`c` = 10–23), as in step 4. Every sampler knew all reconstructors **12.1–15.6 s** after the trial started (median 3–14 s), long before `mark_live`. Cost per node and era: **1 DHT lookup** (cached) and 4 small requests per query, 8–23 requests in a 5–10 minute trial. Adversarial registry nodes (answering empty) did not hide reconstructors. |
| 2. Re-sampling budget | 12 unrecoverable + 1 recoverable segment: without a budget, honest nodes sent **1,105–1,179 sample requests per node and minute** for as long as the segments stayed `Pending`; with the budget (4 segments, 600 requests/min, `Live` first, then least-failing, then newest, no round held back more than 120 s) **490–590**. The recoverable segment still healed (all 48 after 593 s, against 382–492 s without the budget; the budget adds about 2 minutes of catch-up). The first budget run found two problems (starvation of the oldest segment, and a reconstructor waiting for another that never started), fixed and rerun. |
| 3. Sybil-resistant trigger (b) | (b) now needs a failed **confirmation**: the reconstructor pulls up to 8 of the rows it was asked for; if it obtains them all, it keeps them and dismisses the requests. Two Sybils asking for random rows of an available segment for 2 minutes: **0 reconstructions** and 23 core-s of row checks (8 confirmations, 63 rows pulled), against 1 reconstruction collecting all 256 rows (93 core-s) with step 4's rule. `AF1` (adversaries serve the reconstructor's own samples) still triggered, 10.2 s after `mark_live`, and healed in 311 s. |
| 4. Departed peers in cached sets (32 nodes, churn) | A peer that cannot be dialled is evicted from every cached custodian set; those sets are looked up again when next used. Repeated dial failures to departed peers **271 → 43**, failed sample requests per verdict **2.48 → 1.60**, false alarms **0** (and 0 before). |
| 5. `PieceProvider` addresses | Done (small): the random walk now dials the peers its lookup returns with the lookup's addresses (`NodeRequestsBatchHandle::get_closest_peers_with_addresses`), with a test. The 3-node test passes without the change too; not measured at 128 nodes. |

## Proposed AIP-7 wording

For AIP-7 Section 5 (*Reconstructors*) and Section 3 (*Sampling*). Parameter values are the ones used in the runs.

> **Finding reconstructors.** Reconstructors are DHT clients, which lookups do not return. For each era `e` and each stratum `t` it covers, a reconstructor announces itself, with its addresses, to the `r_c` DHT servers closest to `K_rec(e, t) = H("aip7-reconstructors" ‖ e ‖ t)` (placed in the XOR metric as custody keys are), with `/subspace/das-reconstructors/0.1.0`. It announces at the start of the era and every 60 s; a server keeps an announcement for 180 s, at most 32 per key (the oldest is dropped first), and only for the current era and its neighbours. A node looks up `K_rec(e, t)` at the start of the era (one lookup, cached for the era), asks each of those servers for the reconstructors it knows, keeps the union of the answers with their addresses, and dials reconstructors with those addresses. It asks again after as long as it has known reconstructors (at least 10 s, at most 120 s), and every 10 s while it knows none. A server that answers with nothing cannot hide a reconstructor that another of the `r_c` servers knows.
>
> **Trigger.** A reconstructor SHOULD reconstruct a segment when either (a) its own sampling of the segment failed and it has not found the segment available since, or (b) at least 2 distinct peers asked it for samples of rows of the segment that it does not hold, **and a confirmation failed**: it pulls up to 8 of those rows, chosen at random, from their custodians (and other reconstructors) for 10 s. If it obtains all of them, it keeps and serves them, discards the requests counted so far, and counts (b) again only from requests by 2 peers that arrive afterwards, and no sooner than 15 s later; if one of them cannot be obtained, (b) holds. [Start and attempt as in step 4.] Requests alone never make a reconstructor decode a segment whose rows its custodians serve: a reconstructor decodes on (b) only after it was itself refused a row that samplers report missing.
>
> **Re-sampling budget.** A node bounds re-sampling (the first round of every `Pending` segment is not limited): at most 4 segments re-sampled at a time, and at most 600 sample requests per minute in re-sampling rounds (a token bucket holding one minute's worth). Due rounds start in this order: a round held back for 120 s or more; then segments a block marked `Live`; then the segments whose last round failed on the smallest share of its rows, in eighths (a segment that cannot be reconstructed lacks more than half of its rows, so about half or more of a round's rows fail on it; a recoverable one that some custodians withhold fails on few); then the newest. A reconstructor gives its reconstruction slots to triggered segments in the same order.
>
> **Departed peers.** A node that cannot dial a peer (the connection is refused, as after the peer left) removes it from every custodian set it cached, and looks each of those sets up again the next time it uses it.

## What was built

All in `crates/sc-das`, except the registry protocol's message types and item 5, in `crates/subspace-networking`.

- **Reconstructor registry** (`src/discovery.rs`, new). `reconstructors_key(era, stratum)`; a registry node's handler (`handle_reconstructors`) keeps announcements per (era, stratum) in memory with the TTL and cap above; the availability loop announces (at reconstructors) and queries (at every node, reconstructors included, so that they know each other for the FK20 split) through `registry_exchange`: one cached lookup of the key with `CustodyManager::custodians` (the same lookup and address cache as for custodians), then one request per registry node. `DasNode::reconstructors_for(data_index)` returns the reconstructors set by hand (as before) plus those found for the segment's stratum; the sampler's fallback, the row pull and the rendezvous split use it. `DiscoveryPolicy` (`enabled`, `announce_interval` 60 s, `registry_ttl` 180 s, `query_interval` 120 s, `empty_requery` 10 s, `registry_cap` 32). `ServePolicy::hide_reconstructors` makes an adversarial registry node drop announcements and answer empty; the harness sets it on every adversary.
- **`/subspace/das-reconstructors/0.1.0`** (`subspace-networking`, `handlers/das.rs`): `DasReconstructorsRequest { era, stratum, announce: Option<addresses> }`, answered with the (peer ID, addresses) the node holds. The announcer's peer ID is the connection's, so a node can only announce itself. The DSN's Kademlia keeps no records (`DummyRecordStore`), hence an application-level registry rather than provider records.
- **Re-sampling budget** (`availability.rs`, `ResampleBudget { max_segments: 4, requests_per_minute: 600, max_defer: 120 s }`, `DasNode::set_resample_budget`, `ResampleBudget::unbounded()` for step 4's behaviour). Re-sampling rounds are charged their previous round's requests when they start and corrected when they end. The same priority orders a reconstructor's triggered segments for its `max_concurrent` slots.
- **Confirmed trigger (b)** (`availability.rs`, `confirm_evidence`). The evidence now records the rows asked for (`Evidence { peers, rows }`). `ReconstructPolicy::{confirm_rows: 8, confirm_window: 10 s, confirm_interval: 15 s}`; `DasNode::set_confirm_rows(0)` restores step 4's rule. `ReconstructionStatus` gained `confirmations`, `dismissed`, `confirm_pulled`, `evidence_confirmed`, `confirmed_at`.
- **Cover phase** (`reconstruction_attempt`): a reconstructor that left rows to others checks after the time the others should need (once, not twice); if they hold none of those rows it computes them at once, otherwise it waits as long again (step 4's rule). See section 2.
- **Eviction** (`custody.rs`: `CustodyManager::evict`, `take_stale`, `relookup`; `node.rs`: `note_request_error`, `relookup_if_stale`; `DasConfig::evict_on_dial_failure`, default on). A `DialFailure` of a sample request or a row fetch removes the peer from all cached sets and its cached addresses; a set marked stale is looked up again in the background (within the bulk-lookup budget) the next time a sampler uses it, and used as it is meanwhile.
- **Metrics**: `resample_requests`, `resample_deferred`, `evidence_confirmations`, `evidence_dismissed`, `evidence_rows_pulled`, `discovery_lookups`, `discovery_requests`, `discovery_micros`, `registry_announces`, `registry_queries`, `custodians_evicted`, `stale_relookups`.
- **Harness** `examples/das_step5.rs` (new; step 4's set-up and adversary placement): runs `A1`, `A2`, `AF1` as in step 4 but with **no reconstructor list from the harness** (`--harness-reconstructors` restores it); `SY1`/`SN1` (Sybil requesters, with and without the confirmation); `M2`/`MN2` (many unrecoverable segments, with and without the budget). It polls every 100 ms when each node knows all active reconstructors. `das_step3` gained `--no-evict` and a summary line on evictions.
- **Tests**: `tests/discovery.rs` (new, 8 nodes: every node finds the reconstructor and an address through the registry; two distinct peers ask the reconstructor for rows it lacks on an available `Live` segment; it confirms, obtains the rows, keeps them, and makes no attempt); unit tests `custody::tests::evict_removes_a_peer_from_cached_sets_and_marks_them_stale`, `discovery::tests::registry_keys_differ_by_era_and_stratum`; `subspace-networking`: `piece_provider::tests::get_piece_from_archival_storage_by_random_walk`.

## Results

All 64-node runs: 64 Kademlia servers, a writer, 1–2 reconstructors (Kademlia clients, 2 CPU permits each), 16 adversaries (`β` = 0.25, two custodian sets placed first), 48 honest nodes of which 24 are favoured; adversaries answer samples only from the favoured half and rows from nobody honest, and hide reconstructors when they are registry nodes; `mark_live` 30 s after the announcement (the verdict point). Peer IDs are random per process, so the captured rows `c` differ between directories.

### 1. Finding reconstructors through the registry ([`heal/`](./heal/), [`budget/`](./budget/) trial 1)

No node was given a reconstructor list. "Knowing" means the node's `reconstructors_for` contains every active reconstructor; it is timed from the start of the trial (drivers started, registries empty), so it includes the reconstructors' own announcement.

| run | `c` | samplers knowing all reconstructors (of 48), median / max | discovery per honest node during the trial: lookups / registry requests / time in exchanges | all 48 honest available after `mark_live` | reconstructors done after the verdict point; rows | CPU per reconstructor, core-s: checks / decode / FK20 | step 4 (harness-given list) |
|---|---|---|---|---|---|---|---|
| A1 | 23 | 48: 3.3 / 12.1 s | 1.00 / 12.2 / 2.9 s | **316 s** | 233 s; 23 | 88 / 21 / 282 | 324 s at `c` = 30, 334 s at `c` = 40 |
| A2 (re-query every 120 s once one is known) | 23 | 25: 11.0 / 12.5 s (the other 23 knew one of the two within 120 s) | 0.00 / 21.8 / 1.6 s | **305 s** | 197 s, 221 s; 11 + 12 | 116 / 36 / 169; 117 / 45 / 160 | 239 s at `c` = 30 |
| A2 (re-query after as long as known, the rule above) | 10 | **48: 12.2 / 12.9 s** | 1.00 / 22.7 / 2.3 s | **231 s** | 131 s, 149 s; 3 + 7 | 99 / 22 / 108; 101 / 22 / 72 | 143 s at `c` = 8 |
| AF1 | 23 | 48: 13.6 / 15.6 s | 0.00 / 14.9 / 4.2 s | **311 s** | 231 s; 23 | 124 / 23 / 226 | 335 s at `c` = 40 |

- **Every healing run healed with no harness-provided list,** in times in line with step 4 (which measured 239–335 s at `c` = 30–40 with the list given). A2 at `c` = 23 (305 s) was slower than step 4's A2 at `c` = 30 (239 s); its reconstructors finished their shares at 197 and 221 s and spent 36–45 core-s decoding (step 4: 21–23), consistent with the heavier machine load in this run, not with discovery (all samplers knew at least one reconstructor within 13 s, long before `mark_live`).
- **Cost:** one DHT lookup of `K_rec` per node and era (cached: 1.00 in the first trial of the era, 0 afterwards), plus 4 small requests per query, 8–23 requests per node over a 5–10 minute trial. Registry nodes answered 420–820 queries and 12–60 announcements per trial in all (48–50 nodes querying), about 1–2 requests per second over the network.
- **Time until a sampler knows:** 12–16 s at most. Samplers query at the first driver tick, usually before the reconstructors' announcements have landed (the reconstructors' first tick also does their lookup), so most first queries come back empty and the 10 s re-query finds them. That is well before any verdict could need a fallback (`T_s` = 30 s), and long before `mark_live`.
- **First version's weakness (A2, `heal/`):** a sampler that had found one reconstructor waited the full 120 s before asking again, so 23 of 48 samplers knew only one of the two reconstructors for the first two minutes of the era (healing still worked, through the one they knew). The re-query now waits as long as the node has known reconstructors (10, ~20, ~40 s ... up to 120 s); with it all 48 knew both within 12.9 s (`budget/` trial 1).
- **Adversarial registry nodes** (every adversary drops announcements and answers empty) did not stop discovery: a node takes the union of the 4 registry nodes' answers, so one honest registry node suffices.

### 2. Re-sampling budget: 12 unrecoverable segments and one recoverable ([`budget/`](./budget/), [`budget-2/`](./budget-2/), [`budget-3/`](./budget-3/))

13 segments announced 3 s apart (the recoverable one, the real segment served selectively as in `A`, first; then 12 all-zero segments whose 129 rows with the most adversarial custodians were given only to adversarial custodians), each marked `Live` 30 s after its announcement, 2 reconstructors. Requests are sample requests of the 48 honest nodes; "steady" is from 150 s after the first announcement (after the first rounds) to the end.

| dir, run | budget | `c` | honest sample requests per node and minute: first minutes / steady | re-sampling requests in all | due rounds held back | rounds per node and unrecoverable segment (median) | recoverable segment: all 48 honest available after its `mark_live` | reconstructors done (after its `mark_live`) |
|---|---|---|---|---|---|---|---|---|
| `budget/` MN2 | none | 10 | 736, 1,768, 1,919 / **1,105** | 456,772 (in 484 s after the last `mark_live`) | 0 | 7 | 382 s | 307 s, 302 s |
| `budget/` M2 (before the two fixes below) | 4 segments, 600/min | 10 | 463, 1,361 / **492** | 215,481 | 1,702 | 3 | **not within 484 s** (27 / 48) | 215 s (3 rows); the other reconstructor never started |
| `budget-2/` MN2 | none | 30 | 734, 1,566, 1,470 / **1,179** | 472,097 | 0 | 7 | 492 s | 408 s, 317 s |
| `budget-2/` M2 | 4 segments, 600/min | 30 | 635, 1,598 / **532** | 234,757 | 1,865 | 4 | not within 484 s (40 / 48 at the end, still rising: 24 → 40 in the last 40 s) | 409 s, 478 s |
| `budget-3/` M2 (longer window) | 4 segments, 600/min | 26 | 568, 1,564 / **590** | 370,117 (in 724 s) | 2,530 | 5 | **593 s** | 375 s, 391 s |

- **The load is bounded.** Without a budget every unconvinced node re-sampled each of the 13 segments every 60–90 s: 1,100–1,180 sample requests per node and minute for as long as the segments stayed `Pending`, growing with the number of such segments. With the budget, re-sampling stayed at 490–590 per node and minute (the 600 per minute cap; the token bucket lets a round overdraw once), whatever the number of segments, and each unrecoverable segment got 3–5 rounds per node instead of 7. The first minutes (1,360–1,920) are first rounds of 13 new segments, which the budget does not limit.
- **A recoverable segment among them still heals, later.** With the budget, all 48 were available 593 s after the recoverable segment's `mark_live` (`budget-3/`), about 200 s after the reconstructors finished (375 and 391 s); without it, 84 s after (`budget-2/` MN2: 408 → 492 s). The budget delays the last unconvinced nodes' catch-up round by one or two budget periods. Most of the time is the reconstruction itself, which is slow here because 13 segments' rounds load the custodians and the shared CPU: collection took 300 core-s of row checks per reconstructor (step 4: about 90).
- **Two problems found by the first budget run (`budget/` M2), both fixed before `budget-2/`:**
  1. *Starvation of the recoverable segment.* The first rounds of 13 segments at once overloaded the network (0–2 of 48 convinced at the verdict, even of the recoverable segment), so the recoverable segment's first round also failed on many rows, and as the oldest segment it came last on the "newest" tie-break. Now a round held back for 120 s goes first (`max_defer`).
  2. *A reconstructor counted on another that never started.* Reconstructor 1 decoded and computed its rendezvous share (3 of 10 missing rows) and left 7 to reconstructor 2. Reconstructor 2's own sampling of that segment had succeeded, and its one confirmation of (b) was dismissed (the rows samplers had asked it for were rows that failed under load, not the captured ones), so it never started, and reconstructor 1 would cover only after twice the others' expected time (about 270 s). Now the covering reconstructor checks once after the expected time and computes at once if the others hold none of the rows; in `budget-2/` and `budget-3/` both reconstructors started on their own failed sampling (trigger (a)), so the check was not exercised by a 64-node run.
- A reconstructor now gives its single slot (`max_concurrent` = 1) to triggered segments in the same order, so a recoverable segment is not queued behind attempts at unrecoverable ones (each takes 60–80 s and is retried up to 3 times).

### 3. Trigger (b) with confirmation ([`heal/`](./heal/) trials 3–5)

`SY1`, `SN1`: honest network (no adversary policy), the segment available to everyone (48 / 48 convinced at the verdict), one reconstructor whose own sampling succeeded. From the verdict point, for 120 s, two Sybil clients each sent the reconstructor every 10 s one sample request for each of 4 random rows (88–96 requests in all).

| run | trigger (b) rule | confirmations (dismissed) | rows pulled to confirm | reconstruction attempts | rows the reconstructor collected | reconstructor CPU, core-s: row checks / decode / FK20 |
|---|---|---|---|---|---|---|
| SN1 | step 4: 2 distinct peers | – | – | **1** (at `mark_live`, 0.25 s after the verdict point) | **256** (all) | **93** / 0 / 0 |
| SY1 | + confirmation (8 rows, 10 s, every ≥ 15 s) | 8 (8) | 63 | **0** | 63 (kept and served) | **23** / 0 / 0 |
| AF1 (adversaries serve the reconstructor's samples, refuse it rows) | + confirmation | 1 (0): the first confirmation was refused a captured row | 0 of 8 needed | 1, trigger (b) **10.2 s** after `mark_live` | 233 | 124 / 23 / 226; all 48 available after 311 s |

- **Two Sybils no longer cause a reconstruction** of an available segment: every confirmation obtained its rows from the custodians, so the evidence was dismissed each time. Without the confirmation the reconstructor collected all 256 rows (93 core-s here; on a segment with missing rows it would also decode and compute FK20). Decoding was 0 core-s in `SN1` because the reconstructor held every row after collection: the cost of (b) on an available segment is collection, not decoding.
- **What Sybils can still cause:** one confirmation per segment every 15 s, at most 8 row pulls each (here 63 rows and 23 core-s in 120 s). A persistent pair could make a reconstructor pull every row of a `Live` segment over about 8 minutes (the same 93 core-s), but never decode it or compute a proof set. AIP-7 reconstructors custody whole strata, so these are rows they are meant to hold anyway.
- **The adversarial-serving case still triggers** (`AF1`): the samplers' fallback requests named captured rows, the confirmation was refused one of them, and the reconstructor started 10.2 s after `mark_live` (the confirmation window), against within a tick in step 4. The heal time (311 s at `c` = 23) is in step 4's range (335 s at `c` = 40, 137 s at `c` = 8).
- Not done: requiring distinct `/16` prefixes or "plausible samplers" among the requesters. On localhost every peer has the same address, and Sybils can choose their peer IDs (custody topics) freely, so these filters could not be tested and would add little against a determined attacker; the confirmation is what removes the decode.

### 4. Evicting departed peers (churn, 32 nodes)

`das_step3 --scenario churn --nodes 32` (step 3b's scenario: the writer leaves after custody fills; one node leaves and one joins every 10 s for 300 s, 29 each; custody refreshed from lookups every 20 s; every node samples every 45 s). Same binary, `--no-evict` and default, run back to back ([`churn-no-evict-2/`](./churn-no-evict-2/), [`churn-evict-2/`](./churn-evict-2/)). "Departed" means the target left before the request was sent; requests from samplers that had left are excluded.

| | step 3b final (`churn-3-final`) | no eviction | **eviction** |
|---|---|---|---|
| verdicts (samplers that stayed) / unavailable | 254 / 0 | 253 / 1 (a node that joined 4 s before held 0 of its custody rows yet; all samples verified) | 253 / **0** |
| sample false alarms (samples failed) | 0 | 0 | **0** |
| failed sample requests per verdict | 2.17 | 2.48 | **1.60** |
| `DialFailure` to departed peers: in all / per verdict | 537 / 2.11 | 590 / 2.33 | **373 / 1.47** |
| of those, first failures per (sampler, departed peer) / repeats | 301 / 236 | 319 / 271 | 330 / **43** |
| most failures by one sampler to one departed peer | 9 | 7 | **3** |
| samples time per round, median (range over the 8 rounds) | 1.9–6.4 s | 1.8–6.1 s | 2.3–6.2 s |
| rows below 4 live holders: back to 4, median / p90 / max | 28 / 62 / 139 s | 20 / 59 / 108 s | 30 / 50 / 93 s |
| evictions (peer removed from a cached set) / sets looked up again | – | – | 7,805 / 3,669 |

- **Repeated dial failures to departed peers fell from 271 to 43** (−84%), and failed sample requests per verdict from 2.5 to 1.6 (−35%). What remains is the first failure each sampler meets per departed peer it had cached (319–330 in both runs), which a node cannot avoid without being told of the departure, plus a few parallel requests already in flight to the same peer (at most 3).
- **False alarms stayed 0** (the one unavailable verdict without eviction is a joining node's custody, as in step 3b, not sampling).
- **Cost:** 3,669 extra custodian lookups over the 5-minute churn phase (about 115 per node, in the bulk-lookup budget of 4 at a time), next to the refreshes' 314 × 256 lookups. Sampling time and repair time were unchanged within the run-to-run noise.
- The first pair of runs ([`churn-evict/`](./churn-evict/), [`churn-no-evict/`](./churn-no-evict/)) showed the same direction (repeats 49 against 621) but the no-eviction run was disturbed by the other agent's load (15 unavailable verdicts, samples time median up to 21 s); it is not used.

### 5. `PieceProvider` addresses (`subspace-networking`)

`PieceProvider`'s random walk (`get_piece_by_random_walking_from_single_round`) took peer IDs from `NodeRequestsBatchHandle::get_closest_peers` and requested pieces with no addresses, the pattern that failed at 128 nodes for `sc-das` (step 3b). It now uses a new `NodeRequestsBatchHandle::get_closest_peers_with_addresses` (the batch handle's counterpart of `Node::get_closest_peers_with_addresses`) and passes the lookup's addresses with each request. The other `Vec::new()` call sites request pieces from peers that are already connected and are unchanged. Test: `get_piece_from_archival_storage_by_random_walk` (3 nodes: the client is connected to a server without the piece and finds the holder by lookup). Honest limitation: in a 3-node network the holder is reachable without the addresses too (the test passes with them removed: the lookup's connections are still open), so the test checks that the path works, not that the addresses are needed; that was shown for the same pattern in `sc-das` at 128 nodes. A network test at 128 nodes for `PieceProvider` was not run.

## Tests

| Command | Result |
|---|---|
| `cargo test --release -p sc-das` | all pass, 12 min 47 s: unit tests (5, including the new `custody::tests::evict_removes_a_peer_from_cached_sets_and_marks_them_stale` and `discovery::tests::registry_keys_differ_by_era_and_stratum`), the new `discovery.rs` 83 s, `handover.rs` 82 s, `reconstruction.rs` 166 s, `testnet.rs` 138 s, `trigger.rs` 266 s (it now runs with discovery, the budget and the confirmation on by default) |
| `cargo test --release -p subspace-networking` | all 23 pass, including the new `piece_provider::tests::get_piece_from_archival_storage_by_random_walk` |
| `cargo fmt -p sc-das -p subspace-networking --check` | clean |
| `cargo clippy --release -p sc-das -p subspace-networking --all-targets` | no warnings in the two crates; the one warning (`manual_is_multiple_of` in `subspace-data-segments`) predates this step |

No test covers the re-sampling budget or eviction in a small network beyond the unit test; the 64-node and churn runs above are their test.

## Deviations and simplifications

- **Shared machine.** Another agent ran 5–10 Python simulations during most runs (load average 4–14; [`load.txt`](./load.txt) logs it every 30 s from 22:22 on, that is, from the `heal/` run). The first churn pair (`churn-evict/`, `churn-no-evict/`) is kept but not used: the no-evict run overlapped with the start of those simulations (load 14) and had 15 unavailable verdicts, 11 of them from nodes that had not pulled their custody rows by `T_s`, which step 3b traced to load, not to departed peers. The pair was rerun back to back (`*-2/`).
- **The budget runs are not paired by placement.** Each `das_step5` process has its own peer IDs, so `budget/`, `budget-2/` and `budget-3/` have different captured rows (10, 30, 26). `budget-2/` M2 used a 484 s window, which ended while the last nodes were healing; `budget-3/` repeats M2 with 724 s.
- **`budget/` was run with the binary before the two fixes of section 2 and before the per-trial counters** (its `summary.md` line for MN2 shows cumulative counters: 682,230 re-sampling requests and 1,702 deferred include M2's; the table above gives MN2's own: 456,772 and 0). `heal/` was run before the discovery re-query change, the cover change and the reconstruction ordering (none of which applies to its single-segment trials except the re-query, shown separately).
- **Unrecoverable segments are all-zero** (one shared row and extension in memory), so 12 of them fit in memory; their samples verify against identity commitments at the same cost as real ones.
- **The registry is not checked for responsibility or abuse.** A registry node does not check that it is among the `r_c` closest to `K_rec`, and anyone can announce itself as a reconstructor (it costs a connection); a flood of announcements pushes out the oldest entries (cap 32). Samplers that ask a fake reconstructor lose one request per row in the fallback. See open issues.
- **Everything else as in step 4** (`mark_live` at the verdict point, custody seeded directly, one stratum).

## Open issues

1. **Registry admission.** Any peer can announce itself as a reconstructor and push honest entries out of a full registry (32 per key). Options: rank entries by uptime or by whether they actually served rows to the registry node, cap entries per `/16`, or require a stake. Samplers could also drop reconstructors that fail their fallback requests.
2. **A reconstructor that never starts.** The rendezvous split assumes the reconstructors a node knows will all work on a segment, but one whose own sampling succeeded and whose confirmations were dismissed never starts. The cover check now limits the delay to the expected time of the others' share; a short "started" notice to the other reconstructors (or splitting only among those that asked each other for rows) would remove it.
3. **Budget versus catch-up time.** The budget roughly halved the steady re-sampling load at 12 unrecoverable segments but added about 2 minutes before the last unconvinced node healed. A reconstructor that finishes could notify the peers that asked it (step 4's open issue 9); that would let those nodes re-sample the healed segment first, outside the budget.
4. **First rounds are not budgeted.** 13 segments announced within 40 s overloaded the 64-node network (almost nobody convinced at the verdict, even of the recoverable segment). Bursts of `Pending` segments may need staggered first rounds; AIP-7's `T_s` assumes a steady rate.
5. **Trigger (b) filters on requesters** (distinct `/16`, connected samplers) were not implemented (see section 3).
6. **First-contact dial failures under churn remain** (one per sampler and departed peer it had cached); only repeats are removed. Gossiping departures would need a new message.
7. Not done: reconstructors leaving mid-reconstruction, several strata (`S_e` > 1; the registry is per stratum but only one stratum was run), the `PieceProvider` change at 128 nodes.

## Files

| Path | Content |
|---|---|
| [`heal/`](./heal/) | `A1`, `A2`, `AF1`, `SY1`, `SN1`: `summary.md`; `trials.csv` (per trial: captured rows, convinced, heal time, discovery: nodes knowing all reconstructors, median and max time, lookups, requests and time per node, registry announcements and queries; reconstructor trigger, trigger time, confirmations, dismissed, rows pulled to confirm, attempts, rows held and recovered, done time, CPU by phase, row fetches, fallback misses); `nodes.csv` (per honest node: first verdict, available, heal time, rounds, requests, fallbacks, time to know the reconstructors); `discovery.csv` (time to know per node and reconstructor); `timeline.csv` (honest available per second after `mark_live`) |
| [`budget/`](./budget/) | `A2` (with the discovery fix), `M2`, `MN2` before the budget fixes; same files plus `load.csv` (per 10 s: honest sample requests, re-sampling requests, row fetches, honest nodes with the recoverable segment available, sum over unrecoverable segments) |
| [`budget-2/`](./budget-2/), [`budget-3/`](./budget-3/) | `M2`, `MN2` after the fixes; `M2` with a longer window |
| [`churn-evict-2/`](./churn-evict-2/), [`churn-no-evict-2/`](./churn-no-evict-2/) | Churn, 32 nodes, with and without eviction, back to back (step 3b's files) |
| [`churn-evict/`](./churn-evict/), [`churn-no-evict/`](./churn-no-evict/) | First pair, kept for the record; the no-evict run is contaminated by load |
| [`load.txt`](./load.txt) | Load average every 30 s during the runs, and the number of the other agent's simulation processes |

Times in the CSVs are in ms: `first_verdict_ms`, `available_ms`, `know_reconstructors_ms` from the start of the trial; `heal_ms`, `heal_all_ms` from `mark_live`; `recon_trigger_ms`, `recon_done_ms` from the verdict point. Columns with one value per reconstructor separate them with `;`.

## Code changes

- `crates/sc-das/src/discovery.rs` (new): registry key, registry handler, announcements and queries, `reconstructors_for`, `DiscoveryPolicy`; unit test.
- `crates/sc-das/src/availability.rs`: `ResampleBudget` and its scheduling, reconstruction ordering, `Evidence` with rows, `confirm_evidence`, cover check, status fields.
- `crates/sc-das/src/custody.rs`: `evict`, `take_stale`, `relookup`; unit test.
- `crates/sc-das/src/node.rs`: config fields (`resample_budget`, `discovery`, `evict_on_dial_failure`, `ReconstructPolicy::{confirm_rows, confirm_window, confirm_interval}`), `ServePolicy::hide_reconstructors`, registry request handler, `note_request_error`, `relookup_if_stale`, `set_confirm_rows`, `set_resample_budget`; row pulls use `reconstructors_for`.
- `crates/sc-das/src/sampler.rs`: fallback to `reconstructors_for`; eviction on dial failure; stale sets looked up again.
- `crates/sc-das/src/metrics.rs`, `src/lib.rs`: new counters, module.
- `crates/sc-das/examples/das_step5.rs` (new); `das_step3.rs`: `--no-evict`; `das_step4.rs`: `ServePolicy` literal.
- `crates/sc-das/tests/discovery.rs` (new).
- `crates/subspace-networking/src/protocols/request_response/handlers/das.rs`: `DasReconstructorsRequest`, `DasReconstructorsResponse`, handler type.
- `crates/subspace-networking/src/node.rs`: `NodeRequestsBatchHandle::get_closest_peers_with_addresses`.
- `crates/subspace-networking/src/utils/piece_provider.rs`: the random walk dials with the lookup's addresses; `piece_provider/tests.rs`: new test.

---

## 中文摘要

**PoC-4 第五步：发现重建节点、重抽样预算、经确认的触发条件 (b)、驱逐已离开的节点**

- **重建节点的发现**（不再由测试工具告知）：重建节点是 Kademlia 客户端，DHT 查找找不到它们。每个纪元、每个分层，重建节点向离键 `H("aip7-reconstructors" ‖ 纪元 ‖ 分层)` 最近的 4 个 DHT 服务器登记自己及地址（每 60 秒一次，保存 180 秒，每键最多 32 条）；节点查找同一个键，向这些服务器询问，取各回答的并集并保存地址。64 节点下 A1、A2、AF1 全部愈合（`mark_live` 后 231–316 秒，与第四步相当）；每个抽样节点在试验开始后 12–16 秒内知道全部重建节点；代价为每节点每纪元 1 次查找（缓存）加每次询问 4 个小请求。对手作为登记节点返回空列表也无法隐藏重建节点。首版在已知一个重建节点后要等 120 秒才再问，导致半数节点两分钟内只知道一个；改为“已知多久就等多久”（10 秒起，最多 120 秒）后，48 个节点 12.9 秒内都知道两个。
- **重抽样预算**：每节点同时最多重抽 4 个数据段、重抽每分钟最多 600 个样本请求；优先级依次为：被推迟超过 120 秒的、已标记 `Live` 的、上一轮失败行比例最小的（不可恢复的段至少一半行缺失）、最新的。12 个不可恢复段加 1 个可恢复段：无预算时每节点每分钟 1,105–1,179 个请求，有预算时 490–590 个；可恢复段仍全部愈合（593 秒，对比无预算 382–492 秒，预算使最后几个节点晚约 2 分钟）。首次运行发现两个问题并已修复：最旧的可恢复段被“最新优先”饿死；一个重建节点把行留给另一个从未启动的重建节点（其自身抽样成功、证据被驳回），等待覆盖时间过长。
- **抗女巫的触发条件 (b)**：除至少 2 个不同节点请求它没有的行外，还需“确认失败”：重建节点从托管者处拉取最多 8 个被问到的行；若全部拿到，就保留并提供这些行，丢弃已有证据，15 秒后才重新计数。两个女巫节点对一个可用段持续请求 2 分钟：0 次重建、23 核·秒行检查（原规则：收集全部 256 行，93 核·秒）。对手只向重建节点提供样本的 AF1 仍然触发（`mark_live` 后 10.2 秒），311 秒愈合。
- **驱逐已离开的节点**（32 节点流失场景）：拨号失败的节点从所有缓存的托管者集合中移除，相关集合下次使用时重新查找。对已离开节点的重复拨号失败 271 → 43，每次判定的失败请求 2.48 → 1.60，误报仍为 0；代价是约每节点 115 次额外查找。
- **`PieceProvider`**：随机游走现在使用查找返回的地址拨号，并加了测试（3 节点测试在不改代码时也能通过，128 节点下未测）。
- **测试**：新增 `tests/discovery.rs` 和两个单元测试；`subspace-networking` 新增一个测试。共享机器负载较高，部分运行重做。
- **未解决问题**：登记表的准入（任何人都能登记为重建节点并挤掉旧条目）；未启动的重建节点对 rendezvous 分工的影响；预算与追赶时间的权衡（重建完成后通知请求过的节点）；首轮抽样未受预算限制，一批段同时变为 `Pending` 会造成过载；请求者的 /16 过滤未实现。
