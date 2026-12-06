# AIP-7 fork choice under selective availability: event simulation

This answers AIP-7 open question 3 (`T_retry` and fork choice under selective serving) and is the event simulation of PoC-4 step 4 ([`poc-4-design.md`](../poc-4-design.md), Section 7). Script: [`sim.py`](./sim.py). Raw results: `grid.csv`, `grid2.csv`, `margin.csv`, `margin2.csv`, `tretry.csv`.

## Model

- A block `B` contains `mark_live` for a blob. The adversary (share `α` of block production) authors it and always builds on `B`'s side.
- Honest nodes are two classes with identical views inside each class:
  - **C** (convinced, share `q` of honest power) found the blob available.
  - **U** (unconvinced, the rest) did not. For U the blob becomes available at time `τ`: adversary release, reconstruction, or a slow sampler that succeeds on retry. `τ` = ∞ means never.
- Block production is Poisson with a mean block time of 6 s, and each class sees blocks created at least `d` seconds ago (1 s; 3 s in the latency runs).
- Fork choice is the longest valid chain. A pending block gets no weight and is not built on.
- A node archives the block `K` = 100 below its head. Once it has archived a block at or above `h(B)` it is locked to that side for good.
- Outcome of a run:
  - **split**: C and U archived conflicting blocks. This is the failure AIP-7 must exclude.
  - **agree**: both classes archived the same side.
  - **stalled**: a class has not archived past `h(B)` after 1,500 blocks. This is a liveness cost, not a safety failure.
- Grid: `α` ∈ {0, 0.1, 0.25, 0.33} × `q` ∈ {0.1, …, 0.9} × `τ` ∈ {8 s, 31 s, 200 s, 400 s, 1,200 s, ∞}, with 1,000 runs per cell. `T_retry` = 60 blocks (360 s) unless swept.

## Rules compared

| Rule | Description |
|---|---|
| **R0** | AIP-7 as written. After `T_retry`, `B` is invalid for good. Archiving is never past a pending block, and otherwise normal. |
| R0g | R0 plus R1's guard (b), without re-admission. |
| R1 | (a) **Re-admission**: after `T_retry`, `B` gets no weight and is not built on, but the node keeps sampling and re-admits it when the blob becomes available, unless the node has already archived the other side. (b) **Guard**: the node does not archive past `h(B)` on a branch without `B` unless that branch is heavier than the rejected one by a margin `m` (6 blocks). |
| **R2** | R1 plus (c). A node that has seen the rejected chain at archiving depth while it was not lighter by more than `m` never archives a branch without `B` past `h(B)`. This holds even after re-admission. The node keeps producing blocks, and its archiving waits until it can follow `B`. |

## Results

Share of runs that split (permanent conflicting archives among honest nodes), 1,000 runs per cell:

| `α` | `q` | R0, `τ` = ∞ | R0, `τ` = 400 s | R1, `τ` = ∞ | R2, any `τ` |
|---|---|---|---|---|---|
| 0 | 0.4 | 0% | 0% | 0% | 0% |
| 0 | 0.5 | 11.8% | 12.1% | 5.4% | 0% |
| 0 | 0.6 | 58.7% | 60.1% | 0.1% | 0% |
| 0 | 0.9 | 98.8% | 97.8% | 0% | 0% |
| 0.1 | 0.4 | 3.5% | 3.4% | 4.1% | 0% |
| 0.1 | 0.5 | 36.9% | 39.6% | 0.2% | 0% |
| 0.25 | 0.25 | 1.4% | 1.2% | 0.7% | 0% |
| 0.25 | 0.4 | 41.9% | 42.2% | 0.1% | 0% |
| 0.33 | 0.25 | 23.2% | 21.7% | 5.9% | 0% |
| 0.33 | 0.4 | 67.8% | 69.9% | 0% | 0% |

Totals over the grid (168,000 runs per rule):

| Rule | Runs that split | Stalled, `τ` = ∞ | Stalled, `τ` finite |
|---|---|---|---|
| R0 | 40,449 | 685 | 1,379 (no class reached archiving within the horizon; these would split later) |
| R0g | 520 | 14,045 | 27,905 |
| R1 | 166 | 14,014 | 0 |
| **R2** | **0** | 14,181 | 4 |

R2 also had 0 splits in 144,000 latency and margin runs (`d` = 1 or 3 s, `m` = 0, 2 or 6, at the balance points).

## Findings

1. **`T_retry < K` does not prevent an irreversible split.** It only bounds how long a node waits before treating `B` as invalid. If the side that has the data (`α` plus the convinced share of honest power) is about as heavy as the rest or heavier, convinced nodes archive `B`, and unconvinced nodes, which treat `B` as invalid, archive their own chain.
   - Under R0 this happens in 12% of runs with no adversary at all and half of honest nodes convinced, in 59% with 60% convinced, and in 42% with `α` = 0.25 and 40% of honest nodes convinced.
   - Sweeping `T_retry` from 20 to 300 blocks does not change the split rate when the data never reaches the unconvinced nodes (`tretry.csv`).
   - `T_retry` only decides whether data that arrives late can still be accepted, i.e. whether `τ` is less than `T_retry` × 6 s.
