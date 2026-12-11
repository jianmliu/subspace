# AIP-10: Merkle Proofs of Archival Storage, Switched Ahead of Quantum Attacks

| | |
|---|---|
| **AIP** | 10 (draft number) |
| **Title** | Merkle proofs of archival storage, switched ahead of quantum attacks |
| **Author** | Jianming Liu |
| **Status** | Draft, not built (the proof itself is built and measured with AIP-8) |
| **Category** | Consensus, farming |
| **Requires** | AIP-8 Sections 1–3: segment roots for every segment of history, recorded on chain, and record-root lists served by nodes |
| **Created** | 2026-12-08 |
| **Research and data** | [`pq-analysis/`](./pq-analysis/README.md) (measurements; the pre-KZG Merkle archiving of 2021–22), `crates/subspace-archiving/src/hash_commitments.rs` |

## Abstract

The proof of archival storage (PoAS) checks, in every solution, two KZG openings on BLS12-381: the audited chunk against its record commitment, and the record commitment against the segment commitment. A quantum computer, or a classical break of the discrete logarithm, lets anyone open these commitments to any value, and PoAS then no longer shows that a farmer stores history.

AIP-8 commits every segment with a BLAKE3 Merkle tree as well. It leaves KZG in solutions until a tripwire fires or governance decides. AIP-10 switches PoAS to Merkle proofs **without waiting for that**:
- From an activation block, a solution from a history slot carries an 832-byte Merkle proof against the segment root recorded on chain, in place of the KZG record commitment and the two openings.
- Pieces fetched from the network are checked against the same roots.

Plots, encoding and auditing are unchanged. Data slots use the same proof against their data segment's root (AIP-6 revision of 2026-12-08); KZG stays only in AIP-4/5 witness encryption.

Before September 2022 Subspace committed archived history with a Merkle tree: 256 records per segment, an 8-level witness in each piece, and the root in the segment header ([`pq-analysis`](./pq-analysis/README.md), "Before KZG"). AIP-10 returns PoAS to that kind of commitment. It adds a tree inside each record, because records are now 1 MiB and a farmer proves one 32-byte chunk of a record rather than a whole piece.

## Motivation

- **KZG's advantages for PoAS are small today.** KZG gave constant 48-byte openings and commitments to parity records derived without the data.
  - For archived history, every node runs the archiver and holds the data, so the second advantage is not needed.
  - The first costs 656 bytes more per solution with Merkle: about 6.6 KB per slot (one block and about 9 votes), about 95 MB a day.
- **Merkle proofs are cheaper to verify.** A Merkle storage proof checks in 3.3 µs, against 1.7 ms for the two KZG openings. A farmer produces one in about 0.5 s, against about 0.8 s. These figures were measured for AIP-8.
- **A switch planned in advance is safer than one made in an emergency.** AIP-8's tripwire only catches a breaker who chooses to report. An attacker who stays quiet could forge storage proofs until someone notices. Switching now removes elliptic curves from PoAS before anyone can break them, and leaves time for testing, farmer upgrades and audits.
- **The cost of the switch does not grow later, but the risk of delay does.** A history segment needs no new work: AIP-8 already gives it a root.

## Specification

### 1. The proof

As built in `subspace_archiving::hash_commitments` (`HashChunkProof`):

- the audited chunk (32 bytes, the s-bucket chunk of the record, as today);
- its path to the record root: 16 × 32 bytes;
- the record root: 32 bytes;
- the record root's path to the segment root: 8 × 32 bytes.

In all, 832 bytes. The leaves, inner nodes and domain separation are those of AIP-8, Section 1.

### 2. Solutions

From the activation block (Section 5), a solution for a **history slot** carries a `HashChunkProof` in place of `record_commitment`, `record_witness` and `chunk_witness`. Verification:

1. as today: the proof of space, the masked chunk and the solution range;
2. the chunk's path: `chunk_leaf(chunk)` at index `s_bucket_audit_index` must lead to `record_root`;
3. the record's path: `record_leaf(record_root)` at the piece's position in its segment must lead to `SegmentRoot[segment_index]`. The runtime holds that root for every segment after AIP-8 Section 3, and exposes it through a runtime API for the node and light clients.

The checks of piece position, history size and sector expiry are unchanged.

