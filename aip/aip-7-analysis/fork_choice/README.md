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

## Second round: per-node simulation (`sim2.py`)

`sim2.py` simulates each of 64 honest nodes on its own: a propagation delay uniform in 0.5–3 s, its own verdict time, and its own archiving, modelled as the chain it archived and the height. Inputs come from PoC-4 step 3 ([`das_testnet/step3/selective*`](../das_testnet/step3/)): convinced nodes decide 3.4–9.8 s after the block; unconvinced ones get the data at `τ` plus 3–10 s of sampling, or never. A split is two honest nodes whose archived chains conflict.

```bash
python3 sim2.py measured 500 > sim2_measured.csv
python3 sim2.py multi 150 > sim2_multi.csv     # or one rule at a time: python3 sim2.py multi 150 R3
```

**Measured inputs, one contested block** ([`sim2_measured.csv`](./sim2_measured.csv), 168 cells × 500 runs; produced by the first version of `sim2.py`, whose per-block locking is equivalent to the fork-point model for one contested block). Convinced share `q` 0.07 and 0.17 with the data never arriving (a colluding writer), and 0.5, 0.75, 0.88 with the data arriving after `τ` = 60, 300, 1200 s or never (recoverable data served to a favoured half); adversary 0.1–0.33, static or balancing.

| | R0 (AIP-7 as first written) | R2 (re-admission and guard) |
|---|---|---|
| splits, `q` ≥ 0.5, `τ` ≥ 1200 s, static adversary | 23–83% of runs | 0 |
| splits, `q` = 0.17, never, `α` = 0.33 | 5% | 0 |
| splits, all 42,000 runs | 3,563 | **0** |
| stalls, data within 20 min | 0 | 0 |
| stalls, data never, `q` ≥ 0.5 | (splits instead) | 25–87% of runs, 7–35% of nodes |

The balancing adversary (half of its convincible nodes at first, the rest released one by one whenever the chain through `B` falls behind, and its own blocks on the lighter side) caused fewer splits than the static one. A stronger adaptive strategy is not ruled out.

**Three contested blocks** ([`sim2_multi.csv`](./sim2_multi.csv), 72 cells × 150 runs per rule): blocks 30 s apart, stacked on one chain or each on the chain without the others, with independent or identical convinced sets; `q` 0.17, 0.5, 0.75; data at 300 s or never.

| Rule | splits | stalled runs |
|---|---|---|
| R0 | 2,396 of 10,800 | 557 |
| R2, guard worded as "never archive past `h(B)` on a branch without `B`" | **333** of 10,800 | 2,593 |
| R3, guard keyed to the fork point with the chain through `B` | **0** of 10,800 | 2,593 |

With several contested blocks, a node's branch can conflict with the chain through `B` below `h(B)`. In the stacked case: a node accepts `B2` but not `B3`, and follows a branch with `B1` only, because the chain through `B1` and `B2` is lighter. Archiving that branch past `h(B2)` excludes the heavier chain through `B3`, which it rejects only for `B3`, but the guard checks `h(B3)`. R3 never split and stalled in exactly the same runs as R2: it is strictly safer at no cost in liveness. AIP-7 Section 4 now states the guard with the fork point.

**Liveness rests on reconstruction.** No run stalled when the data arrived within 20 minutes; when it never does, the unconvinced nodes do not finalize. AIP-7 Section 5 now asks a reconstructor to start collecting rows as soon as a block marks a blob `Live` and its own sampling fails.

The third round (below) found two things about these results. `sim2.py`'s R2/R3 code lifts the guard when a node re-admits `B`, whereas AIP-7 words it to persist. And the zero splits hold against the static and balancing adversaries, not against the adaptive ones.

## Third round: measured healing times and adaptive adversaries (`sim3.py`)

[`sim3.py`](./sim3.py) takes the healing times measured in PoC-4 step 4 ([`das_testnet/step4`](../das_testnet/step4/README.md)) and adds adversaries that see every node's state. It also reports how long the guard delays finality. Raw results: `sim3_control.csv`, `sim3_measured3.csv`, `sim3_adaptive.csv`, `sim3_margin3.csv`, `sim3_halt.csv`.

