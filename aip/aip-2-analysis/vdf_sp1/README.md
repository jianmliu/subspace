# Class-group VDF verification in SP1 (RQ-S6)

Measures what it costs to verify one class-group Wesolowski VDF proof inside the SP1 zkVM, for proposal Section 5.4.4. The guest checks each group composition from prover-supplied hints, with multiplications only.

## Contents

| Path | Role |
|---|---|
| `trace.py` | Builds a proof with `../vdf_proto/vdf_proto.py` and writes a verification trace (`AVDF3`): a statement header, compositeness proofs for the discriminant derivation, `y`, `π`, and one hint record per composition. Also holds the shared header and discriminant code |
| `agg_trace.py` | Builds one aggregated proof for all `K` slot outputs of a segment and writes an `AVDF4` trace (same header as `AVDF3`): 128-bit Fiat–Shamir coefficients, a 256-bit `ℓ`, and hints for the left side `π^ℓ · x^(E mod ℓ)` and the right side `∏ y_i^(c_i)` (Pippenger, 6-bit windows, compositions with the identity skipped). `--fake J` corrupts output `J` and computes every hint honestly for the fake data; `--unreduced J` sends output `J` as an equivalent unreduced form; `--skip-prime 1` claims the first prime candidate composite with a bogus witness |
| `program/` | SP1 guest (`no_std` crate on SP1's `std`). For both formats it first derives the discriminant from the header (below), takes the fixed generator as `x`, and checks that every input form is reduced. For `AVDF3` it recomputes `ℓ` by hash to prime and Miller–Rabin, computes `r = 2^T mod ℓ`, drives the multi-exponentiation `π^ℓ · x^r`, checks every composition from its hints, compares with `y`, and commits the result. For `AVDF4` it also recomputes the coefficients, `E mod ℓ`, and the Pippenger product, and commits whether both sides agree. Both commit the verdict and a SHA-256 digest of the statement. Feature `precompile` routes large multiplications through SP1's `uint256` multiply-add and add-with-carry precompiles |
| `program/riscv64im-succinct-zkvm-elf.json` | Target spec emulating SP1's `riscv64im-succinct-zkvm-elf` with a stock Rust nightly, because SP1's prebuilt toolchain could not be downloaded here |
| `script/` | Host on `sp1-sdk` 6.10.0: executes the guest and prints instructions, syscalls, and SP1 prover gas. Feature `portable` selects SP1's portable executor |

The hint checks per composition: `w = gcd(a1, a2, g)` through `a1 = s·w`, `a2 = t·w`, `g = u·w`, and a Bézout identity; the composition congruences `l·s = k·t − h` and `m·(s·t) = t·u·k − h·u − s·c1`; the unreduced composite `(s·t, w·u − (k·t + l·s), k·l − w·m)`; and a unimodular matrix mapping it to the claimed result, which must be reduced. **These checks are a prototype and need cryptographic review.**

## Statement header and discriminant

Both formats start with a 56-byte header: segment id (`u64`), 32 bytes of public randomness, discriminant bit length (`u32`), `T` (`u64`), and the output count `K` (`u32`). Candidates are `p_i = (H("aigg-vdf-disc" ‖ id ‖ rand ‖ i) with top bit set) | 7`; the discriminant is `D = −p_c` for the first prime candidate `p_c`. The trace gives `c` and, for each `i < c`, a nontrivial factor (tag 0) or a Miller–Rabin witness (tag 1), so the prover can neither choose `D` nor skip to another prime. The start is `x = (2, 1, (1 − D)/8)`. The Fiat–Shamir hashes for `c_i` and `ℓ` and the committed digest cover the header, `D`, and all outputs, with separate tags. These requirements come from the soundness proof in proposal Section 5.4.4.

## Build and run

Requirements: Rust stable and nightly with `rust-src`, `protoc`, Python 3.

```bash
python3 -I trace.py 1024 1000 /tmp/trace1024.bin [SEGMENT_ID]
```

```bash
python3 -I agg_trace.py 1024 300 10 /tmp/agg1024.bin
```

Append `--fake 150` to the second command for the faked-output test, `--unreduced 7` or `--skip-prime 1` for the input-check tests, and `--seg ID` for another segment.

```bash
cd program && RUSTFLAGS="-C passes=lower-atomic -C link-arg=--image-base=2013265920 -C panic=abort --cfg getrandom_backend=\"custom\"" cargo +nightly build --release -Z build-std=std,panic_abort -Z build-std-features=compiler-builtins-mem -Z json-target-spec --target riscv64im-succinct-zkvm-elf.json
```

Add `--features precompile` for the precompile variant. The `RUSTFLAGS` mirror those of `sp1-build` 6.10.0 (`--image-base` is SP1's `STACK_TOP`, `0x7800_0000`).

```bash
cd script && cargo build --release
```

```bash
script/target/release/vdf-verify-script program/target/riscv64im-succinct-zkvm-elf/release/vdf-verify-program /tmp/trace1024.bin
```

## Results, first formats `AVDF1`/`AVDF2` (4 December 2026; sp1-sdk 6.10.0; T = 1,000; 256-bit ℓ)

These runs predate the statement header: the prover supplied `D` and `x`. They measure verification alone.

| Discriminant | Compositions | Guest | Instructions | Precompile calls | Prover gas | Verified |
|---|---|---|---|---|---|---|
| 1,024 bits | 451 | software | 55,632,510 | 0 | 46,560,931 | yes |
| 1,024 bits | 451 | precompile | 94,115,725 | 98,416 | 79,690,169 | yes |
| 1,665 bits | 445 | software | 102,112,682 | 0 | 85,939,601 | yes |
| 1,665 bits | 445 | precompile | 158,115,492 | 381,656 | 135,185,736 | yes |
| 2,048 bits | 444 | software | 106,199,680 | 0 | 88,324,198 | yes |
| 2,048 bits | 444 | precompile | 146,035,780 | 402,554 | 124,425,195 | yes |

Tamper tests: flipping one byte in the middle of the hints, or in the last hint record, makes the guest halt with exit code 1, for both guests.

Aggregated segment, `K = 300` outputs (`agg_trace.py`, software guest):

| Discriminant | Compositions | Instructions | Prover gas | Result |
|---|---|---|---|---|
| 1,024 bits | 8,292 | 1,132,148,353 | 990,710,074 | accepted |
| 1,024 bits, output 150 faked, hints honest for the fake data | 8,325 | 890,721,829 | 744,659,674 | rejected by the batch equation (`verified: false`, exit code 0) |
| 2,048 bits | 8,285 | 2,635,460,213 | 2,305,815,249 | accepted |

Execution took about one minute per segment on 4 cores. Prover gas varies between runs with the same composition count, among other things because hash to prime may test a different number of candidates.

Findings:

- **The software guest is the faster one.** SP1 6.10.0 still exports `syscall_u256x2048_mul`, but its executor implementation panics with "This method should be deprecated." The remaining `uint256` precompiles work 256 bits at a time, and the conversions and calls cost more than `num-bigint`'s 64-bit software multiplication saves.
- **The earlier RV32 cost model overestimated by about 6.5×** (`3.0 × 10^8` modeled against `4.7 × 10^7` measured at 1,024 bits), mainly because SP1 is RV64 and multiplies 64-bit limbs.
- With SP1's native executor, the precompile variant initially aborted the executor process; with the portable executor, the cause showed as the deprecated `u256x2048_mul`. After switching to the `uint256` precompiles, both executors give identical counts.

## Results with the statement header (`AVDF0`/`AVDF3`/`AVDF4`, same setup, software guest)

| Input | 1,024 bits | 2,048 bits |
|---|---|---|
| `AVDF0`, derivation only, segment ids 1, 2, 3 (first prime at candidate) | `3.70 × 10^8` (326), `1.06 × 10^9` (973), `1.37 × 10^9` (1,280) | `3.27 × 10^9` (280), `6.30 × 10^9` (879), `8.18 × 10^9` (1,060) |
| `AVDF3`, single proof, `T = 1,000` | `4.11 × 10^8`, verified | `3.37 × 10^9`, verified |
| `AVDF4`, `K = 300` | `1.14 × 10^9` (8,301 compositions), verified | `5.18 × 10^9` (8,316 compositions), verified |
| `AVDF4`, `K = 300`, output 150 faked | `1.35 × 10^9`, `verified: false` | — |
| `AVDF4`, `K = 20`, output 7 unreduced | rejected, exit code 1 | — |
| `AVDF4`, `K = 20`, first prime claimed composite | rejected, exit code 1 | — |

Values are SP1 prover gas. Each Miller–Rabin exponentiation costs about `9.7 × 10^6` gas at 1,024 bits and `6.7 × 10^7` at 2,048. The first prime sits near candidate `ln p / 2` on average (about 355 and 710; a sample of 40 segment ids at 1,024 bits gave a mean of 358), with a geometric tail, so a fresh discriminant per segment is costly; proposal Section 5.4.4 proposes one per era.

### Cheaper derivation (prover side only)

The guest accepts any nontrivial factor as a compositeness proof, so a prover that factors more candidates replaces exponentiations by single divisions without changing the consensus rule. `trace.py --rho N` tries Pollard–Brent rho for about `2N` steps on each candidate that survives trial division to `2^16`:

| `AVDF0` input | MR witnesses, default → `--rho 65536` | Gas, default → `--rho 65536` |
|---|---|---|
| 1,024 bits, segment 1 | 28 → 13 | `3.70 × 10^8` → `2.29 × 10^8` (−38%) |
| 1,024 bits, segment 2 | 99 → 44 | `1.06 × 10^9` → `5.45 × 10^8` (−49%) |
| 2,048 bits, segment 1 | 39 → 17 | `3.27 × 10^9` → `1.81 × 10^9` (−45%) |

Python's rho took 44–182 s per derivation here; GMP-ECM would reach larger factors. Over 16 discriminant derivations (about 8,500 candidates), the share of candidates with no factor below `B` matched `1.123 / ln B` within 3% for `B = 2^16, 2^20, 2^24`. A hand-written fixed-size Montgomery exponentiation was also tried and cost 16–23% **more** gas than `num-bigint`'s `modpow`, so it was dropped.

### Final test: Baillie–PSW (`--features bpsw`)

With feature `bpsw` the guest decides the discriminant's primality by Baillie–PSW (trial division, Miller–Rabin to base 2, strong Lucas with Selfridge's method A) instead of 10 fixed Miller–Rabin bases. The Lucas ladder's three multiplications per bit run in the Montgomery domain. The same Rust code, compiled natively, agrees with a sieve on all odd numbers from 31 to 200,000 and rejects the strong Lucas pseudoprimes 5459, 5777, 10877, … and the base-2 strong pseudoprimes 2047, 3277, 4033, …

| `AVDF0` input | 10 Miller–Rabin bases | Baillie–PSW, `%` reduction (first version) | Baillie–PSW, Montgomery |
|---|---|---|---|
| 1,024 bits, segment 1 | `3.70 × 10^8` | `3.38 × 10^8` | `3.21 × 10^8` |
| 1,024 bits, segment 1, `--rho 65536` | `2.29 × 10^8` | `1.97 × 10^8` | `1.80 × 10^8` |
| 2,048 bits, segment 1 | `3.27 × 10^9` | `2.95 × 10^9` | `2.90 × 10^9` |

The final test thus falls from 10 to about 5.0 (1,024 bits) or 4.4 (2,048 bits) Miller–Rabin equivalents; the strong Lucas test costs about 4 of them. Both rules pick the same discriminants here.

With feature `esbpsw` the Lucas half is Grantham's extra strong Lucas test instead: `Q = 1`, `P` the first of 3, 4, 5, … with Jacobi symbol `((P^2 − 4)/n) = −1`, pass if `U_d ≡ 0` and `V_d ≡ ±2`, or `V_(d·2^r) ≡ 0` for some `0 ≤ r < s − 1`. Only `V` is computed (two Montgomery multiplications per bit), and `U_d ≡ 0` is checked as `2 V_(d+1) ≡ P V_d`. Natively it agrees with a sieve from 31 to 200,000, its pseudoprimes there are OEIS A217719 (989, 3239, 5777, 10877, 27971, …), and it accepts the Mersenne primes `2^521 − 1` and `2^607 − 1`.

| `AVDF0` input | 10 Miller–Rabin bases | Baillie–PSW, Selfridge, Montgomery | Baillie–PSW, extra strong |
|---|---|---|---|
| 1,024 bits, segment 1 | `3.70 × 10^8` | `3.21 × 10^8` | `3.04 × 10^8` |
| 1,024 bits, segment 1, `--rho 65536` | `2.29 × 10^8` | `1.80 × 10^8` | `1.63 × 10^8` |
| 2,048 bits, segment 1 | `3.27 × 10^9` | `2.90 × 10^9` | `2.81 × 10^9` |
| 2,048 bits, segment 1, `--rho 65536` | `1.81 × 10^9` | `1.49 × 10^9` (`%` version) | `1.35 × 10^9` |

The extra strong variant brings the final test to about 3.2 Miller–Rabin equivalents at either size (its Lucas part about 2.2).

## Limitations

- **Executed, not proven.** Prover gas approximates proving cost (SP1 documents it as "roughly calibrated to be of a similar magnitude to RISC-V cycle count"); no proof was generated, as this machine (4 cores, 15 GB) is too small for proofs of this size.
- **Toolchain emulation.** The guest was built with a stock nightly and a custom target spec, not SP1's own toolchain; instruction counts may differ slightly from an official build.
- The hint checks and the soundness proof (proposal Section 5.4.4) need review. Primality tests use 10 fixed Miller–Rabin bases, which is adequate for hash-derived candidates but should become Baillie–PSW in production.
- The 32 bytes of public randomness are a constant here; in a chain they would come from the previous era's proof-of-time outputs.
