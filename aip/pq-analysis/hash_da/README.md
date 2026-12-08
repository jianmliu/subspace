# Hash-based data availability for data segments: survey and a ZODA measurement

**Status:** research, 2026-12-08. **Question:** AIP-3/6 data segments and AIP-7 sampling are not deployed yet. Should they use hash-based commitments from the start instead of KZG, which a quantum computer breaks? **Code:** `crates/pq-das-bench` (`das-zoda-bench`). **Measurements:** [`zoda_measurements.md`](./zoda_measurements.md).

## Summary

- **What KZG does for AIP-6/7 that a plain Merkle root cannot:**
  - it proves that a writer's segment is a consistent erasure code without anyone holding the data (AIP-6's 6 KiB manifest and `extend_commitments`);
  - it gives each 16-cell sample a 48-byte proof (AIP-7).

  A hash-based replacement must prove correct encoding some other way.
- **Three hash-based approaches exist** (section 2):
  - **ZODA:** tensor codes; sampled rows and columns prove their own encoding.
  - **FRIDA:** a FRI proximity proof turned into an erasure-code commitment.
  - **Encode-and-prove with a STARK:** LeanDA, used by Ethereum's EIP-8479 draft for PeerDAS.
- **ZODA measured on our segment** (2²² BLS12-381 scalars, 4 threads):
  - **Writer:** about 16 core-s per segment, against 2,052 core-s for FK20 today, about **130 times cheaper**.
  - **Reconstruction from half the data:** about 15 s, against about 1,100 core-s, because KZG reconstruction must recompute proof sets by FK20.
  - **Sampler CPU:** 17 ms, against about 0.21 s.
  - **But each sampler downloads about 1.1 MiB per segment** at AIP-7's per-node error (2⁻³¹), against 41.6 KiB, **about 28 times more**; at 2⁻⁸⁰ it is 2.1 MiB.
  - Honest encodings were accepted, a tampered row was caught, and reconstruction matched the data, in every shape tried.
- **What decides it is AIP-7's rule that every full node samples every segment.** With ZODA as measured, per-node sampling grows from about 343 MiB to about 9.3 GiB per TiB written. That is about 0.5 GiB a day at today's target write rate, but about 580 GiB a day (about 57 Mbit/s) at late 2024's.
- **Options, not yet a recommendation:**
  1. ZODA over a smaller field. Bandwidth scales with the square root of the symbol size, so 2–3 times less is expected; not measured.
  2. Relax per-node sampling (section 4).
  3. Keep KZG only for `Pending` blobs, with AIP-8's tripwire, and use hashes for everything long-lived.
  4. STARK-based encode-and-prove: writer cost about that of FK20, small samples, but a proof of a few hundred KB for every sampler, and heavy machinery.

## 1. What is being replaced

From AIP-6 and AIP-7 (PoC-1, PoC-2 and PoC-4 measurements):

| Role | KZG today |
|---|---|
| Writer | record commitments (one 2¹⁵-point MSM per record); FK20 proof sets for every 16-cell group: 0.57 core-hours per segment |
| Consistency check (AIP-6 §5.1a) | 6 KiB manifest of 128 source record commitments, `extend_commitments`, compared with the segment commitment: about 0.1 s, no data needed |
| Sampler (AIP-7) | 75 groups per segment, 568 bytes each (41.6 KiB), 1.49 ms each to verify (about 0.21 s with the manifest check); false acceptance `(3/4)^75 = 4.3 × 10⁻¹⁰` per node and segment |
| Custodian | a row (1 MiB) and its proof set (192 KiB); batched check 0.36 s |
| Reconstructor | decode (7.7 s on 3 threads for 96 rows), then FK20 for the recovered rows (about 0.31 core-hours for half a segment); in PoC-4's many-segment runs, 9–23 minutes per segment |

## 2. Approaches surveyed

Read on 2026-12-08:
- **ZODA:** the paper itself (pages 1–3, 8–13 and 16–22).
- **FRIDA:** only the abstract and a blog summary. The ePrint PDF was refused to automated fetching.
- **LeanDA and EIP-8479:** the forum posts and the benchmark supplement.

