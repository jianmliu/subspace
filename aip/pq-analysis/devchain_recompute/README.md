# AIP-8 recomputation on a development chain

Run of `history-roots recompute` (`crates/subspace-history-roots`) against a live development chain, 2026-12-07: the procedure of [AIP-8](../../aip-8-pq-history-commitments-draft.md), Section 3, step 1, with several "parties" on one machine.

## Set-up

- Same 4-core cloud VM as the measurements in [`../dual_commitment_measurements.md`](../dual_commitment_measurements.md); release builds of this branch.
- `subspace-node run --dev` (IPv4 only: `--listen-on /ip4/127.0.0.1/tcp/30333 --dsn-listen-on /ip4/127.0.0.1/tcp/30433`), and one `subspace-farmer farm --dev --cache-percentage 50` with a 4 GiB farm (2 GiB of piece cache).
- History grown with `history-roots fill --mib 400 --remark-kib 512 --batch 6`: 800 remarks of 512 KiB from Alice, in 251 blocks. One-MiB remarks stayed in the pool and were never included, so 512 KiB was used. Segments 0 (genesis) to 3 were archived; `S_c` = 4.

```bash
F=/ip4/127.0.0.1/tcp/30533/p2p/<farmer peer ID>
history-roots recompute --allow-private-ips --bootstrap-node $F --out partyA                  # caches, then plots
history-roots recompute --allow-private-ips --bootstrap-node $F --source cache --out partyB
history-roots recompute --allow-private-ips --bootstrap-node $F --source archival --up-to 1 --out partyC
history-roots check partyA    # and partyB, partyC
```

## Results

| Run | Piece source | Segments | Pieces | Fetch | KZG check and hashing | Digest |
|---|---|---|---|---|---|---|
| A | piece caches (then plots, not needed) | 0–3 | 1,024 from caches | 4.4 s | 159 s (about 40 s per segment) | `68f695ad726ee78a409e327beacecff7084ac9c0226c4db4146e17b2dda76182` |
| B | piece caches only, new DSN identity | 0–3 | 1,024 from caches | 4.3 s | 152 s | `68f695ad726ee78a409e327beacecff7084ac9c0226c4db4146e17b2dda76182` |
| C | farmers' plots only (archival storage) | 0 | 256 from plots | 0.9 s | 38 s | `0adf111e…` (S_c = 1) |

- **A and B agree** on every segment root and on the digest. Every piece passed `is_piece_valid` against the segment commitment the node reported; there were no retries.
- **C**, reading segment 0 from the farmer's plot instead of its cache, gives the same root as A and B for segment 0 (`edbb798a…`). Segments 1–3 could not be read from plots: the farm's sectors were plotted while history was segment 0 only.
- `history-roots check` re-derived each segment root from its 8 KiB record-root list and the digest from the roots, offline, for all three directories.
- Time: about 40 s per segment on 4 threads with the node and farmer running (load average about 3–4), against 84 core-s per segment estimated from single-thread measurements. At that rate mainnet's roughly 1,500 segments take about 17 hours on this machine.

The roots per segment, record-root lists (`record_roots/<segment>.bin`), digests and summaries are in `partyA/`, `partyB/` and `partyC/`. They hold for this development chain only (genesis `c4fcb005…`).

## Findings and deviations

1. **Finding piece caches on a two-peer network.** With only the node as bootstrap, the client connected to it but found no piece (256 misses per segment, every attempt). With the farmer's address added as a bootstrap node, every piece came from its cache at once. On a real network the DHT has many servers, so this matters only on development set-ups; the tool now adds `--bootstrap-node` addresses to the node's own and bootstraps Kademlia before lookups.
2. **"Independent parties" are separate runs on one machine**, with fresh DSN identities, the same binary and the same piece sources. Independence in AIP-8's sense (different organizations, builds and piece sources) is not tested here.
3. **Tampered pieces** were not injected into the live network. `tests/offline.rs` covers them: a changed record, two swapped pieces and a missing piece are refused, and a changed record-root list is caught by `check`.
4. Not done: signed statements of the parties, the runtime migration that records the roots (AIP-8, Section 3, step 3), and `SegmentHeader::V1` from an activation block (Section 2).

## 中文摘要

在开发链上跑通了 AIP-8 的重算工具：`subspace-node --dev` 加一个农民，写入 400 MiB 数据后归档出段 0–3。两次独立运行（新的 DSN 身份，各自从农民的 piece 缓存取 1,024 个 piece，逐个用 `is_piece_valid` 对照链上段承诺校验）得到完全相同的段根和摘要 `68f695ad…`；第三次只从农民的绘图（archival storage）读段 0，段根与前两次一致。离线 `check` 能从每段 8 KiB 的记录根列表重新推出段根和摘要。每段约 40 秒（4 线程，节点和农民同时运行）；按此速度主网约 1,500 段在这台机器上约需 17 小时。发现：只有两个节点的开发网络里，仅靠节点做引导找不到农民的缓存，需把农民地址加为引导节点（真实网络中 DHT 节点多，不受影响）。尚未做：各方签名、写入链上状态的运行时迁移、段头 V1。
