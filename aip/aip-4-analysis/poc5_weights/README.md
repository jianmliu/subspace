# PoC-5: publish-challenge cap and benchmarked weights

The two items the [implementation plan](../../implementation-plan.md) left open after step 5 of the [PoC-5 design](../poc-5-design.md): the cap on open publish challenges that AIP-4 Section 5a adopted, and FRAME benchmarks in place of the pallet's placeholder weights.

## Cap on open publish challenges

AIP-4 Section 5a limits the publish challenges open at once to `3 · T_pub / 2`, so that answers that are due fit in the blocks before their deadlines (three 1 MiB answers per block).

- `Config::MaxOpenPublishChallenges`: 15 in the mock and in `subspace-test-runtime`, where `T_pub` = 10.
- The storage value `OpenPublishChallenges` counts the entries of `PublishChallenges`. It goes up in `publish_open` and down in `publish_answer` and `publish_resolve`, the only places a publish challenge is removed.
- `publish_open` at the cap fails with `TooManyPublishChallenges` before the reader's deposit is taken.
- Test `publish_challenge_cap`: 15 openings, the 16th refused with the reader's balance unchanged, an answer and 14 resolutions each free a slot, and the counter equals the number of open challenges after every step.

## Benchmarks

```bash
CARGO_TARGET_DIR=… ./scripts/poc5-runtime-benchmark.sh      # about 3.5 minutes
```

- **Benchmarks:** `crates/pallet-data-domain/src/benchmarking.rs`, FRAME v2, all 21 calls.
- **Runner:** `crates/data-domain-benchmark`, frame-benchmarking-cli's `benchmark pallet` over the Wasm of `subspace-test-runtime` built with `runtime-benchmarks`. The test runtime has no node binary with a benchmark command, and everything in the crate is behind that feature.
- **Test runtime:** `define_benchmarks!` and the `Benchmark` runtime API, only under `runtime-benchmarks`. The production runtime is not changed.
- **Run:** Wasm compiled, 20 steps × 10 repeats, from empty storage.
- **Output:** [`benchmark_output.txt`](./benchmark_output.txt); the weights are in `crates/pallet-data-domain/src/weights.rs`, used by the test runtime as `SubstrateWeight<Runtime>`.
- **Fixture:** `crates/pallet-data-domain/src/fixtures/challenges.data`, 6,777 bytes, generated natively by `sp-data-domain`:
  ```bash
  SKIP_WASM_BUILD=1 cargo test -p pallet-data-domain --features runtime-benchmarks generate_poc5_fixtures -- --ignored
  ```
  - It holds a record commitment, a publish answer `(y, π)`, and for widths 1–8 a published challenge (`β`s, ciphertexts, key hash) and the D2 openings.
  - The 1 MiB record is not stored: its scalars are derived in Wasm.

**Machine.** Apple M4 Mac mini, idle. Step 5's Wasm times were measured on a 4-core 2.3 GHz cloud Xeon shared with other builds (load about 13), so the two sets of figures are not from the same machine. Weights for a deployment must be benchmarked on its reference hardware.

### Weights at the largest components

Each weight is the benchmarked execution time plus ParityDb reads (8 µs each) and writes (50 µs each). Values are `ref_time` in ms.

