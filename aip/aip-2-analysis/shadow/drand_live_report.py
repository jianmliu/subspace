#!/usr/bin/env python3
"""Report on drand_live.py output: availability and latency per relay, and the margin AIP-2 slots have.

drand quicknet emits round r at g + 3·(r − 1) (round 1 at genesis g). AIP-2 maps slot s to round
r(s) = ⌊(t(s) − g) / 3⌋, so the first slot that uses round r starts at g + 3·r, three seconds after
the round is emitted. The margin is that start minus the time a node first saw the round; a negative
margin means a producer would have to wait.

Usage: python3 -I drand_live_report.py DRAND_LIVE.jsonl
"""
import collections, hashlib, json, statistics, sys

G, P = 1692803367, 3

def q(xs, p):
    xs = sorted(xs); return xs[min(len(xs) - 1, int(p * len(xs)))]

def main(path):
    recs = [json.loads(l) for l in open(path)]
    errors = collections.Counter(r['relay'] for r in recs if 'error' in r)
    ok = [r for r in recs if 'error' not in r]
    by_round = collections.defaultdict(dict)
    for r in ok:
        by_round[r['round']][r['relay']] = r
    rounds = sorted(by_round)
    r0, r1 = rounds[1], rounds[-2]                     # skip partial first and last
    span = range(r0, r1 + 1)
    print(f'{len(span)} rounds ({(r1 - r0 + 1) * P / 60:.1f} min), rounds {r0}-{r1}')
    bad_rand = sum(hashlib.sha256(bytes.fromhex(r['signature'])).hexdigest() != r['randomness'] for r in ok)
    disagree = sum(len({x['signature'] for x in by_round[k].values()}) > 1 for k in span if k in by_round)
    print(f'randomness == SHA-256(signature) violations: {bad_rand}; rounds where relays disagree: {disagree}')
    relays = sorted({r['relay'] for r in ok})
    for relay in relays + ['any relay (first seen)']:
        lat, margin, missing = [], [], 0
        for k in span:
            seen = [x['seen'] for name, x in by_round.get(k, {}).items() if relay.startswith('any') or name == relay]
            if not seen:
                missing += 1; continue
            t = min(seen)
            lat.append(t - (G + P * (k - 1)))
            margin.append((G + P * k) - t)
        print(f'{relay}: missing {missing}, errors {errors.get(relay, 0)}; latency after emission median {statistics.median(lat):.2f} s, '
              f'99th percentile {q(lat, 0.99):.2f} s, max {max(lat):.2f} s; slot margin min {min(margin):.2f} s; '
              f'rounds a slot would wait for: {sum(m < 0 for m in margin)}')

if __name__ == '__main__':
    main(sys.argv[1])