```bash
python3 sim3.py control 300   > sim3_control.csv
python3 sim3.py measured3 500 > sim3_measured3.csv   # or one rule per process: python3 sim3.py measured3 500 R5h
python3 sim3.py adaptive 400  > sim3_adaptive.csv    # or: python3 sim3.py adaptive 400 R5h jump
python3 sim3.py margin3 400 R3p,R4,R5,R5h > sim3_margin3.csv
python3 sim3.py halt 400 R3p,R5,R5h > sim3_halt.csv
python3 sim3.py trace 5 rush1 R3p 0.33 0.5 never     # one run, event by event
python3 sim3.py trace adaptive:153 jump R5 0.33 0.17 never   # replay run 153 of an adaptive cell
```

Every cell has its own seed, so a table split across processes by rule (as the CSVs were made, 4 cores) is identical to a single run. `sim2.py` and its tables are unchanged.

### Method

- **One contested block, two chains.** `B` is the block that marks the blob `Live`, created at t = 0 on the fork point. Every one of 64 honest nodes is simulated on its own, as in `sim2.py`: delay uniform in 0.5–3 s, convinced nodes decide 3.4–9.8 s after `B`, and blocks are Poisson with a 6 s mean.
- **Event by event.** A node re-evaluates fork choice, guard and archiving on every block arrival, every data arrival and at `T_retry`. `sim2.py` re-evaluated all nodes only when a block was created, so two blocks that arrived between two creations looked simultaneous. The order of arrivals is what the timing attacks below exploit.
- **Adversary.** It may deliver its own blocks directly to chosen nodes 0.05 s after release. Every other node gets them by honest relay, its delay after that. Honest nodes relay every block, including blocks that are pending for them. The adversary may mine on private branches, and may give the data to any node at any moment (it holds the data).
- **Validation against `sim2.py`** (same static and balancing adversaries, 200 runs per cell). R0, `α` = 0.33, `q` = 0.5, data never: 66% of runs split (`sim2`: 69%). R3: 72% of runs and 36% of nodes stalled (71%, 35%). R0, `q` = 0.17: 5.5% split (5.4%).
- **Healing time `τ`**, mapped from step 4. In the simulation `B` is the `mark_live` block, so "after `mark_live`" is `τ` itself.
  - `recon`: trigger at `mark_live` (step 4 runs `A1`, `A2`, `AF1`, `AP1`). Per run, `τ` is uniform in 140–335 s. Unconvinced nodes heal in a burst that ends at `τ`: node `i` heals at `τ`(1 − 0.15`u`), with `u` uniform in 0–1.
  - `early`: early start (runs `E1`, `E2`). Every node has the data 139–234 s after the verdicts, that is, 9.8 s + `U`(139, 234) s after `B`. This is conservative: in AIP-7 the `Live` block comes `D_s` = 100 blocks after `Pending`, so the real `τ` is 0 and no node ever has a pending `Live` block.
  - `never`: `τ` = ∞. This covers no reconstructor, and unrecoverable data (runs `B1`, `B2`). Only the adversary can still hand out the data.
- **Convinced shares** `q`: 0.5, 0.75, 0.88 for recoverable data served selectively (steps 3 and 4: 24–28 of 48 in step 4). 0, 0.07, 0.17 for unrecoverable data (step 3; step 4 measured 0 and 10 of 48).
- **Rules.** With one contested block the fork point is `B`'s parent, so `sim2`'s R2 and R3 coincide.

| Rule | Description |
|---|---|
| R0 | AIP-7 as first written. |
| R3 | `sim2.py`'s R2/R3 **as implemented there**: re-admission, and the guard with `m` = 6. The code consults the guard only while `B` is rejected, so re-admitting `B` lifts it. |
| R3p | R3 as AIP-7 Section 4 **words it**: the guard holds "even after re-admitting `B`". |
| R4 | R3p, plus the margin for every node: no node archives past the fork point while the other chain is heavier or within `m`, whether or not `B` is valid for it. |
| R5 | R4, plus the guard for every node and for both chains. A node that has seen either chain at archiving depth while it was heavier than the other or within `m` of it never archives past the fork point on a branch without that chain. |
| **R5h** | R5, plus a node archives past the fork point only after its archiving condition has held without interruption for `H` = 12 s (twice the 3 s relay bound of the model). |

- **Adversaries.** `static` and `balance` are those of `sim2.py`. The adaptive ones know every node's view, guard flags and archive.

