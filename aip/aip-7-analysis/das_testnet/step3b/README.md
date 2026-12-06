# DAS test network, step 3b: the two remaining false-alarm causes of step 3 (PoC-4)

Follow-up to [step 3](../step3/README.md) for [AIP-7](../../../aip-7-data-availability-sampling-draft.md). Step 3 left two unexplained sources of failed sample requests:

1. **Churn** (`das_step3 --scenario churn --nodes 32`): 27 of 250 sampling verdicts (11%) were false alarms from request timeouts, mostly at long-lived nodes. Step 3 guessed, without checking, that refresh lookups competed with sample requests.
2. **128 nodes**: even one node sampling alone had about 10 fast-failing requests per segment. Step 3 guessed, without checking, that `get_closest_peers` returns peer IDs without addresses, so custodians outside the sampler's routing table cannot be dialled.

Both guesses were right, with an extra cause behind the first. This step adds instrumentation, isolates each cause from the data, fixes it, and reruns. Same machine (4-core cloud VM, shared with another agent's work, so CPU timings are noisy), same cached segments, same in-process network.

```bash
cargo build --release -p sc-das --examples
B=target/release/examples; O=aip/aip-7-analysis/das_testnet/step3b
$B/das_step3 --scenario churn --nodes 32 --out $O/churn-3-final
$B/das_testnet --nodes 128 --segments 1 --strata 1 --no-adversarial --no-lookup-addresses --out $O/n128-1-no-addresses
$B/das_testnet --nodes 128 --segments 1 --strata 1 --no-adversarial --out $O/n128-2-addresses
$B/das_testnet --nodes 64 --segments 2 --strata 1 --out $O/n64
cargo test --release -p sc-das
cargo test --release -p subspace-networking
```

## Results in brief

| | before | after |
|---|---|---|
| Churn, 32 nodes: unavailable verdicts (samplers that stayed until their verdict) | 27 / 250 (step 3); 92 / 251 in the instrumented rerun | **0 / 254** |
| Churn: sampling time median / p90 / max | 11.2 / 30.8 / 68.7 s (step 3) | 4.3 / 6.3 / 10.3 s |
| Churn: rows below 4 live holders, time back to 4: median / p90 / max | 41 / 139 / 369 s (step 3) | 28 / 62 / 139 s |
| 128 nodes, one node sampling at a time: failed requests per node and segment | 7.4 (59 dial failures in 8 segments) | **0** |
| 128 nodes, all at once: failed requests per node; rows answered by the first custodian; median time | 24.0; 74.2%; 18.0 s | **0**; 99.6%; 13.4 s |
| 64 nodes: honest available; withholding (rows, groups) found available | 128 / 128; 0 / 64, 0 / 64 | 128 / 128; **0 / 64, 0 / 64** |

## Instrumentation (kept in the code)

- **Request log** (`DasNode::set_request_log`, `take_request_log`; `sampler::RequestRecord`). For every sample request it records: when it was sent, and the sampling start; row, retry round, and position in the custodian order; whether lookup addresses were passed; the node's DHT lookups in flight; the time spent waiting for one of the node's outgoing request permits, apart from the time in flight; the elapsed time and the timeout; and the outcome. Outcomes are `Answered`, `Incomplete` ("don't have"), `PermitTimeout` (the attempt timed out before a permit was free), `Timeout` (timed out in flight), or the request error's kind (`DialFailure`, `ConnectionClosed`, ...). For failed requests it also probes whether the target was in the routing table with an address. To time the permit wait, the sampler takes the permit through `Node::get_requests_batch_handle` and then sends through that handle. This is what `send_generic_request` does internally.
- **Harness.** In `das_step3 --scenario churn`, a target counts as departed if it left before the request was sent. The harness writes `churn-requests-failed.csv` (one line per failed request) and `churn-refreshes.csv` (start, end and result of every custody refresh), and adds `max_lookup_wait_ms` (the longest time one row waited for custodian lookups) to `churn-sampling.csv`. `das_testnet` writes `<round>-requests-failed.csv` and, per round, a table of outcomes by target state, routing-table presence and whether addresses were passed.
- `CustodyManager::lookups_in_flight()`, and a metric `refreshes_skipped`.

A first version probed the routing table before **every** request. At 128 nodes this added one command per request to the node runner's single-slot command channel, and the all-at-once round collapsed (1 / 128 available, in `n128-0-probe/`). The probe now runs only after a failed request. Only the solo round of that run is used below.

## 1. Churn: refreshes piled up and took every request permit

### Evidence (`churn-0-before/`, instrumented, before any fix)

The rerun was worse than step 3: 92 / 251 verdicts unavailable, all from failed samples, none from missing custody rows. It had less churn (18 departures instead of 25, because the overloaded harness loop fell behind its schedule), so the cause was, if anything, under-exercised.

Failed sample requests, by outcome. "Departed" means the target left before the request was sent. Requests from samplers that had themselves left are excluded.

| outcome | target alive | target departed | mean time | mean permit wait |
|---|---|---|---|---|
| `PermitTimeout` | 2,101 | 6 | 2.0 s | 2.0 s (all of it) |
| `Timeout` (in flight) | 396 | 20 | 2.0 s | 1.5 s |
| `DialFailure` | 6 | 120 | 0.2 s (departed) | 0.07 s |
| `ConnectionClosed` | 10 | 1 | – | – |

- **79% of failures were `PermitTimeout`.** The 2 s attempt expired before the sample request had even been sent. In the 396 in-flight timeouts to live peers, 1.5 of the 2 s had gone, on average, on the permit wait as well. The networking crate gives a node `min(out, pending out) / (3 · 2)` = 80 / 6 = **13** permits (`RateLimiter`), shared by DHT lookups and requests. A `get_closest_peers` query holds its permit until the query ends.
- **The permits were held by custody lookups.** At every `PermitTimeout`, the sampler had at least 13 of its own DHT lookups in flight (median 32).
- **Refreshes overlapped.** The harness starts `refresh_from_lookups` (256 lookups, 4 at a time) on every node every 20 s, as a node on a timer would. But a refresh took a median of 75 s (max 327 s), so they piled up: up to **15 at once** on one node, each with 4 lookups. Slower lookups (waiting for permits themselves) made the refreshes longer still, a feedback loop.
- **Unavailable verdicts track the number of refreshes running**, not node age or departures:

  | refreshes running at the node when sampling started | 0–1 | 2–3 | 4–5 | 6–7 | 8 or more |
  |---|---|---|---|---|---|
  | unavailable / verdicts | 4 / 94 | 14 / 68 | 31 / 45 | 18 / 19 | 25 / 25 |

  In step 3, the long-lived nodes were simply those that had been running long enough to build up such a backlog.
- **Departed peers were not the cause.** Requests to departed peers that were still in routing tables and cached custodian sets failed fast (dial refused on localhost, 0.2 s), and the sampler went on to the next custodian. In this harness they cost a fraction of a second per row. On a real network an unreachable host may instead time out (see "Not resolved").
- Connection limits and per-peer queues played no part: there were no `ConnectionClosed` bursts, and no failures at one server.
- **Verdicts after `T_s`.** Samples finished up to 174 s after the start: a row's re-lookup waited for a permit and for a slow query, and that wait had no bound.

### Fixes (in `sc-das`)

(a) **One refresh at a time per node.** `CustodyManager::refresh_from_lookups` returns `None` at once while the node's previous refresh is still running.

(b) **A budget for bulk lookups.** `lookup_all` and `refresh_from_lookups` take a permit from a per-node semaphore. Its size is `DasConfig::background_lookups`, default 4. However many callers there are, bulk lookups then hold at most 4 of the node's 13 request permits, and samples keep the others.

(c) **Sampler lookups are bounded by `T_s`** (`custodians_until`). A lookup still running at the deadline counts as "no custodians found", so a verdict cannot come later than `T_s`. This does not apply to the pull of missing custody rows, as in step 3.

After (a)–(c) (`churn-1-no-overlap/`):

- `PermitTimeout` fell from 2,107 to 4. The mean permit wait of answered requests fell from 0.33 s to 0.00 s.
- Unavailable verdicts: 10 / 243.
  - **3** came from failed samples. Those samplers had waited 7.6–12.9 s for custodian lookups.
  - **7** came from missing custody rows. These nodes had joined, or gained topics in a refresh, and had not pulled the new rows by `T_s`.

Both had one cause. A refresh began by **dropping all 256 cached lookups** (`forget`) and then looked them up again over about 50 s. During that window, samplers and pulls found an empty cache and ran slow lookups of their own.

(d) **A refresh replaces cached lookups as fresh results arrive**, and never empties the cache. Samplers keep using the previous lookups meanwhile. If a cached set misses a new custodian, the sampler's existing re-lookup after a failed round covers it. `CustodyManager::custodians` is split into the cached call and an uncached `lookup`.

After (d) (`churn-2-keep-cache/`): **1 / 250** unavailable. All samples verified for every node. The one verdict came from node 56, which had joined 24 s earlier and still had 36 of its 56 custody rows to pull. AIP-7 Section 3 requires that verdict (a node holds every row it custodies before finding a segment available), so it is not a sampling false alarm. Its pulls are bound by row checks on the 3 CPU permits that all nodes share.

The final run (`churn-3-final/`) has (a)–(d) and the address fix of part 2:

| run (32 nodes, 1 segment, writer gone; 1 leave + 1 join every 10 s for 300 s) | step 3 | 0: instrumented, no fix | 1: (a)–(c) | 2: + (d) | 3: + addresses (final) |
|---|---|---|---|---|---|
| departures / joins | 25 / 25 | 18 / 18 | 25 / 25 | 29 / 29 | 29 / 29 |
| verdicts (samplers that stayed) | 250 | 251 | 243 | 250 | 254 |
| unavailable | 27 (10.8%) | 92 (36.7%) | 10 (4.1%) | 1 (0.4%) | **0** |
| of which samples failed / custody rows missing | 27 / 0 | 92 / 0 | 3 / 7 | 0 / 1 | 0 / 0 |
| verdicts with samples done after `T_s` + 0.5 s | 25 | 86 | 0 | 0 | 0 |
| samples time median / p90 / max (s) | 11.2 / 30.8 / 68.7 | 19.0 / 94.3 / 173.6 | 15.0 / 23.6 / 30.1 | 8.1 / 9.2 / 16.9 | **4.3 / 6.3 / 10.3** |
| longest lookup wait of a row, median / max (s) | – | 4.1 / 74.5 | 4.3 / 14.7 | 0 / 3.8 | 0 / 2.5 |
| failed requests (sampler alive): `PermitTimeout` / in-flight `Timeout` / `DialFailure` to departed peers | – | 2,107 / 416 / 120 | 4 / 155 / 437 | 0 / 28 / 890 | 0 / 14 / 537 |
| refreshes run / skipped; duration median / max (s); most at once at one node | – | 530 / 0; 75 / 327; 15 | 184 / 353; 53 / 83; 1 | 221 / 320; 41 / 59; 1 | 332 / 209; 24 / 41; 1 |
| rows below 4 live holders: time back to 4, median / p90 / max (s) | 41 / 139 / 369 | 40 / 189 / 189 | 76 / 145 / 253 | 56 / 119 / 197 | **28 / 62 / 139** |
| rows with no live holder | 0 | 0 | 0 | 0 | 0 |

- **False alarms under churn: 0 of 254.** In the final run, every node verified all 75 samples in every round, within 10.3 s.
- **Repair is also faster** (median 28 s, against 41 s in step 3), even though a node now skips a refresh while its previous one runs. Each refresh is quick now that it does not compete with itself.
- **Requests to departed peers remain** (537 fast dial failures over 254 verdicts, about 2 per verdict). They are harmless here (0.2 s each). Removing departed peers from cached sets on a dial failure would avoid them. Not done.

## 2. 128 nodes: custodians found by lookup could not be dialled

### Evidence

`get_closest_peers` returned only peer IDs, and the sampler sent `send_generic_request(peer, vec![], ...)`. Kademlia's dial addresses come from the routing table and from queries **still in progress** (`handle_pending_outbound_connection`). Once a lookup ends, a peer found by it but absent from the 20-entry buckets has no address. The connections a query opened close after the 3 s idle timeout.

One node sampling at a time, 128 nodes, 8 node-segments:

| run | failed requests | `DialFailure`: target not in routing table / in routing table | mean time of a dial failure |
|---|---|---|---|
| `n128-0-probe/` (code before step 3b's address change) | 70 | **56 / 0** | 0.01 s |
| `n128-1-no-addresses/` (`--no-lookup-addresses`) | 59 | **59 / 0** | 0.00 s |
| `n128-2-addresses/` | **0** | 0 / 0 | – |

Every fast failure was a dial failure to a custodian that was not in the sampler's routing table. Not one dial to a peer in the routing table failed. The hypothesis is confirmed.

### Fix (minimal, in `subspace-networking`, used by `sc-das`)

- `subspace-networking`: `Node::get_closest_peers_with_addresses(key)` returns `(PeerId, Vec<Multiaddr>)`. These are the addresses of libp2p's `GetClosestPeersOk` / `Timeout` `PeerInfo`, which the runner used to drop. The runner's channel now carries the pair. `get_closest_peers` (and the batch handle's) map it back to peer IDs, so their callers are unchanged. New test: `node::tests::closest_peers_with_addresses`.
- `sc-das`: `CustodyManager` keeps the addresses that lookups returned (`addresses(peer)`). Sample requests, row fetches (pulls, replication) and row offers pass them to `send_generic_request`. `DasConfig::dial_lookup_addresses` (default on) switches this off for sample requests, for the measurement (`das_testnet --no-lookup-addresses`).

128 nodes, 1 segment, `S_e` = 1, the same binary with and without addresses, one run each:

| | without addresses | with addresses |
|---|---|---|
| All at once: available; median / p90 / max | 128 / 128; 18.0 / 19.8 / 20.5 s | 128 / 128; **13.4 / 13.5 / 13.5 s** |
| All at once: requests / failed per node | 89.6 / 24.0 (7.1 dial failures, 16.3 timeouts) | 63.3 / **0** |
| All at once: rows answered by the first custodian | 74.2% | 99.6% |
| One at a time: median; failed requests per node | 0.24 s; 7.4 | 0.19 s; **0** |
| Manifest check median, all at once (CPU load indicator) | 2.8 s | 2.8 s |
| Lookups (all 256 topics at every node), per lookup | 11.5 s | 3.9 s |

- **The fast failures are gone**, alone and all at once.
- **The all-at-once timeouts disappeared too.** The no-address run had 2,086 in-flight timeouts, almost all in the first pass over custodians and spread over 101 targets. Only 49 followed a dial failure to the same peer, so temporary bans do not explain them. They are consistent with server overload, which the 40% of extra requests from retries made worse: step 3 recorded 20 timeouts per node at 128 nodes. That is one run each, and the mechanism was not isolated. 128 nodes is at this machine's CPU limit (step 3), so the times above are indicative.
- Lookup times vary between runs (3.1 s in step 3, 6.5 s in `n128-0-probe`, 11.5 s and 3.9 s here). Lookups run before any sample request, so the address change does not touch them. The variation follows machine load, which was shared with another agent's work.
- **This affects every user of `get_closest_peers` followed by a request.** `subspace-networking`'s own `PieceProvider` does the same thing (`get_closest_peers` and then requests without addresses). It will see the same dial failures once a network outgrows routing tables. Not changed here.

## 3. Regression at 64 nodes (detection intact)

`das_testnet --nodes 64 --segments 2 --strata 1` with all fixes (`n64/`), against step 3's `n64/`:

| | step 3 | step 3b |
|---|---|---|
| Custody fill; lookups (agreement with self-assigned custodians) | 253 s; 99.9% | 261 s; 99.8%, 673 ms per lookup |
| Honest, all at once: available; median | 128 / 128; 10.6 s | 128 / 128; 10.9 s; **0 failed requests** |
| One at a time: median; failed requests | 0.16 s; 0 | 0.17 s; 0 |
| Silent quarter, cold extension cache (first silent round, no reconstructor): available; median / max | 96 / 96; 25.6 / 29.7 s | 92 / 96; 25.7 / 30.0 s (see below) |
| Silent quarter, warm (second round, reconstructor as fallback): available; median | 96 / 96; 11.0 s | 96 / 96; 11.1–11.8 s |
| Withholding writer, 129 rows: available | 0 / 64 | **0 / 64** |
| Withholding writer, 2,049 groups in 129 rows: available | 0 / 64 | **0 / 64** |

The first silent round sits at the `T_s` edge. Step 3 measured a maximum of 29.7 s there. It runs with a cold extension cache: about 1,550 FFT extensions on the one-at-a-time request handlers, while 16 silent nodes make every sampler wait 2 s, then 4 s, per silent custodian. So I repeated the 64-node run, and ran the **step-3 code** (built from `HEAD` with these changes stashed) under the same load:

| first silent round (cold cache), 2 segments × 48 honest samplers | available | median time (s) | answered requests / timeouts / FFT extensions |
|---|---|---|---|
| step 3 (as published) | 96 / 96 | 25.6, 25.4 | 8,800 answered, 1,566 extensions |
| step 3b code, run 1 (`n64/`) | 92 / 96 | 25.7, 26.2 | 8,374 / 5,856 / 1,527 |
| step 3b code, run 2 (`n64-repeat/`) | 68 / 96 | 29.0, 27.5 | 8,603 / 5,977 / 1,565 |
| **step 3 code, today** (`n64-step3-code/`) | **62 / 96** | 29.1, 29.5 | 9,277 answered, 1,629 extensions |

The step-3 code does no better today than the new code. This round's result depends on machine load (all its verdicts fall at 25–30 s). The request pattern is the same in every run, so it is not a regression from this step. In all three new runs, everything else matched step 3:
- honest sampling: 128 / 128, and 64 / 64 per segment, with no false alarm;
- warm silent round: 96 / 96;
- withholding: found unavailable by **every node** (0 / 64 for rows, 0 / 64 for groups).

The cold silent round is an overload artefact of the harness, which drops cached extensions to bound memory (step 3, Result 2). It is not a scenario of this step.

## Tests

| Command | Result |
|---|---|
| `cargo test --release -p sc-das` | all pass: unit tests (2), `handover.rs` (88 s), `reconstruction.rs` (166 s), `testnet.rs` (139 s); 7 min 23 s in all |
| `cargo test --release -p subspace-networking` | all 22 pass, including the new `node::tests::closest_peers_with_addresses` (3 nodes; the lookup from node 3 finds node 2 with a non-empty address list) |
| `cargo fmt --check -p sc-das -p subspace-networking` | clean |
| `cargo clippy --release -p sc-das -p subspace-networking --all-targets` | no warnings in the two crates. The one warning (`manual_is_multiple_of` in `subspace-data-segments`, which this step does not touch) predates this step and makes `-D warnings` fail there |

No new test covers the refresh guard, the lookup budget or the cache-preserving refresh in a small network: they only matter under load, and the churn runs above are their test.

## Files

| Directory | Content |
|---|---|
| [`churn-0-before/`](./churn-0-before/) | Instrumented churn run before any fix: `summary.md`, `churn-sampling.csv` (per verdict, with `max_lookup_wait_ms`), `churn-refreshes.csv`, `churn-requests-failed.csv` (one line per failed sample request; rows from samplers that had left are omitted, and so are two constant columns, to stay under 200 KB), `churn-timeline.csv`, `churn-episodes.csv` |
| [`churn-1-no-overlap/`](./churn-1-no-overlap/), [`churn-2-keep-cache/`](./churn-2-keep-cache/) | After fixes (a)–(c), and after (d) |
| [`churn-3-final/`](./churn-3-final/) | All fixes, with lookup addresses |
| [`n128-0-probe/`](./n128-0-probe/) | 128 nodes, before the address change, with the per-request probe (only its solo round is used) |
| [`n128-1-no-addresses/`](./n128-1-no-addresses/), [`n128-2-addresses/`](./n128-2-addresses/) | 128 nodes, the same binary without and with lookup addresses |
| [`n64/`](./n64/), [`n64-repeat/`](./n64-repeat/) | 64-node regression with all fixes (two runs): `summary.md` and per-round `*-sampling.csv` |
| [`n64-step3-code/`](./n64-step3-code/) | The same 64-node run with step 3's code, for the comparison of the cold silent round |

Columns of `*-requests-failed.csv`:
- `sent_s`: seconds after the start of churn, or of the sampling round.
- `round`: the row's retry round. `attempt`: its position in the custodian order.
- `target_state`: `alive` or `departed`. `in_routing_table`: probed after the failure.
- `permit_wait_ms`: time waiting for an outgoing request permit. `elapsed_ms`: time until the outcome.

## Code changes

- `crates/sc-das/src/custody.rs`:
  - one refresh at a time;
  - a bulk-lookup budget (`background_lookups`);
  - refresh replaces cached lookups instead of emptying the cache;
  - `lookup` split from `custodians`;
  - lookup addresses kept (`addresses`);
  - `lookups_in_flight`.
- `crates/sc-das/src/sampler.rs`:
  - lookups bounded by `T_s`;
  - lookup addresses passed on sample requests;
  - request log (`RequestRecord`, `RequestOutcome`);
  - `SamplingReport::max_lookup_wait`.
- `crates/sc-das/src/node.rs`:
  - `DasConfig::background_lookups` (4) and `dial_lookup_addresses` (true);
  - request log switch;
  - lookup addresses passed on row fetches and offers.
- `crates/sc-das/src/metrics.rs`: `refreshes_skipped`.
- `crates/sc-das/examples/`: request and refresh logs in `das_step3` (churn) and `das_testnet` (every sampling round); `das_testnet --no-lookup-addresses`.
- `crates/subspace-networking/src/{node.rs, node_runner.rs, shared.rs}`: `get_closest_peers_with_addresses`; the runner passes the query's addresses along. `node/tests.rs`: new test.

## Deviations and simplifications

- The churn baseline was rerun with the instrumentation and turned out worse than step 3 (92 against 27 false alarms), with fewer churn events (18). The cause is the same; the size of the effect depends on how far refreshes fall behind, which depends on load. Both baselines are reported.
- The refresh interval (20 s), refresh size (all 256 topics) and lookup parallelism (4) are unchanged from step 3, so the fix is in how refreshes are scheduled, not in doing less work. A real node should still refresh less (topics near its own ID, or on disconnections), as step 3 suggested.
- One run per configuration at 128 nodes. The machine was shared, and run-to-run variation of CPU-bound times is large (lookups 3.9–11.5 s).
- The custody condition is unchanged. A node that just joined, or that just became a custodian, finds a segment unavailable until it has pulled its rows (one such verdict, in `churn-2-keep-cache`). This is AIP-7's rule, kept so that detection is not weakened.

## Not resolved

- **Requests to departed custodians** still happen (about 2 per verdict under this churn). They fail fast on localhost. On a real network, an unreachable host can instead cost a dial timeout, and the per-attempt timeout (2 s, doubling per round) then bounds the cost. Dropping a peer from cached custodian sets after a dial failure, or on disconnection, would avoid them.
- **`PieceProvider` in `subspace-networking`** has the same missing-address pattern. Not changed.
- **Overload at 128 nodes** (step 3's silent and handover rounds) was not rerun. The address fix removes one source of extra requests, but 128 nodes stay at this machine's CPU limit.
- The 128-node timeouts that disappeared with addresses were not isolated to one mechanism.

---

## 中文摘要

**PoC-4 第三步补充（3b）：查清并修复第三步剩下的两类误报**

- **节点流动下的误报（第三步 32 节点时为 11%）**
  - **原因**：托管刷新查找占满了请求许可。
    - 每个节点有 13 个出站请求许可，DHT 查找和抽样请求共用。一次 `get_closest_peers` 在整个查询期间都占着一个许可。
    - 测试框架每 20 秒对每个节点启动一次刷新（256 次查找，4 个并行），但一次刷新的中位时长是 75 秒，于是刷新越堆越多，一个节点上最多同时有 15 个。
    - 加了插桩的基线中，失败请求有 79% 是“等许可就超时”（`PermitTimeout`），请求根本没有发出去；每次这样超时时，节点上都有至少 13 个查找在进行。
    - 误报率随正在运行的刷新数单调上升：0–1 个时为 4/94，6 个及以上时为 43/44。
    - 向已离开节点发的请求在本机会很快失败（0.2 秒），不是原因。
  - **第二个原因**：刷新开始时先清空查找缓存，导致抽样者和拉取行时只能自己做慢查找。
  - **修复**（均在 `sc-das`）：
    - 每个节点同一时间只运行一次刷新；
    - 批量查找最多占 4 个许可（`background_lookups`）；
    - 抽样者自己的查找以 `T_s` 为限；
    - 刷新时边查边替换缓存，不先清空。
  - **结果**：0/254 误报（第三步为 27/250），抽样中位 4.3 秒、最长 10.3 秒；托管修复中位 28 秒（原 41 秒）。
- **128 节点时的快速失败**
  - **原因已证实**：`get_closest_peers` 只返回节点 ID，不在抽样者路由表里的托管者在查询结束后无地址可拨。单节点抽样时的全部失败都是拨号失败，目标都不在路由表中；而对路由表内节点的拨号没有一次失败。
  - **修复**：
    - 在 `subspace-networking` 中新增 `get_closest_peers_with_addresses`，把 Kademlia 查询已有的地址传出来；
    - `sc-das` 保存这些地址，并在抽样、拉取行和推送行时传给请求。
  - **结果**：
    - 单节点和全体同时抽样时，失败请求都降为 0；
    - 全体同时抽样的中位时间从 18.0 秒降到 13.4 秒；
    - 首个托管者即答复的行从 74% 升到 99.6%。
  - `subspace-networking` 自己的 `PieceProvider` 也有同样的问题，未改动。
- **回归检查（64 节点）**：诚实抽样 128/128 可用，没有失败请求；扣留整行、扣留分组两种情况下，64 个节点都判为不可用，检测能力未受影响。
- **未解决**：
  - 已离开的节点仍留在缓存的托管者集合中，在真实网络里可能变成拨号超时；
  - 128 节点仍处于本机 CPU 极限。
