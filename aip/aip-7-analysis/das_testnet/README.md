# DAS test network: sampling, custody and serving on the DSN (PoC-4 step 2)

The first test of [AIP-7](../../aip-7-data-availability-sampling-draft.md) on a real network: 16 and 32 DSN nodes in one process (real libp2p over TCP on localhost, Kademlia in server mode), a writer, synthetic data segments with real commitments and FK20 proof sets, custody by stratum, a 75-sample round per node and segment, and adversarial runs. Design: [PoC-4 design](../poc-4-design.md), Sections 3–6 and 8–9.

```bash
# segments and proof sets are built once and cached in target/das_testnet_cache (about 9 minutes per segment on 4 cores)
cargo run --release -p sc-das --example das_testnet -- --nodes 32 --segments 2 --strata 1,2,4 --out aip/aip-7-analysis/das_testnet/n32
cargo run --release -p sc-das --example das_testnet -- --nodes 16 --segments 2 --strata 1,2 --seed 2 --out aip/aip-7-analysis/das_testnet/n16
cargo test --release -p sc-das                          # 10-node network test (about 2 minutes)
taskset -c 0 cargo run --release -p subspace-das --example costs
```

Machine: 4-core cloud VM (2.3 GHz Xeon), 15 GiB RAM. A run of 32 nodes with three eras takes 16 minutes, most of it the custodians' checks of 2,048 rows per era on 3 cores.

## Files

| File | Content |
|---|---|
| [`n32/summary.md`](./n32/summary.md), [`n16/summary.md`](./n16/summary.md) | full output of the final runs |
| `n32/*-sampling.csv`, `n16/*-sampling.csv` | per node and segment: availability, time, manifest and verification time, requests, failures, timeouts, retries, fallbacks, bytes |
| `n32/*-serving.csv`, `n16/*-serving.csv` | per node: custody topics, groups sampled, answered from own custody, served, bytes, row extensions |
| [`n32-single-pass/`](./n32-single-pass/), [`n16-single-pass/`](./n16-single-pass/), [`n32-before-relookup/`](./n32-before-relookup/) | earlier runs that exposed the problems described under Findings 4 and 5 (kept as evidence) |
| [`prepare.txt`](./prepare.txt) | writer: building the segments and their FK20 proof sets |
| [`costs_568_output.txt`](./costs_568_output.txt) | `subspace-das` costs on one core with the 568-byte sample |

## What was built

- **`subspace-das`** now has the **568-byte sample** of AIP-7 Section 2: index fields (40-bit `data_index`, row, group), 16 cells, and the multi-proof. It no longer carries `C_row` or a witness. `Sample::verify` takes `C_row` from a `CheckedManifest`: the manifest check keeps the 256 record commitments, both as bytes and decoded. Tests check that each of these commitments equals the piece's commitment and verifies with the piece's witness against the segment commitment. All of the earlier sample tests were adapted, including the check that every single-bit flip of the encoding is rejected. A full sample check now takes **1.52 ms** on one core, down from 2.5–2.8 ms for the 664-byte form ([`costs_568_output.txt`](./costs_568_output.txt)).
- **`subspace-networking`**: three `GenericRequest` protocols in `handlers/das.rs`. They carry plain bytes, so the crate has no dependency on `subspace-das`.
  - `/subspace/das-sample/0.1.0`: `DasSampleRequest { data_index, row, groups ≤ 16 }` returns, for each group, `Option<(16 cells, proof)>`.
  - `/subspace/das-row/0.1.0`: `DasRowRequest { data_index, row }` returns the record and the proof set, if held.
  - `/subspace/das-row-offer/0.1.0`: the push. The writer or a custodian offers rows, and the receiver answers with the rows it will fetch through the row protocol.

  A new `MultihashCode::DasCustodyKey` places custody keys in the XOR metric, as piece indices are placed. Existing protocols are unchanged.