| Strategy | What it does | Aimed at |
|---|---|---|
| `overtake` | Keeps the chain through `B` ahead (own blocks, data to one more unconvinced node whenever that chain falls behind) until some node archives `B`. Then all its blocks go to the other side. When that side leads by more than `m`, it gives the data to every node. | a guard lifted by re-admission (R3) |
| `rush1` | Keeps the chain through `B` publicly ahead, so convinced nodes follow it and unconvinced ones extend the other. Publishes its own blocks on the other side up to one below, and keeps the rest private. When both chains reach archiving depth, it delivers, at one instant, its private block on `B`'s side to half of the convinced nodes and its private stash on the other side to the rest. | nodes without a margin (R0–R3p) |
| `rushm` | `rush1`, with each half seeing its side ahead by `m` + 1. | R4, R5 |
| `flip` | When the chain through `B` first becomes archivable under R4 (at depth, ahead by `m`), delivers one more block of the other side to the slower half of the convinced nodes, so that they see `B`'s lead as `m` − 1. Then all its blocks go to the other side, and it withholds the data until that side leads by `m`. | a margin without persistence (R4) |
| `jump` | `flip`, with the overtaking side kept private and delivered to the held nodes in one piece once it leads by `m` + 1. They never see it within `m`, and if it arrives before `B`'s depth block reaches them, they have not seen `B` at depth either. | R5 |

- **Grid and metrics.**
  - `measured3`: rules × `static`/`balance` × `α` ∈ {0.1, 0.25, 0.33} × (`q` ∈ {0.5, 0.75, 0.88} with `recon` and `early`, `q` ∈ {0, 0.07, 0.17} with `never`). 500 runs per cell.
  - `adaptive`: rules × 5 strategies × `α` ∈ {0.1, 0.25, 0.33, 0.4} × `q` ∈ {0.17, 0.5, 0.75, 0.88} × {`recon`, `never`}. 400 runs per cell. **`α` = 0.4 is a stress point**, outside AIP-7's assumptions.
  - A run **splits** when two honest nodes archive different sides.
  - A node is **stalled** if it has not finalized `h(B)` after 700 blocks (4,200–6,300 s).
  - A node is **held** if it finalized `h(B)` more than 60 s after the first honest node. Its **lag** (stall duration) is the difference.
  - The control (`α` = 0, every node convinced) finalizes `h(B)` at a median of 770 s and a p99 of 910–950 s.

### Results with the measured healing times

`sim3_measured3.csv` has 324 cells × 500 runs.

| Rule | splits, `recon` and `early` (18,000 runs) | splits, `never`, `q` ≤ 0.17 (9,000) | stalled runs, `never` | held nodes, `recon` and `early` |
|---|---|---|---|---|
| R0 | 0 | 23 (`α` = 0.33, `q` = 0.17, static) | 0 | 0 |
| R3 | 0 | 0 | 32 | 0 |
| R3p | 0 | 0 | 29 | 0 |
| R4 | 0 | 0 | 30 | 0 |
| R5 | 0 | 0 | 28 | 0 |
| R5h | 0 | 0 | 26 | 0 |

- **With measured reconstruction nothing splits, nothing stalls, and no node is held, under any rule.** That includes R0, because the slowest measured heal (335 s) still comes before `T_retry` (360 s). That margin is thin: R0 would split with a slower reconstructor.
- **Every node finalizes as if `B` had not been contested.** No node finalized `h(B)` more than 60 s after the first, so the guard's stall duration is zero. The median finality time is 733–1,088 s (control: 770 s). The spread comes from the adversary's blocks, which are wasted on the losing side or withheld, so the chain grows more slowly for everyone; the guard adds nothing. R5h's hold adds 12 s.
- **Why the guard never fires:** the data reaches everyone (at most 335 s) long before the chain through `B` is `K` blocks deep (about 700–1,000 s here). After that, all honest nodes follow one chain.
- **Data never, unrecoverable shares (`q` ≤ 0.17):** the guard rules stall 26–32 of 500 runs at `α` = 0.33, `q` = 0.17 (5% of nodes), and these stalls do not end. R0 splits in 23 runs instead.

### Results with adaptive adversaries

`sim3_adaptive.csv` has 960 cells × 400 runs. Runs that split, out of 24,000 (`recon`, `α` ≤ 0.33) or 8,000 (each other column):