| | ZODA | FRIDA | LeanDA / EIP-8479 |
|---|---|---|---|
| Source | Evans, Mohnblatt, Angeris, [ePrint 2025/034](https://eprint.iacr.org/2025/034) (Dec 2024) | Hall-Andersen, Simkin, Wagner, [ePrint 2024/248](https://eprint.iacr.org/2024/248), CRYPTO 2024 | [LeanDA](https://ethresear.ch/t/leanda-design-and-benchmark/25642) (Meng, Wagner, Kadianakis, Risitano, Aug 2026); [EIP-8479 draft](https://ethereum-magicians.org/t/eip-8479-post-quantum-peerdas-and-variable-size-blobs/30167) (Nov 2026) |
| Idea | tensor code `G X̃ D_r̄ G'ᵀ`; the random diagonal `D_r̄`, derived from the commitment to the rows of `X = G X̃`, makes sampled rows and columns proofs of their own encoding (a Ligero-style check) | a FRI proximity proof that the committed vector is close to a Reed–Solomon codeword; any further position opens in O(log² n) | Reed–Solomon encode, Merkle-commit cells, rows and columns, and prove with a STARK (LeanVM, KoalaBear field, Poseidon) that the commitment is to a valid codeword |
| Writer | encoding plus hashing (measured here) | encoding, FRI | encoding plus a STARK: about 0.9 MiB/s on a 16-core desktop, so a 124 MiB segment would take about 140 s × 16 cores, roughly FK20's 0.57 core-hours (extrapolated, not measured) |
| Sampler | whole rows of `X` and a column of `Y`; about 1.1 MiB per segment here | the FRI proof (size not obtained) plus O(log² n) per sample | the proof (about 330–420 KB in their profiles) plus samples (about 90–340 KB at 40-bit subset soundness), for blobs of 2–9 MiB |
| Status | paper; no deployment | paper | Ethereum research; EIP draft, no external review |

**Repairability.** LeanDA's authors say FRIDA and ZODA lack it: reconstructed symbols must verify against the original, possibly malicious, commitment when they are re-inserted. KZG and LeanDA have it. They give no argument. Our reading of ZODA:
- If the encoding was honest, a reconstructor recomputes `X`, `r̄`, `Y` and `Z`, and every opening, deterministically.
- If the encoder was malicious but passed sampling, the committed `X` is only close to `G X̃`. A few committed rows may then match no re-encoding, so those positions cannot be served.

This matters for AIP-7, where reconstructors re-seed custodians.

## 3. ZODA measured on a data segment

`cargo run --release -p pq-das-bench`, on a 4-core cloud VM with load average below 1.
- **Data:** 2²² random scalars of BLS12-381, the size of a data segment's 128 source records of 2¹⁵ chunks.
- **Codes:** Reed–Solomon at rate 1/2 in both dimensions, using `subspace-erasure-coding` FFTs.
- **Commitments:** BLAKE3 Merkle trees over the rows of `X`, the columns of `Y` and the entries of `Z`.
- **Samplers** open `|S|` rows of `X` and one parity column of `Y`, with Merkle paths, and check `encode_{G'}(X_i ∘ r̄)[j] = (G y_j)_i`. At rate 1/2 the unique-decoding error is `(3/4)^|S|` (paper §4): `|S|` = 75 gives AIP-7's 4.3 × 10⁻¹⁰ and `|S|` = 193 gives 2⁻⁸⁰.

| Shape `n × n'` | Encoder total (X, commit, Y, commit, Z, commit) | Reconstruct from half the rows of `X` | Download per node, `|S|` = 75 | Sampler CPU | Download, `|S|` = 193 |
|---|---|---|---|---|---|
| 16384 × 256 | 4.1 s | 15.2 s | 1,148 KiB | 17 ms | 2,147 KiB |
| 8192 × 512 | 3.8 s | 13.6 s | 1,489 KiB | 19 ms | 3,429 KiB |
| 4096 × 1024 | 3.9 s | 12.7 s | 2,559 KiB | 31 ms | 6,383 KiB |
| 2048 × 2048 | 3.9 s | 11.9 s | 4,893 KiB | 52 ms | 12,489 KiB |

- **Checks in every shape:**
  - honest encodings were accepted;
  - replacing one parity row of `X` was caught by a sampler that drew it;
  - reconstruction from a random half of the rows of `X` reproduced the data.
- **Writer:** about 4 s on 4 threads. About a third of it is hashing `Z`'s 2²⁴ entries (1.4 s), which a design that does not open single entries could drop.
- **Download:**
  - it is dominated by the sampled rows: `|S| · n'` field elements, plus one column of `n`;
  - the optimum shape is near `n' ≈ sqrt(N/|S|)` ≈ 236 for `N` = 2²², which is why 16384 × 256 is best;
  - the floor is about `2·sqrt(|S|·N)·32` bytes, about 1.1 MiB, for 32-byte symbols;
  - a smaller base field reduces it with the square root of the symbol size. Not measured: the challenge `r̄` must then come from an extension field, which enlarges the columns of `Y`.
- **Not measured:**
  - the network level (how many samplers, custody, gossip);
  - the extension-field variant;
  - a malicious encoder that passes sampling (only a gross tamper was tested).

## 4. What it would mean for AIP-3, AIP-6 and AIP-7

- **AIP-6 consistency.** ZODA proves correct encoding by itself. It would replace the manifest and `extend_commitments` check, and the segment commitment would be the three roots. This is the hard problem a plain Merkle root left open (AIP-10, section 2), so ZODA solves it.
- **Records and plotting (AIP-3).** The data layer would view a segment as, say, a 16384 × 256 matrix. A record (2¹⁵ scalars) would then be 128 rows of `X̃`. A record's hash root for plotting (AIP-8 style) would be bound to the segment commitment through those rows. The piece format is unchanged.
- **AIP-7 sampling bandwidth, the deciding cost:**

  | Per node | KZG | ZODA, `|S|` = 75 |
  |---|---|---|
  | Per segment | 41.6 KiB | 1,148 KiB |
  | Per TiB written | about 343 MiB | about 9.3 GiB |
  | At today's target write rate | about 17 MiB a day | about 0.5 GiB a day |
  | At late 2024's target rate | about 21 GiB a day (2.1 Mbit/s) | about 580 GiB a day (about 57 Mbit/s) |

  Ways to bring it down:
  - **A smaller field:** 2–3 times less, estimated.
  - **Fewer rows per node:** sample fewer rows per node and rely on the samplers collectively, ZODA's own model. AIP-7 keeps full sampling at every node because fork choice needs each author's own check (AIP-7 §3a).
  - **Sample a share of segments,** as light clients already may.
- **Reconstruction.** Seconds instead of the FK20 recomputation that dominated PoC-4's healing (9–23 minutes per segment under load). This would remove the main bottleneck AIP-7 found, subject to the repairability question.
- **Custody.** Rows of `X` (8 KiB at `n'` = 256) or columns of `Y` would replace 1 MiB rows plus 192 KiB proof sets as the unit of custody. AIP-7's custody arithmetic would change.

## 5. Next steps (step 1 continues)

1. Measure ZODA over a small field with the challenge in an extension field (for example Goldilocks or KoalaBear), for bandwidth.
2. Work out ZODA's repairability against a malicious encoder, and what re-seeding needs.
3. Obtain FRIDA's concrete sizes. The paper must be read from a copy other than the blocked ePrint PDF.
4. Model AIP-7 network bandwidth per node for ZODA (full sampling, share sampling, collective) at today's and late 2024's write rates, against KZG.
5. Then decide, per component, whether AIP-6/7 move to hashes, and write the revisions.

## 中文摘要

- **问题**：AIP-3/6 数据段和 AIP-7 抽样还没上线，要不要一开始就用哈希承诺代替 KZG？KZG 在这里起两个作用，普通 Merkle 根都做不到：一是不需要任何人持有数据，就能证明写入者的段是一致的纠删码（AIP-6 的 6 KiB 清单和 `extend_commitments`）；二是给每个 16 格样本提供 48 字节的证明（AIP-7）。
- **调研**：基于哈希的方案有三类。
  - ZODA：张量码，抽到的行和列本身就证明编码正确；已读论文。
  - FRIDA：基于 FRI 的接近性证明；论文 PDF 被拒绝自动下载，只读到摘要和博客。
  - LeanDA / 以太坊 EIP-8479 草案：Merkle 承诺加 STARK 证明编码正确。
- **对 ZODA 的实测**（我们的数据段：2²² 个 BLS12-381 标量，4 线程）：
  - 写入者每段约 16 核秒，FK20 要 2,052 核秒，便宜约 130 倍；
  - 从一半数据重建约 15 秒（KZG 要重算 FK20，约 1,100 核秒）；
  - 抽样 CPU 17 ms（KZG 约 0.21 秒）；
  - **但每个节点每段要下载约 1.1 MiB**（每节点错误率 2⁻³¹），KZG 只要 41.6 KiB，多约 28 倍；2⁻⁸⁰ 时为 2.1 MiB；
  - 诚实编码通过、篡改被发现、重建结果正确。
- **决定性因素**：AIP-7 要求每个全节点抽样每一段。按今天的目标写入速率，每节点每天约 0.5 GiB；按 2024 年底的速率约 580 GiB（约 57 Mbit/s）。
- **好处**：ZODA 自己就证明编码正确，正好补上 Merkle 根做不到的 AIP-6 一致性检查；重建从要重算 FK20（PoC-4 中每段 9–23 分钟）变成几秒。
- **可选方向**：
  - 用小域 ZODA 降低带宽，估计 2–3 倍，未测；
  - 放宽每节点的抽样要求；
  - KZG 只留给 Pending 期间、由绊线兜底，其余都用哈希；
  - 基于 STARK 的方案：写入者成本与 FK20 相当，但每个抽样者要下载几百 KB 的证明。
- **下一步**：测小域 ZODA；分析恶意写入者下的可修复性；拿到 FRIDA 的具体数字；建模 AIP-7 的网络带宽；然后再决定 AIP-6/7 的修订。
