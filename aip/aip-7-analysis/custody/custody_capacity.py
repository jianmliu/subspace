#!/usr/bin/env python3
"""Sample assignment and custody for AIP-7 (Sections 3 and 5a): per-node cost, serving load,
recoverability from custodians. Standard library only; no network access.
Run: python3 -I custody_capacity.py
"""
import math

TIB = 2**40
RAW_RECORD = 1_015_808                  # source bytes per record
SEG_SOURCE = 128 * RAW_RECORD           # about 124 MiB of source data per segment
ROWS = 256                              # records per segment, source and parity
RECORD = 2**20                          # a record (piece payload) is 2^15 chunks of 32 bytes
PROOF_SET = 4096 * 48                   # coset proofs per record for c = 16: 192 KiB
UNIT = RECORD + PROOF_SET               # one custody unit: one row with its proof set
SAMPLE, K = 568, 75                     # bytes per sample, samples per segment
BLOCKS_PER_DAY = 14_400
ERA_BLOCKS = 2_016
R_C = 4                                 # target custodians per row and stratum
C_TARGET = 2                            # target custody topics per node
GOSSIP = 2                              # custody bytes received and forwarded, per byte held

def strata(n):
    """S_e: power of two with about C_TARGET topics per node and R_C custodians per topic."""
    return max(1, 2 ** math.floor(math.log2(max(1, n * C_TARGET / (ROWS * R_C)))))

def section(t):
    print(f"\n== {t}")

def gib(x):
    return x / 2**30

section("1. Per-node cost per day, full node (samples every segment, custody by stratum)")
print(f"  custody unit {UNIT / 2**20:.3f} MiB (record + proof set); "
      f"all custody per segment {R_C} x {ROWS * UNIT / 2**20:.0f} MiB = {R_C * ROWS * UNIT / SEG_SOURCE:.1f}x the source")
print(f"  {'TiB/day':>8} {'nodes':>8} {'S_e':>5} {'topics/node':>11} {'sample':>8} {'serve':>8} {'custody':>8} {'total':>8} {'Mbit/s':>7}  (GiB/day)")
for w in (0.05, 0.13, 5, 13, 64, 130):
    seg = w * TIB / SEG_SOURCE
    for n in (1_000, 10_000, 100_000):
        s = strata(n)
        topics = ROWS * s * R_C / n
        sample = seg * K * SAMPLE
        serve = sample                       # every sample served by a custodian; averaged over nodes
        custody = R_C * ROWS * UNIT * seg / n * GOSSIP
        total = sample + serve + custody
        print(f"  {w:>8} {n:>8,} {s:>5} {topics:>11.2f} {gib(sample):>8.2f} {gib(serve):>8.2f} "
              f"{gib(custody):>8.2f} {gib(total):>8.2f} {total * 8 / 86_400 / 1e6:>7.2f}")

section("2. Serving load per segment, before and after")
for n in (1_000, 10_000, 100_000):
    requests = n * K
    before = requests * SAMPLE                 # writer and caches (AIP-7 v1)
    s = strata(n)
    custodians = ROWS * R_C                   # per segment, whatever n
    per_custodian = requests * SAMPLE / custodians
    print(f"  {n:>7,} samplers: v1 {before / 1e6:7.1f} MB from writer and caches ({before / SEG_SOURCE:5.2f}x source); "
          f"v2 {per_custodian / 1e3:7.1f} KB per custodian of a row it holds "
          f"({per_custodian / UNIT:5.3f}x its unit); a node custodies rows of about 1 in {max(1, n / (ROWS * R_C)):.0f} segments")
print("  per node per day, serving equals its own sampling on average (section 1), whatever n.")

section("3. Recoverability from custodians alone")
def tail_lt(n, p, k):
    """P(X < k) for X ~ Binomial(n, p), computed exactly."""
    return sum(math.comb(n, i) * p**i * (1 - p)**(n - i) for i in range(k))
for beta in (0.1, 1 / 3, 0.5):
    for r in (2, 4, 8):
        p_row = 1 - beta**r                    # row has at least one honest, online custodian
        fail = tail_lt(ROWS, p_row, 128)
        print(f"  bad or offline custodians {beta:.2f}, r_c = {r}: row held by an honest custodian with p = {p_row:.4f}; "
              f"P(fewer than 128 rows held) = {fail:.2e}")

section("4. Sample fallback: rows whose custodians are all unreachable")
for beta in (0.05, 0.1, 1 / 3):
    p = beta**R_C
    print(f"  unreachable {beta:.2f}: {p:.2e} of samples fall back to reconstructors; "
          f"P(at least one of {K} samples falls back) = {1 - (1 - p)**K:.3f}")

section("5. Bursts: A_blk caps segments made Pending per block")
for q_tib in (0.13, 5, 130):
    seg_day = q_tib * TIB / SEG_SOURCE
    a_blk = max(8, math.ceil(4 * seg_day / BLOCKS_PER_DAY))
    burst = a_blk * K * SAMPLE / 6
    print(f"  quota {q_tib:>6} TiB/day = {seg_day:>9,.0f} segments/day: A_blk = {a_blk:>3}; "
          f"worst-case sampling {burst * 8 / 1e6:5.2f} Mbit/s for at most D_s = 100 blocks")

section("6. Finding custodians")
for n in (1_000, 10_000, 100_000):
    s = strata(n)
    topics = ROWS * s
    print(f"  {n:>7,} nodes: S_e = {s:>3}, {topics:>6,} topics; one DHT lookup per topic per era "
          f"= {topics / ERA_BLOCKS:5.1f} lookups per block per sampler, cached for the era")
