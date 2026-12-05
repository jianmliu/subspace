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
  - The group public key is fixed in the chain spec.
- **Round time:** drand emits round `r` at `1692803367 + 3 · (r − 1)` (round 1 at genesis). Below, `T(r) = 1692803367 + 3 · r` denotes the start of the first slot that uses round `r` (Section 2), three seconds after its emission.
- **Validity of an entry:** `e(σ_r, g2) = e(H(SHA-256(r as 8 bytes big-endian)), pk)`, with `H` the RFC 9380 hash to G1 (DST `BLS_SIG_BLS12381G1_XMD:SHA-256_SSWU_RO_NUL_`).
- **Distribution:** nodes fetch entries from drand relays and re-gossip them on an Autonomys topic. An entry is self-authenticating.

### 2. Slots

- **Wall-clock slots, anchored at activation:** slot `s ≥ s_fork` starts at `t(s) = t_fork + (s − s_fork)` seconds, where `s_fork` is the last proof-of-time slot plus one and `t_fork` is its activation time. The slot duration stays 1 s.
  - Slot numbers stay continuous. Counting from `chain_genesis_time` instead would make them jump by about 1.11 million at activation (12.9 days' worth): mainnet PoT slots have averaged 1.017 s since block 1 ([`aip-2-analysis/shadow`](./aip-2-analysis/shadow/)).
  - Wall-clock slots run about 1.6% faster than today's PoT slots (1.016 s recently). The per-era solution-range adjustment absorbs the change in block rate.
- **Mapping to rounds:** slot `s` uses round `r(s) = ⌊(t(s) − 1692803367) / 3⌋`. Three consecutive slots share a round and differ by slot number in the challenge. A round is therefore at least 3 s old when its first slot starts. Measured over an hour on four public relays, every round was available at least 1.69 s before then, with no missing rounds and no relay disagreement ([`aip-2-analysis/shadow`](./aip-2-analysis/shadow/)).
- **Future blocks:** a node rejects a block whose slot starts more than `MAX_DRIFT` (2 s) after its local clock. This is the BABE convention, and it requires loosely synchronized clocks (NTP).
- **Unchanged:** `SLOT_PROBABILITY` (1/6), era length (2,016 blocks), and the solution range adjustment. Slot counts are now wall-clock slots.

### 3. Bitcoin anchor

Nodes follow Bitcoin headers (about 4 MB a year), from their own header sync or from an on-chain relay. They select the chain with the most cumulative work.

```text
MTP(h)    = median of the timestamps of Bitcoin blocks h−10 .. h
anchor(r) = the lowest height h with MTP(h) > T(r) − Δ                    (Δ = 4 h)
usable(r) once the node's best Bitcoin chain has k blocks at or above anchor(r)   (k = 3)
```

- **Confirmation depth `k`.** A slot uses `anchor(r)` only once the anchor has `k` confirmations, so that a shallow Bitcoin reorganization cannot change challenges after blocks were built on them. The rule that selects `anchor(r)` is unchanged; only its use waits.
  - On 60 days of real Bitcoin headers (1.72 million rounds), the anchor was 1–2 blocks deep in 2.6 × 10^-4 of rounds and at most 5 deep in 2.4 × 10^-3. Both cases came from two long Bitcoin block gaps.
  - With `k` = 3, about 2.6 × 10^-4 of rounds wait, about 22 seconds of slots a day on average.
  - The alternative, `Δ` = 6 h, had a minimum depth of 10 but lets colluding beacon operators see challenges up to 5.9 h ahead.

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

- **Header contents:** the pre-digest carries the drand round `r(s)` and its signature `σ` (48 bytes), and the Bitcoin anchor height `anchor(r(s))`. The PoT fields `proof_of_time` and `future_proof_of_time`, the PoT justifications, and `PotParametersChange` are removed.
- **Validity:**
  - the beacon entry is valid;
  - the anchor is the one given by Section 3, for the node's Bitcoin header chain;
  - the solution is valid for `global_challenge(s)`;
  - all existing checks still apply.
- **When an input is missing:** a node that lacks the beacon entry or the Bitcoin headers delays validation in a bounded holding queue keyed by slot. It does not reject the block.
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
- **Verification cost:** one BLS signature check per block, a few milliseconds natively.

### 6. Bitcoin timestamps

- **Commitment:** once per era, the hash of the era's last block at confirmation depth 100 (the archiving point) is committed to Bitcoin.
  - Format: an `OP_RETURN` output of 72 bytes: magic `AIP2`, genesis hash prefix (4 bytes), block number (8 bytes), block hash (32 bytes), and the hash of the latest archived segment header at that block (24-byte prefix).
- **Relayers:** anyone may post. A relayer then submits an unsigned extrinsic with the Bitcoin header chain and Merkle proof. The runtime records the timestamp and pays a fixed reward from the treasury: one per era, to the first valid proof.
- **Timeliness:** era `e` is *timely* if its commitment appears in a Bitcoin block `b` with `MTP(b) ≤ T(end of era e) + S`. The proposed `S` is 6 h. On 60 days of real headers, a commitment posted 10 minutes after each era's end had at least 24 Bitcoin blocks to be included in (median 40) before missing the deadline. With `S` = 3 h it would have had at least 10 ([`aip-2-analysis/shadow`](./aip-2-analysis/shadow/)).
- **Use:**
  - Fresh nodes and light clients accept a history only if every era since their trusted checkpoint is timely. Among such histories, they select the heaviest chain by `1 / solution_range` fork weight (Section 5).
  - Verifiers that prove statements about history apply the same check. One example is witness-encryption conditions, which motivate this AIP.
  - Synced nodes are unaffected within the 100-block archiving window.
- **Effect:** a history built after the fact cannot be timely. So a forger must build its fork in real time, and must therefore hold its storage while each challenge is published.

### 7. Removed

- Timekeepers and their hardware requirement.
- PoT proving, checkpoints, gossip, and the verifier cache (`subspace-proof-of-time`, `sc-proof-of-time`).
- Entropy injection: `POT_ENTROPY_INJECTION_INTERVAL`, `…_LOOKBACK_DEPTH`, `…_DELAY`.
- `BLOCK_AUTHORING_DELAY` as a PoT pipelining parameter. A producer may author for slot `s` once it has `σ_{r(s)}`, the anchor, and a solution.

### 8. Parameters

| Parameter | Value | Note |
|---|---|---|
| Beacon | drand quicknet | chain hash and public key in the chain spec; governance-rotatable in emergencies |
| Slot duration | 1 s | three slots per beacon round |
| `MAX_DRIFT` | 2 s | future-block tolerance |
| `Δ` | 4 h | anchor lag; bounds colluding lookahead (3.92 h on real headers) |
| `k` | 3 Bitcoin blocks | anchor confirmations before use; about 2.6 × 10^-4 of rounds wait |
| `S` | 6 h | timestamp timeliness slack; at least 24 inclusion chances per era on real headers |
| Timestamp period | one era (2,016 blocks) | about 7 Bitcoin transactions a day |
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

- A hard fork: client and runtime upgrade, activated at a slot announced in advance.
- **Existing plots remain valid:** sector contents depend on the farmer's identity, sector index, and history, not on PoT.
- Farmers and nodes must upgrade their software. Timekeepers are retired.
- Before activation, the first Bitcoin timestamp commits the last pre-fork era, and fresh-node checkpoints are updated.

## Security considerations

- **Trust.**
  - The drand threshold must not collude to reveal future rounds early, and must keep publishing. At quicknet's launch in 2023 the threshold was 12 of 22 League of Entropy nodes.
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
  - **drand outage:** block production halts, as in Filecoin. Governance can rotate the beacon key or trigger an emergency fallback via runtime upgrade if quicknet is retired.
  - **Bitcoin stall:** if fewer than about six Bitcoin blocks are mined over four hours (`3.1 × 10^-6` analytic probability), rounds wait for the crossing Bitcoin header rather than falling back to `⊥`, preserving determinism across live and historical verifiers.
  - **Relayer outage:** eras go untimestamped, which weakens fresh-node and verifier protection for those eras but does not stop the chain.
- **Fork-weight arithmetic.** The cumulative weight is a saturating `u128`. If any reachable `solution_range` let it saturate within the chain's life, every chain would tie and fork choice would fail. The numerator `2^96 − 1` keeps at least 2^32 blocks of headroom whatever the solution range (Section 5).
- **Clock attacks.** Nodes with skewed clocks may reject or delay valid blocks; the standard NTP-based mitigations of slot-clock chains apply.
- **Unchanged:** the 100-block archiving-point rejection and the archiver's refusal to reorganize past archived blocks. We recommend, independently of this AIP, applying the archiving-point check to every block origin, not only `NetworkBroadcast`.

## Costs

| Item | Cost |
|---|---|
| Node verification per block | one BLS12-381 signature check (milliseconds) |
| Header size change | +48 bytes signature, +round and anchor height; minus PoT outputs and justifications |
| Bitcoin | about 7 `OP_RETURN` transactions a day; relayer rewards from the treasury |
| SNARK or light-client verification of an era's beacons | `9.8 × 10^8` SP1 prover gas, measured with BLS12-381 precompiles (23–39 s on one 16-GPU cluster); Bitcoin headers and Merkle proofs add a few dozen double SHA-256 per era (estimated) |
| Removed | timekeeper hardware; re-execution of about 206.6 million AES iterations per slot on every node |

## Reference implementation (plan)

1. Prototype in a fork of `autonomys/subspace` (shipped as a standalone consensus hard fork before data-segment changes):
   - beacon client and gossip;
   - challenge derivation and `1 / solution_range` fork weight in `subspace-verification`;
   - pre-digest changes in `sp-consensus-subspace`;
   - slot worker on wall-clock slots and bounded deferred-validation queue in `sc-consensus-subspace`;
   - Bitcoin header follower and anchor rule;
   - timestamp pallet and relayer.
2. Local testnet: liveness under drand delays, slow Bitcoin intervals, shallow Bitcoin reorgs, and clock skew; era difficulty transition across the hard-fork block.
3. Public testnet, then an audit, then mainnet activation.

## Open questions

1. **drand outage policy:** halt until recovery or governance key rotation, as Filecoin does, or specify a pre-armed emergency fallback? Any automatic fallback to chain-internal entropy reopens grinding.
2. **Slack `S` and timestamp period:** short enough to deny a forger a head start, long enough to survive Bitcoin congestion. Real headers leave at least 24 inclusion chances at 6 h and 10 at 3 h, so `S` could be lowered; fee spikes are not yet modelled.
3. **Relayer rewards** and their funding.
4. **Parameter validation** on real Bitcoin data. Done for block-interval tails, anchor depth, lookahead, and timestamp margins on 60 days of headers (shadow mode). Open: orphan and reorganization rates at the crossing block, which public header data does not show, and the choice of `k`.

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
  - 比特币锚点要有 **k = 3 个确认**才能使用，防止浅层重组事后改变挑战；用 60 天真实区块头回放，约 2.6 × 10⁻⁴ 的轮次需要等待。
  - 分叉选择权重由近乎区块计数的 `MAX − solution_range` 改为按隐含空间加权 `(2^96 − 1) / max(solution_range, 1)`，防止低空间实时分叉在降难度后凭相同出块速率混淆轻客户端与新节点。分子取 2^96 而不是 `u128::MAX`：早先的 `u128::MAX / solution_range` 在空间达到今天的 100 倍（或 2025 年峰值）时，每块权重约 2^105，u128 累计和约 1.7–1.9 年后饱和，所有链权重相同，分叉选择失效；改后无论 solution_range 多小，至少 2^32 块（817 年）才会饱和，舍入误差不超过 2^-32，并消除了除以零。
  - 每个 era 把归档确认点区块哈希及最新归档段头哈希前缀写入比特币（OP_RETURN），作为时间戳。
  - 删除计时者、PoT 检查点和 gossip、熵注入。绘图、PoAS 审计、难度调整和奖励都不变，现有绘图继续有效；可作为独立共识硬分叉先行上线。
- **为什么**：AES PoT 只能靠重算来验证，轻客户端和 SNARK 都无法验证；它依赖 AES 硬件对等，运维也复杂。类群 VDF 需要 3,200–4,096 位判别式和 ASIC 计时者，SNARK 成本约 3.0e11 gas/era（外推）。drand 一个 era 的验证实测只需 9.8e8 gas。
- **三个机制各管什么**：
  - drand：挑战在所有分叉上相同，无法被磨；
  - 比特币锚点：drand 门限即使合谋，最多提前约 4 小时知道挑战，避免“绘一次、只留中奖部分”；
  - 比特币时间戳：只承认按时写入比特币的历史，伪造的分叉必须实时构建，因而必须持有存储，恢复了 PoT 原本提供的这层保护。思路来自 Babylon，但不依赖签名法定人数，而是做及时性检查并配合空间加权分叉选择。
- **信任**：只信任 drand 门限（不合谋、持续出值，紧急情况下可由治理轮换公钥）和比特币，加上节点时钟大致同步。不引入质押。
- **影子模式实测（真实数据）**：drand 四个中继一小时内无缺失、无分歧，每个轮次在需要它的 slot 开始前至少 1.69 秒就可获得；锚点规则在 60 天真实比特币区块头上回放，Δ = 4 h 时深度中位数 19、合谋最多提前 3.92 小时、无需等待锚点出现；时间戳在 S = 6 h 下每个 era 至少有 24 个比特币区块可收录。
- **待定**：drand 长期停摆时的治理恢复细则；时间戳宽限期 S（实测可降到 3 小时）和写入频率；中继者奖励；比特币孤块与重组率（公开区块头数据看不到），以及 k 的最终取值。
