# DAS test network, step 6: registry admission, "started" and "recovered" notices, a first-round budget (PoC-4)

Follows [step 5](../step5/README.md) and its open issues 1–4 for [AIP-7](../../../aip-7-data-availability-sampling-draft.md). Same machine (4-core cloud VM, 15 GiB), same cached segment, same in-process network (real libp2p over TCP on localhost, Kademlia), 64 nodes, β = 0.25, `mark_live` at the verdict point. The machine was shared with another agent's fork-choice simulations during every run (load average 2.2–24.9, median 9.8; [`load.txt`](./load.txt)), so CPU times are noisy and each comparison is a single pair or trio of trials.

```bash
cargo build --release -p sc-das --examples
B=target/release/examples; O=aip/aip-7-analysis/das_testnet/step6
$B/das_step5 --nodes 64 --runs RFO2,RF2 --out $O/flood              # fake reconstructors, without / with admission
$B/das_step5 --nodes 64 --runs AIO2,AI2 --out $O/inert              # a reconstructor that never starts, without / with notices
$B/das_step5 --nodes 64 --runs M2,MR2,MF2 --many 12 --out $O/budget-short                     # first trio (inconclusive)
$B/das_step5 --nodes 64 --runs M2,MR2,MF2 --many 12 --many-window 1500 --out $O/budget       # rerun
cargo test --release -p sc-das -- --test-threads=1
cargo test --release -p subspace-networking das
```

## Results in brief

| Open issue (step 5) | Change | Result |
|---|---|---|
| 1. Registry admission | Announcements are signed by the farmer key; a registry node keeps them only from keys that signed a block or vote in the previous era, only for keys it is responsible for (its cached lookup of `K_rec`), one entry per key, and does not let newcomers push out entries that are re-announced in time. Samplers re-verify every entry they are given. | 40 fake reconstructors flooding announcements (`c` = 30): without admission **0 / 48** honest nodes knew both real reconstructors, fakes absorbed **155,556** sample requests, both reconstructors computed all 30 rows (~790 core-s FK20 each), and the segment was not healed for all within 600 s (32 / 48). With admission **48 / 48** knew both, only the 2 fakes holding eligible keys were admitted (8,880 requests), registries refused 14,964 announcements, the split worked (15 + 15 rows, ~450 core-s each), and all 48 were available **561 s** after `mark_live`; honest requests after the verdict 178k → 47k. |
| 2. A reconstructor that never starts | A reconstructor tells the others it knows that it **started** on a segment (`/subspace/das-reconstruction/0.1.0`); the rendezvous split counts only reconstructors that said so. | One of two reconstructors inert (`c` = 26): without notices the active one computed its 13 rows, waited, then covered the other 13 (all available **481 s**); with notices it computed all 26 at once (**208 s**). |
| 3. Catch-up after the budget | A reconstructor that **recovered** a segment notifies the peers that asked it for rows it lacked (at most 512 per segment); each re-samples at once, outside the budget order, once per segment and reconstructor, and only for reconstructors it knows. | In `AI` 23 honest nodes acted on the notice. In the many-segment runs below 7–8 did; the effect on healing time could not be measured (see 4). |
| 4. First rounds unbudgeted | At most `first_segments` (4) first rounds at a time, oldest first; re-sampling that is neither notified nor held back past `max_defer` waits while first rounds are queued. | **Inconclusive.** 12 unrecoverable segments plus one recoverable (`c` = 25): in none of the three trials (no cap / notices only / notices and cap) were all honest nodes healed within 1,500 s, and 0, 0 and 3 of 48 were convinced at the verdict (step 5: almost none either). Reconstruction itself took 560–1,370 s on this machine. The cap held back 432 first rounds and the reconstructors finished sooner with it (560 / 786 s against 983 / 990 s and 1,367 / 1,370 s), but with one trial each on a loaded machine that is not evidence. |

## Proposed AIP-7 wording

For AIP-7 Section 5 (*Finding reconstructors*, *Several reconstructors*) and Section 3 (*Re-sampling budget*). Adopted in AIP-7 (Sections 3 and 5, Security considerations, Costs) except the first-round budget, which stays open.

> **Admission.** A reconstructor announcement carries the reconstructor's farmer public key and a signature by it over `"aip7-reconstructor-announcement" ‖ e ‖ t ‖ peer_id` (protocol `/subspace/das-reconstructors/0.2.0`). A registry node accepts it only if (1) the signature verifies, (2) the key signed a block or a vote in era `e − 1` (the set used for `n̂_e`), and (3) the node is among the `r_c` closest to `K_rec(e, t)` by its own lookup. It keeps one entry per key (the newest peer ID and addresses replace the old). When the key's list is full it refuses announcements from new keys rather than drop entries that are re-announced within their 180 s. A node receiving entries from a registry node verifies (1) and (2) itself and drops the rest. Samplers try fallback reconstructors in order of (rows served − rows refused), ties at random.
>
> **Notices.** A reconstructor that starts reconstructing a segment sends `Started` to the other reconstructors it knows for the segment's stratum; the rendezvous split of the missing rows is among itself and the reconstructors from which it received `Started` (with no notices, among all it knows, as before). When it holds all rows, it sends `Recovered` to the peers that asked it for samples of rows it did not hold (at most 512 per segment). A node receiving `Recovered` from a reconstructor it knows, for a segment it has not yet found available and is not sampling, starts a re-sampling round at once, outside the budget's order; at most once per segment and reconstructor.
>
> **First rounds.** A node runs at most 4 first sampling rounds at a time, oldest segment first. While first rounds are waiting, re-sampling rounds wait too, except rounds started by a `Recovered` notice and rounds held back for `max_defer` (120 s) or more.

