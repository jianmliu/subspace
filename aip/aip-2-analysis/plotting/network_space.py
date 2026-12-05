from substrateinterface import SubstrateInterface
s = SubstrateInterface(url="https://rpc-0.mainnet.autonomys.xyz")
sr = s.query('Subspace', 'SolutionRanges').value
print('SolutionRanges', sr)
MAX = 2**64 - 1
cur = sr['current']
# pieces_to_solution_range: MAX / 6 * 1 / NUM_CHUNKS * NUM_S_BUCKETS / pieces, NUM_CHUNKS = 2^15, NUM_S_BUCKETS = 2^16
pieces = MAX // 6 * 1 // 2**15 * 2**16 / cur
print(f'pieces ~ {pieces:.4e}; at 1 MiB per piece ~ {pieces * 2**20 / 2**50:.1f} PiB; sectors of 1000 pieces ~ {pieces/1000:.3e}')
