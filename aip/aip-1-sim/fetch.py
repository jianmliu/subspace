import json, sys, time
from substrateinterface import SubstrateInterface
s = SubstrateInterface(url="https://rpc-0.mainnet.autonomys.xyz")
head = s.get_block_header()['header']['number']
out = open('blocks.jsonl', 'a')
done = {json.loads(l)['n'] for l in open('blocks.jsonl')} if True else set()
for k in range(2000):
    n = head - 100 - 50 * k
    if n in done: continue
    for attempt in range(4):
        try:
            bh = s.get_block_hash(n)
            ev = s.get_events(block_hash=bh)
            break
        except Exception as e:
            time.sleep(2 * (attempt + 1)); s = SubstrateInterface(url="https://rpc-0.mainnet.autonomys.xyz")
    else:
        continue
    rec = {'n': n, 'votes': [], 'author': None, 'block_reward': None}
    for e in ev:
        v = e.value
        if v['module_id'] == 'Rewards' and v['event_id'] == 'VoteReward':
            rec['votes'].append([v['attributes']['voter'], int(v['attributes']['reward'])])
        elif v['module_id'] == 'Rewards' and v['event_id'] == 'BlockReward':
            rec['author'] = v['attributes']['block_author']; rec['block_reward'] = int(v['attributes']['reward'])
    out.write(json.dumps(rec) + '\n'); out.flush()