## What was built

- **`subspace-networking`** (`handlers/das.rs`): `DasReconstructorAnnouncement { addresses, farmer_key, signature }` and `das_reconstructor_announcement_message`; the registry protocol is now `/subspace/das-reconstructors/0.2.0` and answers `(peer ID, announcement)`; a new protocol `/subspace/das-reconstruction/0.1.0` with `DasReconstructionNotice { data_index, event: Started | Recovered }`.
- **`sc-das` admission** (`discovery.rs`): `admissible(eligible, era, stratum, peer, announcement)`; `handle_reconstructors` refuses inadmissible announcements and keys it is not responsible for (`CustodyManager::cached_lookup` of `K_rec`), keeps one entry per farmer key and refuses new keys when full (`registry_refused`); `registry_exchange` re-verifies answers; `DiscoveryPolicy::responsibility_check`; `DasNode::set_farmer_key`, `set_eligible_farmers` (the harness gives the honest reconstructors' keys, plus `--fake-keys` of the fakes'; `None` turns admission off).
- **Notices** (`availability.rs`, `node.rs`): `send_notices`, `handle_notice`, `notify_recovered`; `reconstruction_share` filters by `started_by` when notices are on; askers recorded in `note_fallback_miss` (cap 512); `ReconstructPolicy::notices` (default on), `DasNode::set_notices`.
- **Fallback ordering** (`sampler.rs`): fallback reconstructors are shuffled and then ordered by their score (hits − misses), updated on every fallback response.
- **First-round budget** (`availability.rs`): `ResampleBudget::first_segments` (4; 0 = unbounded); counters `first_deferred`, `notices_sent`, `started_received`, `recovered_received`, `fallback_hits`, `registry_refused`.
- **Harness** (`examples/das_step5.rs`): modes `RF`/`RFO` (40 fakes announcing every 5 s, 2 of them with eligible keys, 15 placed at the head of the registry; with / without admission), `AI`/`AIO` (reconstructor 2 inert; with / without notices), `MR`/`MF` (many segments with notices, without / with the first-round cap; `M` has neither); `step6.csv` per directory; many-segment trials wait for the reconstructors to be idle for 30 s (up to 1,200 s) before the next trial.
- **Tests**: `tests/discovery.rs::signed_admission` (an unsigned writer and a node with an ineligible key both announce; neither is found; `registry_refused ≥ 4`); `tests/trigger.rs` checks that notices are sent and received; unit test `discovery::tests::signed_announcements`.

## Results

### 1. Fake reconstructors ([`flood/`](./flood/))

40 fake reconstructors (Kademlia clients that refuse every sample) announce every 5 s, 15 of them before the real ones; 2 hold eligible farmer keys. `c` = 30 captured rows.

| | `RFO2` (no admission) | `RF2` (admission) |
|---|---|---|
| honest nodes knowing both real reconstructors | 0 / 48 (fakes known: median 39) | 48 / 48 (fakes known: 2) |
| all honest available after `mark_live` | not within 600 s (32 / 48) | 561 s |
| sample requests absorbed by fakes | 155,556 | 8,880 |
| reconstructor rows computed / FK20 core-s | 30 + 30 / 792 + 782 | 15 + 15 / 450 + 458 |
| honest requests after the verdict | 177,693 | 46,982 |
| announcements refused | – | 14,964 |

Without admission the reconstructors did not see each other either (the fakes filled the 32 entries), so each computed every row.

### 2. A reconstructor that never starts ([`inert/`](./inert/))

Reconstructor 2 is registered and known but never triggers (as one whose own sampling succeeded). `c` = 26.

| | `AIO2` (no notices) | `AI2` (notices) |
|---|---|---|
| all honest available after `mark_live` | 481 s | 208 s |
| rows computed by reconstructor 1 | 13, then 13 in the cover phase | 26 at once |
| honest nodes that re-sampled on `Recovered` | – | 23 |
| FK20 core-s | 284 | 227 |

### 3. Many segments and the first-round cap ([`budget/`](./budget/); [`budget-short/`](./budget-short/) inconclusive)

12 unrecoverable segments plus one recoverable, announced 3 s apart; re-sampling budget 4 segments, 600 requests/min. `budget-short/` (600 s window) ended before any reconstruction finished, and its reconstructions ran into the next trial; the harness then gained the idle wait and the run was repeated with a 1,500 s window.