- **`sc-das`** (new crate):
  - `PendingFeed`: a mock chain feed of `Pending` segments and era parameters.
  - `ManifestCache`: each segment's manifest is checked once per node.
  - `CustodyStore`: rows and proof sets by `(data_index, row)`, plus an LRU of extended rows.
  - `CustodyManager`:
    - topics per era: whether the node is among the `r_c` closest to each of the `256 · S_e` keys in its own routing table (`get_closest_local_peers`);
    - custodians by Kademlia `get_closest_peers(key)`, cached per era.
  - `DasNode`: the three request handlers, registered through `Config::request_response_protocols` like the existing protocols, and custody intake. On an offer a custodian fetches the row, checks it, stores it, and replicates it to the other custodians it finds.
  - The sampler: `k` = 75 secret draws grouped by row. Each row's request goes to a random custodian. The others, then reconstructors, are retried in rounds with back-off until `T_s` = 30 s, with one re-lookup after a failed round. Every group is verified against `C_row` from the manifest.
  - The writer's push.
  - Metrics.
- **`sc-das/examples/das_testnet.rs`**: the harness for the runs below. **`sc-das/tests/testnet.rs`**: a 10-node network test that needs no FK20, using an all-zero segment whose commitments and proofs are the identity. It covers:
  - custody push and replication to exactly 4 holders per row;
  - every node finding the segment available;
  - stale lookups repaired by re-lookup;
  - two silent nodes;
  - a writer withholding 129 rows;
  - a wrong proof set rejected by every custodian.

### Parameters of the runs

