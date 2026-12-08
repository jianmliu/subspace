# AIP-8 on a development chain: `SegmentHeader::V1`, mid-chain activation, legacy roots

Run of 2026-12-08: [AIP-8](../../aip-8-pq-history-commitments-draft.md) Sections 2 and 3 end to end on a development chain, with the code of this branch (`SegmentHeader::V1`, the archiver's activation, the pallet's roots, `history-roots`).

## What was built

- **`SegmentHeader::V1`** (`subspace-core-primitives`): V0's fields plus `segment_root`, the BLAKE3 Merkle root over the segment's record roots. `segment_root()` is `None` for V0. Also `legacy_segment_roots_digest`.
- **Archiver** (`subspace-archiving`): `set_segment_roots_from(Option<SegmentIndex>)`. A segment gets a V1 header if its index is at least that value when it is produced.
- **Node** (`sc-consensus-subspace`): before archiving each block, the archiver reads `SubspaceApi::segment_roots_from` at that block. A segment is V1 if the activation is in the state of the block that completes it, so every node produces the same headers.
- **Runtime** (`pallet-subspace`):
  - `SegmentRootsFrom`, `SegmentRootsCutover` (the first V1 segment, `S_c`), `SegmentRoot` (per segment) and `LegacySegmentRootsDigest`;
  - `store_segment_headers` records a V1 header's root and the cutover;
  - two root calls stand in for AIP-8's two runtime upgrades: `set_segment_roots_from`, and `set_legacy_segment_roots`. The second requires exactly `S_c` roots that hash to the given digest, and works once.
- **`history-roots`** gained:
  - `activate` and `record-legacy` (sudo on the dev chain);
  - `chain-roots`, which compares header roots, recorded roots and recomputed roots for every segment and fails on any disagreement;
  - `recompute --from`;
  - `rearchive`, which re-archives every block from genesis as a node does and compares every segment header.
- **Tests:**
  - archiver: V0 before the activation, V1 after it, roots equal to `hash_commitments::segment_root`, headers chain across the version change, and the reconstructor reads a V1 parent header;
  - pallet: cutover recorded; activation frozen after the cutover; legacy roots refused before the cutover, with a wrong count, with a wrong digest, and a second time.

## Run

One `subspace-node run --dev` (IPv4) and one farmer (4 GiB, 50% piece cache), as in [`../devchain_recompute`](../devchain_recompute/).

| Step | What happened |
|---|---|
| 1 | 260 MiB of remarks: segments 0–2 archived with V0 headers |
| 2 | `activate --from 2`, included in block 105 |
| 3 | 400 MiB more: segment 2 stayed **V0**, because block 99 completed it, before the activation. Segments 3, 4, 5 are **V1** (completed by blocks 150, 198, 248). The runtime recorded each V1 root and the cutover `S_c` = 3 |
| 4 | `recompute --from 3 --up-to 6`: segments 3–5 recomputed from 768 DSN pieces, each checked by KZG. The roots equal the header roots and the recorded roots |
| 5 | `recompute --up-to 3`, twice (one run taking caches then plots, one caches only), 768 pieces each: same digest `da4c1cdf…` |
| 6 | `record-legacy` with a consistent list of only 2 roots: refused by the runtime (`WrongLegacySegmentRootsCount`). With the full list: recorded in block 301 |
| 7 | `chain-roots --compare`: for all 6 segments the header root (V1), the recorded root and the recomputed root agree ([`chain_roots.txt`](./chain_roots.txt)) |
| 8 | A second node synced from scratch past every V1 header and the legacy record without an import error. It has the same segment headers and the same recorded roots |
| 9 | `rearchive`: all 249 blocks were fetched and re-archived with the activation read from each block's state. All 6 headers were identical to the chain's, byte for byte (217 s; [`rearchive.txt`](./rearchive.txt)) |

Recomputation times: about 40–50 s per segment on 4 threads with the chain running (fetch about 1 s per segment from the piece cache).

## Findings

1. **The activation is a lower bound, not the cutover.** "From segment 2" produced a V0 segment 2, because the block completing it predates the activation. The real cutover (3) is whatever the first V1 header says, and the runtime records it. This matches AIP-8 ("the first segment whose archiving completes after the activation"). AIP-8 should say that the legacy range is `0 … S_c − 1` with `S_c` read from the chain, not taken from the activation value.
2. **Nodes syncing from the DSN do not re-check headers they downloaded.** `SegmentHeadersStore::add_segment_headers` skips indexes it already holds without comparing. A node that syncs from the DSN stores the downloaded headers, and its own archiver's headers for those segments are dropped. This is how V0 commitments behave upstream too. So step 8 shows that V1 headers propagate and that blocks reconstruct from segments with V1 parent headers. It does not show independent derivation; step 9 does. Comparing the derived header with the stored one, and stopping on a difference, would make every syncing node a check. Adopted as a rule in AIP-8 Section 2 (*Headers obtained before archiving*); not implemented yet.
3. **The node archiver treats a failed runtime-API call as "no activation".** A runtime without the method (before the upgrade) means V0, which is intended. But a node whose call fails for another reason would derive V0 where others derive V1. That node would then reject the next block carrying the headers, which is safe but stalls it. Distinguishing "method missing" from other errors would be better. Adopted as a rule in AIP-8 Section 2 (*Reading the activation*); not implemented yet.

## Not done

- The two root calls stand in for runtime upgrades: no `on_runtime_upgrade` migration, no governance path.
- Record-root lists are not served by nodes (AIP-8, Section 2); the tool recomputes them from pieces.
- Signed statements of the recomputing parties; parties on separate machines.
- Benchmarked weights for the two new calls (`DbWeight` estimates are used).

## 中文摘要

在开发链上跑通了 AIP-8 的段头 V1 和中途激活：
- **前置数据**：先写 260 MiB 数据，段 0–2 为 V0。
- **激活**：在第 105 块执行 `activate --from 2`。
- **结果**：段 2 由第 99 块完成、早于激活，仍为 V0；段 3–5 为 V1，运行时记下各自的根和切换点 `S_c` = 3。
- **核对**：
  - 从 DSN 取 piece、经 KZG 校验后独立重算的段 3–5 的根，与段头和链上记录完全一致；
  - 两次重算段 0–2 得到相同摘要；
  - 只含 2 个根的提交被运行时拒绝，完整的 3 个根在第 301 块记录成功；
  - 6 个段的段头根、链上根和重算根全部一致；
  - 第二个节点从零同步通过了所有 V1 段头；
  - 用 `rearchive` 从创世块起重新归档全部 249 块，6 个段头与链上逐字节相同，证明节点能确定性地推出 V1 段头。
- **发现**：
  - 激活值只是下限，真正的切换点以第一个 V1 段头为准；
  - 从 DSN 同步的节点不会把自己推出的段头与下载的比对，与 V0 现状相同，可另行加检查；
  - 运行时 API 调用失败会被当成"未激活"，应区分"方法不存在"和其他错误。
- **尚未做**：真正的运行时升级迁移、节点提供记录根列表、各方签名、权重基准。
