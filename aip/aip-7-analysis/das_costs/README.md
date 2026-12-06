# Costs of data availability sampling on Subspace records (PoC-4 step 1)

The cryptography of AIP-7's samples, proof sets and consistency checks, implemented in [`crates/subspace-das`](../../../crates/subspace-das) ([PoC-4 design](../poc-4-design.md), Sections 3, 4, 6) and measured on a full data segment (synthetic bytes, real commitments built by PoC-1's `subspace-data-segments`) with the reference string Subspace embeds.

```bash
cargo test --release -p subspace-das            # add -- --ignored for the FK20 order test
taskset -c 0 cargo run --release -p subspace-das --example costs
```

Output: [`costs_output.txt`](./costs_output.txt). One core of a 2.3 GHz Xeon (cloud machine), `rust-kzg-blst` at the revision Subspace pins.

## What is implemented and tested

- **Grid and ordering.** 256 rows (piece positions, source and parity interleaved as the archiver lays them out) by 65,536 columns. Column `s` is `f_row(ω^s)` in **natural order**, the same position as the farmer's s-bucket `s` and the point at which solutions open the record commitment. Group `g` holds columns `g + j · 4096`, `j = 0 … 15`: the coset `ω^g · ⟨ω^4096⟩`, in the order `check_proof_multi` expects. `rust-kzg`'s FK20 `data_availability` returns proofs bit-reversed; the crate uses `data_availability_optimized` (natural order) and stores proof sets in natural group order. Tests pin all of this: the extension's even columns are the record's chunks, its odd columns are `ErasureCoding::extend`'s parity in order, `Kzg::create_witness(poly, 2^16, s)` verifies against column `s`, and FK20's bit-reversed output at `bitrev12(g)` equals proof `g` (ignored test, slow).
- **Row extension** by FFT, consistent with the record commitment computed as the archiver does (`Kzg::poly` and `Kzg::commit`), for a source and a parity row.
- **FK20 proof sets** for all 4,096 groups (4,096 × 48 bytes = 192 KiB), strict decoding (canonical, on the curve, in the subgroup), and a single group's multi-proof on demand. FK20 proofs equal on-demand proofs at 8 groups, including 0, 1 and 4,095.
- **Samples** of 664 bytes for `c` = 16 and their check: the multi-proof against `C_row` on the coset (needs `[τ^16]_2`), and `C_row` against the segment commitment by `subspace-verification`'s `is_record_commitment_hash_valid`. A sample from a source row (FK20 proof) and a parity row (proof on demand) verify; corrupting any field fails (index fields, each of the 16 cells, the proof, `C_row`, the witness, the segment commitment), and so does every single-bit flip of the 664-byte encoding.
- **Batched proof-set check** of all 4,096 proofs of a row with one random linear combination, as EIP-7594's `verify_cell_kzg_proof_batch` (Fiat–Shamir weights `r^g`, an aggregated interpolation polynomial of degree < 16, two 4,096-point MSMs, one two-pairing check; the algorithm is documented in `proof_set.rs`). It accepts a correct set and rejects one wrong proof at groups 0, 1,234 and 4,095, two swapped proofs, one wrong cell, and another row's commitment.
- **Custody keys and strata.** `t = LE64(BLAKE3(LE64(data_index))[0..8]) mod S_e`, key `= BLAKE3("aip7-custody" ‖ row (1 byte) ‖ LE64(t) ‖ LE64(era))`, `S_e = max(1, 2^⌊log2(n · 2 / 1024)⌋)` in integers (1 at 1,000 nodes, 128 at 100,000). Known values were checked against an independent implementation.
- **Manifest check.** 256 commitments are `extend_commitments` of the 128 source commitments (the archiver's code path), and the segment commitment derived from them matches the header. A real segment passes; a modified parity commitment, a modified source commitment, and a segment commitment over an inconsistent parity row fail.

## Results (one core)

| Operation | Who | Time | AIP-7 cites |
|---|---|---|---|
| FK20, all 4,096 group proofs of one record | writer | **7.9 s** | 8.0 s |
| FK20 precomputation for `c` = 16 (once per reference string) | writer | 24 s | — |
| Encode / strictly decode a proof set (192 KiB) | writer / custodian | 11 ms / 213 ms | — |
| Row extension, FFT 2^16 from coefficients | server | **16 ms** | 21 ms |
| Row extension from the record's values (inverse FFT 2^15 + FFT 2^16) | server | 24 ms | — |
| One group's multi-proof on demand | server without proof sets | 366 ms | about 0.3 s |
| Record commitment (MSM 2^15) | custodian | 272 ms | about 0.3 s |
| Verify one sample: multi-proof only | sampler | **1.49 ms** | 1.55 ms |
| Verify one sample: decode, multi-proof and row witness | sampler | 2.5–2.8 ms | — |
| Batched check of one row's 4,096 proofs | custodian | **113 ms** | — |
| Manifest check (extend 128 commitments, derive the segment commitment) | sampler | 94–100 ms | — |
| All 32,768 custody keys of an era (`S_e` = 128) | every node | 2.7 ms | — |

## Findings

- **AIP-7's CPU figures hold in the crate.** FK20 takes 7.9 s per record (0.56 core-hours per segment against AIP-7's 0.57), the multi-proof check 1.5 ms, and the row extension 16 ms (24 ms when starting from the record's values instead of its coefficients).
- **A full sample check is about 2.5 ms, not 1.55 ms.** The 1.55 ms covers the multi-proof. The witness of `C_row` against the segment commitment is a second KZG check of about 1 ms. With 75 samples a segment costs a sampler about 0.19 s of CPU plus 0.1 s for the manifest check.
- **The row witness is redundant once the manifest is checked** (adopted in AIP-7 Section 2: samples are now 568 bytes). A sampler that has checked the manifest holds all 256 record commitments, so it can compare `C_row` by equality and skip the witness. A sample would then need only the index fields, the cells and the proof: 568 bytes instead of 664, and about 1.5 ms to check. Adopted in AIP-7; `subspace-das` encodes the 568-byte form since PoC-4 step 2 (this page's figures are for the 664-byte form).
- **The batched proof-set check works and is cheap.** It takes 113 ms per row, against 6.1 s for 4,096 separate checks, so the custodian's check is not a bottleneck. Decoding the proof set with subgroup checks (213 ms) costs more than the check itself. A custodian's whole check of one row (commitment, extension, decoding, batched check) takes about 0.6 s.
- **Proofs on demand are as expensive as AIP-7 says.** A multi-proof on demand costs 0.37 s, as much as a single opening, so proof sets from the writer remain necessary.
- **The 664-byte encoding packs `data_index` into 40 bits.** AIP-7 budgets 8 bytes for the index fields, and a u64 index with the row and group would take 11. 2^40 segments of 128 MiB is far more than needed.
- **Ordering is natural everywhere except inside `rust-kzg`'s FK20.** The crate converts FK20's output once and documents the convention, so samplers, servers and farmers agree on column `s`.

---

## 中文摘要

**PoC-4 第一步：数据可用性抽样的密码学部分与开销**

- **实现**：新 crate `subspace-das`，包括：
  - 网格与顺序约定：列按自然顺序，第 s 列就是农民的第 s 个 s-bucket；第 g 组是陪集 ω^g·⟨ω^4096⟩ 上的 16 个格；rust-kzg 的 FK20 输出是位反转顺序，crate 改为自然顺序存储；
  - 用 FFT 扩展行，与归档器的记录承诺一致；
  - FK20 证明集（4,096 × 48 字节 = 192 KiB）和按需计算单组证明；
  - 664 字节样本及其校验；
  - 用随机线性组合批量校验整行证明集；
  - 托管键与分层数 S_e；
  - 承诺清单一致性检查。
- **测试**：用真实承诺的合成数据段测试。样本可以通过校验，篡改任一字段或编码中的任一比特都会被拒绝；FK20 证明与按需计算的证明一致；批量校验接受正确的证明集，拒绝含一个错误证明的证明集；清单检查拒绝被改动的校验行承诺。
- **单核开销**：
  - 每条记录 FK20 7.9 秒（AIP-7 引用 8.0 秒，每段 0.56 核时）；
  - 多重证明校验 1.49 毫秒（AIP-7 引用 1.55 毫秒），加上行承诺见证的完整样本校验约 2.5 毫秒；
  - 行扩展 16 毫秒（AIP-7 引用 21 毫秒）；
  - 整行证明集批量校验 113 毫秒，逐个校验则约 6.1 秒；
  - 清单检查约 0.1 秒，按需计算单组证明 0.37 秒。
- **发现**：
  - 抽样节点检查清单后已经掌握全部 256 个记录承诺，样本中的行承诺和见证就多余了，样本可以缩到 568 字节、校验降到约 1.5 毫秒（建议，未采用）；
  - 为了保持 664 字节，data_index 用 40 位编码。
