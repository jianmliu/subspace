#!/usr/bin/env python3
"""Fork-weight arithmetic for AIP-2 Section 5. Standard library only; no network access.

Compares three per-block weights against the u128 cumulative weight that
`sc-consensus-subspace` keeps (`BlockForkWeight = u128`, summed with `saturating_add`):

  current  SolutionRange::MAX - solution_range          (today: nearly a block count)
  draft    u128::MAX / solution_range                     (earlier AIP-2 draft)
  revised  (2^96 - 1) / max(solution_range, 1)            (AIP-2 as revised)

Run: python3 -I fork_weight.py
"""
import math

U64_MAX, U128_MAX = 2**64 - 1, 2**128 - 1
NUMERATOR = 2**96 - 1
BLOCKS_PER_YEAR = 14_400 * 365                 # 6-second blocks on average
PRE_FORK_HEIGHT = 10_699_623                    # mainnet height in the AIP-1 sample, 2026-12-05

def solution_range(pieces, slot_probability=(1, 6)):
    # subspace-core-primitives pieces_to_solution_range; NUM_CHUNKS = 2^15, NUM_S_BUCKETS = 2^16
    sr = U64_MAX // slot_probability[1] * slot_probability[0] // 2**15 * 2**16
    return max(sr // pieces, 0)

def current(sr): return U64_MAX - sr
def draft(sr): return U128_MAX // sr if sr else None    # divides by zero at sr = 0
def revised(sr): return NUMERATOR // max(sr, 1)

# Weight accumulated before the hard fork, under today's rule.
pre_fork = PRE_FORK_HEIGHT * current(solution_range(int(6.9e9)))
print(f"weight accumulated before the fork (height {PRE_FORK_HEIGHT:,}): 2^{math.log2(pre_fork):.1f}")

cases = [
    ("today, 6.9e9 pieces (~6.4 PiB)", solution_range(int(6.9e9))),
    ("2025 peak, 562.5 PiB", solution_range(int(562.5 * 2**30))),
    ("100x today", solution_range(int(6.9e11))),
    ("10,000x today", solution_range(int(6.9e13))),
    ("worst case, solution_range = 1", 1),
    ("test runtime, solution_range = MAX", U64_MAX),
]

print("\nper-block weight and blocks until the cumulative u128 sum saturates (counted from the fork)")
for label, sr in cases:
    print(f"- {label}: solution_range = 2^{math.log2(sr):.1f}")
    for name, f in (("current", current), ("draft", draft), ("revised", revised)):
        w = f(sr)
        if not w:
            print(f"    {name:8} weight 0: the block adds nothing to fork choice")
            continue
        blocks = (U128_MAX - pre_fork) // w
        print(f"    {name:8} weight 2^{math.log2(w):6.1f}; saturates after {blocks:.3e} blocks "
              f"= {blocks / BLOCKS_PER_YEAR:.3g} years")

print("\nrevised rule: proportionality and rounding")
worst = 0.0
for sr in [1, 2, 3, 1000, 2**23, solution_range(int(6.9e9)), 2**40 + 12345, 2**63, U64_MAX]:
    w = revised(sr)
    rel_err = (NUMERATOR / sr - w) / (NUMERATOR / sr)
    worst = max(worst, rel_err)
print(f"  max relative rounding error over the sampled ranges: {worst:.2e} (bound 2^-32 = {2**-32:.2e})")
sr = solution_range(int(6.9e9))
for ease in (2, 4, 16):
    ratio = revised(sr) / revised(sr * ease)
    print(f"  a fork with a {ease}x wider solution_range adds 1/{ratio:.6f} of the weight per block")
print("  zero solution_range: revised treats it as 1 (no division by zero); draft divides by zero")
