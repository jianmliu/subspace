#!/usr/bin/env python3
"""Class-group VDF with Wesolowski proofs: reference prototype and verification cost counter.

Companion to proposal Section 5.4.4 (RQ-S6). Standard library only; runs in about ten seconds:

    python3 -I vdf_proto.py

It (1) implements the group, evaluation, Wesolowski proving and verification, and checks them
(group law, evaluation equals repeated squaring, honest proof accepted, tampered output and proof
rejected); (2) counts big-integer operations in one verification at 1024, 1665 and 2048-bit
discriminants; (3) converts the counts to zkVM cycles for a verifier that receives gcds, reduced
forms and quotients as hints and only checks them with multiplications, using measured RISC-V costs
of schoolbook multiplication (count_mul.py). The hint-checking costs (BEZOUT_CHECK_MULS,
REDUCTION_CHECK_MULS) are modeled, not implemented; no zkVM precompile is assumed.

Group: reduced binary quadratic forms (a, b, c) of discriminant D = -p, p prime, p = 7 mod 8,
so the form (2, 1, (1 - D) / 8) exists; Chia uses the same initial element.
"""
import hashlib, random, sys
from math import gcd

# ---------------- operation counting (big-integer cost model) ----------------
class Counter:
    def __init__(self): self.reset()
    def reset(self):
        self.mul = {}      # bucket(bits) -> count; multiplications and exact divisions
        self.xgcd = {}     # bucket(bits) -> count
        self.compositions = 0
        self.reduce_steps = 0
        self.in_reduce = False
        self.red_mul = {}            # multiplications inside the reduction loop
        self.unreduced_bits = []     # max coefficient size of each composite before reduction
    def _b(self, bits):
        for lim in (64, 128, 256, 512, 1024, 1536, 2048, 3072, 4096):
            if bits <= lim: return lim
        return 8192
    def m(self, *xs):  # one multiplication or division, sized by the largest operand
        k = self._b(max(abs(x).bit_length() for x in xs))
        d = self.red_mul if self.in_reduce else self.mul
        d[k] = d.get(k, 0) + 1
    def g(self, *xs):
        k = self._b(max(abs(x).bit_length() for x in xs))
        self.xgcd[k] = self.xgcd.get(k, 0) + 1
C = Counter()

def xgcd(a, b):
    C.g(a, b)
    x0, y0, x1, y1 = 1, 0, 0, 1
    while b:
        q, a, b = a // b, b, a % b
        x0, x1 = x1, x0 - q * x1
        y0, y1 = y1, y0 - q * y1
    return a, x0, y0

