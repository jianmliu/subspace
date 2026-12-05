# AIP-1 revision notes: response to feedback (draft for the forum thread)

**Status:** draft reply for [AIP-1: Proposal to Distribute Voting Rewards based on Staking](https://forum.autonomys.xyz/t/aip-1-proposal-to-distribute-voting-rewards-based-on-staking/5005), to be posted by the author · **Date:** 2026-12-05 · **Analysis:** [`analysis/aip1_sim/`](./aip-1-sim/)

Everything between the two rules below is meant to be pasted as one forum post. Forum handles are written as plain names; add @-mentions when posting if wanted. A Chinese summary for a separate post follows it.

---

## AIP-1 v0.2: response to feedback, with an economic analysis on mainnet data

Thank you, Jim, coca, uuliao and dong liu, for the detailed feedback. This post answers the open questions, reports an economic analysis on mainnet data, corrects two points in my earlier replies, and proposes the changes for v0.2. The analysis and its data are public: [simulation and data](https://github.com/jianmliu/subspace/tree/main/aip/aip-1-sim). The proof of concept is [jianmliu/subspace@02ea92b](https://github.com/jianmliu/subspace/commit/02ea92b6e6074604ca0c8896552dff4ac11fb914).

### 1. What AIP-1 is, and what it is not

AIP-1 changes **how the consensus vote reward of each block is divided**. It does not change consensus security, block rewards, or who may farm.

- To receive a vote at all, a farmer still needs a winning proof of archival storage. Storage remains the only thing that decides who produces blocks and votes, and which chain is valid.
- Stake only decides each voter's **share** of the vote reward pool of the block in which the votes are included.
- Stake is never slashed and can be withdrawn at any time. It is not a security deposit.

In an earlier reply I called this a "hybrid system of both PoW and PoS". That wording was misleading: nothing about consensus becomes proof of stake. A better description is **stake-weighted division of storage-earned vote rewards**. And "vote" here always means a **consensus vote**, an extra proof-of-storage solution included in a block, not governance voting.

### 2. Where the extra rewards come from

AIP-1 creates no new issuance, needs no treasury transfer, and does not reduce block rewards. It **redistributes the existing vote reward pool among the voters of the same block**: stakers' extra income is paid by unstaked voters in the same blocks.

The pool is large. From a sample of 2,000 mainnet blocks (every 50th block over one week, 10,599,673 to 10,699,623):

- each vote paid 0.3815 AI3, which is 90% of the reference subsidy; the proposer receives the other 10% (`ProposerTaxOnVotes = 1/10`);
- blocks carried 9.93 votes on average (median 7), against a target of 9;
- so **voters received 82% of farming rewards**, and block authors 18% (0.84 AI3 per block including the tax on votes).

Because AIP-1 re-weights most of farming income, its parameters matter a great deal.

### 3. Two corrections to the proof of concept

The analysis found two problems in the PoC, and I want to state them plainly:

1. **Unstaked voters get nothing, and sometimes nobody does.** In the PoC, an unstaked voter receives no vote reward whenever another voter in the same block has stake. And if no voter in a block has stake, neither the voter pool nor the proposer's tax is paid at all. So my earlier statement that "min_stake=max_stake=0 will be current no-stake design" was wrong: with every weight at zero, the PoC pays no vote rewards. In the simulation, when 10% of addresses stake, up to a third of the vote pool goes unpaid.
2. **Weight by absolute stake favours large holders per terabyte.** Weight is attached to each vote, so a farmer with more AI3 gets more per vote, that is, per terabyte. With 30% of addresses staking a year of their own vote income, the largest stakers earn up to **59 times** more per terabyte than small stakers, and the income Gini rises from 0.87 to 0.98. coca's question, "Why should a rich farmer get paid more per Terabyte than a poor farmer?", is exactly right about the PoC.

### 4. The v0.2 rule

Each block's vote pool is split in two parts:

```text
reward of a vote by address a = pool × ( α / n  +  (1 − α) × w(a) / Σ w )
w(a) = 0                          if stake(a) < MIN_VOTING_BALANCE
w(a) = min( stake(a) / V(a), k )  otherwise
```

where `n` is the number of votes in the block, `V(a)` is the number of votes address `a` received over the last `N` blocks (an on-chain estimate of the storage behind `a`), and `k` is the maximum stake per vote that counts. If no voter in the block has weight, the whole pool is split equally.

- **Base share `α`.** Every vote keeps at least `α / n` of the pool, so unstaked farmers keep most of their income, and nothing goes unpaid. **`α = 1` reproduces today's rewards exactly**; that is governance's off switch.
- **Stake per vote, capped.** Because the weight is stake *per vote*, two farmers who stake the same amount per terabyte get the same weight per vote, whatever their size. Splitting stake across many addresses gains nothing, since each address's density follows its own votes, and pooling stake gains nothing beyond the cap `k`.

### 5. Economic analysis (preliminary)

Simulated on the sampled blocks, with space shares estimated from each reward address's solutions, and full weight at a stake of one year of the address's own vote income. "Income ×" is relative to today; "per TB" compares the largest tenth of stakers with the smaller half (1.00 is equal):

| Scenario | Rule | Stakers' income | Unstaked income | Pool moved | Unpaid | Extra return on stake | Per TB, large vs small stakers |
|---|---|---|---|---|---|---|---|
| 30% of addresses stake one year of income | PoC | ×1.40 | **×0.00** | 44% | 0% | 39.5%/yr | **59×** |
| | v0.2, α 0.5 | ×1.20 | ×0.51 | 14% | 0% | 19.8%/yr | 1.01× |
| | v0.2, α 0.8 | ×1.08 | ×0.80 | 6% | 0% | 7.9%/yr | 1.01× |
| 10% stake one year of income | PoC | ×9.08 | ×0.00 | 76% | **34%** | 808%/yr | — |
| | v0.2, α 0.8 | ×2.62 | ×0.87 | 12% | 0% | 161.6%/yr | — |

- With `α = 0.8`, unstaked farmers keep at least about 80% of today's vote income, at most 6–12% of the pool moves, and concentration stays at the level of the space distribution.
- The stakers' extra return is a transfer, and it falls as the staked share of space rises (at `α = 0.8`: 162%/yr when stakers hold 7% of the space, 27% at 42%, 8% at 71%). Participation should settle where this return meets the cost of holding AI3.
- The sample also shows how concentrated payouts already are: 65 reward addresses in a week, the largest receiving 43% of solutions and the top ten 88%. A reward address can be a pool, and small farmers are under-sampled in one week; both are limitations of this first analysis.

Next, before any vote: a longer sample, parameter sweeps for `α`, `k`, `N` and `MIN`, and behavioural scenarios in which farmers choose whether to stake.

### 6. Flash staking and timing games

"One block feels extremely short" is right. v0.2 adds:

1. **Activation delay.** New stake counts toward `w` only after it has been held for `D` blocks (proposed: one era, 2,016 blocks, about 3.4 hours). Lowering stake takes effect immediately and funds are released at once, so "unstaking SHALL be allowed at any time" with "no penalties" still holds.
2. **Vesting of vote rewards.** Vote rewards vest over `W` blocks (proposed: 100, the archiving depth) before they become spendable.

Vesting also gives a fair answer to equivocation. Subspace removed plot-identity bans in [PR #3072](https://github.com/autonomys/subspace/pull/3072) because they punished honest but careless farmers far more than attackers ([forum thread](https://forum.autonomys.xyz/t/farmer-equivocation-is-problematic/3063)); delayed rewards were proposed there but never built. With vesting, evidence of equivocation (two different blocks or votes from the same solution) forfeits only the **unvested reward of that solution**: never the stake, never the plot.

### 7. Decentralisation and the "free and fair" ethos

- **Optional and bounded.** Unstaked farmers keep their block rewards, their proposer tax, and at least the `α` share of vote rewards; stake can raise a farmer's income per terabyte only up to the cap `k`, the same for every size.
- **Reversible.** Governance can set `α = 1` at any time.
- **Measured.** Payback and the shift between staked and unstaked farmers come from the analysis above and from testnet data, not from assumptions.

### 8. Testing and audit

- The PoC adds unit tests to `pallet-voting-stake`, `pallet-rewards` and `pallet-subspace`; it is not audit-ready.
- Next: implement v0.2; add property tests (rewards sum to the pool, `α = 1` reproduces today's rewards exactly, nothing goes unpaid when no voter has stake, weight never exceeds `k`); run on a testnet; then request an audit. AIP-1 requires a runtime upgrade.

### 9. Changes in v0.2, summarised

| Item | v0.1 / PoC | v0.2 |
|---|---|---|
| Framing | "hybrid PoW and PoS" | stake-weighted division of storage-earned vote rewards; consensus unchanged |
| Unstaked voters | receive nothing when anyone in the block stakes | keep the base share `α / n` |
| No voter staked | nothing paid | equal split, as today |
| Weight | `min(stake, MAX)` (PoC: no cap) | `min(stake / V(a), k)`, stake per vote |
| Off switch | stated as `MIN = MAX = 0` (does not work) | `α = 1` |
| Stake activation | 1 block recommended | after `D` blocks (one era proposed) |
| Unstaking | any time, no penalty | unchanged |
| Rewards | paid at once | vest over `W` blocks; equivocation forfeits that solution's unvested reward |
| Funding | not stated | no new issuance; redistribution within each block's vote pool |
| Economics | open | preliminary analysis on mainnet data (section 5); fuller analysis before any vote |

Feedback on `α`, `k`, `N`, `D` and `W` is especially welcome.

---

## 中文摘要（可作为单独一帖）

**AIP-1 v0.2：对反馈的回应，附主网数据的经济分析**

1. **定位**：AIP-1 只改变每个区块的共识投票奖励如何分配，不改变共识安全、出块奖励和谁能挖矿。质押只决定份额，不罚没，可随时取回。之前“PoW + PoS 混合”的说法不准确。这里的“投票”是共识投票，与治理投票无关。
2. **奖励从哪来**：不增发、不动国库、不减少出块奖励，在同一区块的投票者之间重新分配：质押者多拿的部分来自同块未质押的投票者。主网抽样 2,000 个区块（一周内每 50 块取 1 块）：每票 0.3815 AI3，平均每块 9.93 票，**投票者拿到 farmer 奖励的 82%**。
3. **对 PoC 的两点更正**：
   - 只要同块有人质押，未质押的投票者就一分拿不到；如果整块没人质押，投票奖励和出块者抽成都不发放。所以我之前说“min_stake = max_stake = 0 等同于现状”是错的，那样会完全不发投票奖励。
   - 权重按绝对质押额计算，等于按每 TB 偏向大户：30% 地址质押一年收入时，大质押者每 TB 收入可达小质押者的 59 倍。coca 的质疑对 PoC 是成立的。
4. **v0.2 规则**：每票奖励 = 奖励池 × (α / n + (1 − α) × w / Σw)；w = min(质押 / 近 N 块所得票数, k)，即“每票质押额”并设上限。基础份额 α 保证未质押者的大部分收入，α = 1 时完全等同于现状（治理开关）；按“每票质押”计权，同样每 TB 质押的大小 farmer 每 TB 收入相同，拆分或集中质押都没有好处。
5. **初步经济分析**：α = 0.8 时，未质押者保留约 80% 以上的投票收入，奖励池只移动 6–12%，没有未发放的奖励，收入集中度不高于空间分布。质押者的额外收益是转移支付，随质押空间占比上升而下降（质押者占 7% 空间时约 162%/年，42% 时 27%，71% 时 8%）。样本也显示发放已经高度集中：一周内只有 65 个奖励地址，最大者占 43%，前十占 88%（地址可能是矿池，小 farmer 在一周样本中代表不足）。投票前还将做更长样本、参数扫描和行为情景分析。
6. **闪电质押**：新质押持有 D 个区块后才计入权重（建议一个 era）；减少质押立即生效、资金立即释放。投票奖励锁定 W 个区块（建议 100）后发放；锁定期内出现同一解重复签名的证据，只没收该解未发放的奖励，不动质押、不动绘图。
7. **去中心化**：可选、有上限、可由治理以 α = 1 关闭。
8. **测试与审计**：PoC 附有单元测试，尚未达到审计标准；下一步实现 v0.2、加属性测试、上测试网、申请审计。需要 runtime 升级。
