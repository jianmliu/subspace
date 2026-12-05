#!/usr/bin/env python3
"""Fetch Bitcoin block headers (height, hash, timestamp, median-time-past) for the last DAYS days.

Usage: python3 -I btc_headers.py DAYS OUT.json
Source: mempool.space `/api/v1/blocks/{height}` (15 blocks per call), which reports `mediantime`.
"""
import json, sys, time, urllib.request

API = 'https://mempool.space/api'

def get(url):
    for attempt in range(6):
        try:
            req = urllib.request.Request(url, headers={'User-Agent': 'aip2-shadow/0.1'})
            with urllib.request.urlopen(req, timeout=30) as r:
                return json.loads(r.read())
        except Exception:
            time.sleep(2 ** attempt)
    raise RuntimeError(url)

def main(days, out):
    blocks = {}
    tip = get(f'{API}/v1/blocks')
    h = tip[0]['height']
    stop_time = tip[0]['timestamp'] - days * 86400 - 3 * 3600   # margin for MTP lookback
    while True:
        batch = get(f'{API}/v1/blocks/{h}')
        for b in batch:
            blocks[b['height']] = dict(height=b['height'], hash=b['id'], time=b['timestamp'], mtp=b['mediantime'])
        h = min(blocks) - 1
        if blocks[min(blocks)]['time'] < stop_time:
            break
    rows = [blocks[k] for k in sorted(blocks)]
    for a, b in zip(rows, rows[1:]):
        assert b['height'] == a['height'] + 1
    json.dump(rows, open(out, 'w'))
    print(f'{len(rows)} headers, heights {rows[0]["height"]}-{rows[-1]["height"]}')

if __name__ == '__main__':
    main(float(sys.argv[1]), sys.argv[2])
