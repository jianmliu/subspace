"""Tickets needed to observe 128 distinct positions of a 256-piece segment (AIP-6 5.4.3).

Tickets land on uniformly random positions (piece indices) of a segment. `Recoverable` needs
128 distinct positions in every segment, so a blob of B segments needs the slowest of B
segments to get there. Prints the distribution per segment and per blob, and the stage E1
capacity T_blk * 14,400 / (2 E_P).

Run: python3 positions.py  (standard library only; about a minute)
"""

import random
import statistics

POSITIONS = 256
NEEDED = 128
TRIALS = 200_000
SEED = 1


def tickets_to_cover(rng: random.Random) -> int:
    seen = set()
    n = 0
    while len(seen) < NEEDED:
        seen.add(rng.randrange(POSITIONS))
        n += 1
    return n


def quantile(sorted_xs, p):
    return sorted_xs[min(len(sorted_xs) - 1, int(p * len(sorted_xs)))]


def main():
    rng = random.Random(SEED)
    per_segment = sorted(tickets_to_cover(rng) for _ in range(TRIALS))
    print("per segment: mean %.1f, sd %.1f, p50 %d, p99 %d, p99.9 %d, max %d" % (
        statistics.mean(per_segment), statistics.pstdev(per_segment),
        quantile(per_segment, 0.5), quantile(per_segment, 0.99),
        quantile(per_segment, 0.999), per_segment[-1]))

    e_p = 200
    covered = sum(1 for n in per_segment if n <= e_p) / len(per_segment)
    print("P(one segment covered within E_P = %d tickets) = %.4f" % (e_p, covered))
    for segments in (1, 8, 64, 4096):
        # The blob is covered when its slowest segment is; sample the maximum directly
        trials = max(200, TRIALS // segments)
        maxima = sorted(max(tickets_to_cover(rng) for _ in range(segments)) for _ in range(trials))
        print("blob of %4d segments: P(covered within E_P) = %.2f; tickets per segment needed: "
              "p50 %d, p99 %d (%d trials)" % (
                  segments, covered ** segments, quantile(maxima, 0.5), quantile(maxima, 0.99),
                  trials))

    for t_blk in (16, 32):
        segments_a_day = t_blk * 14_400 / (2 * e_p)
        print("T_blk %d: %.0f segments a day, %.3f TiB a day of source data" % (
            t_blk, segments_a_day, segments_a_day * 124 / 1024 / 1024))


if __name__ == "__main__":
    main()
