import json, time
from substrateinterface import SubstrateInterface
s = SubstrateInterface(url="https://rpc-0.mainnet.autonomys.xyz")
out = {}
for a in json.load(open('addrs.json')):
    for t in range(3):
        try:
            r = s.query('System', 'Account', [a]).value; break
        except Exception:
            time.sleep(2); s = SubstrateInterface(url="https://rpc-0.mainnet.autonomys.xyz")
    out[a] = {'free': int(r['data']['free']) / 1e18, 'reserved': int(r['data']['reserved']) / 1e18}
json.dump(out, open('balances_raw.json', 'w'))
json.dump({a: v['free'] for a, v in out.items()}, open('balances.json', 'w'))
print(len(out), 'balances; total free', round(sum(v['free'] for v in out.values())), 'AI3')