| Rule | `recon`, `α` ≤ 0.33 | `recon`, `α` = 0.4 (stress) | `never`, `α` = 0.1 | 0.25 | 0.33 | 0.4 (stress) |
|---|---|---|---|---|---|---|
| R0 | 0 | 39 | 2,296 | 3,051 | 3,540 | 4,221 |
| R3 (`sim2`'s code) | 0 | 42 | 96 | 252 | 589 | 1,322 |
| R3p (AIP-7 as worded) | 0 | 51 | 0 | 2 | **21** | 194 |
| R4 | 0 | 14 | 0 | 18 | 72 | 492 |
| R5 | 0 | 5 | 0 | 0 | 4 | 69 |
| **R5h** | **0** | **0** | **0** | **0** | **0** | **0** |

Splits by strategy, data never, `α` = 0.33 (1,600 runs each):

| Rule | `overtake` | `rush1` | `rushm` | `flip` | `jump` |
|---|---|---|---|---|---|
| R3 | 351 | 111 | 112 | 5 | 10 |
| R3p | 0 | 12 | 2 | 1 | 6 |
| R4 | 1 | 3 | 1 | 50 | 17 |
| R5 | 0 | 0 | 0 | 0 | 4 |
| R5h | 0 | 0 | 0 | 0 | 0 |

R5h also had no split in `sim3_margin3.csv` (`rush1`, `flip`, `jump`; `α` = 0.33 and 0.4; `q` = 0.5 and 0.75; `m` = 6 and 12; 9,600 runs).

Stalls (runs with a node not final at the horizon, and the share of nodes):

| Rule | `recon`, `α` ≤ 0.33 | `recon`, `α` = 0.4 | `never`, `α` = 0.33 | `never`, `α` = 0.4 |
|---|---|---|---|---|
| R3 | 0 | 0 | 3,151 of 8,000 (7.2%) | 3,525 (7.8%) |
| R3p | 0 | 0 | 3,515 (9.7%) | 4,260 (12.5%) |
| R4 | 0 | 0 | 3,505 (9.7%) | 4,225 (12.6%) |
| R5 | 0 | 220 (2.4%) | 3,511 (11.5%) | 4,360 (22.4%) |
| R5h | 0 | 258 (3.1%) | 3,519 (12.8%) | 4,398 (26.8%) |

**How bad the stalls are** ([`sim3_halt.csv`](./sim3_halt.csv): the adaptive runs again with the same seeds, pooled over strategies and `q`, 8,000 runs per row):

| Rule | data, `α` | runs with a stall | at least half the nodes stalled | every node stalled | runs where nodes that have the data are stalled |
|---|---|---|---|---|---|
| R3p | never, 0.25 | 3,063 | 208 | 0 | 222 |
| R3p | never, 0.33 | 3,515 | 338 | 0 | 379 |
| R3p | never, 0.4 | 4,260 | 498 | 0 | 704 |
| R5 | never, 0.33 | 3,511 | 558 | 167 | 722 |
| R5h | never, 0.25 | 3,104 | 287 | 72 | 324 |
| R5h | never, 0.33 | 3,519 | 650 | **347** | 810 |
| R5h | never, 0.4 | 4,398 | 1,923 | 1,342 | 2,318 |
| R3p | recon, 0.4 | 0 | 0 | 0 | 0 |
| R5 | recon, 0.4 | 220 | 181 | 166 | 220 |
| R5h | recon, 0.4 | 258 | 247 | **233** | 258 |

- **Most stalls end when the data does.** Most stalled nodes are unconvinced nodes that never get the data.
- **Some stalls never end.** In the last column, nodes that have the data still cannot finalize, because the guard forbids the winning chain: 379 runs for R3p and 810 for R5h at `α` = 0.33.
- **R5 and R5h turn splits into network-wide halts.** Where R3p split in 21 of 8,000 runs at `α` = 0.33, R5h halted finality on every node in 347. With reconstruction, that happened only at the stress point `α` = 0.4, in 233 runs.

### What the adaptive adversaries found

1. **`sim2`'s R3 code lifts the guard at re-admission, and `overtake` splits it.** The code checks the guard only while `B` is rejected, but AIP-7 words it to hold "even after re-admitting `B`".
   - Trace: `python3 sim3.py trace 2 overtake R3 0.25 0.5 never`. 32 convinced nodes archive `B` at 907 s, when the chain through `B` is at 101 and the other at 56. The 32 unconvinced nodes have seen `B` at depth, so their guard has fired.
   - The adversary then builds on the other side, together with those 32 nodes, which never stopped extending it. That side overtakes, and at 1,832 s it leads 156 to 149. The adversary gives the data to everyone. The guarded nodes re-admit `B`, R3 forgets their guard, and they archive the heavier side: 32 against 32.
   - Under R3p, R4, R5 and R5h the same run does not split. The 32 nodes stall **for good**, although they have the data: the heavier chain lacks `B`, and the guard forbids archiving it.
   - So the claim that a stall lasts "only until the data reaches them" (AIP-7 Security considerations) is wrong once the chain without `B` wins. `sim2`'s zero for R3 holds only against its weaker adversaries.
2. **AIP-7 as worded (R3p) splits under `rush1`.** With the data withheld, it split in 21 of 8,000 runs at `α` = 0.33, 12 of them (of 1,600) under `rush1`. With reconstruction it split in none at `α` ≤ 0.33.
   - Minimal trace (`python3 sim3.py trace 5 rush1 R3p 0.33 0.5 never`, 1,310.59 s):
     - The public chains are at 99 (without `B`) and 100 (with `B`). 50 convinced nodes follow `B`'s chain; 14 unconvinced nodes extend the other.
     - The adversary holds two private blocks on the side without `B` (100, 101) and one on `B`'s side (101).
     - It sends its `B`-side block to the 25 fastest convinced nodes and the other stash to the other 39 nodes, at one instant.
     - Each convinced node sees its own side at archiving depth (101) and strictly heavier, and archives it within 0.05 s: 25 against 25. The 14 unconvinced nodes are blocked by the guard.
   - The guard protects only nodes that lack the data. A node that has the data applies plain longest-chain archiving at depth `K`. That is safe when honest nodes converge on one chain. It is not safe when a persistent availability partition keeps two chains within a block or two of each other all the way to depth: the unconvinced nodes keep extending one side while everyone else follows the other.
   - The same split also happened without a deliberate rush: one `overtake` run (`α` = 0.4, `q` = 0.17) split 18 against 4 in a natural race in which both chains reached depth within 2 s.
3. **A margin for every node (R4) stops `rush`, but `flip` splits it.**
   - `flip` holds the slower convinced nodes at a lead of `m` − 1 while the others archive at `m`. Then the side without `B` overtakes by `m`, and the held nodes archive it.
   - That gave 50 of 1,600 runs at `α` = 0.33, and 3 of 1,600 even with reconstruction at `α` = 0.4.
   - A margin needs persistence: a node that was held because the other chain was close must never archive that chain's opponent.
4. **The persistent, symmetric guard (R5) still splits under `jump`:** 4 of 8,000 runs at `α` = 0.33, and 69 at 0.4 (stress), when the data never arrives.
   - Trace (`python3 sim3.py trace adaptive:153 jump R5 0.33 0.17 never`, which replays run 153 of that cell): at 1,491.47 s the fast group sees `B`'s chain at depth 101 against 95 and archives it (21 nodes).
   - 1.2 s later, before `B`'s depth block has reached the slow group, the adversary delivers to it a side that is at 108. That group has not seen `B` at depth, so its guard has not fired, and it archives the other side (27 nodes).
   - This needs a view gap of about 2`m` + 2 blocks within one relay delay. The side without `B`, extended by the unconvinced nodes and the adversary, outgrows the side with `B`, and the adversary shows it only to the slow group.
   - A larger margin does not remove it. In the same `margin3` cells, `m` = 12 split 0 runs at `α` = 0.33 (against 2 with `m` = 6) and 37 at 0.4 (against 58).
5. **R5h closes that gap.** A node archives only after its condition has held for `H` ≥ 2 × the relay bound. By then it has seen every block that any honest node saw `H` − Δ earlier.
   - For a split, the two groups' views would have to stay more than 2`m` + 1 blocks apart for the whole hold. That needs private stashes on both sides that grow by more than 2`m` + 1 blocks in every 2Δ window.
   - R5h had no split in 64,000 adaptive runs (`α` up to 0.4), 9,600 `margin3` runs and 27,000 `measured3` runs.
   - Its cost is 12 s of finality, and more stalls when the data never arrives: 12.8% of nodes against 9.7% for R3p at `α` = 0.33.
6. **The cost of a safe rule is a permanent stall, and with R5/R5h the stall can be network-wide.**
   - A node that saw the two chains within `m` at depth never finalizes that fork, even with the data. In the `rush1` trace above, R5 leaves all 64 nodes stalled. The table above counts how often.
   - All of this needs the data withheld from part of the network past archiving depth: no reconstructor, unrecoverable data that a colluding writer hands out, or a reconstructor slower than about 770 s. It also needs an adversary with a quarter to a third of block production.
   - With reconstruction at the measured speed, no rule from R3 on split, stalled or held any node at `α` ≤ 0.33. The rules differ only when the data is withheld past depth, and only at a large `α`. There, AIP-7 as worded splits rarely (21 of 8,000 runs at `α` = 0.33) and R5h halts finality more often (347 of 8,000).
   - Choosing between them is a protocol decision. R5h never split in this model, but a halt needs an out-of-band recovery; R3p is cheaper in liveness but not safe against a timing adversary.

### Proposed AIP-7 wording (Section 4, replacing the archiving-guard bullet)

If safety is to come first (R5h):

> **Archiving guard.** Let `B` be a block that marks a blob `Live`, and `F` the last block that the chain through `B` shares with a branch without `B` (the fork point). Every node applies the guard to that fork, whether or not the blob is available to it:
> - It MUST NOT archive past `F` while the other chain is heavier than its own or within `m` = 6 blocks of it.
> - Once it has seen either chain at archiving depth (`K` blocks above `F`) while that chain was heavier than the other or within `m` of it, it MUST NOT archive past `F` on a branch without that chain, even after re-admitting `B`. A node that saw the two chains within `m` of each other at depth therefore does not archive past `F`.
> - It archives past `F` only after the conditions to do so have held without interruption for `H` = 12 s, at least twice the block propagation bound.
>
> With several contested blocks, the fork point can lie below `h(B)`. A node that holds its archiving point keeps producing blocks on the heaviest valid chain and keeps sampling.

And in Security considerations, replace "only until the data reaches them" with:

> A stall ends when the data reaches the node and the chain through `B` leads by more than `m`. If the chain without `B` wins after the guard fired, the node does not finalize past the fork point at all, and recovering it needs an out-of-band decision (operator or social). Safety assumes block propagation within `H`/2. If the data is withheld from part of the honest nodes until archiving depth, an adversary with a third of block production can force such a halt on every node (simulation: 4% of runs at `α` = 0.33). Reconstruction that delivers the data before archiving depth removes both the halts and the splits for `α` ≤ 0.33 (PoC-4: 137–335 s, against about 770 s to depth).

Smaller changes, needed whichever rule is chosen:
- State that the guard is checked after re-admission: an implementation that lifts it, as `sim2.py`'s did, splits under the `overtake` strategy (351 of 1,600 runs at `α` = 0.33).
- Replace the Security considerations claim that the guard stalls nodes "only until the data reaches them", as above. Also replace the claim that no split occurred in 52,800 runs: that holds for the static and balancing adversaries only.
- Make reconstruction finish before archiving depth a stated requirement, not only a liveness aid. It is what removes the attacks at `α` ≤ 0.33. The measured 137–335 s also stays under `T_retry` × 6 s = 360 s, but only just.


## Limitations

- Block weight is block count; Subspace's solution-range weighting is not modelled.
- Natural forks between honest nodes are not modelled: honest blocks extend the author's head, and only contested blocks create branches.
- The first two rounds' adversaries were simple (static, balancing). The third round's adaptive strategies are scripted heuristics, written against each rule, not an optimal adversary. That none of them split R5h is evidence, not proof.
- Nodes have equal power; the 64 honest nodes stand for the honest network.
- The first round used two classes of identical honest nodes; the second and third rounds model each node.
- Third round only:
  - One contested block.
  - Forks inside one side are merged by height.
  - Each node's relay delay is fixed, uniform in 0.5–3 s, and the adversary's direct delivery takes 0.05 s. A real network has heavier tails, so R5h's `H` must exceed the real propagation bound, not the model's.
  - The adversary can give the data to any node at any instant. For unrecoverable data this is stronger than measured: in step 3, honest custodians refused the segment, and at most 17% of honest nodes were convinced.
  - Reconstruction time is drawn between the measured extremes and cannot be delayed by the adversary. If it could be delayed past archiving depth, for example by attacking reconstructors, the case is `never`.
  - Stalls are counted at a horizon of 700 blocks. Whether a stalled node ever finalizes is argued from the rule, not simulated.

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
- **第二轮（逐节点）**：64 个诚实节点各自建模（传播延迟 0.5–3 秒、各自的判定时间和归档），输入取 PoC-4 第 3 步实测：数据可恢复但只服务一半诚实节点时被说服 50–88%，与写入者合谋时 0–17%。单个争议区块 42,000 次运行中 R2 分叉 0 次（原规则 3,563 次）；数据 20 分钟内到达时没有停顿，永远不到时 25–87% 的运行有节点停止最终确定。
- **三个争议区块**：归档保护若按 `h(B)` 判断，10,800 次中分叉 333 次，因为分支可能在低于 `h(B)` 处就与含 `B` 的链冲突；改为按与该链的分叉点判断后分叉 0 次，停顿完全相同。已写入 AIP-7 第 4 节。
- **活性靠重建**：停顿只能靠数据到达结束，AIP-7 第 5 节要求重建者在区块标记 `Live` 而自己抽样失败时自动开始收集行。
- **第三轮（`sim3.py`，实测治愈时间与自适应攻击者）**：每个节点在每次收到区块时重新判断（攻击者可利用到达顺序），只有一个争议区块。
  - 治愈时间取 PoC-4 第 4 步实测：在 `mark_live` 触发时 `τ` 在 140–335 秒均匀分布；提前触发时为判定后 139–234 秒（保守，实际 `τ` = 0）；没有重建者或数据不可恢复时 `τ` = ∞。
  - 攻击者知道所有节点的状态，可以把自己的区块直接、定时地交给任意节点，可以私下出块，也可以随时把数据给任意节点。
- **实测治愈下**：108,000 次运行中（`recon` 与 `early`），任何规则（包括 R0）都没有分叉、没有停顿，也没有节点比第一个节点晚 60 秒以上才最终确定 `h(B)`。最慢的治愈 335 秒仍早于 `T_retry`（360 秒），远早于归档深度（约 770 秒）。自适应攻击者在 `α` ≤ 0.33 时也无法造成分叉（每条规则 24,000 次）。
- **数据被扣到归档深度之后（`never`）**：
  - `sim2.py` 的 R3 代码在重新接纳后不再检查保护，与 AIP-7 的措辞（“即使重新接纳 `B` 之后”）不符。`overtake` 攻击先让一部分节点归档 `B`，再让另一侧反超，然后把数据给所有节点，于是造成分叉：`α` = 0.33 时 1,600 次中 351 次。按 AIP-7 措辞实现（R3p）则不分叉，但这些节点永远停顿，即使数据已经到达。
  - AIP-7 按措辞（R3p）在自适应攻击下仍会分叉：`α` = 0.33 时 8,000 次中 21 次，其中 `rush1` 1,600 次中 12 次。被说服的节点没有余量保护，攻击者在两条链同时到达归档深度时，把各自一侧的私有区块交给两半被说服节点，两半各自归档。最小轨迹：`python3 sim3.py trace 5 rush1 R3p 0.33 0.5 never`。
  - 给所有节点加余量（R4）挡住 `rush1`，但挡不住 `flip`；保护对两条链、所有节点都持久（R5）后，`jump`（在中继延迟内把领先 2`m` + 2 块的一侧交给慢的一组）仍在 `α` = 0.33 时 8,000 次中分叉 4 次。
  - 再要求归档条件连续保持 `H` = 12 秒（至少两倍传播上界，R5h）后，64,000 次自适应运行、9,600 次余量运行和 27,000 次实测运行中分叉均为 0。
- **代价**：安全的规则把分叉变成永久停顿，R5/R5h 还可能让全网停止最终确定。`never`、`α` = 0.33 时，R5h 在 8,000 次中有 347 次全部节点停顿；R3p 没有全网停顿，但分叉 21 次。实测治愈下，`α` ≤ 0.33 时任何规则都没有停顿。
- **建议**（供合入 AIP-7）：
  - 若安全优先，第 4 节的保护改为 R5h：对所有节点、两条链都适用，持久，归档条件须连续保持 `H`。
  - 无论选哪条规则，都要明确保护在重新接纳后仍然有效，并改正“停顿只持续到数据到达”的说法：若不含 `B` 的链胜出，停顿是永久的，需要链外恢复。
  - 把“重建在归档深度之前完成”写成安全前提，而不只是活性手段。
  - `α` = 0.4 是压力点，超出 AIP-7 的假设。
