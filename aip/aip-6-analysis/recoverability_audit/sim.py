#!/usr/bin/env python3
"""AIP-6 open question: a recoverability audit faster than waiting for solution hits.

Audit (per value-bearing segment, every era until Recoverable):
- the beacon picks m random piece positions of the segment;
- any sector holding such a piece in a data slot may submit an audit proof (a solution for that
  piece at a beacon-chosen s-bucket, without the solution-range check);
- the first c_min proofs from distinct sectors per position are counted;
- the segment passes in an era when at least q of the m sampled positions have c_min proofs; the
  blob is Recoverable when all its segments have passed;
- audits start once E_copies (estimated on chain from the plotting rate and the fill share) reaches
  e_start, so that most audits pass at the first attempt.

c_min = min(c_cap, max(c_floor, ceil(ρ_seg · E_copies))), with E_copies the expected number of
plotted copies of a piece filled since the blob became Live:
  E_copies(t) = f(t) · S_data / (256 · N),   f(t) = min(1, g · t)
S_data is the number of data slots in the network (6.88 million sectors × 500 at today's space).
Honest copies of a piece are Poisson(E_copies); each holder answers with probability a.

Compared with the per-segment hit rule (rule A of ../plotted_stats): time to Recoverable for honest
blobs, false passes for a blob whose segment has 129 of 256 pieces withheld, proof traffic, and what
an adversarial writer must plot to fake copies of withheld pieces.

Usage: python3 -I sim.py [TRIALS=2000]
"""
import math, sys
import numpy as np

ERA_DAYS = 2016 * 6.12 / 86400
S_DATA = 6.88e6 * 500
PROOF_BYTES = 1_000          # audit proof: solution fields, PoS proof, data-slot witness (~660 B)

def c_min_of(E, rho_seg=0.6, c_floor=3, c_cap=15):
    return int(min(c_cap, max(c_floor, math.ceil(rho_seg * E))))

def run(n, N, g, withheld, trials, rng, m=64, q=56, a=0.9, e_start=6.0, horizon_days=365, **cm):
    """withheld: number of withheld positions in the last segment (0 = honest)."""
    eras = int(horizon_days / ERA_DAYS)
    done = np.full(trials, np.nan)
    passed = np.zeros((trials, n), dtype=bool)
    proofs = np.zeros(trials)
    R = S_DATA / (256 * N)
    for e in range(1, eras + 1):
        t = e * ERA_DAYS
        E = min(1.0, g * t) * R
        c = c_min_of(E, **cm)
        active = np.isnan(done)
        if not active.any():
            break
        if E < e_start:                      # audits start once enough copies are expected
            continue
        pos = rng.integers(0, 256, size=(trials, n, m))
        copies = rng.poisson(E, size=(trials, n, m))
        answered = rng.binomial(copies, a)
        if withheld:
            # positions 0..withheld-1 of the last segment hold no honest copies
            answered[:, -1, :] = np.where(pos[:, -1, :] < withheld, 0, answered[:, -1, :])
        counted = np.minimum(answered, c)
        proofs += np.where(active, (counted * ~passed[:, :, None]).sum(axis=(1, 2)), 0)
        seg_ok = (answered >= c).sum(axis=2) >= q
        passed |= seg_ok & active[:, None]
        newly = active & passed.all(axis=1)
        done[newly] = t
    return done, proofs, R

def main(trials=2000):
    rng = np.random.default_rng(7)
    print(f'era {ERA_DAYS * 24:.2f} h; m = 64 positions, pass if q = 56 reach c_min; audits start at E_copies ≥ 6; holders answer with p = 0.9; '
          f'c_min = min(15, max(3, ceil(0.6 · E_copies))); {trials} trials; one-year horizon\n')
    print('n   N         fill/day | E_copies at f=1 | honest: Recoverable, median time | proofs per segment | withheld 129/256: false Recoverable')
    for n in (1, 8, 64):
        for N, g in [(10_000, 0.05), (10_000, 0.0015), (541_000, 0.05), (541_000, 0.0015)]:
            d, pr, R = run(n, N, g, 0, trials, rng)
            # only the withheld segment matters for a false pass: the honest ones pass anyway
            dw, _, _ = run(1, N, g, 129, trials, rng)
            ok = np.isfinite(d)
            med = f'{np.nanmedian(d):6.1f} d' if ok.any() else '     —'
            print(f'{n:<3} {N:<9,} {g:6.2%}   | {R:15,.0f} | {ok.mean():6.1%}, {med}          | '
                  f'{np.median(pr[ok]) / n if ok.any() else float("nan"):8.0f} ({np.median(pr[ok]) / n * PROOF_BYTES / 1024 if ok.any() else float("nan"):5.0f} KiB) | '
                  f'{np.isfinite(dw).mean():6.2%}')
    print('\nFaking copies of withheld pieces (adversarial writer plotting its own sectors, ground so that one')
    print('data slot of each lands on its segment): sectors needed ≈ withheld positions × c_min')
    for N in (10_000, 541_000):
        R = S_DATA / (256 * N)
        c = c_min_of(R)
        sectors = 129 * c
        print(f'  N = {N:,}: c_min at f = 1 is {c}; about {sectors:,} sectors (~{sectors:,} GiB plotted, '
              f'~{sectors * 1000 * 0.264 / 3600:,.0f} CPU-hours at 0.264 s per record on 4 vCPU, '
              f'~{sectors * 1000 * 0.0075 / 3600:,.1f} GPU-hours)')

if __name__ == '__main__':
    main(*map(int, sys.argv[1:2]))
