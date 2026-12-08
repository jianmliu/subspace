# Security of the hybrid hash-based data availability scheme

**Status:** argument written 2026-12-08, **not externally reviewed**. Companion to [`README.md`](./README.md), section 6. The parameters are those of AIP-6 and AIP-7 data segments.

## Summary

- **One random combination is not enough.** The writer sees `ρ` before it decides which records to release. It can therefore try to make the released records look consistent while some combination of them is not. A union bound over the record sets it could leave standing gives about **0.11**, not a negligible error. This does not show an attack, but it means the claim made earlier ("one combination suffices") was proven only when every record is checked.
- **Two independent combinations fix it:**
  - the error is at most `(Q+1) · C(256,129) · |F|⁻²` ≈ `(Q+1) · 2⁻²⁵⁸`, for a writer making `Q` hash queries;
  - the cost is a second `y` (8 KiB in all) and 5 ms per custodian check (47 ms instead of 42, measured).
  - **Every record any honest party accepts is then a record of the encoding of one unique data matrix,** however the writer chooses what to withhold.
- **What the scheme then needs**, compared with KZG:
  - the hash and the random-oracle assumptions in place of the KZG setup and pairings;
  - **fraud proofs that reach nodes within the pending window**;
  - AIP-7's existing assumptions (custody condition, reconstruction, fork-choice guard).

  It does **not** need an honest custodian for every record, which section 6 of the README stated. A writer's inconsistent record either reaches an honest custodian or reconstructor, and is then proven wrong, or it does not, which is the withholding case AIP-7 already handles.
- **One property weaker than KZG is repairability.** A record that only the adversary holds and that matches no consistent encoding cannot be re-served by honest reconstructors. It stays unavailable, as if withheld, and the data stays unique and recoverable. A compact column fraud proof can expose it if any sampler holds one of its cells.

## 1. Setting

- **Field.** `F` is the scalar field of BLS12-381, `|F| ≈ 2^254.86`.
- **Data.** `X̃ ∈ F^{k×n}` with `k = 128` source records and `n = 2^15` chunks per record.
- **Codes.**
  - The column code `G: F^k → F^m`, `m = 256`, is Reed–Solomon (MDS) with distance `d = m − k + 1 = 129`. Any `k` rows of `G` form an invertible `G_S`.
  - The row code `G': F^n → F^{2n}` extends each record to its `2^16` s-bucket chunks.
- **The writer commits:**
  - 256 extended records `R_i ∈ F^{2n}`, by AIP-8's record roots and segment root `C`;
  - write `X_i ∈ F^n` for the source half (even positions) of `R_i`, and `X ∈ F^{m×n}` for the matrix of these rows.
- **Challenges.** `ρ_l = H(C, l)` for `l = 1 … t`. The writer then publishes `y_l ∈ F^k`, bound to the segment: in its header, or hashed with `C` into the segment's identifier.
- **Acceptance.** A party holding `R_i` with its path **accepts** record `i` if:
  - (a) `R_i` is under `C`;
  - (b) `R_i = G'(X_i)`;
  - (c) `⟨X_i, ρ_l⟩ = (G y_l)_i` for every `l`.
- **Fraud proof.** A record that fails (b) or (c), with its path and the `y_l`, is a fraud proof.

Let `P` be the set of records that pass (b) and (c). `P` is a function of `X`, the `ρ_l` and the `y_l`, which the writer chooses after seeing the `ρ_l`. The adversary chooses which records honest parties see; that does not change `P`, only which members of it get checked.

## 2. Properties wanted

1. **Agreement.** All records that pass, `X_P`, are rows of `G X̂` for one `X̂`, if `|P| ≥ k`. So any honest reconstructor decoding from any `k` accepted records obtains the same `X̂`.
2. **Recoverability.** If `k` accepted records can be obtained, `X̂` can be recovered. This is AIP-7's sampling and reconstruction, unchanged.
3. **Soundness of fraud proofs.** No valid fraud proof exists against an honestly encoded segment.
4. **Detection.** An inconsistent record that reaches an honest custodian or reconstructor leads to a fraud proof.

## 3. One combination, full coverage

**Lemma 1.** If `X` has a column outside the code `C_G = G·F^k`, then `Pr_ρ[Xρ ∈ C_G] ≤ 1/|F|`.

*Proof.* Let `π: F^m → F^m / C_G` be the quotient map. Then `ρ ↦ π(Xρ)` is linear, and nonzero because some column of `X` is not in `C_G`. Its kernel is a proper subspace of `F^n`, which a uniform `ρ` hits with probability at most `1/|F|`. ∎

`X` is fixed by `C` before `ρ = H(C)`; changing `X` means a new `C` and a new `ρ`. A writer trying `Q` commitments succeeds with probability at most `(Q+1)/|F|`.