**Data slots** (AIP-3, AIP-6) use the same proof. Since the revision of 2026-12-08, every data segment is born with a BLAKE3 `segment_root`, carried in the writer's `add_segments` and kept in runtime state (AIP-6, Section 2), and the data-slot seed binds the record root (AIP-3, Section 6). Step 3 checks the record's path against that data segment's root instead of `SegmentRoot`. Data slots have no legacy roots, so they can use the proof from their own activation, without waiting for AIP-8's recorded roots.

### 3. Farmers

- **Plots are unchanged.** The plot stores encoded s-bucket chunks and per-record metadata, as now.
- **Proving.**
  - The farmer recovers the record from its sector, as today.
  - It rebuilds the record tree: the record's 2^16 s-bucket chunks and 2^17 BLAKE3 calls, about 40 ms. It takes the chunk's path.
  - It takes the record's path from the segment's record-root list.
- **Record-root lists.** A farmer fetches the 8 KiB list of each segment its sectors hold, from nodes (AIP-8, Section 2), and checks it against `SegmentRoot`. It keeps the lists of its sectors: 8 KiB per segment, so a farm whose sectors span 1,500 segments keeps 12 MiB. A farmer MAY instead store each record's 256-byte path in the sector metadata when plotting.

### 4. Pieces from the network

Nodes, farmers and gateways check pieces they fetch with `is_piece_valid`: the record's KZG commitment recomputed and an opening against the segment commitment, about 0.29 s per piece. From activation they check instead:
- the record root, computed from the piece's record (about 40 ms);
- its path, from the segment's record-root list, against `SegmentRoot`.

This applies to DSN sync, the farmer's piece getter and the gateway. The record commitment and witness stay in the piece until a later format change, but are no longer checked.

### 5. Activation

- **Preconditions:**
  - AIP-8 is active, so segments from `S_c` on carry V1 headers;
  - the legacy roots are recorded (`LegacySegmentRootsDigest` set);
  - nodes serve record-root lists.
- **Activation.** A runtime upgrade sets the activation block, no sooner than `T_upgrade` after the upgrade (proposed: two weeks), so that farmers can update their software and fetch their lists. From that block, history-slot solutions with KZG openings are invalid.
- **No overlap period.** Accepting both kinds of proof would keep the KZG risk for as long as the overlap lasts. The notice period plays the overlap's role instead.

### 6. What stays on KZG

- AIP-4 and AIP-5 witness encryption.

AIP-8's KZG tripwire remains, and now concerns only these.

## Rationale

- **Switch now, not at a trip.** The proof costs little, is faster to verify, and has been measured. Waiting buys nothing but risk: a quiet attacker would not trip the tripwire.
- **Keep KZG in pieces for now.** Removing it would change the piece format, the DSN and plotting, for no gain once nobody checks it. It can be removed with the next change to the piece format.
- **History slots first.** Their roots come from every node's archiver and are already on chain after AIP-8. Data segments get theirs from the writer's `add_segments` (AIP-6, revised 2026-12-08), so data slots switch with AIP-6 itself.
- **No overlap.** A fixed notice is simpler and leaves no window in which forged KZG proofs still count.
- **The pre-2022 design.** Subspace used a Merkle tree for history until 2022, with a per-piece witness and the root in the segment header. AIP-10 is that design adapted to 1 MiB records with chunk audits.

## Backward compatibility

- **Hard fork at the activation block:** the solution format for history slots and its verification.
- **Farmers:** new software before activation. Plots stay valid; no replotting.
- **Nodes, gateways, light clients:** verify the new proof; check pieces by hash.
- **Pieces, sectors, DSN formats:** unchanged.

## Security considerations

- **PoAS for history rests on BLAKE3** (about 128-bit security against quantum preimage search) and on the proof of space. It no longer rests on BLS12-381 or on the KZG setup.
- **Storing less than the data.** A farmer must produce the audited chunk and its path. That requires the record's chunks (or, equivalently, the leaves of its tree), as the KZG opening requires the record today. Nothing becomes cheaper to fake.
- **Legacy roots.** The proof for an old segment is only as good as its recorded root. AIP-8's recomputation by several independent parties, recorded while KZG is sound, is therefore a precondition, not an option.
- **Record-root lists** are checked against `SegmentRoot`. A wrong list is detected, and a missing one can be recomputed from the segment's pieces.
- **Data slots** are not exposed to a KZG break: they are hash-committed from the start (AIP-6).

