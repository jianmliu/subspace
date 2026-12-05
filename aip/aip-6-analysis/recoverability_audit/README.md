# AIP-6: a recoverability audit faster than waiting for solution hits

**Status: considered, not adopted.** AIP-6 specifies storage tickets (Section 5.4) for the same purpose. Tickets reach the same result, where `Recoverable` waits about as long as replication itself, at about 48 KB of tickets per segment, against 0.8–3.4 MiB of audit proofs here. This analysis is kept as an independent check of that conclusion and of the faking bound.

The per-segment `Recoverable` rule of AIP-6 Section 5.4 waits for solution hits: about 40 expected hits per segment. At AIP-3 capacity (541,000 live segments) that takes more than a year (`../plotted_stats/`). This directory designs and simulates a **recoverability audit**, which counts plotted copies of sampled pieces directly instead of waiting for them to win. Output: `sim_output.txt`.

## Audit

For each segment of a value-bearing blob, every era until the blob is `Recoverable`:

1. **Sampling.** The beacon picks `m` = 64 random piece positions of the segment.
2. **Proofs.** Any sector holding such a piece in a data slot may submit an **audit proof**. It is a solution for that piece at a beacon-chosen s-bucket, without the solution-range check: record commitment and witness, chunk and witness, a proof of space under `pos_seed_data`, and the data-slot witness, about 1 KB. Proofs come from distinct sectors, and only the first `c_min` per position count. Provers are paid from an audit fee that the writer prepays.
3. **Passing.** A segment passes in an era when at least `q` = 56 of its 64 positions have `c_min` proofs. The blob is `Recoverable` when all its segments have passed.
4. **Threshold.** `c_min = min(c_cap, max(c_floor, ⌈ρ_seg · E_copies⌉))`, with `ρ_seg` = 0.6, `c_floor` = 3, `c_cap` = 15. `E_copies` is the expected number of plotted copies of a piece filled since the blob became `Live`, estimated on chain from the measured plotting rate and the fill share.
5. **Start.** Audits start once `E_copies` reaches 6, so that most pass at the first attempt.

**Why `q` of `m` rather than all.** A segment withheld just enough to be unrecoverable has at most 127 of 256 pieces held. Then at least 56 of 64 random positions being held has probability 1.9 × 10^-10 per era. An honest segment meets 56 of 64 at almost every attempt, while requiring all 64 would make honest audits fail and repeat, multiplying proof traffic.

## Results (300 trials per row, one-year horizon)

| Blob | Live segments `N` | Fill rate | Honest blob `Recoverable`, median | Proofs per segment | False `Recoverable` with 129/256 withheld |
|---|---|---|---|---|---|
| 64 segments | 10,000 | 5%/day | **0.4 d** (per-segment hit rule: 29 d) | 809 (0.8 MiB) | 0 |
| 64 segments | 10,000 | 0.15%/day | **5.5 d** (hit rule: 160 d) | 1,824 (1.7 MiB) | 0 |
| 64 segments | 541,000 | 5%/day | **7.9 d** (hit rule: not within a year) | 2,160 (2.1 MiB) | 0 |
| 64 segments | 541,000 | 0.15%/day | 168 d (hit rule: not within a year) | 3,469 (3.4 MiB) | 0 |
| 1 segment | 541,000 | 5%/day | 5.3 d (hit rule: 181 d, 64% within a year) | 966 | 0 |

- **The audit removes the dependence on the live-set size.** Under the hit rule, evidence per segment shrinks as `1/N`. Under the audit, it depends only on how many copies exist.
- **What it cannot speed up is replication itself.** At the realized fill rate of 0.15% a day and full capacity, a piece has only about 6 copies after 160 days, because farmers have not yet plotted it. The remaining 168 days measure that, not the test. The replication charge `E` and the quota (AIP-6 Section 6) are what speed replication up.
- **No false passes.** In every row, a blob with one segment unrecoverable never became `Recoverable` (analytically 1.9 × 10^-10 per era).

## Costs and limits

- **Proof traffic.** About 0.8–3.4 MiB of audit proofs per 124 MiB segment, once, for value-bearing blobs only. A 64-segment WE ciphertext would need about 54–220 MiB of proofs, which is large for block space. Aggregating proofs (for example, one SNARK per segment, or verification by a sampled committee of nodes) is the natural next step and is not designed here.
- **An adversarial writer can fake copies** by plotting its own sectors, ground so that their data slots land on the withheld pieces. It needs about 129 × `c_min` sectors: about 1,935 sectors (about 1.9 TiB) at `c_min` = 15, or about 4 GPU-hours of plotting. This is the same bound as the per-segment hit rule, which the adversary defeats by holding copies at about the honest replication level. Because the threat is the writer, **the relying application should set `c_cap`** in proportion to the value it relies on, for example in AIP-5 for slashing ciphertexts. The writer should not set it.
- **Prover incentives** must cover about 1 KB of proof per answer; the writer's audit fee pays for them.

## Limitations

- **Independent Poisson copies.** Copies of a piece are modelled as independent Poisson draws, and holders answer independently (90%).
- **`E_copies` is taken as known.** On chain it is estimated, with error.
- **Size and cost of audit proofs are estimated, not measured.** Their verification cost equals that of a data-slot solution (PoC-1: 0.86 ms for the piece check, plus the proof of space).