| | |
|---|---|
| `k`, `r_c`, `T_s` | 75, 4, 30 s (AIP-7) |
| `S_e` | 1, then forced to 2 and 4 (32 nodes) or 2 (16 nodes); a new era each time (AIP-7's formula gives 1 at these sizes) |
| Segments | 2, synthetic bytes, real commitments (PoC-1 builder), FK20 proof sets for all 256 rows; data indices 0 and 1, which fall in different strata for `S_e` = 2 and 4 |
| Sampler | 8 rows in parallel; 2 s per attempt, doubling per round; back-off between rounds |
| Server | keeps up to 160 extended rows (2 MiB each); a custodian keeps the extension its check computed |
| CPU | all nodes share 3 permits for heavy jobs (row checks, sample verification, FFT) on 4 cores, leaving a core for networking |

## Results

### Custody (per era, 2 segments, 32 nodes)

| | `S_e` = 1 | `S_e` = 2 | `S_e` = 4 |
|---|---|---|---|
| Rows stored by custodians / rejected / fetches failed | 2,048 / 0 / 0 | 2,048 / 0 / 0 | 2,048 / 0 / 0 |
| Holders per row (every row of both segments) | exactly 4 | exactly 4 | exactly 4 |
| Writer push accepted by the first custodian offered | 512 / 512 | 512 / 512 | 512 / 512 |
| Time to fill custody (CPU-bound: 2,048 checks on 3 cores) | 249 s | 248 s | 244 s |
| Custodian check per row (decode proof set, FFT, batched check; wall) | 0.36 s | 0.36 s | 0.35 s |
| Topics per node: min / median / mean / max | 18 / 30 / 32 / 59 | 38 / 58 / 64 / 115 | 55 / 128 / 128 / 253 |
| Custody MiB received per node: min / median / mean / max | 43 / 71 / 76 / 140 | 45 / 69 / 76 / 137 | 34 / 69 / 76 / 154 |
| Custody MiB forwarded (replication): median / mean / max | 43 / 57 / 285 | 46 / 57 / 224 | 46 / 57 / 232 |
| Writer upload per segment | 304 MiB (2.4 × the 128 MiB source) | | |

**Agreement.** In every era, with 16 and with 32 nodes, the self-assigned custodians equal the true `r_c` closest of all nodes for every topic. Each node then looked up all `256 · S_e` topics of the era: 8,192, 16,384 and 32,768 Kademlia lookups (about 0.26 s each with 32 nodes all looking up at once, 0.08 s with 16). The result equals the self-assigned custodians for 100% of lookups in the final runs. One earlier 32-node run (`n32-before-relookup`) had 99.9% agreement in era 1. About 16 of 16,384 lookups missed a custodian, which caused one false alarm (Finding 5).

### Sampling, honest network

| Nodes, `S_e` | Node-segments available | Samples verified | Time per segment, all nodes at once: median / p90 / max | Same, one node at a time | Manifest check (median, wall) | Requests per node and segment | Failed requests | Rows answered by the first custodian |
|---|---|---|---|---|---|---|---|---|
| 32, 1 | 64 / 64 | 4,800 / 4,800 | 4.99 / 5.10 / 5.13 s | 0.15 / 0.18 / 0.18 s | 1.46 s (0.10 s alone) | 56.5 | 0 | 100% |
| 32, 2 | 64 / 64 | 4,800 / 4,800 | 4.45 / 4.87 / 4.93 s | — | 0.70 s | 57.7 | 0 | 100% |
| 32, 4 | 64 / 64 | 4,800 / 4,800 | 4.90 / 4.94 / 4.95 s | — | 1.48 s | 56.8 | 0 | 100% |
| 16, 1 | 32 / 32 | 2,400 / 2,400 | 2.42 / 2.44 / 2.44 s | 0.15 / 0.15 / 0.17 s | 0.75 s (0.10 s alone) | 49.3 | 0 | 100% |
| 16, 2 | 32 / 32 | 2,400 / 2,400 | 2.37 / 2.52 / 2.54 s | — | 0.56 s | 49.9 | 0 | 100% |

- **Latency.** On its own a node finishes a segment in **0.15 s**: the manifest check (0.10 s), 75 sample checks spread over 3 cores, and about 57 requests over localhost. When all nodes sample both segments at once, the time is set by the 4 shared cores: 64 manifest checks and 4,800 sample checks (about 13 core-seconds) queue for 3 permits. On separate machines the time per segment would be the solo time plus network round trips. `T_s` = 30 s and `D_s` = 100 blocks leave a wide margin.
- **Requests.** About 57 requests per node and segment: 75 draws fall on about 66 distinct rows, minus the rows the node holds itself (12.5% of samples at 32 nodes, 25% at 16, as `r_c / n` predicts).

### Serving against sampling (AIP-7: "each node serves, on average, as many samples as it requests")

Per node over a sampling round of 2 segments. AIP-7 counts 568 bytes per sample. A node samples 75 × 568 B = 41.6 KiB per segment (83.2 KiB for 2), which every node in every honest run hit exactly. On the wire, an encoded request and response cost **572.5 bytes per remotely served group**, about 36.6 KiB per node and segment once the samples a node answers from its own custody are left out.

| Nodes, `S_e` | (served to others + answered from own custody) / sampled: min / median / mean / p90 / max | Served to others only: mean | Correlation of a node's load with its custody topics |
|---|---|---|---|
| 32, 1 | 0.59 / 0.90 / **1.00** / 1.77 / 1.89 | 0.87 | 0.97 |
| 32, 2 | 0.57 / 0.92 / **1.00** / 1.59 / 1.97 | 0.88 | — |
| 32, 4 | 0.49 / 0.91 / **1.00** / 1.93 / 2.15 | 0.87 | 0.97 |
| 16, 1 | 0.66 / 1.03 / **1.00** / 1.21 / 1.23 | 0.76 | — |
| 16, 2 | 0.61 / 1.11 / **1.00** / 1.37 / 1.47 | 0.77 | — |

- **On average, yes.** The mean is 1.00 in every run. Every sample is served by exactly one node, so this is an accounting identity once all nodes sample. Without the samples a node answers from its own rows, the mean is `1 − r_c / n` (0.87 at 32 nodes, 0.76 at 16).
- **Per node, within a factor of about 2.** A node's serving load follows its number of custody topics (correlation 0.97). The topics are uneven: from 18 to 59 at `S_e` = 1 with 32 nodes, because nodes custody keys by XOR distance and the gaps between peer IDs are uneven. The most loaded node served 1.9–2.2 times what it sampled. Raising `S_e` with only 2 segments did not narrow the spread.

### Silent custodians (32 nodes: 8 silent; 16 nodes: 4 silent)

A silent node answers no sample request (the requester times out). It still holds its rows, so the segment is recoverable. Silent nodes were drawn at random. No row had all of its 4 holders silent in either network, so the writer, which also acts as a reconstructor, was never asked.

| Nodes | Honest node-segments available | Time per segment: median / p90 / max | Failed requests (timeouts) per node and segment | Retries per node and segment | Rows answered by the first custodian |
|---|---|---|---|---|---|
| 32 | 48 / 48 (both rounds) | 7.9 / 9.4 / 11.3 s | 18.5 | 18.5 | 73–74% |
| 16 | 24 / 24 (both rounds) | 6.7 / 8.7 / 9.0 s | 15 | 15 | 69–75% |

Sampling succeeds through retries. Each silent custodian costs one 2 s attempt timeout. The share answered by the first custodian, about 74%, is about the share of rows whose first custodian drawn was not silent. With a quarter of nodes silent, the chance that all 4 holders of a row are silent is about 0.4% per row at large `n` (0.2% at 32 nodes), so in a larger network some samples would reach reconstructors.

### Withholding writer

| Run | Withheld | Expected | Nodes that found the segment available | Requests per node | Time to the verdict |
|---|---|---|---|---|---|
| Rows, 32 nodes | 129 of 256 rows given to nobody (the least that makes the segment unrecoverable from rows) | each sample fails with probability 0.50 | **0 / 32** | 162 | 31.0 s (`T_s`) |
| Groups, 32 nodes | 2,049 of 4,096 groups in each of 129 rows, by every holder and the writer (25.2% of the grid, just above the 1/4 bound) | all 75 samples succeed with probability 3.5 × 10^-10 | **0 / 32** | 182 | 30.9 s |
| Rows, 16 nodes | as above | | **0 / 16** | 160 | 31.0 s |
| Groups, 16 nodes | as above | | **0 / 16** | 177 | 30.7 s |

Every node finds withheld segments unavailable. Across the honest rounds of the final runs there were no false alarms: 0 of 256 node-segments, plus 0 of 144 in the silent-custodian rounds. A sampler cannot tell a missing group from a slow custodian, so it keeps retrying until `T_s`. The verdict therefore takes `T_s` = 30 s. The back-off between rounds keeps this to about 2.4 requests per sample. In the first version, without back-off, it was about 450 (Finding 5). The "samples verified" counts in the raw output (16% and 47%) understate the share of available samples: rows queued behind failing rows were not started before `T_s` ran out.

## Findings

1. **AIP-7's mechanism works on the DSN as specified.**
   - Custodians decide from their own routing tables, and samplers find them by Kademlia lookups cached per era. Both views agreed for every topic in these networks (static, with full routing tables).
   - The writer's push, one offer per row followed by replication among custodians, filled every row to exactly `r_c` = 4 holders.
   - Every honest node found every honest segment available, and every node found both withholding patterns unavailable.
2. **Sampling is cheap and fast.** A node needs 0.15 s per segment on its own: 0.1 s for the manifest and 75 checks of 1.5 ms. It downloads 41.6 KiB of samples (36.6 KiB on the wire, without the rows it holds) in about 57 requests. Under load the cost is CPU, not network.
3. **Serving equals sampling on average, but a node's load varies about 2× with its custody share.** This follows from XOR placement, as for piece caches. For AIP-7, a node's serving and custody budget should allow about 2× the average, or custody should be spread more evenly, for example with more custodians per node at small `n`.
4. **Servers need a larger request queue and cached extensions.** `subspace-networking`'s `GenericRequestHandler` answers one request at a time and silently drops incoming requests beyond a queue of 50.
   - Two earlier runs used one pass over the custodians and a 96-row cache.
     - `n32-single-pass`, `S_e` = 4: the most loaded custodians (up to 231 topics) had to recompute evicted extensions by FFT (61–64 per node). There were 392 request timeouts, and 89–92% of rows were answered by the first custodian.
     - `n16-single-pass`, `S_e` = 2: 3 of 32 node-segments were falsely found unavailable, because all 4 custodians of a row timed out within one pass.
   - The final runs fix this in `sc-das`: custodians keep the extension their check computed (no FFT when serving), and samplers retry in rounds until `T_s`. A production server would also need concurrent handling, or a queue larger than the 50 requests the generic handler holds. The 10-node test keeps samplers to 4 rows in parallel for this reason.
5. **Lookups can miss custodians, so samplers should look up again.** In `n32-before-relookup`, about 0.1% of lookups in era 1 returned a set that missed custodians. One node then failed one sample of 75 and wrongly found a segment unavailable. The sampler now looks the custodians up again after a failed round. The 10-node test corrupts all of a node's cached lookups and checks that it recovers. Under churn this matters more (not measured).
6. **The custodian's record-commitment MSM is redundant.** The batched proof-set check shows that `C_row` opens to the record's extension on all 4,096 cosets, so the record is the polynomial `C_row` commits to: the extension has 2^16 points and the committed polynomial has degree below 2^15. Skipping the 2^15-point MSM cuts a custodian's check from about 0.6 s to 0.36 s: proof-set decoding 0.21 s, FFT 0.02 s, batched check 0.11 s. Decoding the proof set with subgroup checks is now the largest part. The MSM can be turned back on (`DasConfig::check_record_commitment`).
7. **Withholding is detected only at `T_s`.** A node cannot tell withholding from slowness, so its verdict on a withheld segment comes after `T_s` = 30 s, with about 2.4 requests per sample. That is acceptable within `D_s` = 100 blocks. An earlier verdict is possible when every custodian of a row answers promptly without the group, but it is not implemented.
8. **The writer's figures hold.** FK20 for one segment's 256 rows took 515 s on 4 threads: 8.0 s per row per core, **0.57 core-hours per segment** ([`prepare.txt`](./prepare.txt); the first segment was built while other jobs ran and is slower). The writer uploads 304 MiB per segment, 2.4 times the source, as AIP-7 says.

## Simplifications and deviations

- **A third protocol.** The design's `DasRowOffer` is its own protocol, `/subspace/das-row-offer/0.1.0`, next to the two listed. The design describes it but does not name it.
- **`MultihashCode::DasCustodyKey`** was added to `subspace-networking` to place custody keys in the DHT.
- **The custodian's check skips the record-commitment MSM** by default (Finding 6). AIP-7 Section 5 says custodians "check the record against the record commitment". The batched check does so implicitly.
- **Local samples.** A node that holds a row answers its own samples of that row locally. AIP-7 does not say either way.
- **Retry policy.**
  - AIP-7: retry the row's other custodians "for up to `T_s`".
  - Implemented: rounds over the custodians, then reconstructors, with back-off and doubling attempt timeouts until `T_s`, plus one re-lookup after a failed round.
  - `T_s` is counted from the start of a segment's sampling, not per request.
- **Adversarial segments are seeded directly into the stores** of their self-assigned custodians, bypassing push and check, to save 4 minutes of checks per run. They reuse segment 0's content under data indices 1000 and 1001.
- **Group withholding** is modelled as every holder refusing the chosen groups. An honest custodian cannot hold a partial row, so this models adversarial custodians colluding with the writer.
- **One machine.** All nodes share one process, 4 cores, and a semaphore of 3 permits for heavy work. Times measured with all nodes sampling at once are dominated by CPU queueing. The one-at-a-time rounds give the per-node latency.
- **The writer** is a Kademlia client node, so it is not in routing tables and never custodies. It also serves as the reconstructor.
- **No handover at era change.** Stores are cleared and the writer pushes again.
- **Chain and eras are mocked** (`PendingFeed`). `S_e` is set by the harness.
- **Lookups for all topics are made once per era** before sampling, as AIP-7 Section 5 says. Sampling latency therefore excludes lookups. A cold lookup took about 0.26 s with 32 nodes all looking up at once.
- **Byte counts** are encoded message sizes (SCALE), not bytes on the socket. Kademlia and connection overhead are not counted.
- **Agreement** is measured in a static network with complete routing tables. That is the best case.

## Not done

- The reconstructor component: a node that extends 128 rows back to 256 and re-seeds custodians. The writer only serves as a fallback.
- Churn and handover at era change.
- Selective custodians and the fork-choice event simulation (step 4).
- Wrong proofs and inconsistent parity in the harness. They are covered by the `sc-das` test (a wrong proof set is rejected by every custodian) and by `subspace-das` (the manifest check).
- Keeping records as piece-cache entries after `Live`.
- Relay privacy.
- Networks larger than 32 nodes (`S_e` > 4).
- Real bandwidth limits and latency between nodes.

---

## 中文摘要

**PoC-4 第二步：在 DSN 上测试数据可用性抽样**

- **实现内容**：
  - `subspace-das` 改用 AIP-7 的 568 字节样本，样本不再携带 C_row 和见证，抽样节点从检查过的承诺清单取 C_row；单个样本校验降到 1.52 ms。
  - `subspace-networking` 新增三个请求响应协议：抽样、整行、整行推送提议；它们只传字节，不依赖 `subspace-das`。
  - 新 crate `sc-das` 实现托管存储、托管管理（按路由表判断自己托管哪些主题，用 Kademlia 查找托管节点，每个 era 缓存一次）、服务端、抽样器、写入者推送；另有单进程测试网络和一个 10 节点测试。
- **测试网络**：16 和 32 个节点，真实 libp2p，2 个带真实承诺和 FK20 证明集的合成数据段，r_c = 4，S_e = 1，另外强制 S_e = 2 和 4。
- **结果**：
  - 每一行都正好由 4 个节点托管。在每个 era 中，托管节点的自我判断、真实的最近 4 个节点、抽样节点查到的节点三者 100% 一致；早先一次运行有 0.1% 的查找不一致，造成一次误报，加入“失败后重新查找”后修复。
  - 诚实网络中所有节点对所有数据段都判为可用，没有误报。单个节点抽一个数据段只需 0.15 秒（清单检查 0.1 秒，加 75 次 1.5 ms 的校验），下载 41.6 KiB；所有节点同时抽样时受 4 核 CPU 限制，约 2.4–5 秒。
  - 服务量等于抽样量：平均值正好为 1.00，这是记账恒等式；单个节点在 0.5–2.2 倍之间，与其托管主题数高度相关（0.97），原因是 XOR 距离分布不均。
  - 四分之一节点沉默时，通过重试仍全部判为可用，每个数据段约 8 秒。
  - 写入者扣留 129 行，或在 129 行中各扣留 2,049 组（占网格 25.2%）时，所有节点都判为不可用；由于无法区分扣留和慢速，判定要等到 T_s = 30 秒。
- **发现**：
  - 托管节点的批量证明集校验已经把记录绑定到 C_row，可以省掉 2^15 点 MSM，单行检查从约 0.6 秒降到 0.36 秒。
  - `subspace-networking` 的通用请求处理器逐个处理请求，队列满 50 个后静默丢弃；服务端需要缓存行扩展、扩大队列或并发处理。
  - 写入者每段 FFT 证明集 0.57 核时，上传 304 MiB（源数据的 2.4 倍），与 AIP-7 一致。
- **简化**：
  - 对抗性数据段直接放入托管存储；
  - 按组扣留模拟为所有持有者共谋拒绝；
  - 所有节点共享 4 核；
  - era 切换不做交接；
  - 链来源为模拟；
  - 字节数按编码后的消息长度计。
- **未完成**：重建节点组件、节点进出、选择性服务和分叉选择模拟、扩大网络规模。
