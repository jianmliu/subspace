"""Peak space, fastest growth, and the AIP-6 quota it implies.

Usage: python3 -I analyze.py mainnet_space_every20000.jsonl
Standard library only.
"""
import json
import sys

PIECES_PER_SECTOR = 1000
RECORD_PAYLOAD = 1_015_808
RHO = 25  # AIP-3 replication target
BETA = 0.5  # AIP-6 share of measured data-slot plotting at the target
ENC_PER_TIB = 2 * RHO * 2**40 / RECORD_PAYLOAD  # e(rho), record encodings per TiB of source data
PHI = 0.5  # AIP-3 history share of a sector

rows = [json.loads(line) for line in open(sys.argv[1])]
errors = [r for r in rows if "error" in r]
r = [x for x in rows if "pib" in x]
print(f"samples {len(rows)}, errors {len(errors)}, {r[0]['date']} .. {r[-1]['date']}")
print(f"e(rho={RHO}) = {ENC_PER_TIB:.3e} encodings per TiB of source data")

peak = max(r, key=lambda x: x["pib"])
print(f"peak {peak['pib']:.1f} PiB at block {peak['block']} ({peak['date']})")
for frac in (0.25, 0.5, 0.9):
    x = next(x for x in r if x["pib"] >= frac * peak["pib"])
    print(f"  {frac:.0%} of peak first reached {x['date']}")
print(f"latest {r[-1]['pib']:.1f} PiB ({r[-1]['date']})")


def capacity_tib(pib):
    # AIP-3 data-class capacity in TiB of source data: (1 - phi) * space / (2 rho), 2 for parity.
    return (1 - PHI) * pib * 1024 / (2 * RHO)


print(f"AIP-3 capacity: {capacity_tib(r[-1]['pib']):.0f} TiB now, {capacity_tib(peak['pib']) / 1024:.2f} PiB at peak")


def fastest(days):
    """Largest net growth in sectors per day over any window of at least `days` days."""
    best = None
    for i, a in enumerate(r):
        for b in r[i + 1:]:
            d = (b["ts"] - a["ts"]) / 86_400_000
            if d >= days:
                g = (b["pieces"] - a["pieces"]) / PIECES_PER_SECTOR / d
                if best is None or g > best[0]:
                    best = (g, a["date"], b["date"])
                break
    return best


print("\nfastest net growth (a lower bound on plotting: replots not counted)")
print("window  sectors/day  data-slot TiB/day (W)  AIP-6 Q = 2*beta*W TiB/day  from .. to")
for days in (7, 30, 90):
    g, a, b = fastest(days)
    w = (1 - PHI) * g * PIECES_PER_SECTOR / ENC_PER_TIB
    print(f"{days:>4} d  {g:11.3e}  {w:20.1f}  {2 * BETA * w:26.1f}  {a} .. {b}")

print("\ntoday's realized rate (analysis/plot_throughput/): 6,000-14,000 sectors/day")
for g in (6_000, 14_000):
    w = (1 - PHI) * g * PIECES_PER_SECTOR / ENC_PER_TIB
    print(f"  {g:>6} sectors/day -> W {w:.3f} TiB/day, Q {2 * BETA * w:.3f} TiB/day")
