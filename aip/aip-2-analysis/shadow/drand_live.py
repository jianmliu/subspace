#!/usr/bin/env python3
"""AIP-2 shadow mode, part 1: live drand quicknet availability and latency from several relays.

Usage: python3 -I drand_live.py MINUTES OUT.jsonl

Every relay is polled for `/public/latest` about four times a second. For each relay and round, the
first local time the round was seen is recorded, with its signature and randomness. Afterwards run
drand_live_report.py. Local time is the machine's NTP-synchronized clock.
"""
import json, sys, threading, time, urllib.request

CHAIN = '52db9ba70e0cc0f6eaf7803dd07447a1f5477735fd3f661792ba94600c84e971'
GENESIS, PERIOD = 1692803367, 3
RELAYS = ['https://api.drand.sh', 'https://api2.drand.sh', 'https://api3.drand.sh', 'https://drand.cloudflare.com']

def poll(relay, until, out, lock):
    seen = set()
    while time.time() < until:
        t0 = time.time()
        try:
            req = urllib.request.Request(f'{relay}/{CHAIN}/public/latest', headers={'User-Agent': 'drand-latency-probe/0.1'})
            with urllib.request.urlopen(req, timeout=5) as r:
                b = json.loads(r.read())
            t1 = time.time()
            if b['round'] not in seen:
                seen.add(b['round'])
                rec = dict(relay=relay, round=b['round'], seen=t1, request_start=t0,
                           signature=b['signature'], randomness=b['randomness'])
                with lock:
                    out.write(json.dumps(rec) + '\n'); out.flush()
        except Exception as e:
            with lock:
                out.write(json.dumps(dict(relay=relay, error=str(e)[:200], at=time.time())) + '\n'); out.flush()
        time.sleep(max(0.0, 0.25 - (time.time() - t0)))

def main(minutes, path):
    until = time.time() + 60 * minutes
    lock = threading.Lock()
    with open(path, 'w') as out:
        ts = [threading.Thread(target=poll, args=(r, until, out, lock)) for r in RELAYS]
        for t in ts: t.start()
        for t in ts: t.join()

if __name__ == '__main__':
    main(float(sys.argv[1]), sys.argv[2])
