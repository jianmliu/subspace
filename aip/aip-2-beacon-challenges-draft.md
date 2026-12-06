# AIP-2: Replace Proof of Time with Beacon Challenges, Bitcoin Anchoring, and Bitcoin Timestamps

| | |
|---|---|
| **AIP** | 2 (draft number) |
| **Title** | Replace Proof of Time with beacon challenges, Bitcoin anchoring, and Bitcoin timestamps |
| **Author** | Jianming Liu |
| **Status** | Draft |
| **Category** | Consensus |
| **Requires** | none (AIP-1 is independent) |
| **Created** | 2026-12-05 |
| **Analysis and data** | [jianmliu/subspace/tree/main/aip/aip-2-analysis](https://github.com/jianmliu/subspace/tree/main/aip/aip-2-analysis): [`drand_sp1`](https://github.com/jianmliu/subspace/tree/main/aip/aip-2-analysis/drand_sp1), [`btc_anchor`](https://github.com/jianmliu/subspace/tree/main/aip/aip-2-analysis/btc_anchor), [`plotting`](https://github.com/jianmliu/subspace/tree/main/aip/aip-2-analysis/plotting), [`pot_speed`](https://github.com/jianmliu/subspace/tree/main/aip/aip-2-analysis/pot_speed), [`fork_weight`](https://github.com/jianmliu/subspace/tree/main/aip/aip-2-analysis/fork_weight), [`vdf_sp1`](https://github.com/jianmliu/subspace/tree/main/aip/aip-2-analysis/vdf_sp1), [`shadow`](https://github.com/jianmliu/subspace/tree/main/aip/aip-2-analysis/shadow) (real-data shadow mode) |

## Abstract

Replace the AES-based Proof of Time (PoT) with three mechanisms:

1. **Beacon challenges.** Each slot's global challenge is derived from the drand quicknet beacon, a public, unpredictable, unbiasable BLS threshold signature published every 3 seconds.
2. **Bitcoin anchoring.** The challenge also mixes in a Bitcoin block hash, chosen by a deterministic rule from Bitcoin's median time past. If the beacon's signers collude, they learn challenges at most about four hours ahead.
3. **Bitcoin timestamps.** A hash of each era is committed to Bitcoin. Fresh nodes, light clients, and SNARK verifiers can then reject histories that were not built in real time.

Slots follow wall-clock time. Timekeepers, PoT checkpoints, PoT gossip and entropy injection are removed. Plots, PoAS audits, solution ranges and rewards are unchanged.

Consensus then trusts the drand threshold (honesty and liveness) and Bitcoin. No stake is involved.

## Motivation

PoT in Subspace does three jobs:
- it supplies challenges that cannot be ground;
- it acts as a clock, so a private fork costs real time;
- it makes every fork pay in sequential time, which forces an attacker to hold storage.

The AES design does these jobs at a high cost:

- **Verification means re-execution.** Each slot runs about 206.6 million AES iterations. Every node re-executes 8 checkpoints in parallel, so verification costs as much CPU as proving. Light clients cannot verify it, and SNARKs cannot verify it at any practical cost: proving an era of AES PoT inside a zkVM is about `2.2 × 10^15` cycles.
- **Security rests on hardware parity.** It assumes nobody's AES hardware is meaningfully faster than the honest timekeepers'. Fork weight in Subspace is nearly a block count, and difficulty eases on a slow fork. Without the 100-block archiving guard, any speed advantage would eventually let a minority fork overtake. Under a simplified model, a quarter of the space with a 10% faster PoT does so in about 68 hours.
- **Operational complexity.** Timekeepers, PoT gossip, entropy injection intervals and delays, `PotParametersChange`, and reorg handling (still being fixed recently, `autonomys/subspace` PR #4017).

**The alternative without outside trust is costly.** A verifiable class-group VDF, as in Chia, would need discriminants of about 3,200–4,096 bits for long-lived security. It would also need ASIC timekeepers, and about `3.0 × 10^11` prover gas per era (extrapolated). The beacon design below needs none of that: an era of real drand beacons verifies in SP1 for `9.8 × 10^8` prover gas (measured).

## Specification

### 1. Beacon

- **Source:** drand quicknet.
  - Chain hash: `52db9ba70e0cc0f6eaf7803dd07447a1f5477735fd3f661792ba94600c84e971`.
  - Scheme: `bls-unchained-g1-rfc9380`.
  - Period: 3 s. Genesis time: 1692803367.
  - The group public key is fixed in the chain spec, as an entry of a **beacon schedule** keyed by slot (below, *Outages and beacon changes*).
  - The League of Entropy has run its mainnet beacons since July 2020 with no recorded halt of beacon production, quicknet included since its launch in August 2023. Every mainnet incident was at the relay level, where fetching a round by number from another relay still worked ([`aip-2-analysis/drand_outages.md`](./aip-2-analysis/drand_outages.md)).
- **Round time:** drand emits round `r` at `1692803367 + 3 · (r − 1)` (round 1 at genesis). Below, `T(r) = 1692803367 + 3 · r` denotes the start of the first slot that uses round `r` (Section 2), three seconds after its emission.
- **Validity of an entry:** `e(σ_r, g2) = e(H(SHA-256(r as 8 bytes big-endian)), pk)`, with `H` the RFC 9380 hash to G1 (DST `BLS_SIG_BLS12381G1_XMD:SHA-256_SSWU_RO_NUL_`).
- **Distribution:** nodes fetch entries **by round number** from at least five relays and re-gossip them on an Autonomys topic. An entry is self-authenticating. Nodes do not rely on the `latest` endpoint, which has served stale rounds. Asked by round number on four public relays, every one of 600 rounds was verified by the node client within 0.55 s of emission (median at most 0.33 s), leaving at least 2.45 s before the first slot that uses it ([`aip-2-analysis/beacon_client`](./aip-2-analysis/beacon_client/)).
  - **Gossip rules.** A node forwards an entry only after it verifies, and only the first entry for each round. It drops rounds too far ahead of or behind its clock, rate-limits each peer, and bans a peer after 3 invalid entries. In a 6-node test network where one node could reach drand, every node received all 300 rounds, and forged or conflicting entries went no further than the first node ([PoC-3 step 2](./aip-2-analysis/poc-3-fork-design.md#12-step-1-results-library-crates)).
- **Outages and beacon changes.**
  - drand never skips a round. After a halt it signs the missed rounds in order, one about every 2 s for quicknet, until it is current. A late round is indistinguishable from an on-time one, so no rule may depend on when a round was received.
  - **During an outage the chain halts.** No block can be built without the slot's round. This is Filecoin's behaviour.
  - **Catch-up authoring.** When rounds resume, producers author, in order, every past slot whose round has arrived and which is above the best block's slot. The chain therefore resumes as soon as drand does, advancing about 1.5 slots per second until it is current. Without it, nothing could be authored until drand's catch-up reaches the present, about three times the outage, and the empty slots would push the next era's solution range to its 4× limit.
  - **Beacon schedule.** The client and the chain spec hold a schedule of beacon parameters keyed by activation slot, as Lotus does for Filecoin; old entries stay so that history still verifies, and the runtime's verification host function uses the same schedule. Planned changes, such as a drand network's retirement, are announced at least 14 days ahead and ship as a runtime upgrade with a client release.
  - **Emergency change.** A halted chain cannot run on-chain governance, so an emergency change ships as a client release with a future activation slot. Trigger: no new round for 24 hours with no credible recovery date from the League of Entropy, or a key compromise or retirement. The parameters of drand's `default` network ship in the client, inactive.
  - **No automatic fallback.** No trigger is both deterministic for syncing nodes and outside producers' control, the League's other networks share operators and software with quicknet, and chain-internal entropy reopens grinding.

### 2. Slots

- **Wall-clock slots, anchored at activation:** slot `s ≥ s_fork` starts at `t(s) = t_fork + (s − s_fork)` seconds, where `s_fork` is the last proof-of-time slot plus one and `t_fork` is its activation time. The slot duration stays 1 s.
  - **Activation parameters.** A runtime upgrade fixes, well in advance, the last proof-of-time block `N` and `t_fork`, a multiple of 3 s after drand genesis at which block `N` is expected about 10 minutes earlier. Then `s_fork = slot(N) + 1`, read from block `N` itself, so every branch derives its own `s_fork` from its chain.
    - Block `N + 1` must carry the new pre-digest (Section 5) and a slot `≥ s_fork`; blocks up to `N` must carry the old one.
    - If block `N` arrives before `t_fork`, the chain pauses until `t_fork`: a planned pause of about 10 minutes. If it arrives after `t_fork`, the first new block uses the current wall-clock slot, and slot numbers skip forward by the delay.
  - Slot numbers stay continuous. Counting from `chain_genesis_time` instead would make them jump by about 1.11 million at activation (12.9 days' worth): mainnet PoT slots have averaged 1.017 s since block 1 ([`aip-2-analysis/shadow`](./aip-2-analysis/shadow/)).
  - Wall-clock slots run about 1.6% faster than today's PoT slots (1.016 s recently). The per-era solution-range adjustment absorbs the change in block rate.
- **Mapping to rounds:** slot `s` uses round `r(s) = ⌊(t(s) − 1692803367) / 3⌋`. Three consecutive slots share a round and differ by slot number in the challenge. A round is therefore at least 3 s old when its first slot starts. Measured over an hour on four public relays, every round was available at least 1.69 s before then, with no missing rounds and no relay disagreement ([`aip-2-analysis/shadow`](./aip-2-analysis/shadow/)); asked by round number rather than through the `latest` endpoint, at least 2.45 s before ([`aip-2-analysis/beacon_client`](./aip-2-analysis/beacon_client/)).
- **Future blocks:** a node holds a block whose slot starts more than `MAX_DRIFT` (2 s) after its local clock until it no longer does, and drops it if it would still be early after 30 s. This is the BABE convention, and it requires loosely synchronized clocks (NTP). Today's node has no wall-clock future-block check at all; the slot clock and this check are new.
- **Unchanged:** `SLOT_PROBABILITY` (1/6), era length (2,016 blocks), and the solution range adjustment. Slot counts are now wall-clock slots.

### 3. Bitcoin anchor

Nodes follow **the most-work Bitcoin chain that is valid under Bitcoin Core's consensus rules**.
- **Block producers and full nodes** follow Bitcoin through a fully validating Bitcoin node, their own or one they trust; a pruned node suffices (about 10 GB).
  - Consensus cannot observe how a producer learns Bitcoin's state, so this is a client rule, not a consensus rule. The client refuses to author with a follower that does not validate, unless its operator explicitly opts out. A remote Bitcoin Core node is allowed; its operator is then trusted.
  - A producer that opts out and follows an invalid most-work branch builds blocks that validating nodes reject. That harms the producer, not the network, while most block production validates.
- **Light clients and verifiers** may follow headers only (about 4 MB a year), from their own header sync or from an on-chain relay, selecting the chain with the most cumulative work. They then accept the risk below.
- **Why validity, not just work.** Every Bitcoin fork deeper than two blocks since 2012 came from a disagreement over consensus rules, not from block races: BIP50 in 2013 (about 24 blocks), validation-less mining after BIP66 in 2015 (6 and 3), the Bitcoin Cash split in 2017, and an 8-block minority chain in August 2026 ([`aip-2-analysis/shadow/btc_reorg_rates.md`](./aip-2-analysis/shadow/btc_reorg_rates.md)). A header-only follower cannot tell such a chain from a valid one, and no value of `k` protects against it.
- **Contentious consensus splits: detect, halt authoring, and let governance choose.**
  - "Valid" means valid under the Bitcoin Core versions that the Autonomys release states it supports.
  - Nodes watch Bitcoin's competing chain tips. A split is declared when a branch the node considers invalid or has not validated is at least 6 blocks past the fork point, with at least 1/4 of the valid branch's work since then (client parameters).
  - A split reaches anchors only about `Δ` after it starts, since until then anchors lie below the fork point. Nodes keep following their own valid branch, raise an alarm, and stop authoring once the split could reach anchors.
  - Governance chooses a branch by recording a Bitcoin checkpoint (height and hash) in the runtime; followers then follow the most-work valid chain through it. Operators can set the same checkpoint on the command line in an emergency.
  - No automatic choice: nodes running different Bitcoin Core versions would disagree, splitting Autonomys along Bitcoin's line. A pause keeps one chain, as for a drand outage. Uncontentious soft forks need nothing, since old and new versions follow the same chain.
- **Follower, as built** (`sc-bitcoin-follower`, [`aip-2-analysis/bitcoin_follower`](./aip-2-analysis/bitcoin_follower/)).
  - Every header a source serves is re-checked locally: linkage, proof of work, retargeting with the 4× clamp, a timestamp above MTP and at most 2 h ahead. Competing branches are kept, so splits and reorganizations are visible.
  - Sources: Bitcoin Core's RPC (the only one that validates blocks), an Esplora server, and recorded headers for tests. Without Core the client refuses to author unless `--unsafe-bitcoin-header-only` is set; `--bitcoin-checkpoint` sets the emergency checkpoint.
  - On 2,067 real mainnet headers every hash and MTP matched Bitcoin Core, and a difficulty retarget was recomputed correctly. Over 10,337 drand rounds every anchor matched the reference rule.
  - Followed live on mainnet for 30 minutes through Esplora: new tips were seen 11–43 s after their timestamp (a 30 s poll), the current round's anchor was 15–21 blocks deep, and there was no reorganization, split or rejected header. A new tip therefore arrives minutes before any anchor could need it.

```text
MTP(h)    = median of the timestamps of Bitcoin blocks h−10 .. h
anchor(r) = the lowest height h with MTP(h) > T(r) − Δ                    (Δ = 4 h)
usable(r) once the node's best Bitcoin chain has k blocks at or above anchor(r)   (k = 3)
```

- **Confirmation depth `k`.** A slot uses `anchor(r)` only once the anchor has `k` confirmations, so that a shallow Bitcoin reorganization cannot change challenges after blocks were built on them. The rule that selects `anchor(r)` is unchanged; only its use waits.
  - On 60 days of real Bitcoin headers (1.72 million rounds), the anchor was 1–2 blocks deep in 2.6 × 10^-4 of rounds and at most 5 deep in 2.4 × 10^-3. Both cases came from two long Bitcoin block gaps.
  - With `k` = 3, about 2.6 × 10^-4 of rounds wait, about 22 seconds of slots a day on average.
  - The alternative, `Δ` = 6 h, had a minimum depth of 10 but lets colluding beacon operators see challenges up to 5.9 h ahead.
  - **Why `k` = 3, from Bitcoin's reorganization history** ([`aip-2-analysis/shadow/btc_reorg_rates.md`](./aip-2-analysis/shadow/btc_reorg_rates.md)).
    - Since 2020, stale blocks occur about 1.4 times per 1,000 blocks: about 70 depth-1 reorganizations a year.
    - There were four depth-2 reorganizations, in 2020, 2023 (two), and March 2026: about 1.1 × 10^-5 per block, one every two years.
    - Since 2012, no reorganization of depth 3 or more has come from ordinary block races.
    - An anchor used at `k` confirmations is therefore replaced with probability about 1.3 × 10^-3 at `k` = 1 and 1.1 × 10^-5 at `k` = 2 (both measured), and about 10^-7 at `k` = 3 (extrapolated; the data alone bound it below 5 × 10^-6).
    - `k` = 2 would meet a replacement every two years. `k` = 4 or more buys little against races and nothing against consensus splits.
- **When an anchor is replaced anyway.** If the node's valid most-work Bitcoin chain no longer contains `anchor(r)` for a round already used:
  - **Unarchived Autonomys blocks** (within the 100-block archiving depth) that used it become invalid for the node. It reorganizes back to the last block before the first affected slot and rebuilds with the new anchor.
  - **Archived Autonomys blocks are kept.** The anchor's role is unpredictability, not Bitcoin finality. The replaced Bitcoin block carried real proof of work and could not be foreseen when it was used, so the archived challenges stay unpredictable after the fact. Autonomys already refuses forks deeper than its archiving depth, so the anchor of an archived block is final for Autonomys.
  - **The checkpoint is the anchor in the archived header.** The pre-digest carries the anchor's hash (Section 5), so archiving a block archives its anchor; nothing else is stored.
  - A syncing node checks an archived block's anchor against its Bitcoin chain without the confirmation condition. If Bitcoin has since replaced the anchor, the node accepts a **stale-anchor proof** from a peer: the Bitcoin headers from a common ancestor on its chain to the anchor, with valid proof of work and the anchor rule holding on that branch. Until it has the proof, it holds the block rather than rejecting it.

Properties:

- **Deterministic and unsteerable.**
  - The rule uses only Bitcoin header data and `r`, so no Autonomys producer can steer it.
  - Bitcoin's MTP never decreases. So once a crossing block exists, later blocks cannot change the answer.
  - The alternative "highest h with MTP(h) ≤ T − Δ" is rejected: blocks mined after `r` change it in 0.76% of rounds at `Δ` = 2 h (simulated).
  - An automatic Bitcoin-outage fallback to `⊥` (such as "if `timestamp(anchor(r)) > T(r) + W` or no such block exists") is also rejected: Bitcoin consensus permits a block mined after `T(r) + W` to carry any timestamp above `MTP(parent)`, including `≤ T(r) + W`, so live nodes and later syncing nodes could derive different challenges; and letting producers elect `⊥` directly would let colluding beacon signers omit anchors on a private fork.
- **Behaviour at `Δ` = 4 h**, replayed on 60 days of real Bitcoin headers ([`aip-2-analysis/shadow`](./aip-2-analysis/shadow/)), which confirms the earlier Poisson simulation:
  - Colluding beacon operators see challenges at most 3.92 h ahead (median 3.07 h; simulated 3.95 h and 3.05 h).
  - The anchor is typically 19 blocks deep when used (1st percentile: 7 blocks; simulated 18 and 7).
  - No round had to wait for its anchor to exist (analytic rate `3.1 × 10^-6`). At `Δ` = 2 h, 2.7% of rounds would have waited, up to 108 minutes. When a round must wait, block production and validation wait for the crossing Bitcoin header, as they do for a delayed drand entry.
  - MTP never decreased over the 8,745 blocks, although 290 block timestamps were out of order.

### 4. Global challenge

```text
global_challenge(s) = blake3("autonomys-beacon-challenge-v1" ‖ σ_{r(s)} ‖ bitcoin_block_hash(anchor(r(s))) ‖ s)
```

This replaces the PoT-derived global challenge. Everything downstream is unchanged: the sector slot challenge (sector ID XOR global challenge), the s-bucket audit, the solution, and its verification.

### 5. Blocks and fork weight

- **Header contents:** a new pre-digest version carries the drand round `r(s)` and its signature `σ` (48 bytes), and the Bitcoin anchor's height `anchor(r(s))` and hash (32 bytes). The hash lets nodes detect disagreement on the anchor at once, and makes the archived header the anchor checkpoint (Section 3). Blocks before activation keep the old version and are verified as today. The PoT fields `proof_of_time` and `future_proof_of_time`, the PoT justifications, and `PotParametersChange` are removed.
- **Validity:**
  - the beacon entry is valid;
  - the anchor is the one given by Section 3, for the node's Bitcoin header chain;
  - the solution is valid for `global_challenge(s)`;
  - all existing checks still apply.
- **When an input is missing:** a node that lacks the beacon entry or the Bitcoin headers delays validation in a bounded holding queue keyed by slot. It does not reject the block.
- **Votes and domain bundles:** votes and domain bundle election proofs carry the beacon entry and anchor in place of the PoT outputs, and their challenges use the formula of Section 4. The runtime checks the beacon signature through a host function (BLS is too slow in Wasm) and the anchor against the anchors of recent blocks. Bundle slots use a fixed lookahead from the parent's slot equal to today's `BLOCK_AUTHORING_DELAY` (4), so bundle timing does not change.
- **Fork weight:** each block adds weight proportional to implied space, replacing `SolutionRange::MAX − solution_range` (nearly a block count):

  ```text
  weight(block) = (2^96 − 1) / max(solution_range, 1)        // u128 integer division
  ```

  - **Why space-proportional.** Without PoT, a small real-time fork eases its `solution_range` by up to `4×` per era until its block rate matches the honest chain, and it can still post valid Bitcoin timestamps. Block-count weight would then fail to distinguish it for fresh nodes and light clients.
  - **Why `2^96 − 1` and not `u128::MAX`.** The cumulative weight stays a `u128` (`BlockForkWeight`, summed with `saturating_add`). An earlier draft used `u128::MAX / solution_range`. That puts 2^105 into every block at 100× today's space, or at the 2025 peak of 562.5 PiB, and the sum saturates after about 1.7–1.9 years. Every chain then has the same weight, and fork choice stops working. With `2^96 − 1`:
    - a block adds at most 2^96, so the sum needs at least 2^32 blocks (817 years) to saturate even at `solution_range = 1`, and about 7 × 10^9 years at 100× today's space;
    - the relative rounding error is below `solution_range / 2^96 ≤ 2^−32`, so a fork with a `4×` wider `solution_range` adds 1/4 of the weight per block, to within that error;
    - `max(solution_range, 1)` removes the division by zero, and a block at `solution_range = SolutionRange::MAX` (the test runtime) still adds weight 2^32, so the test-only special case in `calculate_block_fork_weight` is no longer needed.
  - **Across activation.** Blocks before the activation slot keep today's weight and blocks after it use the new one. Every branch counts the same block heights the same way, so branches that diverge before activation are still compared consistently. The weight carried over from before the fork, about 2^87.4 at today's height, does not affect the bounds above.
  - Figures: [`aip-2-analysis/fork_weight`](./aip-2-analysis/fork_weight/).
- **Verification cost:** one BLS signature check per block, 0.72 ms natively (measured).

### 6. Bitcoin timestamps

- **Commitment:** once per era, the hash of the era's last block at confirmation depth 100 (the archiving point) is committed to Bitcoin.
  - Format: an `OP_RETURN` output of 72 bytes: magic `AIP2`, genesis hash prefix (4 bytes), block number (8 bytes, little-endian), block hash (32 bytes), and the hash of the latest archived segment header at that block (24-byte prefix).
- **Relayers:** anyone may post. A relayer then submits an unsigned extrinsic with the transaction and its Merkle proof. The runtime records the timestamp and pays a fixed reward from the treasury: one per era, to the first valid proof.
  - **Header relay.** The runtime keeps a header-only Bitcoin chain from a checkpoint fixed at activation, extended by anyone with headers that pass proof-of-work, retargeting and MTP checks, as Babylon's Bitcoin light client does. The proof's block must be on it with 6 confirmations. This relay serves timestamps only; nodes check anchors against their own follower.
  - **Reward recipient.** The reward goes to a key named in the Bitcoin transaction itself (a dust output to a Taproot key encoding the reward account), not to whoever submits the proof, so a proof cannot be front-run.
- **Timeliness:** era `e` is *timely* if its commitment appears in a Bitcoin block `b` with `MTP(b) ≤ T(end of era e) + S`. `S` is 6 h. On 60 days of real headers, a commitment posted 10 minutes after each era's end had at least 24 Bitcoin blocks to be included in (median 40) before missing the deadline. With `S` = 3 h it would have had at least 10 ([`aip-2-analysis/shadow`](./aip-2-analysis/shadow/)).
  - **Fees** ([`aip-2-analysis/timestamp_fees`](./aip-2-analysis/timestamp_fees/)). The commitment transaction is 237 vB with a Taproot input, or 194 vB with the reward paid to its change output's key rather than a separate dust output, which saves 330 sats as well. Every era was priced on real per-block fees for December 2017, April–May 2021, May 2023, April 2024 and the last 60 days, with a relayer that starts low and raises its bid by replace-by-fee after each Bitcoin block:
    - In normal times a commitment costs about 570 sats (about 0.015 BTC a year at 7 a day), and `S` hardly matters.
    - In fee spikes, using the slack saves 29–55% against paying for the next block, and 13–26% against `S` = 3 h. The dearest single commitment was about 340,000 sats (April 2024).
    - With no fee cap, no era missed its deadline at `S` = 6 h in any period; at 3 h, 3 of 1,046 windows missed in May 2023.
    - **A relayer's fee cap matters more than `S`.** At a cap of 200 sat/vB, 281 of 1,566 eras would have missed at 6 h in December 2017, because fees stayed above 200 sat/vB for up to 20 hours. At 1,000 sat/vB, at most 2 missed. Relayer software must therefore be willing to pay up to about 1,500 sat/vB, and an operator-run backstop relayer posts whenever no commitment has landed by `T + S/2`.
- **Reward:** a fixed reward of about 20,000 sats-equivalent per era, paid in AI3 at a rate governance sets: about 0.5 BTC a year from the treasury. It is more than four times the dearest commitment of the last 60 days, covers 81–86% of eras in the 2021, 2023 and 2024 spikes and exceeds their mean cost; only a December 2017–like period loses money on average, about 0.14 BTC over 8 weeks. The reward goes to a key named in the Bitcoin transaction (the change output's key), so the proof submission cannot be front-run.
- **Use:**
  - Fresh nodes and light clients accept a history only if every era since their trusted checkpoint is timely. Among such histories, they select the heaviest chain by `1 / solution_range` fork weight (Section 5).
  - Verifiers that prove statements about history apply the same check. One example is witness-encryption conditions, which motivate this AIP.
  - Synced nodes are unaffected within the 100-block archiving window.
  - **An untimely honest era.** No fee level defeats censorship by a majority of Bitcoin miners, and a drand outage longer than about 6 h (with catch-up authoring) leaves the era it straddles untimely. The release that follows such an event moves fresh nodes' trusted checkpoint past that era, by the same client-release route as an emergency beacon change. There is no automatic exemption, which a forger could exploit.
- **Effect:** a history built after the fact cannot be timely. So a forger must build its fork in real time, and must therefore hold its storage while each challenge is published.

### 7. Removed

- Timekeepers and their hardware requirement.
- PoT proving, checkpoints, gossip, and the verifier cache (`subspace-proof-of-time`, `sc-proof-of-time`). PoT **verification** stays for pre-fork history: syncing nodes still verify about 10.7 million pre-fork blocks. It is removed once a post-fork checkpoint lets fresh nodes skip it.
- Entropy injection: `POT_ENTROPY_INJECTION_INTERVAL`, `…_LOOKBACK_DEPTH`, `…_DELAY`.
- `BLOCK_AUTHORING_DELAY` as a PoT pipelining parameter. A producer may author for slot `s` once it has `σ_{r(s)}`, the anchor, and a solution. The value survives only as the bundle lookahead (Section 5).

### 8. Parameters

| Parameter | Value | Note |
|---|---|---|
| Beacon | drand quicknet | chain hash and public key in a slot-keyed beacon schedule in the chain spec; planned changes by runtime upgrade, emergency changes by client release (Section 1) |
| Slot duration | 1 s | three slots per beacon round |
| `MAX_DRIFT` | 2 s | future-block tolerance |
| `Δ` | 4 h | anchor lag; bounds colluding lookahead (3.92 h on real headers) |
| `k` | 3 Bitcoin blocks | anchor confirmations before use; about 2.6 × 10^-4 of rounds wait; no race reorganization of depth ≥ 3 since 2012 |
| `S` | 6 h | timestamp timeliness slack; at least 24 inclusion chances per era on real headers; no missed era in five fee periods without a fee cap |
| Timestamp period | one era (2,016 blocks) | about 7 Bitcoin transactions a day |
| Relayer reward | about 20,000 sats-equivalent per era, in AI3 | about 0.5 BTC a year; relayer fee ceiling about 1,500 sat/vB |
| Fork weight | `(2^96 − 1) / max(solution_range, 1)` in `u128` | proportional to implied space; at least 2^32 blocks before the `u128` sum can saturate |

## Rationale

- **Why a beacon.**
  - Challenges become identical on every fork, so grinding over forks gains nothing. This also removes the amplification Chia attributes to many parallel timelords.
  - Filecoin's Expected Consensus, a storage-based consensus without a VDF, has used drand in production: its election tickets are VRF outputs over drand beacons.
- **Why a Bitcoin anchor.** A colluding threshold cannot bias BLS outputs, but it can sign all future rounds at once.
  - Unlimited foreknowledge would allow **plot once, keep winners**: plot a large space, keep only the few hundred bytes of each future winning solution, and discard the rest. Storage would then be replaced by one-time plotting compute.
  - The anchor bounds that foreknowledge to about four hours.
  - Chain-internal entropy would bound it too, but it reopens grinding for anyone who builds the fork's blocks. Bitcoin hashes are fixed for everyone, and producing alternatives costs Bitcoin proof of work.
- **Why Bitcoin timestamps.** Beacon challenges of past slots are public. Without timestamps, a forger of history needs no collusion at all: plot the space once, audit each sector against every past challenge, and discard it.
  - At the network's current size, about 6.4 PiB by the solution range read on 2026-12-05 (a single reading; space varied between 5 and 7 PiB in December 2026), half of it plots in about 4,800–10,000 high-end GPU-hours, against about 3,600 TB of disks to hold it.
  - Timestamps force forks to be built in real time. That restores the storage requirement, as PoT did, without a VDF.
  - This is the device Babylon uses to protect proof-of-stake chains against long-range attacks. Here it is applied without a signing quorum, as a timeliness check.
- **Why no stake.**
  - Staking beacon operators cannot deter private collusion, which is undetectable.
  - pBTC as stake is circular.
  - Native BTC staking would move security to a staking committee, and would deter little for verifiers that use forged signatures privately.
  - This AIP therefore trusts only the drand threshold and Bitcoin. AIP-1's stake remains a reward-weighting matter.
- **Why wall-clock slots.** They are the simplest deterministic mapping from slots to beacon rounds. Keeping AES PoT as the clock would leave its costs in place. It would also require a slot-to-round mapping that producers cannot steer, which remains unsolved.

## Backward compatibility

- A hard fork: client and runtime upgrade, activated after block `N` at time `t_fork`, both announced in advance (Section 2).
- **Existing plots remain valid:** sector contents depend on the farmer's identity, sector index, and history, not on PoT.
- Farmers and nodes must upgrade their software. Timekeepers are retired.
- Before activation, the first Bitcoin timestamp commits the last pre-fork era, and fresh-node checkpoints are updated.

## Security considerations

- **Trust.**
  - The drand threshold must not collude to reveal future rounds early, and must keep publishing. At quicknet's launch in 2023 the threshold was 12 of 22 League of Entropy nodes. The group has changed since (a resharing in March 2024 and a swap of two members in December 2025), and its current size and threshold are not published.
  - Bitcoin must keep its honest majority of hash power, and timestamps must keep flowing.
  - Node clocks must be loosely synchronized.
- **Colluding beacon, live chain.**
  - Foreknowledge is bounded by the anchor to about four hours. This bounds the duration of the advantage, not its cost: a majority for a few hours costs one window of plotting.
  - At today's size, that is about 9,600–20,000 high-end GPU-hours for the whole network. That compares with about 7,200 TB of disks to hold the space honestly; at today's size honest storage is itself inexpensive.
  - These figures scale with the network.
- **Offline forgery of history.** It is defeated by timeliness (Section 6) together with difficulty-proportional fork weight (Section 5): an after-the-fact fork cannot be timely, and a real-time minority fork that eases its `solution_range` accumulates proportionately less fork weight than the honest chain.
- **Three-slot round sharing.** Three consecutive 1 s slots share one drand signature `σ_r`. When `σ_r` arrives, farmers learn whether they win any of those three slots at once, giving up to 2 s of intra-round lookahead and a 3 s cadence in solution traffic; across rounds challenges remain unpredictable.
- **Bitcoin miners and shallow anchors.** A majority of miners can shift timestamps, and therefore MTP, within Bitcoin's rules, moving anchors by a few blocks. Steering challenges would need both beacon collusion and mining power. In rare slow-block tails where fewer than seven blocks were mined in `Δ`, the crossing anchor sits near the Bitcoin tip. With `k` = 3 a slot then waits until the anchor is 3 blocks deep, so only a Bitcoin reorganization of 3 or more blocks could change it; the cost is a short wait in about 2.6 × 10^-4 of rounds.
- **Liveness.**
  - **drand outage:** block production halts, as in Filecoin, and resumes with catch-up authoring as soon as drand does. Beacon changes follow the beacon schedule; an emergency change ships as a client release, since a halted chain cannot run on-chain governance (Section 1). No League of Entropy mainnet halt has been recorded since 2020.
  - **Bitcoin stall:** if fewer than about six Bitcoin blocks are mined over four hours (`3.1 × 10^-6` analytic probability), rounds wait for the crossing Bitcoin header rather than falling back to `⊥`, preserving determinism across live and historical verifiers.
  - **Relayer outage:** eras go untimestamped, which weakens fresh-node and verifier protection for those eras but does not stop the chain.
- **Fork-weight arithmetic.** The cumulative weight is a saturating `u128`. If any reachable `solution_range` let it saturate within the chain's life, every chain would tie and fork choice would fail. The numerator `2^96 − 1` keeps at least 2^32 blocks of headroom whatever the solution range (Section 5).
- **Clock attacks.** Nodes with skewed clocks may reject or delay valid blocks; the standard NTP-based mitigations of slot-clock chains apply.
- **Unchanged:** the 100-block archiving-point rejection and the archiver's refusal to reorganize past archived blocks. We recommend, independently of this AIP, applying the archiving-point check to every block origin, not only `NetworkBroadcast`.

## Costs

| Item | Cost |
|---|---|
| Node verification per block | one BLS12-381 signature check: 0.72 ms measured with `blst` on one 2.3 GHz Xeon core; 0.095 ms per entry when batched during sync ([PoC-3 step 1](./aip-2-analysis/poc-3-fork-design.md#12-step-1-results-library-crates)) |
| Header size change | +48 bytes signature, +round, anchor height and 32-byte anchor hash; minus PoT outputs and justifications |
| Bitcoin | about 7 `OP_RETURN` transactions a day, about 570 sats each in normal times; relayer rewards about 0.5 BTC a year from the treasury |
| SNARK or light-client verification of an era's beacons | `9.8 × 10^8` SP1 prover gas, measured with BLS12-381 precompiles (23–39 s on one 16-GPU cluster); Bitcoin headers and Merkle proofs add a few dozen double SHA-256 per era (estimated) |
| Removed | timekeeper hardware; re-execution of about 206.6 million AES iterations per slot on every node |

## Reference implementation (plan)

A code-level design of the fork, with the affected crates and functions, activation, anchor checkpoints, the timestamp relayer, and a test plan, is in [`aip-2-analysis/poc-3-fork-design.md`](./aip-2-analysis/poc-3-fork-design.md).

1. Prototype in a fork of `autonomys/subspace` (shipped as a standalone consensus hard fork before data-segment changes):
   - beacon client and gossip (`sp-beacon`, `sc-beacon`, built; gossip runs on an in-memory transport until it is connected to the node's network);
   - challenge derivation and `1 / solution_range` fork weight in `subspace-verification`;
   - pre-digest changes in `sp-consensus-subspace`;
   - slot worker on wall-clock slots and bounded deferred-validation queue in `sc-consensus-subspace`;
   - Bitcoin header follower and anchor rule (`sc-bitcoin-follower`, built: header checks, branches, the anchor service, the split policy and the authoring guard);
   - votes and domain bundle election proofs on beacon challenges;
   - timestamp pallet with a runtime Bitcoin header relay (`pallet-bitcoin-timestamps`, built: implementation plan, Section 7), and the relayer.
   - **Status:** steps 1 and 2 of the [PoC-3 design](./aip-2-analysis/poc-3-fork-design.md#12-step-1-results-library-crates) are built and tested. Not yet done: the Bitcoin Core backend and its reorganization and invalid-block scenarios against a real `bitcoind` (tested only against a mock server), ZMQ notifications, the stale-anchor proof (Section 3), and the consensus changes themselves.
2. Local testnet: liveness under drand delays, slow Bitcoin intervals, shallow Bitcoin reorgs, and clock skew; era difficulty transition across the hard-fork block.
3. Public testnet, then an audit, then mainnet activation.

## Open questions

1. **drand outage policy:** resolved: halt, resume with catch-up authoring, beacon changes by a slot-keyed schedule, emergency changes by client release, no automatic fallback (Section 1, [`drand_outages.md`](./aip-2-analysis/drand_outages.md)). Open: the League of Entropy's current quicknet group and threshold, and a measurement of quicknet's catch-up speed.
2. **Slack `S` and timestamp period:** resolved for `S`: 6 h, which survived every fee spike since 2017 without a fee cap, where 3 h did not (Section 6).
3. **Relayer rewards:** proposed at about 20,000 sats-equivalent per era (Section 6). Open: how governance sets and updates the AI3 rate.
4. **Parameter validation** on real Bitcoin data. Done for block-interval tails, anchor depth, lookahead, and timestamp margins on 60 days of headers, and for reorganization rates by depth since 2012, which support `k` = 3 (shadow mode). Since resolved: producers follow a validating Bitcoin node by client default with an explicit opt-out, and contentious splits halt authoring until governance chooses a branch (Section 3); previously open: orphan and reorganization rates at the crossing block, which public header data does not show, and the choice of `k`.

## References

- drand: [quicknet is live](https://drand.love/blog/2023/10/16/quicknet-is-live) (threshold 12 of 22 at launch).
- Filecoin specification: [Expected Consensus](https://spec.filecoin.io/algorithms/expected_consensus/), [drand](https://spec.filecoin.io/libraries/drand/).
- E. N. Tas et al., [Bitcoin-Enhanced Proof-of-Stake Security: Possibilities and Impossibilities](https://arxiv.org/abs/2207.08392), IEEE S&P 2023; [Babylon: Reusing Bitcoin Mining to Enhance Proof-of-Stake Security](https://arxiv.org/abs/2201.07946), 2022.
- Chia: [Proof of Time](https://docs.chia.net/chia-blockchain/consensus/proof-of-time/).
- Measurements and simulations: [AIP-2 analysis](https://github.com/jianmliu/subspace/tree/main/aip/aip-2-analysis) (public).

---

## 中文摘要

**AIP-2：用信标挑战、比特币锚点和比特币时间戳替换 PoT（草案）**

- **改什么**：
  - 每个 slot 的全局挑战改由 drand quicknet 信标产生（每 3 秒一个 BLS 门限签名），并混入一个比特币区块哈希。这个区块由基于比特币 MTP 的确定性规则选出：`MTP(h) > T − Δ` 的最低高度，`Δ = 4` 小时（不设基于超时或时间戳的自动 `⊥` 回退，以防比特币允许回填旧时间戳导致实时节点与历史同步节点分歧）。
  - slot 按墙钟时间划分（仍为 1 秒，每 3 个 slot 共用一轮信标），**从激活时刻起算**：`t(s) = t_fork + (s − s_fork)`，保持 slot 编号连续。若从创世时间起算，由于主网 PoT slot 两年来平均 1.017 秒，激活时编号会跳约 111 万。
  - 激活：运行时升级提前设定最后一个 PoT 区块 N 和起始时刻 t_fork，s_fork = slot(N) + 1；N 早到时链计划性暂停约 10 分钟，晚到时从当前墙钟 slot 开始。未来区块在 2 秒漂移内暂缓而不拒绝，超过 30 秒仍早则丢弃。
  - 比特币锚点要有 **k = 3 个确认**才能使用，防止浅层重组事后改变挑战；用 60 天真实区块头回放，约 2.6 × 10⁻⁴ 的轮次需要等待。
  - 选 k = 3 的依据：2020 年以来比特币孤块约每 1,000 块 1.4 个，2 块深的重组 4 次（约两年一次），3 块以上的重组自 2012 年以来从未因普通出块竞争发生；k = 3 时锚点被替换的概率约 10⁻⁷（外推）。
  - 锚点只取自**在 Bitcoin Core 共识规则下有效**、累计工作量最大的链：出块节点通过完整验证的比特币节点（修剪节点即可，约 10 GB）跟随比特币；只看区块头只适用于轻客户端，并承担风险——历史上所有更深的分叉都来自共识规则分歧（BIP50、BIP66、BCH、2026 年 8 月的 8 块少数链），k 防不住。共识无法强制这一点，所以由客户端默认要求验证型后端才允许出块，运营者可显式关闭。
  - 比特币出现有争议的共识分裂：节点监测竞争链头，分裂约 Δ 后才会影响锚点，在那之前报警并停止出块，由治理在运行时记录比特币检查点选边（紧急时运营者可用命令行先行）；不自动选边，以免不同版本的 Core 把 Autonomys 也分裂开。
  - 锚点万一被替换：尚未归档（100 块以内）的 Autonomys 区块回滚重建；已归档的保持不变，因为锚点只提供不可预测性，被替换的比特币区块当时确有真实工作量，且 Autonomys 本就拒绝深于归档深度的分叉；预摘要带锚点哈希，归档区块头里的锚点就是检查点；锚点事后被替换时，新节点向对等节点索取陈旧锚点证明（从共同祖先到该锚点的区块头）。
  - 分叉选择权重由近乎区块计数的 `MAX − solution_range` 改为按隐含空间加权 `(2^96 − 1) / max(solution_range, 1)`，防止低空间实时分叉在降难度后凭相同出块速率混淆轻客户端与新节点。分子取 2^96 而不是 `u128::MAX`：早先的 `u128::MAX / solution_range` 在空间达到今天的 100 倍（或 2025 年峰值）时，每块权重约 2^105，u128 累计和约 1.7–1.9 年后饱和，所有链权重相同，分叉选择失效；改后无论 solution_range 多小，至少 2^32 块（817 年）才会饱和，舍入误差不超过 2^-32，并消除了除以零。
  - 每个 era 把归档确认点区块哈希及最新归档段头哈希前缀写入比特币（OP_RETURN），作为时间戳。运行时内置比特币区块头中继来校验收录证明，奖励付给比特币交易中指定的密钥，防止抢跑。
  - 投票和 domain bundle 的选举证明也改为携带信标条目和锚点；bundle 的 slot 窗口用固定前瞻（等于现在的 BLOCK_AUTHORING_DELAY = 4），时序不变。
  - 删除计时者、PoT 生成、检查点和 gossip、熵注入；PoT 校验暂时保留，用于同步激活前的历史，等激活后的检查点让新节点可以跳过它再删除。绘图、PoAS 审计、难度调整和奖励都不变，现有绘图继续有效；可作为独立共识硬分叉先行上线。
- **为什么**：AES PoT 只能靠重算来验证，轻客户端和 SNARK 都无法验证；它依赖 AES 硬件对等，运维也复杂。类群 VDF 需要 3,200–4,096 位判别式和 ASIC 计时者，SNARK 成本约 3.0e11 gas/era（外推）。drand 一个 era 的验证实测只需 9.8e8 gas。
- **三个机制各管什么**：
  - drand：挑战在所有分叉上相同，无法被磨；
  - 比特币锚点：drand 门限即使合谋，最多提前约 4 小时知道挑战，避免“绘一次、只留中奖部分”；
  - 比特币时间戳：只承认按时写入比特币的历史，伪造的分叉必须实时构建，因而必须持有存储，恢复了 PoT 原本提供的这层保护。思路来自 Babylon，但不依赖签名法定人数，而是做及时性检查并配合空间加权分叉选择。
- **信任**：只信任 drand 门限（不合谋、持续出值；停摆时链暂停，计划内更换走运行时升级，紧急更换走客户端发布）和比特币，加上节点时钟大致同步。不引入质押。
- **影子模式实测（真实数据）**：drand 四个中继一小时内无缺失、无分歧，每个轮次在需要它的 slot 开始前至少 1.69 秒就可获得；锚点规则在 60 天真实比特币区块头上回放，Δ = 4 h 时深度中位数 19、合谋最多提前 3.92 小时、无需等待锚点出现；时间戳在 S = 6 h 下每个 era 至少有 24 个比特币区块可收录。
- **drand 停摆**：2020 年 7 月以来 League of Entropy 主网没有停止出值的记录，事故都在中继层面。drand 从不跳过轮次，恢复后按约每 2 秒一轮补签。停摆期间链停止出块；恢复后出块者按顺序为过去的 slot 补出块，链随 drand 一起恢复。信标参数按 slot 编排进计划表；紧急更换走客户端发布（停摆的链无法链上治理）；不设自动回退。quicknet 上线时门限为 22 中 12，此后成员变动过，当前门限未公布。
- **时间戳费用**：承诺交易 237 vB（把奖励付给找零输出的密钥可降到 194 vB）。用 2017、2021、2023、2024 年的费用高峰和最近 60 天的真实区块数据逐个 era 定价：平时每笔约 570 sats；不设费用上限时 S = 6 h 在所有时期都没有错过截止，3 h 在 2023 年 5 月错过过；费用上限比 S 更关键，中继软件需愿意出到约 1,500 sat/vB。S 保持 6 h；奖励约每 era 2 万 sats 等值的 AI3，每年约 0.5 BTC。诚实 era 因审查或长时间 drand 停摆而不及时，由随后的客户端发布移动新节点的可信检查点。
- **参考实现进展（PoC-3 第 2 步）**：
  - drand 客户端和信标 gossip 已完成：条目验证通过后才转发，每轮只转发一次，按轮次范围过滤、按节点限速，3 次无效即封禁。6 个节点中只有 1 个能连 drand 时，所有节点都收到了全部 300 轮，伪造条目没有传出第一个节点。gossip 目前跑在内存传输上，尚未接入节点网络。
  - 比特币跟随器 `sc-bitcoin-follower` 已完成：本地复核每个区块头（工作量、难度调整、时间戳），保留竞争分支，实现锚点服务、分裂检测（≥ 6 块深且工作量 ≥ 1/4 即判为分裂，随后停止出块，由检查点解除）和出块保护（没有 Bitcoin Core 时须显式加 `--unsafe-bitcoin-header-only`）。2,067 个真实主网区块头的哈希和 MTP 全部一致，10,337 轮的锚点与参考规则完全相同；在主网实时跟随 30 分钟，新区块在其时间戳后 11–43 秒被看到，当前轮次的锚点深 15–21 块，无重组、无分裂。
  - 尚未完成：在真实 `bitcoind` 上测试 Core 后端及其重组和无效区块场景、ZMQ、陈旧锚点证明，以及共识本身的改动。
- **待定**：quicknet 当前门限和补签速度的实测；治理如何设定奖励的 AI3 汇率。（已解决：k、S、停摆策略、出块者使用验证型比特币节点、有争议分裂的处理。）
