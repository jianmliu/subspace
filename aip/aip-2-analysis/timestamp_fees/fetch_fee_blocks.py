#!/usr/bin/env python3
"""Fetch per-block fee-rate statistics from mempool.space for the AIP-2 timestamp fee analysis.

For each period this saves height, hash, timestamp, median-time-past and mempool.space's block
`extras` fee statistics: `feeRange` = [min, 10th, 25th, 50th, 75th, 90th percentile, max] of the
(effective) fee rates of the block's transactions in sat/vB, `medianFee` and `avgFeeRate`.
It also saves the daily BTC/USD price for each period and the all-history fee-rate aggregate.
Downloads resume: chunks already in data/PERIOD.json are skipped.

Usage: python3 -I fetch_fee_blocks.py DATA_DIR [PERIOD ...]
Source: mempool.space `/api/v1/blocks/{height}` (15 blocks per call, with extras),
`/api/v1/historical-price`, `/api/v1/mining/blocks/fee-rates/all`.
"""
import json, os, sys, time, urllib.request

API = 'https://mempool.space/api'
UA = {'User-Agent': 'aip2-analysis/0.1'}      # generic client name, no personal data
PAUSE = 0.4                                     # seconds between calls, to be gentle

# (name, first height, last height, description)
PERIODS = [
    ('2017_12', 496000, 505200, 'December 2017 peak (1 Dec 2017 - 19 Jan 2018)'),
    ('2021_04', 677000, 685600, 'April-May 2021 peak (31 Mar - 27 May 2021)'),
    ('2023_05', 786500, 792100, 'May 2023 BRC-20 / ordinals spike (23 Apr - 30 May 2023)'),
    ('2024_04', 838000, 843600, 'April 2024 halving spike (6 Apr - 14 May 2024)'),
    ('recent60', None, None, 'most recent 60 days'),
]

def get(url):
    for attempt in range(8):
        try:
            with urllib.request.urlopen(urllib.request.Request(url, headers=UA), timeout=30) as r:
                out = json.loads(r.read())
            time.sleep(PAUSE)
            return out
        except Exception as e:
            print(f'  retry {attempt} {url}: {e}', file=sys.stderr)
            time.sleep(2 ** attempt * 2)
    raise RuntimeError(url)

def slim(b):
    x = b.get('extras') or {}
    return dict(height=b['height'], hash=b['id'], time=b['timestamp'], mtp=b['mediantime'],
                weight=b.get('weight'), tx_count=b.get('tx_count'),
                feeRange=x.get('feeRange'), medianFee=x.get('medianFee'), avgFeeRate=x.get('avgFeeRate'))

def fetch_period(data, name, lo, hi):
    path = os.path.join(data, f'blocks_{name}.json')
    blocks = {}
    if os.path.exists(path):
        blocks = {r['height']: r for r in json.load(open(path))}
    if lo is None:                                  # recent: last 60 days + 1 day margin
        tip = get(f'{API}/v1/blocks')[0]
        hi = tip['height']
        lo = hi - 61 * 144 - 200
    h = hi
    n = 0
    while h >= lo:
        if all(k in blocks for k in range(max(lo, h - 14), h + 1)):
            h -= 15; continue
        for b in get(f'{API}/v1/blocks/{h}'):
            blocks[b['height']] = slim(b)
        h -= 15; n += 1
        if n % 40 == 0:
            json.dump([blocks[k] for k in sorted(blocks)], open(path, 'w'))
            print(f'  {name}: {len(blocks)} blocks', file=sys.stderr)
    rows = [blocks[k] for k in sorted(blocks) if lo <= k <= hi]
    for a, b in zip(rows, rows[1:]):
        assert b['height'] == a['height'] + 1, (a['height'], b['height'])
    json.dump(rows, open(path, 'w'))
    print(f'{name}: {len(rows)} blocks, heights {rows[0]["height"]}-{rows[-1]["height"]}')
    return rows

def fetch_prices(data, name, rows):
    path = os.path.join(data, f'price_{name}.json')
    prices = json.load(open(path)) if os.path.exists(path) else {}
    t = rows[0]['time'] - rows[0]['time'] % 86400
    while t <= rows[-1]['time']:
        if str(t) not in prices:
            p = get(f'{API}/v1/historical-price?currency=USD&timestamp={t}')['prices']
            prices[str(t)] = p[0]['USD'] if p else None
        t += 86400
    json.dump(prices, open(path, 'w'), indent=0)

def main(data, names):
    os.makedirs(data, exist_ok=True)
    for name, lo, hi, desc in PERIODS:
        if names and name not in names:
            continue
        print(f'{name}: {desc}')
        rows = fetch_period(data, name, lo, hi)
        fetch_prices(data, name, rows)
    path = os.path.join(data, 'fee_rates_all.json')
    if not os.path.exists(path):
        json.dump(get(f'{API}/v1/mining/blocks/fee-rates/all'), open(path, 'w'))
    json.dump(get(f'{API}/v1/prices'), open(os.path.join(data, 'price_now.json'), 'w'))

if __name__ == '__main__':
    main(sys.argv[1], sys.argv[2:])