2. **Fast transient failures are harmless under every rule.** With `τ` = 8 s or 31 s (the honest and silent-custodian verdict times measured in PoC-4 step 2), no run split, and views agreed again within about `τ`.
3. **R2 is safe in every case simulated.** It had no split in 312,000 runs, including with 3 s propagation delay and margin 0.
   - Re-admission keeps a slow or late-served node from rejecting a blob for good.
   - The guard keeps a node from finalizing a branch without `B` while the chain with `B` might be finalized by others.
4. **R2's cost is a stall, and only when the convinced side was competitive and the data never arrives.**
   - With `τ` = ∞ at the balance points, 10–40% of runs stall the unconvinced class.
   - With data that reaches them within 20 minutes, 4 runs out of 140,000 stalled, and none in the 400-second runs.
   - A stall ends when the blob becomes available to the node, at which point it follows `B`.
   - An adversary acting almost alone (`q` ≤ 0.1, `α` ≤ 0.33) causes a stall in at most 0.7% of runs (`margin2.csv`), so the stall is not a cheap liveness attack. It needs a large convinced honest share, which in turn needs the adversary to be all custodians of the rows those nodes sample.
5. **`T_retry` becomes a liveness parameter.** Under R2 it sets how soon an unconvinced node may finalize a branch without `B` once that branch has clearly won. Safety comes from the guard, not from `T_retry < K`.

## Proposed change to AIP-7 Section 4

- **Re-admission:** after `T_retry`, a pending block is treated as invalid for fork choice, but the node keeps sampling the blob and re-admits the block when the blob becomes available, unless the node has already archived a conflicting block.
- **Archiving guard:** a node MUST NOT archive past `h(B)` on a branch that excludes a block `B` rejected only for availability, if it has seen the chain through `B` at archiving depth (`K` blocks above `h(B)`) while that chain was within `m` = 6 blocks of the node's own, or while it was heavier. In that case the node keeps building blocks, holds its archiving point, and keeps sampling.
- **Status of `T_retry`:** it bounds how long a block can be pending. It is not a safety mechanism.

## Limitations

- Two classes of honest nodes with identical views, rather than per-node views. A balancing adversary that splits the convinced class with per-node timing is not modelled.
- Only one contested block. Several overlapping `mark_live` blocks are not modelled.
- Block weight is block count; Subspace's solution-range weighting is not modelled.
- `q` is an input here. What share of honest nodes an adversary can convince with selective custodians comes from PoC-4 step 3's measurements.

## 中文摘要

- **问题**：AIP-7 的“有效性待定”规则加上 `T_retry` = 60 < `K` = 100，能否避免不可逆的归档分叉？
- **结论一**：不能。只要能拿到数据的一方（攻击者份额 `α` 加上被说服的诚实节点）与其余部分相当或更重，被说服的节点会归档 `B`，未被说服的节点在 `T_retry` 后把 `B` 判为无效并归档自己的链，造成永久分叉。
  - 没有攻击者、一半诚实节点被说服时，12% 的运行出现分叉；60% 被说服时为 59%；`α` = 0.25 且 40% 被说服时为 42%。
  - 把 `T_retry` 从 20 块调到 300 块，分叉率不变；`T_retry` 只决定晚到的数据还能否被接受。
- **结论二**：暂时的抽样失败（8 秒、31 秒，即 PoC-4 第 2 步测得的诚实和部分保管者沉默时的判定时间）在任何规则下都不会分叉。
- **修正（R2）**：
  - 重新接纳：`T_retry` 后不给 `B` 权重、不在其上出块，但继续抽样，数据可得时重新接纳（除非已归档另一侧）；
  - 归档保护：若节点曾看到含 `B` 的链在归档深度、且不比自己的链轻 `m` = 6 块以上，就永不在不含 `B` 的分支上越过 `h(B)` 归档，只继续出块并等待数据。
- **效果**：R2 在 312,000 次运行中（含 3 秒传播延迟、`m` = 0）分叉 0 次。代价是在被说服一方势均力敌且数据始终不到时，未被说服的一方暂停最终确定（平衡点 10–40% 的运行），数据到达后即恢复；数据在 20 分钟内到达时，140,000 次中只有 4 次停顿。攻击者几乎单独行动（`q` ≤ 0.1，`α` ≤ 0.33）时停顿不超过 0.7%。
- **建议**：AIP-7 第 4 节采用重新接纳和归档保护；`T_retry` 只是活性参数，安全性来自归档保护。
- **局限**：诚实节点按两类建模；只有一个争议区块；权重按块数；被说服比例 `q` 有多大要看 PoC-4 第 3 步对选择性保管者的测量。