def solve_mod(a, b, m):
    """Solve a*x = b (mod m); return (x0, m/g) so all solutions are x0 + k*(m/g)."""
    g, d, _ = xgcd(a, m)
    assert b % g == 0, "no solution"
    C.m(b, g); C.m(b // g, d); C.m(m, g)
    return (b // g * d) % (m // g), m // g

def normalize(f):
    a, b, c = f
    if -a < b <= a: return f
    r = (a - b) // (2 * a); C.m(a - b, a)
    C.m(a, r); C.m(b, r); C.m(a, r)
    b2 = b + 2 * r * a
    c2 = a * r * r + b * r + c
    return (a, b2, c2)

def reduce(f):
    C.unreduced_bits.append(max(abs(x).bit_length() for x in f))
    C.in_reduce = True
    try:
        return _reduce(f)
    finally:
        C.in_reduce = False

def _reduce(f):
    f = normalize(f)
    a, b, c = f
    while a > c or (a == c and b < 0):
        C.reduce_steps += 1
        s = (c + b) // (2 * c); C.m(c + b, c)
        C.m(c, s); C.m(b, s); C.m(c, s)
        a, b, c = c, -b + 2 * s * c, c * s * s - b * s + a
    return normalize((a, b, c))

def compose(f1, f2):
    """Gauss composition (the algorithm of the VDF competition reference), then reduction."""
    C.compositions += 1
    a1, b1, c1 = f1; a2, b2, c2 = f2
    g = (b2 + b1) // 2
    h = (b2 - b1) // 2
    w = gcd(gcd(a1, a2), g); C.g(a1, a2); C.g(w, g)
    j = w; s = a1 // w; t = a2 // w; u = g // w; C.m(a1, w); C.m(a2, w); C.m(g, w)
    C.m(t, u); C.m(h, u); C.m(s, c1); C.m(s, t)
    mu, v = solve_mod(t * u, h * u + s * c1, s * t)
    C.m(t, v); C.m(t, mu)
    lmb, _ = solve_mod(t * v, h - t * mu, s)
    C.m(v, lmb)
    k = mu + v * lmb
    C.m(k, t); C.m(k * t - h, s)
    l = (k * t - h) // s
    C.m(t, u); C.m(t * u, k); C.m(h, u); C.m(c1, s); C.m(s, t)
    m = (t * u * k - h * u - c1 * s) // (s * t)
    C.m(s, t); C.m(j, u); C.m(k, t); C.m(l, s); C.m(k, l); C.m(j, m)
    a3 = s * t; b3 = j * u - (k * t + l * s); c3 = k * l - j * m
    return reduce((a3, b3, c3))

def disc(f): a, b, c = f; return b * b - 4 * a * c

def identity(D): return reduce((1, 1, (1 - D) // 4))

def power(f, e, D):
    r = identity(D)
    for bit in bin(e)[2:]:
        r = compose(r, r)
        if bit == '1': r = compose(r, f)
    return r

def multi_power(f1, e1, f2, e2, D):
    """f1^e1 * f2^e2 with shared squarings (Shamir's trick)."""
    f12 = compose(f1, f2)
    r = identity(D)
    n = max(e1.bit_length(), e2.bit_length())
    for i in reversed(range(n)):
        r = compose(r, r)
        x, y = (e1 >> i) & 1, (e2 >> i) & 1
        if x and y: r = compose(r, f12)
        elif x: r = compose(r, f1)
        elif y: r = compose(r, f2)
    return r

# ---------------- primes, discriminants, hashing ----------------
def is_probable_prime(n, rounds=40, rng=random.Random(7)):
    if n < 2: return False
    for p in (2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37):
        if n % p == 0: return n == p
    d, s = n - 1, 0
    while d % 2 == 0: d //= 2; s += 1
    for _ in range(rounds):
        a = rng.randrange(2, n - 1); x = pow(a, d, n)
        if x in (1, n - 1): continue
        for _ in range(s - 1):
            x = x * x % n
            if x == n - 1: break
        else: return False
    return True

def discriminant(seed: bytes, bits: int) -> int:
    i = 0
    while True:
        h = b''.join(hashlib.sha256(seed + i.to_bytes(4, 'big') + j.to_bytes(2, 'big')).digest()
                     for j in range((bits + 255) // 256))
        n = int.from_bytes(h, 'big') >> (len(h) * 8 - bits)
        n |= 1 << (bits - 1)
        n = n - (n % 8) + 7          # p = 7 mod 8, so D = -p = 1 mod 8
        if is_probable_prime(n): return -n
        i += 1

def hash_to_prime(x, y, bits=256):
    data = repr((x, y)).encode()
    i = 0
    while True:
        n = int.from_bytes(hashlib.sha256(data + i.to_bytes(4, 'big')).digest()
                           + hashlib.sha256(data + i.to_bytes(4, 'big') + b'x').digest(), 'big')
        n = (n >> (512 - bits)) | (1 << (bits - 1)) | 1
        if is_probable_prime(n): return n, i
        i += 1

# ---------------- VDF and Wesolowski proof ----------------
def generator(D): return reduce((2, 1, (1 - D) // 8))

def evaluate(x, T, D):
    y = x
    for _ in range(T): y = compose(y, y)
    return y

def prove(x, y, T, D, ell_bits=256):
    ell, _ = hash_to_prime(x, y, ell_bits)
    q = (1 << T) // ell
    return power(x, q, D)

def verify(x, y, pi, T, D, ell_bits=256):
    ell, _ = hash_to_prime(x, y, ell_bits)
    r = pow(2, T, ell)
    return multi_power(pi, ell, x, r, D) == y

# ---------------- tests and measurement ----------------
def selftest():
    D = discriminant(b'selftest', 512)
    g = generator(D)
    assert disc(g) == D
    a = power(g, 12345, D); b = power(g, 67890, D)
    assert compose(a, b) == power(g, 12345 + 67890, D), "exponent law"
    assert disc(compose(a, b)) == D
    T = 300
    y = evaluate(g, T, D)
    assert y == power(g, 1 << T, D), "evaluation equals repeated squaring"
    pi = prove(g, y, T, D)
    assert verify(g, y, pi, T, D), "honest proof verifies"
    bad_y = compose(y, g)
    assert not verify(g, bad_y, pi, T, D), "wrong output rejected"
    bad_pi = compose(pi, g)
    assert not verify(g, y, bad_pi, T, D), "wrong proof rejected"
    print("self-test passed: group law, evaluation, honest proof, two tampered cases rejected")

def measure(bits, T=1000, ell_bits=256, seed=b'measure'):
    D = discriminant(seed + str(bits).encode(), bits)
    x = generator(D)
    y = evaluate(x, T, D)
    pi = prove(x, y, T, D, ell_bits)
    C.reset()
    ok = verify(x, y, pi, T, D, ell_bits)
    assert ok
    return dict(bits=bits, compositions=C.compositions, reduce_steps=C.reduce_steps,
                mul=dict(sorted(C.mul.items())), red_mul=dict(sorted(C.red_mul.items())),
                xgcd=dict(sorted(C.xgcd.items())), unreduced_bits=list(C.unreduced_bits))

# ---------------- in-SNARK cost model ----------------
# RV32IM instructions for one schoolbook n-bit x n-bit multiplication with 32-bit limbs,
# measured with analysis/vdf_proto/bigmul.c in the Unicorn emulator.
RV_MUL = {64: 122, 128: 350, 256: 1190, 512: 4406, 1024: 16982, 1536: 37750,
          2048: 66710, 3072: 149206, 4096: 264470}
BEZOUT_CHECK_MULS = 4      # an extended gcd is replaced by checking a*x + b*y = g and g | a, g | b
REDUCTION_CHECK_MULS = 15  # reduction is replaced by checking a unimodular matrix and the reduced form
MR_ROUNDS, ELL_BITS = 10, 256

def bucket(bits):
    for lim in sorted(RV_MUL):
        if bits <= lim: return lim
    return max(RV_MUL)

def snark_cycles(r):
    """Estimated zkVM cycles to verify one proof when the prover supplies hints (gcds,
    reduced forms, quotients) and the guest only checks them with multiplications."""
    comp = sum(RV_MUL[k] * n for k, n in r['mul'].items())
    bez = sum(RV_MUL[k] * n * BEZOUT_CHECK_MULS for k, n in r['xgcd'].items())
    red = sum(RV_MUL[bucket(b)] * REDUCTION_CHECK_MULS for b in r['unreduced_bits'])
    # hash to prime: Miller-Rabin on a 256-bit candidate; each modular multiplication is
    # about one 256-bit product and two 512-bit products for the reduction
    mr = MR_ROUNDS * ELL_BITS * 1.5 * (RV_MUL[256] + 2 * RV_MUL[512])
    native_reduce = sum(RV_MUL[k] * n for k, n in r['red_mul'].items())
    return dict(composition=comp, bezout=bez, reduction_check=red, hash_to_prime=mr,
                total=comp + bez + red + mr, naive_reduction_loop=native_reduce)

SLOTS_PER_ERA = 12096
SEGMENTS_PER_ERA = 40          # entropy injection every 50 blocks, about 300 slots
SLOTS_PER_SEGMENT = 300
AGG_COEFF_BITS = 128           # Fiat-Shamir coefficients; 64 bits can be ground (proposal Section 5.4.4)
AGG_WINDOW = 6                 # Pippenger window
AES_ERA_CYCLES = 2.2e15        # Section 5.4.3 of the proposal
CLUSTER_CYCLES_PER_S = (2.5e7, 4.2e7)  # 16 RTX 5090s, estimated from SP1's published results

if __name__ == '__main__':
    selftest()
    print()
    for bits in (1024, 1665, 2048):
        r = measure(bits)
        c = snark_cycles(r)
        comps = r['compositions']
        per_comp = (c['total'] - c['hash_to_prime']) / comps
        # aggregated: per segment, prod y_i^{c_i} by Pippenger (shared squarings, then per window
        # one bucket addition per output and two per bucket) and one proof of exponentiation
        windows = -(-AGG_COEFF_BITS // AGG_WINDOW)
        pip = AGG_COEFF_BITS + windows * (SLOTS_PER_SEGMENT + 2 * (1 << AGG_WINDOW))
        agg_comps = SEGMENTS_PER_ERA * (pip + comps)
        era_slot = SLOTS_PER_ERA * c['total']
        era_agg = agg_comps * per_comp + SEGMENTS_PER_ERA * c['hash_to_prime']
        print(f"D = {bits} bits: {comps} compositions per verification "
              f"({r['reduce_steps']} naive reduction steps avoided by hints)")
        print(f"  zkVM cycles per proof (software bigint, hints): {c['total']:.3e}  "
              f"[composition {c['composition']:.2e}, bezout {c['bezout']:.2e}, "
              f"reduction check {c['reduction_check']:.2e}, hash-to-prime {c['hash_to_prime']:.2e}]")
        print(f"  for comparison, the naive reduction loop alone would cost {c['naive_reduction_loop']:.2e}")
        for label, cyc in (("per-slot proofs", era_slot), ("aggregated per segment", era_agg)):
            lo, hi = (cyc / CLUSTER_CYCLES_PER_S[1] / 3600, cyc / CLUSTER_CYCLES_PER_S[0] / 3600)
            print(f"  one era, {label}: {cyc:.2e} cycles = {AES_ERA_CYCLES / cyc:,.0f}x less than AES; "
                  f"{lo:.1f}-{hi:.1f} h on the 16-GPU cluster (era lasts 3.36 h)")
        print()
