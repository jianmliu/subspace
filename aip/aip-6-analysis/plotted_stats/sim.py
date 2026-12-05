#!/usr/bin/env python3
"""AIP-6 Sections 5.4-5.5: Monte Carlo of the Plotted and demotion tests.

Model. Hits on blob `b` from slots filled since it became Live are Poisson with mean ρ · μ, where μ is
the expected-hit count the chain accumulates from solution versions (AIP-6 Section 5.4) and ρ is the
true relative replication. Each segment gets μ / n of it. The chain tests once per era (2,016 blocks,
about 3.4 hours), starting T_min = 2 eras after Live, until the blob is Plotted or Demoted, within a
one-year horizon.

Evidence rate: expected hits per day = 72,000 · f(t) · n / N, with f(t) = min(1, g · t) the share of
data-slot solutions from slots filled since Live, growing at g per day (0.15%/day at the recent
realized plotting low; faster when the replication charge buys replotting).

Bounds: one-sided exact Poisson bounds (Garwood), computed with the Wilson-Hilferty approximation of
chi-square quantiles: λ_L(O) = O (1 − 1/(9O) − z/(3√O))^3, λ_U(O) = (O+1) (1 − 1/(9(O+1)) + z/(3√(O+1)))^3.

Rules compared:
- current: Plotted if λ_L(O)/μ ≥ ρ_P (ε_P) and every segment has ≥ h_seg hits; Demoted if
  λ_U(O)/μ < ρ_D (ε_D) or any segment's λ_U(O_j)/(μ/n) < ρ_D.
- proposed: Plotted additionally needs every segment's λ_L(O_j)/(μ/n) ≥ ρ_seg (ε_seg), because a
  segment needs at least 128 of its 256 pieces (ρ_j ≥ 0.5) to be recoverable.

Usage: python3 -I sim.py [TRIALS=2000]
"""
import math, sys
import numpy as np

ERA_DAYS = 2016 * 6.12 / 86400            # mainnet: 6.12 s per block
Z = {1e-3: 3.0902, 1e-4: 3.7190, 1e-6: 4.7534}

def lam_lower(o, z):
    o = np.asarray(o, dtype=float)
    with np.errstate(divide='ignore', invalid='ignore'):
        v = o * (1 - 1 / (9 * o) - z / (3 * np.sqrt(o))) ** 3
    return np.where(o > 0, np.maximum(v, 0), 0.0)

def lam_upper(o, z):
    o1 = np.asarray(o, dtype=float) + 1
    return o1 * (1 - 1 / (9 * o1) + z / (3 * np.sqrt(o1))) ** 3

RULES = {
    # name: (rho_seg, eps_seg, rho_D_seg); None disables the per-segment Plotted bound or demotion
    'current': (None, None, None),
    'A: seg ρ ≥ 0.6 @1e-3': (0.6, 1e-3, None),
    'B: seg ρ ≥ 0.7 @1e-4, seg demote < 0.6': (0.7, 1e-4, 0.6),
}

def run(n, N, g, rho_segs, rule, trials, rng, rho_P=0.5, eps_P=1e-3, h_seg=1, rho_D=0.25, eps_D=1e-6,
        horizon_days=365, t_min_eras=2):
    """rho_segs: true relative replication per segment (length n). Returns outcome counts and times."""
    rho_segs = np.asarray(rho_segs, dtype=float)
    eras = int(horizon_days / ERA_DAYS)
    plotted_at = np.full(trials, np.nan)
    demoted_at = np.full(trials, np.nan)
    hits = np.zeros((trials, n))
    mu = 0.0
    active = np.ones(trials, dtype=bool)
    rho_seg, eps_seg, rho_D_seg = RULES[rule]
    zP, zD = Z[eps_P], Z[eps_D]
    zS = Z[eps_seg] if eps_seg else None
    for e in range(1, eras + 1):
        t = e * ERA_DAYS
        f = min(1.0, g * t)
        dmu = 72_000 * f * n / N * ERA_DAYS                 # expected hits this era (whole blob, ρ = 1)
        mu += dmu
        hits += rng.poisson(rho_segs * dmu / n, size=(trials, n))
        if e < t_min_eras or mu <= 0:
            continue
        o = hits.sum(axis=1)
        mu_seg = mu / n
        lowP = lam_lower(o, zP) / mu >= rho_P
        segs_ok = (hits >= h_seg).all(axis=1)
        if rho_seg is not None:
            segs_ok &= (lam_lower(hits, zS) / mu_seg >= rho_seg).all(axis=1)
        plot_now = active & lowP & segs_ok
        dem = (lam_upper(o, zD) / mu < rho_D) | (lam_upper(hits, zD) / mu_seg < (rho_D_seg or rho_D)).any(axis=1)
        dem_now = active & ~plot_now & dem
        plotted_at[plot_now] = t
        demoted_at[dem_now] = t
        active &= ~(plot_now | dem_now)
        if not active.any():
            break
    return plotted_at, demoted_at

def summarize(label, p, d):
    pf, df = np.isfinite(p).mean(), np.isfinite(d).mean()
    pm = f'{np.nanmedian(p):.0f} d' if np.isfinite(p).any() else '—'
    dm = f'{np.nanmedian(d):.0f} d' if np.isfinite(d).any() else '—'
    return f'{label:<38} | {pf:6.1%} | {pm:>6} | {df:6.1%} | {dm:>6}'

def main(trials=1000):
    rng = np.random.default_rng(20261205)
    print(f'era = {ERA_DAYS * 24:.2f} h; horizon 365 days; {trials} trials per row; '
          'columns: case/rule | Plotted | median | Demoted | median\n')
    for n in (1, 8, 64):
        for N, g in [(10_000, 0.05), (10_000, 0.0015), (541_000, 0.05)]:
            print(f'n = {n}, N = {N:,}, f grows {g:.2%}/day (at f = 1: {72_000 * n / N:.2f} hits/day)')
            cases = [('honest ρ=1', [1.0] * n), ('honest ρ=0.8', [0.8] * n),
                     ('one segment 129/256 withheld', [1.0] * (n - 1) + [127 / 256])]
            for label, rs in cases:
                for rule in RULES:
                    p, d = run(n, N, g, rs, rule, trials, rng)
                    print('  ' + summarize(f'{label} [{rule.split(":")[0]}]', p, d))
            p, d = run(n, N, g, [0.0] * n, 'current', trials, rng)
            print('  ' + summarize('fully withheld ρ=0 [current]', p, d))
            print()

if __name__ == '__main__':
    main(*map(int, sys.argv[1:2]))