If **every** record is checked and passes, then `Xρ = G y ∈ C_G`. So, except with that probability:
- every column of `X` is a codeword, `X = G X̂`;
- `y = X̂ρ`, since `G` is injective;
- by (b), every `R_i` is the correct extended record.

Agreement holds.

## 4. Why one combination is not enough in general

The writer can make records fail on purpose and withhold them, so that only a chosen set `P` is ever checked. Agreement fails if some `S ⊆ P` with `|S| ≥ k + 1` is inconsistent, that is, if no `X̂` gives `X_S = (G X̂)_S`.

An inconsistent `S` with more than `k + 1` records contains an inconsistent subset of exactly `k + 1`: take any `k` of its records, which fix `X̂_T = G_T⁻¹ X_T`, and one record of `S` that `G X̂_T` misses. So it is enough to bound the inconsistent `(k+1)`-sets `S` with `X_S ρ ∈ C_S`. For each, Lemma 1 applied to `C_S` (the code punctured to `S`) gives `1/|F|`.

There are `C(256, 129) ≈ 2^251.7` such sets, so the union bound is `2^251.7 / 2^254.86 ≈ 0.11`.

This is only an upper bound. Whether a writer can construct an `X` for which a fresh `ρ` makes an inconsistent `(k+1)`-set pass with noticeable probability is a list-decoding question, at agreement 129 of 256, beyond the Johnson radius (about 181 of 256 here). That is exactly the regime where proximity-gap conjectures were refuted in 2025–26 ([README](./README.md), section 8). We should not rely on it.

## 5. Two combinations

**Lemma 2.** With `t` independent combinations `ρ_1 … ρ_t = H(C, 1) … H(C, t)`:

`Pr[∃ inconsistent S ⊆ P, |S| ≥ k + 1] ≤ (Q + 1) · C(m, k+1) · |F|^{−t}`.

*Proof.*
- For a fixed commitment and a fixed inconsistent `(k+1)`-set `S`, passing on `S` requires `X_S ρ_l ∈ C_S` for every `l`.
- The writer can satisfy that by choosing `y_l` after the fact only if the condition already holds.
- The `ρ_l` are independent, so by Lemma 1 the probability is at most `|F|^{−t}`.
- Take a union bound over the `C(m, k+1)` sets and over the `Q + 1` commitments the writer can try. ∎

With `t = 2`, `m = 256`, `k = 128`: `2^251.7 · 2^{−509.7} = 2^{−258}`.
- Even `Q = 2^128`, which allows a quadratic quantum speed-up of a `2^64` search, leaves about `2^{−130}`.
- With a smaller field, `t` must grow to `⌈(251.7 + λ + log₂ Q) / log₂|F|⌉`. For a 64-bit field at λ = 128 and Q = 2^64 that is 7, which is why a small field would need its challenges in an extension field.

**Consequences, for any choice of what the writer withholds:**
- **Agreement:** all records in `P` are rows of `G X̂` for one `X̂`.
- `y_l = X̂ ρ_l`, since any `k` accepted records fix it.
- An honest reconstructor decoding from any `k` accepted records obtains `X̂`.

## 6. Fraud proofs

- **Content:**
  - the record's source half (1 MiB; the parity half is recomputed), its path to `C`;
  - the `y_l` (8 KiB);
  - the segment header binding `C` and the `y_l`.

  About 1,032 KiB, verified by re-running the check in 45 ms (measured).
- **Soundness (property 3).** For an honest segment every record passes (b) and (c) deterministically. A fraud proof against it would need a record under `C` other than the committed one, which is a hash collision.
- **Rules to add to AIP-6 and AIP-7:**
  - A valid fraud proof makes the blob invalid: `Dropped`, and blocks that mark it `Live` are invalid for fork choice.
  - Nodes relay one fraud proof per (segment, record) and verify it before relaying.
  - Since a valid proof cannot be forged against an honest writer, invalid ones cost their sender, who is rate-limited per peer like other requests.
- **Timing.** A fraud proof must reach nodes before a block that marks the blob `Live` reaches archiving depth:
  - AIP-7 gives at least `D_s` = 100 blocks of `Pending` before `mark_live`, and `K` = 100 blocks more before archiving;
  - custodians check at intake (47 ms per record) during `Pending`;
  - gossip of a 1 MiB message takes seconds.

  The margin is minutes against seconds, but it is a network-synchrony assumption that KZG does not need.

## 7. Comparison with KZG, case by case