## Costs

Measured for AIP-8 on a 4-core cloud VM ([`pq-analysis/dual_commitment_measurements.md`](./pq-analysis/dual_commitment_measurements.md)):

| Item | KZG (today) | Merkle (AIP-10) |
|---|---|---|
| Storage proof in a solution | 176 bytes | 832 bytes: about +6.6 KB per slot, about +95 MB a day |
| Verifying it | 1.7 ms | 3.3 µs |
| Farmer proving a winning chunk | about 0.8 s | about 0.5 s |
| Checking a piece from the network | about 0.29 s | about 0.04 s, plus the segment's list once (8 KiB) |
| Farmer state | – | 8 KiB per segment of its sectors (12 MiB for 1,500 segments), or 256 bytes per record in sector metadata |

## Reference implementation (plan)

1. **Built (with AIP-8):** `HashChunkProof` and its check; segment roots in V1 headers; legacy roots recorded through the pallet.
2. A versioned `Solution` (or a history-slot proof enum) in `subspace-core-primitives`, and its verification in `subspace-verification`, with `SegmentRoot` exposed by a runtime API.
3. Farmer proving in `subspace-farmer-components` (record tree from the recovered record); fetching and caching record-root lists.
4. Hash-based piece validation in DSN sync, the farmer's piece getter and the gateway.
5. Record-root lists served by nodes (AIP-8, Section 2).
6. A development-chain test: activate, farm on plots made before activation, reject KZG solutions after it; measure block size and verification time.

## Open questions

1. `T_upgrade`, and how far ahead of a credible threat to activate.
2. BLAKE3 or SHA-256 for the trees (AIP-8, open question 5). A Merkle PoAS makes this choice permanent for history.
3. When to remove the KZG commitment and witness from pieces.
4. **Done (specification):** the revision of AIP-6 for data segments, and of AIP-7 for samples (2026-12-08).

## 中文摘要

- **问题**：现在的 PoAS 在每个解里校验两个 BLS12-381 上的 KZG opening：被审计的 chunk 对记录承诺、记录承诺对段承诺。量子计算机或离散对数的经典攻破能把这些承诺打开成任意值，PoAS 就不再证明农民存了历史。AIP-8 给每段加了 BLAKE3 Merkle 承诺，但要等绊线触发或治理决定，才把 PoAS 换掉。
- **AIP-10**：不等威胁出现，主动切换。
  - **解**：从激活区块起，历史 slot 的解带 832 字节的 Merkle 证明（chunk、16 层路径、记录根、8 层路径），对照链上 `SegmentRoot` 校验，取代 KZG 的记录承诺和两个 opening。
  - **网络取到的 piece**：也改为按哈希校验：算出记录根，再用每段的记录根列表对照 `SegmentRoot`。
  - **不变的**：绘图、编码、审计、piece 和扇区格式都不变，不需要重绘。
- **为什么现在做**：
  - Merkle 证明每个解只大 656 字节（每天约 95 MB），校验反而快得多（3.3 µs 对 1.7 ms），农民出证明也更快（约 0.5 秒对 0.8 秒）。
  - 绊线只能抓到愿意报告的破解者，悄悄攻破的人不会碰它。
  - 有计划地切换，比紧急切换安全。
- **历史**：2022 年 9 月以前，Subspace 就是用 Merkle 树承诺历史的。AIP-10 回到这种承诺，只是加了记录内的 chunk 树，以适应 1 MiB 的记录和 chunk 审计。
- **前提**：AIP-8 已激活；旧段的根已写入链上；节点提供记录根列表。激活由运行时升级设定，至少提前两周通知，不设两种证明并存的过渡期。
- **数据槽**：AIP-6 已于 2026-12-08 修订，数据段从一开始就有 BLAKE3 段根，数据槽用同样的 Merkle 证明对数据段的段根验证，PoS 种子绑定记录根（AIP-3 第 6 节）。
- **仍用 KZG 的**：只剩 AIP-4/5 的见证加密。AIP-8 的绊线继续覆盖这部分。
- **待定**：通知期长短和激活时机；树用 BLAKE3 还是 SHA-256（一旦切换就永久决定了历史用哪种哈希）；何时从 piece 中移除 KZG 字段。
