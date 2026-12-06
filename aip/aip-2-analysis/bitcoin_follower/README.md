# Bitcoin follower and beacon gossip (`sc-bitcoin-follower`, `sc-beacon::gossip`)

PoC-3 step 2, second part ([fork design](../poc-3-fork-design.md), Sections 3, 5, 6.2, 10 and 13). Two node-side pieces:

- [`crates/sc-bitcoin-follower`](../../../crates/sc-bitcoin-follower): header sources, header-only validation and storage, the anchor service of AIP-2 Section 3, and contentious-split detection.
- [`crates/sc-beacon/src/gossip.rs`](../../../crates/sc-beacon/src/gossip.rs): re-gossip of verified drand entries between Autonomys nodes, transport-agnostic, with an in-memory network.

```bash
cargo test -p sc-bitcoin-follower -p sc-beacon
cargo run --release -p sc-bitcoin-follower --example follow_live -- 30 /tmp/btc-headers.scale
```

Live output: [`follow_live_output.txt`](./follow_live_output.txt).

## What was built

### `sc-bitcoin-follower`

| Part | Content |
|---|---|
| `HeaderSource` (backends) | `CoreRpcSource`: Bitcoin Core JSON-RPC `getblockchaininfo` (refuses while in initial block download), `getblockhash`, `getblockheader <hash> false`, `getchaintips`, basic auth; **validating**. `EsploraSource`: `/blocks/tip/hash`, `/block/{hash}/status`, `/block-height/{h}`, `/block/{hash}/header` (mempool.space, blockstream.info); header-only. `ReplaySource`: recorded headers with a movable visible tip, reorganizations, and competing tips with a status (to model `getchaintips`). Every header any source serves is re-checked; a source is trusted only for block validity, and only if it validates |
| `HeaderChain` (store) | From a checkpoint of at least 11 consecutive headers: linkage, proof of work against `sp_bitcoin_anchor::target_from_bits` and the network limit, `bits` (mainnet: retarget every 2,016 blocks with Core's 4× clamp; regtest: fixed `0x207fffff`), timestamp above the parent's MTP, at most 2 h ahead of the local clock, minimum version. Keeps every branch; best chain = the validating source's tip if it has one, else most cumulative work (`2^256/(target+1)` per header, `U256`); reports tip changes with the disconnected headers. Pruned to `keep_depth` (default 4,032) below the tip. Snapshot = SCALE encoding of a checkpoint (the 11 lowest best-chain headers) plus the other headers, re-validated on load; written to a file atomically or to aux storage under `AUX_KEY` |
| `BitcoinFollower` | Polls the sources (10 s default; catch-up 2,016 headers per poll, 8 requests in flight), finds the last common header by stepping back exponentially, fetches forward, selects the best chain, prunes, saves, and publishes `TipChange`s. Per-source counters (added, rejected, errors) |
| Anchor service | `anchor(T(r))` → `Usable(AnchorRef)`, `Unconfirmed` (wait for `k` = 3), `NotYet` (wait for Bitcoin), `WindowTooShort`, or `Halted`; `check_anchor(AnchorRef, T(r), require_confirmations)` → `Unknown`, `WrongHeight`, `NotOnBestChain` (invalid for this node, not cached), or the rule's error; `is_hold()` separates "hold the block" from "reject". Both call `sp_bitcoin_anchor::{anchor_height, check_anchor}` on the best chain's MTP window, `Δ` = 4 h |
| `is_validating()`, `authoring_allowed()` | True only with a Core backend. Authoring is refused without one unless `unsafe_header_only` (`--unsafe-bitcoin-header-only`) is set, and refused while `Halted` |
| Split policy (AIP-2 Section 3) | A branch off the best chain with **≥ 6 blocks past its fork point and ≥ 1/4 of the best chain's work since then** is a split (both thresholds are parameters). Branches come from Core's `getchaintips` (invalid, valid-headers, headers-only; marked invalid if Core says so) and from header-only sources that disagree. `Status::Split` while the current round's anchor still lies at or below the fork point (`MTP(fork) > T(r) − Δ`): authoring continues, alarm raised. `Status::Halted` once it could lie above: authoring stops and `anchor()` returns `Halted`. `set_checkpoint(height, hash)` (governance or `--bitcoin-checkpoint`) restricts the best chain to the checkpoint's line, excludes other branches from split detection, and may select a lighter branch. Also `Status::Behind` (a source has a tip the store lacks, or no source answered) and `Status::Synced` |

### Beacon gossip (`sc-beacon::gossip`)

- `GossipTransport<P>` (broadcast except a peer; report a peer) and `BeaconGossip<P>`: `on_message(from, bytes) → Verdict`, `announce(entry)` for entries the node fetched from relays, `run()` to announce every new relay entry.
- Rules: an entry is forwarded only after `BeaconClient::import` verified it (BLS, `sp-beacon`); one forward per round (dedupe set, reserved before verifying so that simultaneous copies are verified once); a different signature for a known round is invalid without a pairing; rounds more than 1 ahead of the local clock's latest emitted round, or more than 28,800 behind (24 h), are dropped unverified; per-peer token bucket (burst 32, 2 per s); invalid and malformed messages are reported to the transport and the peer is ignored after 3.
- Message: the SCALE encoding of `BeaconEntry`, 56 bytes.
- Transport: `gossip::memory::MemoryNetwork` (links, inboxes, delivery log, reports). **The `sc-network-gossip` adapter is not written**: it needs the node service (step 3), and building the `sc-network` stack was out of reach on this shared machine. It would be a `Validator` whose `validate` calls `on_message` and maps `Accepted` to process-and-keep and everything else to discard.

## Tests

`cargo test -p sc-bitcoin-follower -p sc-beacon`: 17 follower tests and 10 `sc-beacon` tests (5 existing, 5 gossip), all passing; clippy clean on both crates.

**Real mainnet headers** (`tests/mainnet_replay.rs`): the 2,067 headers 975,734–977,800 that `pallet-bitcoin-timestamps` embeds (no new download was needed), checked against the shadow-mode data `shadow/data/btc_headers_60d.json`.

| Test | Result |
|---|---|
| Sync from a checkpoint at the retarget height 975,744 | 2,056 headers in two polls (the first stops at 2,016 headers, exactly the next retarget height); every best-chain hash equals mempool.space's; every MTP equals Bitcoin Core's `mediantime` |
| Retarget at 977,760 | accepted; bits `0x17021673` → `0x1701f0a3` (the period took 13.01 days), equal to Core's rule recomputed. The same header with the old bits is `BadBits`; a changed nonce or time fails proof of work; changed bits at a non-retarget height are `BadBits`; the 2 h future limit holds |
| Anchor service vs `sp-bitcoin-anchor` and shadow mode | Bitcoin block arrivals replayed as in `anchor_replay.py` (arrival = running maximum of timestamps), the follower polled at each new block, and every 30th drand round over 310,106 rounds (10,337 rounds) compared with `anchor_height` on the shadow data at `Δ` = 4 h, `k` = 3: identical in every round, height and hash; `check_anchor` accepts every usable anchor, holds every unconfirmed one, and accepts it without the confirmation condition. 10,322 usable, 15 unconfirmed, 0 waiting for Bitcoin; depth median 20, 1st percentile 7, minimum 3 (shadow mode over 60 days: 19, 7, 1 at `k` = 1) |
| Disagreeing sources on real data | a lagging source is not a split; a source serving a header with a flipped nonce is counted (`rejected` = 1) and never followed |

**Regtest** (headers mined in the test; regtest rules; `src/tests.rs`):

| Test | Result |
|---|---|
| Header rules | bad bits, version, proof of work, `time ≤ MTP`, more than 2 h ahead, unknown parent, fork inside the checkpoint: each rejected with its error |
| Reorganization | 5 blocks above height 35 replaced by 8: one `TipChange` with fork 35, depth 5, the disconnected heights 36–40; the old branch kept; an anchor on it is `NotOnBestChain` and not a hold |
| Anchor service | usable, unconfirmed (verifier holds; archived check passes), not yet, window too short, wrong height, not lowest, does not cross, unknown hash |
| Split thresholds | 5-block branch: none; 6 blocks against 30: 1/5 of the work, none; 8 against 30: split, ratio 0.267 |
| Split → halt → checkpoint | `Split` while `T − Δ` is below the fork point's MTP (anchors still at or below the fork), `Halted` from then on (`anchor()` returns `Halted`, `authoring_allowed` refuses); a governance checkpoint on the heavier branch, or on the lighter one, ends the split, and later polls do not return to the excluded branch |
| Validating source | Core-like source with an `invalid` branch of more work: the follower stays on Core's chain, flags the branch invalid, and reports a split (ratio > 1); a header-only chain on the same headers follows the invalid branch, the AIP's reason for requiring validation |
| Behind / down / bad source | `Behind { remote: None }` before the first poll and while the source is down; `Behind { remote: Some(40) }` while catching up; a source whose header at height 15 misses its target: 4 headers (11–14) added, 1 rejected, the other source used |
| Store | file store with pruning (`keep_depth` 30): reload with no sources gives the same tip, base, headers, side branch and MTPs; then keeps following; aux-storage encoding round-trips; a corrupt snapshot is refused |
| Core RPC (mock HTTP server) | basic auth (a wrong password fails), initial block download refused, out-of-range height and unknown hash mapped to `NotFound`, `getchaintips` parsed; a follower on it syncs, prefers Core's chain, flags the invalid branch, and allows authoring |
| Esplora (mock HTTP server) | sync, `NotFound`, `Synced`; authoring refused as header-only |

**Gossip** (`sc-beacon/src/tests/gossip.rs`, the 300 recorded real quicknet rounds):

| Test | Result |
|---|---|
| One node reaches relays | 6 nodes in a ring with 2 chords; only node 0 has a relay. All 300 rounds reached every node; each node accepted each round exactly once; 3,300 messages (1.38 per round per link, against a bound of 2); no invalid, malformed or rate-limited message |
| Forged entries | an attacker linked to node 1: its valid entry is accepted and propagates (entries are self-authenticating); another round's signature (invalid after BLS), a second signature for a known round (invalid without pairing), and 3 malformed bytes are rejected; none of them was ever delivered beyond node 1; after 3 strikes the attacker is banned even with a valid entry; reports `InvalidEntry, InvalidEntry, Malformed, Banned`; honest peers never penalized |
| Round bounds | with the clock at round `R`: `R + 2` and `R + 50` dropped unverified, `R + 1` accepted; with 50 past rounds, `R − 50` accepted and `R − 51` dropped; once the clock reaches `R + 50`, that round is accepted |
| Rate limit | burst 3, 1 per s: the 4th message is dropped and reported; another peer is unaffected; after 2 s two more pass |
| Dedupe | the same entry from three peers: accepted once, forwarded to the other two only, not re-announced by the run loop |

## Live: mainnet header-only via Esplora

Run on 6 December 2026, 03:28–04:02 UTC, from one cloud machine, release build: `follow_live 30 <store>`, two Esplora sources (mempool.space, blockstream.info), polls every 30 s, 4 requests in flight per source, from a checkpoint of the embedded headers 977,750–977,760.

| | |
|---|---|
| Initial sync | 1,201 headers (977,761–978,961) in 221.8 s over 3 polls, crossing no retarget; 2 requests per header (`/block-height`, `/header`). blockstream.info answered `429 Too Many Requests` in two polls; the follower kept what it had and continued from mempool.space (962 headers from mempool.space, 247 from blockstream.info). An earlier 1-minute trial synced 1,199 headers in 98.8 s |
| Followed | 30 min: 7 new tips (978,962–978,969; 978,965 and 978,966 arrived within one poll), no reorganization, no branch, no split, no header rejected by validation. Both sources ended on the same tip |
| Detection delay | four new tips were seen 11–43 s after their header's timestamp, bounded by the 30 s poll; three miners' timestamps were ahead of the local clock (by 2, 36 and 338 s), which the 2 h rule allows, so the timestamp is not a measure of arrival |
| Status | `Synced` throughout; `is_validating` false, so `authoring_allowed` = `HeaderOnly`, as AIP-2 requires without `--unsafe-bitcoin-header-only` |
| Anchor of the current round (`Δ` = 4 h, `k` = 3) | 978,947 → 978,949 during the run, depth 15–21 blocks (AIP-2: typically 19, 1st percentile 7); `MTP(anchor) − (T(r) − Δ)` between 42 s and 1,371 s |
| Store | 1,220 headers, 97,648 bytes (80 bytes per header) |
| Request failures | 3 at blockstream.info (rate limit), 2 at mempool.space (one transport error on a header request); none affected the result |

One machine, 34 minutes, an ordinary period: no reorganization happened, so live reorganization and split handling are covered only by the regtest tests.

## Simplifications and what is not done

- **No Bitcoin Core here.** The Core backend is tested against a mock JSON-RPC server only (the responses follow Core's documented formats; Core's real error codes `-5`, `-8`, `-28` are mapped). It has not run against `bitcoind`, so the regtest scenarios of fork design Section 9.3 (`invalidateblock`, two disconnected nodes) remain for a machine with Core.
- **No ZMQ.** New tips are found by polling (10 s default; the live run used 30 s). `getblockheader` verbose (Core's `mediantime` cross-check) is not used; the MTP agreement is tested against mempool.space's `mediantime` instead.
- **No Bitcoin P2P header sync.** The header-only backend is Esplora over HTTPS, which trusts the API for availability (not for validity: headers are checked). The fork design's P2P `getheaders` backend and the runtime-relay backend are not written.
- **Testnet rules** (20-minute minimum-difficulty blocks, testnet4) are not implemented; mainnet and regtest are.
- **Split detection is per node and per poll**, on the branches the node has seen. It sees branches only through `getchaintips` (Core) or through header-only sources that disagree; it does not ask Autonomys peers. A disagreement 3–5 blocks deep is below AIP-2's 6-block threshold and is not reported as a split (it shows as a branch in `chain_tips()`).
- **Validating source as the authority.** With a Core backend, the best chain is Core's active tip (if its headers pass), not the follower's own most-work choice; branches Core reports as `valid-headers`/`headers-only` are split candidates but not marked invalid.
- **Store.** The snapshot is the whole store (80 bytes per header plus a few bytes, about 320 KB at the default 4,032 headers), rewritten after each poll that changed it; branches that fork inside the snapshot's 11-header checkpoint are dropped on reload. The anchor-checkpoint table for stale anchors of archived blocks (fork design Section 7) and pinning of anchors used by unarchived blocks are not implemented; pruning keeps two retarget periods, far more than the ~100 headers anchors need.
- **Reorganization handling in Autonomys** (fork design Section 6.3: re-checking unarchived blocks' anchors on a `TipChange`) is step 5; the follower only reports the change.
- **Gossip** has no `sc-network-gossip` adapter (above); bounds use the local clock, so a node whose clock is more than 3 s slow drops the newest round from gossip until its clock catches up (it still gets it from relays).

## 中文摘要

本目录记录 PoC-3 第 2 步第二部分：节点侧的比特币跟随器 `sc-bitcoin-follower` 与信标八卦层 `sc-beacon::gossip`。

- **跟随器**：三种区块头来源——Bitcoin Core JSON-RPC（全验证；此处无 bitcoind，只用模拟 HTTP 服务器测试）、Esplora REST（mempool.space / blockstream.info，仅区块头）、录制回放。所有区块头都在本地重新检查：工作量证明、链接、主网每 2016 块难度调整（4 倍钳制）、regtest 固定难度、时间戳大于 MTP、不超前 2 小时。保存所有分支，按累计工作量（或 Core 的活动链）选最佳链并报告重组；存储可剪枝、快照到文件或 aux 存储。
- **锚点服务**：`anchor(T(r))` 与 `check_anchor` 直接调用 `sp-bitcoin-anchor`（Δ = 4 h，k = 3）。在 2,067 个真实主网区块头上逐块回放，10,337 个 drand 轮次的锚点与 `sp-bitcoin-anchor` 在影子数据上的结果逐一相同（高度与哈希），并跨过 977,760 的难度调整。
- **分裂策略**（AIP-2 第 3 节）：分叉点之后 ≥ 6 块且工作量 ≥ 最佳链 1/4 的分支即为分裂；锚点仍在分叉点之下时为 `Split`（告警、继续出块），之后为 `Halted`（停止出块），直到治理检查点选定分支。无验证节点时默认拒绝出块，除非 `--unsafe-bitcoin-header-only`。
- **八卦层**：只转发通过 BLS 验证的条目、每轮只转发一次、丢弃超前或过旧的轮次、每个对等节点限速、无效条目计入对等节点并在 3 次后封禁。内存网络测试中，6 个节点只有 1 个能访问 drand 中继，其余节点经八卦收到全部 300 轮；伪造条目从未传播。`sc-network-gossip` 适配器尚未编写（属于第 3 步）。
- **实时运行**：2026 年 12 月 6 日通过两个 Esplora 接口仅跟随主网区块头 30 分钟：初始同步 1,201 个区块头用时 222 秒（blockstream.info 限流时自动改用 mempool.space），随后看到 7 个新区块、无重组、无分裂；当前轮次的锚点深度 15–21 块，与 AIP-2 的典型值 19 一致。仅区块头模式下 `authoring_allowed` 按规定拒绝出块。