| Writer behaviour | KZG | Hybrid |
|---|---|---|
| Honest | samples verify; no false alarms | the same (property 3) |
| Withholds records of a consistent encoding | AIP-7's withholding and selective-serving analysis | the same: accepted records are consistent, missing ones are erasures |
| Commits inconsistent records, and an honest custodian or reconstructor receives one | impossible: openings bind to the polynomial | the record fails (b) or (c); fraud proof; blob invalid |
| Commits inconsistent records and gives them only to adversarial custodians | – | Honest custodians of those records do not hold their rows, so AIP-7's custody condition keeps them unconvinced, exactly as when rows are withheld. Samplers may be served cells of those records by adversarial custodians, as they may be served cells of withheld records with KZG. The convinced share and the fork-choice consequences are those AIP-7 analysed for selective serving |
| All custodians of 129 records adversarial | custody capture, `β^4` per record, below 10⁻⁸⁰ at β = 0.5 | the same bound |

The residual difference is in the fourth row. With KZG, a cell served only by the adversary still belongs to a consistent encoding. With the hybrid it may not. This does not affect agreement (section 5): whatever honest nodes reconstruct is unique. It does affect repair (next section).

## 8. Repairability

Suppose a reconstructor recovers `X̂` from `k` accepted records and re-encodes record `i`. If the committed `R_i` was inconsistent and only the adversary holds it, the re-encoded record does not hash to the committed root, so honest nodes cannot serve record `i`. Its positions stay unavailable, as if withheld. This is the "repairability" that LeanDA's authors say ZODA and FRIDA lack.
- **Effect:** availability of the segment's committed encoding is reduced by the records the adversary keeps to itself. The data `X̂` is unaffected. AIP-7's healing re-seeds every other record.
- **Exposure.** If the adversary served any cell of such a record to a sampler, a compact proof exists. Column `j` of the extended segment is a codeword of `G` for an honest writer. Its 256 chunks, with their paths (about 256 × (32 + 24 × 32) bytes ≈ 200 KiB), prove otherwise. The cell comes from the sampler, the others from accepted records. To make this usable, samplers keep accepted samples until the segment is archived and serve them on request. Not specified yet.

## 9. Assumptions, compared

| | KZG (today) | Hybrid |
|---|---|---|
| Cryptography | KZG setup (powers of tau) and pairings on BLS12-381: broken by a quantum computer | collision-resistant hash (BLAKE3) and Fiat–Shamir in the random-oracle model, about 128-bit against quantum search |
| Encoding correctness | proven at commitment | detected: two combinations make every accepted record consistent (section 5); inconsistent records that reach an honest node yield fraud proofs |
| Network | AIP-7's assumptions | AIP-7's, plus fraud proofs propagating within the pending window |
| Repair | always possible from `k` records | not possible for inconsistent records held only by the adversary (section 8) |

## 10. Open

1. An external review of sections 3–5, and of whether the bound of section 4 can be tightened to make one combination enough. Not needed if `t = 2` is used.
2. Specifying fraud-proof messages and rules in AIP-6 and AIP-7, and measuring propagation under load, as PoC-4 did for samples.
3. Column fraud proofs from sampled cells (section 8).
4. Binding the `y_l` in the segment header (AIP-6) and in AIP-8's roots.

## 中文摘要

- **一个随机组合不够**：写入者先看到 `ρ`，再决定公开哪些记录，可以设法让公开的那部分记录看起来一致。对它可能留下的记录集合取联合界，误差上界约 0.11，不可忽略。这不等于存在攻击，但说明之前"一个组合就够"的说法只在每条记录都被检查时成立。
- **两个独立组合就够**：误差约 `(Q+1)·2⁻²⁵⁸`（`Q` 为写入者能做的哈希尝试次数）。代价只是多公布一个 `y`（合计 8 KiB），保管者检查从 42 ms 变成 47 ms（实测）。之后无论写入者怎么隐瞒，任何诚实方接受的记录都属于同一份数据的编码。
- **欺诈证明**：约 1 MiB，验证 45 ms；无法对诚实写入者伪造；规则是有效的欺诈证明使 blob 作废（`Dropped`），标记它为 `Live` 的区块在分叉选择中无效。它必须在待定期内（`D_s` 加 `K`，共 200 个区块）传到各节点，这是 KZG 不需要的网络同步假设，但余量是分钟对秒。
- **更正**：并不需要"每条记录都有诚实保管者"。不一致的记录要么到达诚实保管者或重建者，从而被证明有错；要么只在对手手里，那就和 AIP-7 已分析过的扣留情形相同。
- **比 KZG 弱的一点是可修复性**：只在对手手里的不一致记录，诚实重建者无法重新提供，效果等同于被扣留；数据本身仍唯一、可恢复。如果对手曾把这种记录的某个单元格发给抽样者，可以用一整列（约 200 KiB）构造紧凑的欺诈证明。
- **待办**：外部审阅；在 AIP-6/7 中写明欺诈证明的消息和规则，并测量传播；列欺诈证明；把 `y` 绑定进段头。
