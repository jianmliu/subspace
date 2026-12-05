# AIP-1 economic simulation on mainnet data

Economic analysis for [AIP-1: Proposal to Distribute Voting Rewards based on Staking](https://forum.autonomys.xyz/t/aip-1-proposal-to-distribute-voting-rewards-based-on-staking/5005) and its proposed v0.2 rule. The AIP-1 proof of concept is commit [`02ea92b6e`](https://github.com/jianmliu/subspace/commit/02ea92b6e6074604ca0c8896552dff4ac11fb914) in this repository.

Requirements: Python 3 (standard library only) for `sim.py`; `pip install substrate-interface` for the two fetch scripts.

## Data

| File | Content |
|---|---|
| `mainnet_blocks_10599673_10699623_every50.jsonl.gz` | `Rewards.VoteReward` and `Rewards.BlockReward` events of 2,000 Autonomys mainnet blocks, every 50th block from 10,599,673 to 10,699,623 (about one week), read on 2026-12-05 from `https://rpc-0.mainnet.autonomys.xyz` by `fetch.py` |
| `mainnet_reward_address_balances.json` | Free balance (AI3) of each of the 65 reward addresses seen in the sample, read the same day by `fetch_balances.py` (which reads the address list from `addrs.json`, one JSON array) |
| `sim.py` | The simulation (model and rules in its docstring) |
| `sim_output.txt` | Its full output on the files above; rerunning reproduces it exactly |

```bash
python3 -I sim.py mainnet_blocks_10599673_10699623_every50.jsonl.gz mainnet_reward_address_balances.json
```

## What the data shows

- **Votes are most of farming income.** Each vote paid 0.3815 AI3 (90% of the reference subsidy; the proposer receives the other 10%). Blocks carried 9.93 votes on average (median 7) against a target of 9. Voters therefore received **82%** of farming rewards, and block authors 18% (0.84 AI3 per block including the tax on votes).
- **Farming is concentrated by reward address.** 21,859 solutions came from only **65 reward addresses**. The largest received 43.3% and the top ten 88.4%; the Gini coefficient of solutions is 0.87. A reward address can stand for many farmers or a pool, so this is concentration of payouts rather than of hardware, and farmers with less than about 1/20,000 of the space are likely missing from a one-week sample.
- **Holdings.** The 65 addresses hold 5.9 million AI3 of free balance; 11 of them hold at least one year of their own vote income.

## Rules compared

- **R0, today:** every vote pays the same.
- **R1, the AIP-1 proof of concept** ([`02ea92b6e`](https://github.com/jianmliu/subspace/commit/02ea92b6e6074604ca0c8896552dff4ac11fb914)): weight = `min(stake, MAX)` if `stake ≥ MIN`, else 0; a block's vote pool is split by weight. Read from the code: **if no voter in a block has weight, neither the voter pool nor the proposer's tax is paid**, so with `MIN = MAX = 0` (every weight 0) no vote rewards are paid at all, contrary to the forum reply that this reproduces today's design; and an unstaked voter receives nothing whenever another voter in the block has stake. The simulation uses `MIN = 1 AI3` and no cap, as in the PoC runtime (`MAX = Balance::MAX`).
- **R2, proposed v0.2:** a base share `α` of each block's pool is split equally among its votes, the rest by weight, with an equal split when no voter has weight; and the weight is **stake per vote, capped**: `w = min(stake / V, k)`, `V` the address's expected votes per day, `k` set so that full weight needs a stake of one year of the address's own vote income. Because weight applies to each vote, it has to be a density: an absolute cap such as `min(stake, k · V)` would give a large farmer more weight per vote.

## Results (selected; all in `sim_output.txt`)

"Income ×" is relative to R0. "Per TB" compares income per unit of space of the largest tenth of stakers with the smaller half (1.00 is equal). The extra return is the stakers' extra income per year divided by their stake.

| Scenario | Rule | Stakers' income | Unstaked income | Pool moved | Unpaid | Extra return on stake | Per TB, large vs small stakers | Income Gini (space 0.872) |
|---|---|---|---|---|---|---|---|---|
| 30% of addresses stake one year of income | R1 | ×1.40 | **×0.00** | 44% | 0% | 39.5%/yr | **59×** | 0.979 |
| | R2, α 0.5 | ×1.20 | ×0.51 | 14% | 0% | 19.8%/yr | 1.01× | 0.905 |
| | R2, α 0.8 | ×1.08 | ×0.80 | 6% | 0% | 7.9%/yr | 1.01× | 0.884 |
| 60% stake one year of income | R1 | ×2.34 | ×0.00 | 62% | 2% | 133.7%/yr | 16.5× | 0.950 |
| | R2, α 0.8 | ×1.27 | ×0.81 | 11% | 0% | 26.7%/yr | 1.00× | 0.859 |
| 10% stake one year of income | R1 | ×9.08 | ×0.00 | 76% | **34%** | 808%/yr | — | 0.974 |
| | R2, α 0.8 | ×2.62 | ×0.87 | 12% | 0% | 161.6%/yr | — | 0.869 |
| Every address stakes its whole free balance | R1 | ×1.00 | — | 54% | 0% | 0 | 20.2× | 0.946 |
| | R2, α 0.5 | ×1.00 | — | 26% | 0% | 0 | 0.69× | 0.850 |
| | R2, α 0.8 | ×1.00 | — | 10% | 0% | 0 | 0.86× | 0.862 |

Findings:

1. **The PoC rule needs two fixes.** Unstaked voters lose all vote income (82% of farming income) as soon as anyone in their block stakes; when few stake, up to a third of the vote pool goes unpaid; and because weight is absolute stake, stakers with more AI3 earn up to 59 times more per terabyte, raising the income Gini from 0.87 to 0.95–0.98. This is the outcome coca's question anticipated.
2. **A base share and a per-vote density cap fix both.** With `α = 0.8`, unstaked farmers keep at least about 80% of today's vote income, at most 6–12% of the pool moves, nothing goes unpaid, stakers at the same stake per terabyte earn the same per terabyte whatever their size, and concentration is no worse than the space distribution. `α = 1` reproduces today exactly, which gives governance a clean off switch.
3. **The yield is a transfer.** No AI3 is created; stakers' extra income is paid by unstaked voters in the same blocks. Its rate falls as the staked share of space rises (at `α = 0.8`, stakers holding one year of income: 162%/yr when they hold 7% of the space, 27% at 42%, 8% at 71%), so participation should settle where this yield meets the holding cost of AI3.
4. **When everyone stakes, nothing is gained on average**, but income shifts toward addresses whose balance is large relative to their space: with the density cap, from large to small farms in this sample (0.69× to 0.86× per terabyte), because the smaller addresses hold more AI3 relative to their space.

## Limitations

- One week, every 50th block; small farmers are under-sampled, and an address can be a pool.
- Space shares are estimated from solution counts; votes per block are drawn from the sample; stakes are fixed, not an equilibrium of farmer behaviour.
- Free balance is only a proxy for what holders would stake.
- Block rewards and the proposer's tax are not re-weighted (as in AIP-1); only the vote pool is.