| Call | Worst case benchmarked | Weight | Placeholder | Step 5, Wasm `apply_extrinsic` |
|---|---|---|---|---|
| `register`, `bond_more`, `bond_less`, `request_exit` | operator 0, whose path in the free-bond Fenwick tree is the longest (13 nodes; the path depends on the id, not on the number of operators) | 1.16, 1.07, 1.07, 0.92 | 0.05, 0.03, 0.03, 0.03 | 0.14–0.6 (small calls) |
| `withdraw` | its only branch | 0.28 | 0.04 | |
| `create(n)`, `update(n)` | `n` = `MaxRecords` = 4,096; all 64 assignment draws made (the first 61 fail) | 6.58, 6.74 (1.45 ms + 0.48 µs per record, plus 221 reads) | 0.2 + 0.00002·n | 0.41 (1 record), 1.26 (1,058 records) |
| `receipt` | the last receipt of a pending update (ingestion challenges on, as in the test runtime) | 0.08 | 0.06 | |
| `release`, `claim`, `cancel_expired` | 8 replicas (`MaxReplicas`), all paid and reservations freed | 3.09, 0.93, 2.37 | 0.15, 0.08, 0.15 | |
| `challenge_commit` | the audit branch | 0.43 | 0.08 | |
| `challenge_publish(w)` | well formed, `w` = 4, an object of 4,096 records (deepest Merkle path) | 1.61 (0.24 + 0.32·w) | 0.16 | 1.0–2.6 |
| `challenge_answer` | `Passed` on an ingestion challenge for the last replica of a pending update that replaces an exiting operator's replica, so the old version is released | 3.51 | 0.06 | |
| `challenge_dispute_value` (D1) | upheld; charged at `MaxWidth`, since the challenge's width is not in the call | 6.96 (5.36 + 0.32·w) | 0.5 | 8.3–9.6 |
| `challenge_dispute_key(w)` (D2) | `Passed`, then the same branch as `challenge_answer`; charged by the number of proofs sent | 36.4 at `w` = 4 (0.86 + 8.16·w) | 3.2 | about 11 per constraint |
| `challenge_resolve`, `publish_resolve` | `Failed` on the replica's last strike: slash, settle, drop, and a replacement found after all 64 draws | 5.05, 5.11 | 0.2, 0.2 | |
| `migrate` | a replacement found after all 64 draws | 3.93 | 0.2 | |
| `publish_open` | 8 replicas, one below the cap | 0.34 | 0.08 | 0.14–0.6 (small calls) |
| `publish_answer` | a 1 MiB record with a 12-level Merkle path | 31.8 | 2.0 | 46–55 |

- **The placeholders were too low for every call, by 1.3 times (`receipt`) to 58 times (`challenge_answer`)**: `register` 23 times, `publish_answer` 16, D1 14, D2 11. Small calls are dominated by storage access, which the placeholders left out: `register` writes 13 nodes of the Fenwick tree, and `create` with 64 assignment draws reads 221 items.
- **The weights do not cover a call's decoding and signature check.** The Step 5 column is the Wasm time of the whole `apply_extrinsic`, on the slower machine: decoding the call, hashing the signing payload (1 MiB for a publish answer) and the transaction extensions, which FRAME weights leave to the base extrinsic weight and the length fee. For `publish_answer` that is about 15–20 ms per answer on the step 5 machine, not charged as weight. Block length limits publish answers to 3 per block (below), so the uncharged time is at most about 60 ms per block.
- **D1 executes in 5.7 ms at width 1 and D2 in 8.2 ms per constraint here, against 8.3–9.6 ms and about 11 ms in step 5.** The step 5 figures include about 0.2 ms of per-extrinsic overhead and were taken on the slower, loaded machine; the difference was not measured on one machine.

### Per block

Normal class: 1,500 ms of weight and 3,932,160 bytes. The base extrinsic weight is 0.108 ms. Tests `data_domain_weights_fit_in_a_block` and `data_domain_calls_per_block` in `subspace-test-runtime`.

| Call | Signed extrinsic | Fit by weight | Fit by length |
|---|---|---|---|
| `publish_answer` | 1,049,209 bytes | 47 | **3** |
| D1 | 222 bytes | **212** | 17,712 |
| D2, `ℓ` = 4 | 331 bytes | **41** | 11,879 |

Every call fits in one block at its largest components. Three publish answers per block, as AIP-4 Section 5a assumes, is set by block length, not weight.

### Checks

- All 12 L1 scenarios pass with the benchmarked weights and the fees they imply, with no change to the test balances: `cargo test --release -p data-domain-l1 --test l1 -- --test-threads 2`.
- Pallet tests: 23, and 44 with `runtime-benchmarks` (each benchmark runs once on the mock).

## Not done

- Benchmarks on reference hardware (here: one M4).
- Weights at AIP-4's values (`T_pub` 100, eras of 2,016 blocks); the test runtime uses the short L1 values.
- Step 3's simplifications remain:
  - audits are not assigned by the beacon, and skipped audits are not penalized;
  - slashed funds stay in the pallet account;
  - operators do not persist state.
