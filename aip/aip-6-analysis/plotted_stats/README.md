# AIP-6 Plotted and demotion tests: Monte Carlo (open question 2)

`sim.py` simulates the tests of AIP-6 Sections 5.4–5.5 as currently specified, and two stricter variants, across blob sizes, live-set sizes, and the rate at which data slots are filled after a blob becomes `Live`. Output: `sim_output.txt` (1,000 trials per row, one-year horizon, a test every era of 3.43 hours from `T_min` = 2 eras).

## Model

- **Hits.** Hits on a blob from slots filled since it became `Live` are Poisson with mean `ρ · μ`. `μ` is the expected-hit count the chain accumulates from solution versions, and `ρ` the true relative replication. Each segment receives `μ / n`.
- **Evidence rate.** Expected hits per day are `72,000 · f(t) · n / N`, with `f(t) = min(1, g · t)`. Here `g` is 5%/day (replotting bought by the replication charge) or 0.15%/day (the recent realized low).
- **Bounds.** One-sided exact Poisson bounds (Garwood), with the Wilson–Hilferty approximation.
- **Rules.**
  - **current** (AIP-6 today): `Plotted` if the blob's lower bound of `ρ` (ε_P = 10^-3) is at least ρ_P = 0.5 and every segment has at least `h_seg` = 1 hit; `Demoted` if the blob's or any segment's upper bound (ε_D = 10^-6) is below ρ_D = 0.25.
  - **A:** current, plus every segment's lower bound (10^-3) at least 0.6. A segment needs 128 of its 256 pieces (`ρ_j ≥ 0.5`) to be recoverable.
  - **B:** current, plus every segment's lower bound (10^-4) at least 0.7, and demotion if any segment's upper bound is below 0.6.
- **Cases.**
  - honest blobs with `ρ` = 1, and with `ρ` = 0.8 (20% of fetches failing);
  - **one segment with 129 of its 256 pieces withheld**, so that it cannot be reconstructed (`ρ_j` = 127/256);
  - a fully withheld blob.

## Findings

"Current" below means AIP-6's rule before it split `Plotted` from `Recoverable`. AIP-6 now keeps that blob-wide rule for `Plotted`, which shows replication only, and adopted rule A's per-segment condition as `Recoverable`, which value-bearing data waits for.

1. **The current rule lets an unrecoverable segment become `Plotted`.**
   - With one segment 129/256 withheld, blobs of 8 or 64 segments became `Plotted` in **100% of trials**, after a median of 5–46 days.
   - The blob-level bound barely moves, because one segment of 8 or 64 is missing about half its hits. `h_seg` = 1 is met long before.
   - Per-segment demotion at ρ_D = 0.25 can never fire for `ρ_j` ≈ 0.5.
   - A single-segment blob is wrongly `Plotted` in 1.2–1.9% of trials, because ρ_P = 0.5 sits at the recoverability edge and the test repeats every era.
   - Applications that wait for `Plotted` before relying on data (AIP-6 Section 5.1) would then rely on data that cannot be recovered.
2. **A per-segment bound fixes it but needs about 40 expected hits per segment.**
   - Rule A never accepted the partially withheld blob for `n` ≥ 8, and did so in at most 0.3% for `n` = 1.
   - But honest blobs take much longer: for 64 segments at `N` = 10,000, 29 days at fast filling and 160 days at the realized low, against 5 and 29 days under the current rule.
   - **At `N` = 541,000 (AIP-3 capacity), honest 8- and 64-segment blobs essentially never reach `Recoverable` (rule A), or pass rule B, within a year.** A segment receives only 0.13 hits a day at `f` = 1.
3. **Demotion of a partially withholding blob** needs a per-segment rule (B). It then took about 160 days at fast filling, and did not happen within a year when filling was slow.
4. **Full withholding is demoted** in 2–106 days, except for single-segment blobs at `N` = 541,000, where evidence is too slow. Stage 2 sampling (AIP-7) is what stops fully withheld blobs, before `Live`.
5. **Honest blobs were never demoted** in any scenario. The demotion side is safe.

## What this means for AIP-6

- **Separate "replicated" from "recoverable".**
  - The current blob-level rule shows replication. It is fast and safe for ordinary data, but it does not show recoverability.
  - Recoverability needs per-segment evidence (rule A). Solution hits provide it only slowly once the live set is large.
- **Value-bearing data needs another recoverability signal at scale.** Options:
  - **(a) Keep Data Domain replicas** (or the writer's custody) until the per-segment rule passes, as Route C does. It is slow but safe.
  - **(b) Add a recoverability audit.** A per-segment sampling of pieces by randomly assigned farmers, faster than waiting for solution hits.
  - **(c) Rely on AIP-7 sampling at `Live` plus replication.** This alone fails against an adversary that serves samplers but withholds whole pieces from plotters.
- **Parameters.**
  - With the per-segment rule, a blob-level ρ_P = 0.5 is no longer the recoverability gate.
  - Single-segment blobs need either the per-segment bound or ρ_P ≥ 0.6, to avoid the 1–2% false acceptance caused by testing every era.

## Limitations

- **Independent Poisson hits per segment.** Correlation from farmers holding several pieces of a segment would widen the variance.
- **Approximate bounds.** Wilson–Hilferty bounds are used in place of the exact integer bound the runtime would use.
- **One-year horizon.**
- **Constant `ρ`.** In reality, `ρ` of an honest blob can drift with churn.