| `budget/` | `M2` (neither) | `MR2` (notices) | `MF2` (notices, cap 4) |
|---|---|---|---|
| convinced at the verdict | 0 / 48 | 0 / 48 | 3 / 48 |
| available at the end (1,505 s) | 47 / 48 | 34 / 48 | 33 / 48 |
| reconstructors done after the verdict | 983 / 990 s | 1,367 / 1,370 s | 560 / 786 s |
| FK20 core-s | 907 + 877 | 1,682 + 934 | 546 + 540 |
| first rounds held back by the cap | – | – | 432 |
| nodes acting on `Recovered` | – | 7 | 8 |
| honest requests per node and minute (median / max) | 429 / 605 | 445 / 554 | 428 / 816 |

What the trio shows: on this machine, with 12 unrecoverable segments being re-sampled, one reconstruction takes 9–23 minutes, far longer than the 3–8 minutes of single-segment runs, so the comparison is dominated by CPU contention and not by the rules under test. The first verdicts failed for nearly every node (the favoured half was convinced in every single-segment run), most likely because sample requests timed out under load; that was not confirmed. `MR2`'s reconstructor 1 computed 58 proof sets for 25 missing rows (an attempt evidently repeated work), unexplained. `M2` ended with more nodes available (47) than `MR2` (34) and `MF2` (33); with one trial each this was not traced and may be run-to-run variation.

## Tests

`cargo test --release -p sc-das -- --test-threads=1`: all pass (20 tests, including `discovery::signed_admission` and `trigger::automatic_reconstruction`, 406 s), load average 8–19. `cargo test --release -p subspace-networking das`: pass. Earlier, under load averages of 17–68, `trigger::automatic_reconstruction` failed 2 of 3 times on its honest-segment false-alarm assertion (sample requests timing out); it passed at lower load. Clippy: no warnings in `sc-das` or `subspace-networking`.

## Deviations and simplifications

- **Eligibility is given by the harness** (`set_eligible_farmers`), not read from the chain: the keys of the honest reconstructors and of `--fake-keys` fakes. The rule "signed a block or vote in era `e − 1`" needs the node (PoC-2).
- **The responsibility check uses the registry node's cached lookup** of `K_rec`; a node that has not looked the key up yet accepts the announcement (the check is skipped, not failed). The proposed wording requires the node's own lookup.
- **Notices are unauthenticated beyond the connection's peer ID**: a `Recovered` notice costs a node one re-sampling round, and only from a peer it knows as a reconstructor, once per segment.
- **The machine was shared** with the fork-choice simulations (2–8 Python processes). Every comparison is one trial per arm.
- **Logs** of the runs are not kept (several hundred kB of libp2p output); `summary.md` and the CSVs are.

## Open issues

1. **Many segments on one machine.** The first-round cap and the notices could not be judged at 12 + 1 segments: reconstruction alone takes 9–23 minutes here. It needs several machines, or a cheaper stand-in for FK20 in the harness.
2. **Why first verdicts fail under many segments** (0–3 of 48 convinced; 24 in single-segment runs). Probably timeouts; needs the failed-request counts per node, which the many-segment summary does not write.
3. **Eligibility from the chain** (block and vote signers of the previous era) and its cost: one set per era, kept by every registry node.
4. **Eligible but malicious reconstructors** (2 here) are not removed; the fallback ordering only moves them last. A cap per key on rows refused, or a report to the registry, is not designed.
5. Still not done: requester /16 filters for trigger (b), several strata, reconstructors leaving mid-reconstruction, more than 64 nodes.

## Files

| Path | Content |
|---|---|
| `flood/`, `inert/`, `budget/`, `budget-short/` | `summary.md`, `step6.csv` (one line per trial), `trials.csv`, `nodes.csv`, `discovery.csv`, `timeline.csv`, `load.csv` |
| `load.txt` | load average every 30 s during the runs |

## 中文摘要

第 6 步处理第 5 步留下的四个问题。（1）**登记准入**：重建者用农民密钥签名公告，登记节点只接受上一 era 签过区块或投票的密钥、只接受自己负责的键、每个密钥一条、满时拒绝新密钥；抽样节点重新校验。40 个假重建者刷公告时，无准入则 0/48 个诚实节点知道两个真重建者、假重建者吸走 155,556 次请求、600 秒内未全部恢复；有准入则 48/48 知道、只有 2 个持合格密钥的假重建者进入、分工正常、561 秒全部恢复。（2）**"已开始"通知**：重建者只与发过"已开始"的重建者分工。一个重建者不工作时，恢复时间由 481 秒降到 208 秒。（3）**"已恢复"通知**：重建完成后通知曾向它要行的节点，它们立即重抽；23 个节点据此重抽。（4）**首轮抽样预算**（同时最多 4 个段的首轮）：12 个不可恢复段加 1 个可恢复段的对比**没有结论**——本机上一次重建就要 9–23 分钟，CPU 争用掩盖了规则本身的差别，需多台机器重测。登记准入和两种通知已写入 AIP-7，首轮抽样预算未写入、仍待解决。
