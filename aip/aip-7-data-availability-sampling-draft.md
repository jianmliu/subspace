# AIP-7: Data Availability Sampling for Data Segments

| | |
|---|---|
| **AIP** | 7 (draft number) |
| **Title** | Data availability sampling for data segments |
| **Author** | Jianming Liu |
| **Status** | Draft |
| **Category** | Consensus, networking |
| **Requires** | AIP-6 (blob ingestion and availability), which requires AIP-3 |
| **Replaces** | AIP-6's stage 1 verifier (Data Domain attestation) as the default for `Pending → Live` |
| **Created** | 2026-12-05 |
| **Research and data** | WE storage chain research proposal, Section 7.2; `analysis/blob_da/`, `analysis/das_serving/`, [`aip-7-analysis/custody/`](./aip-7-analysis/custody/) |

## Abstract

AIP-6 confirms blobs in two steps: `Pending → Live` detects withholding, and `Live → Plotted → Recoverable` shows replication and then, segment by segment, recoverability. It leaves the first step to a replaceable verifier, which in its stage 1 is attestation by stake-secured Data Domain operators. AIP-7 specifies **stage 2**: data availability sampling (DAS) on the two-dimensional erasure code that every Subspace segment already is.

- **Samples.** Each node samples random cell groups of every pending data segment. A cell group is a coset of 16 cells in a row. Each sample is checked with a KZG multi-proof against the record commitment, and the record commitment against the segment header.
- **Custody.** While a segment is `Pending`, each of its 256 rows (pieces) is held by `r_c` = 4 custodians: the nodes closest in the DSN to a key derived from the row and the segment's stratum. The number of strata grows with the network, so each node custodies about one to two rows of one segment in `n / 1,024`. Samples go to the row's custodians, not to the writer, so the serving load is spread over all nodes and no longer grows with the number of samplers.
- **Proofs from the writer.** The writer computes all coset proofs with FK20 and publishes them with the pieces, as in Ethereum's PeerDAS. Servers only look them up. Computing proofs on demand would cost a 2^15-point MSM per sample, which does not scale with the number of samplers (measured).
- **Fork choice.** A block that marks a blob `Live` is valid, for a given node, only once that node's own samples of the blob have succeeded. No on-chain attestation is needed, as in Ethereum's Danksharding.
- **Effect on trust.** After AIP-7, no stake is needed for availability. Availability then rests on storage (through AIP-6's `Recoverable`) and on honest samplers, in line with the series principle ([overview](./aip-series-overview.md), Section 3).

## Motivation

- **Stage 1 depends on stake.** Data Domain attestation bounds ingestion by the operators' bandwidth and makes availability depend on their bonds. The series principle ([overview](./aip-series-overview.md), Section 3) keeps consensus and data free of that dependence.
- **Sampling scales.** A node's sampling work per segment is fixed, about 42 KiB, and with custody (Section 5) its serving equals its sampling on average, whatever the number of nodes. A node's total cost is about 0.07% of the write rate for sampling and serving, plus its share of custody, which falls as nodes join. Ingestion is then limited by plotting (AIP-6, Section 6), not by node bandwidth.
- **The code is already there.** Across records, Subspace's archiver erasure-codes 128 source records to 256 and extends their KZG commitments homomorphically. Within a record, it extends 2^15 chunks to 2^16 positions, at which solutions already open chunks against the record commitment. Sampling needs no new encoding.

## Specification

### 1. The grid

- A data segment is a grid of **256 rows** (records: 128 source, 128 parity) by **65,536 columns** (chunk positions: 32,768 source, 32,768 extension), with 32-byte cells.
- Row `i` is the evaluation of the record polynomial `f_i` on the 2^16 domain. Its commitment `C_i` is the record commitment. Because Subspace's embedded KZG parameters (`subspace-kzg`) contain exactly `NUM_G1_POWERS = 32,768` (`2^15`) G1 powers and no higher powers exist in the SRS, any commitment `C_i` with valid openings automatically binds a polynomial of degree `< 2^15` with no separate degree-bound proof needed.
- Columns are consistent across rows because the parity rows' polynomials are the erasure-coding extension of the source rows' polynomials, and their commitments are the extension of the source commitments.
- The segment commitment commits to the 256 record commitments, as for history segments.
- **Cell groups.** Row `i`'s 65,536 cells are partitioned into `G = 65,536 / c` cosets of `c` cells: group `g` holds the cells at columns `g + j · G` for `j = 0 … c − 1`, which are the evaluations of `f_i` on the coset `ω^g · ⟨ω^G⟩`. The proposed `c` is 16, so `G` = 4,096.
- **Recoverability.** A segment can be reconstructed from any 128 of its 256 rows, and a row from any 32,768 of its 65,536 cells, hence from any half of its cell groups. If at least 3/4 of the cell groups are available, the segment can be reconstructed. An adversary that makes a segment unrecoverable must therefore withhold at least about 1/4 of them.

### 2. Samples

A sample request names `(data_index, row, group)`. The response is:

| Field | Size |
|---|---|
| the group's `c` cell values | `32 · c` B (512 B for `c` = 16) |
| KZG multi-proof of `C_row` on the group's coset | 48 B |
| index fields: `data_index` (40 bits), `row` (1 byte), `group` (2 bytes) | 8 B |

The total is 568 bytes for `c` = 16. A sampler checks the multi-proof, which needs `[τ^c]_2`; Subspace's embedded parameters hold 65 G2 powers, so `c` ≤ 64.

- **No row commitment in the sample.** Every sampler checks the segment's commitment manifest anyway (Section 3), and the manifest gives all 256 record commitments. The sampler takes `C_row` from it, so the sample carries neither `C_row` nor its witness against the segment commitment. That saves 96 bytes and about 1 ms of checking per sample (measured: [`aip-7-analysis/das_costs`](./aip-7-analysis/das_costs/)).
- **`data_index` has 40 bits** in the sample, to keep the index fields at 8 bytes. That allows 2^40 data segments, about 1.1 × 10^12.

### 3. Sampling

- **Which segments.** Every full node that follows the chain with DAS enabled samples every segment of every blob in `Pending` status. It starts when `add_segments` makes the segment `Pending`, not when `mark_live` appears, so it has at least `D_s` blocks to finish. Light clients MAY sample fewer segments (Section 3a).
- **How many groups.** A node draws `k` cell groups per segment uniformly, from randomness it keeps secret until the samples have been requested. Rows and groups are drawn independently.
- **Where.** The request for `(row, group)` goes to a random custodian of the row (Section 5) and is retried at the row's other custodians for up to `T_s`. Only if all of them fail, whether unreachable, timed out or answering that they do not hold the row, MAY the node ask a reconstructor (Section 5). It does not ask the writer or other peers. Retries SHOULD go in rounds over the row's custodians and then reconstructors, with back-off and doubling per-request timeouts, and the node SHOULD look the custodians up again once after a failed round; `T_s` counts from the start of the segment's sampling. A node answers samples of rows it custodies from its own store. In PoC-4's test networks of 16 and 32 nodes, a retry loop without back-off sent about 34,000 requests per node against a withholding writer, and without the second lookup about 0.1% of lookups missed custodians and caused a false alarm ([`aip-7-analysis/das_testnet`](./aip-7-analysis/das_testnet/)).
- **Re-sampling.** A node that found a segment unavailable SHOULD sample it again with fresh draws while the segment is `Pending` or `Live` and not yet available to it, after a back-off that starts at 10 s and doubles to 60 s, with jitter. Data that a reconstructor recovers later reaches the node this way. In PoC-4 a failing round cost 108–187 requests and a passing one about 62.
- **Consistency.** Before sampling, a node checks that each segment's commitment is a consistent erasure code, from the segment's 6 KiB commitment manifest (AIP-6, Section 5.1a), and keeps the 256 record commitments for checking its samples (about 0.1 s per segment, measured). The writer, not the archiver, computes segment commitments, so without this check a writer could commit to parity rows that are not the extension of its source rows, and the 3/4 recovery bound below would not hold.
- **Outcome.** A segment is *available to the node* when all `k` samples have verified, the segment is consistent, and the node holds every row of the segment it custodies (Section 5; during an era handover, the rows it custodied in the previous era). A blob is available to the node when all its segments are.
- **Detection.** For an unrecoverable segment, each sampled group is available with probability at most 3/4. All `k` samples then succeed with probability at most `(3/4)^k`, which is `4.3 × 10^-10` for `k = 75`.

### 3a. Sample assignment and budgets

- **Samples stay private and per segment.** A node's `k` groups of a segment are drawn from its own secret randomness, as before. They are not a public function of the node's identity: public sample sets would let a withholding writer answer exactly the groups each node will ask for. Public assignment applies only to custody (Section 5), which is meant to be found.
- **Full nodes sample every segment.** Fork choice (Section 4) needs each block author to check every blob it builds on. A full node's sampling therefore grows with the write rate: 41.6 KiB per segment, about 0.03% of the data written, or 1.7 GiB a day at 5 TiB a day of writes. It does not grow with the number of nodes. Writes at that rate already need far more bandwidth for plotting.
- **Light clients MAY sample a share.** A light client with a budget samples each `Pending` segment with probability `f`, chosen privately per segment. It detects an unrecoverable segment with probability `f (1 − 4.3 × 10^-10)`, not `1 − 4.3 × 10^-10`, and MUST report its availability of a blob as probabilistic at that level. Light clients do not author blocks, so this does not weaken fork choice.
- **Bursts are bounded.** The runtime makes at most `A_blk` segments `Pending` per block (Section 7), and a node has at least `D_s` blocks to sample each. At AIP-6's quota at the plotting rate of late 2024 (the fastest 30 days after launch) (130 TiB a day), the worst burst costs about 17 Mbit/s for at most `D_s` blocks; at 5 TiB a day, under 1 Mbit/s ([`aip-7-analysis/custody`](./aip-7-analysis/custody/)).

### 4. Fork choice

- **`mark_live`.** A blob may become `Live` through an inherent `mark_live(blob_id)` in a block at least `D_s` blocks after the archiving of its last segment, and before AIP-6's `T_live` expires.
- **Authors.** A block author SHOULD include `mark_live` only for blobs available to it, which includes holding the rows it custodies (Section 3).
- **Validity for a node.** A node treats a block containing `mark_live(blob_id)` as **pending validity** until the blob is available to it.
  - The node neither builds on such a block, nor counts its weight in fork choice, nor advances local irreversible archiving (`K = 100` blocks) past it until all `mark_live` blobs in its ancestry are available to the node.
  - If the blob does not become available to the node within `T_retry` (60 blocks), the node treats the block as invalid for fork choice: it gives it no weight and does not build on it. The node keeps sampling the blob, and **re-admits** the block if the blob becomes available later, unless the node has already archived a conflicting block.
  - **Archiving guard.** Let `B` be a block that marks a blob `Live`, and `F` the last block that the chain through `B` shares with a branch without `B` (the **fork point**). Every node applies the guard to that fork, whether or not the blob is available to it:
    - It MUST NOT archive past `F` while the other chain is heavier than its own or within `m` = 6 blocks of it.
    - Once it has seen either chain at archiving depth (`K` blocks above `F`) while that chain was heavier than the other or within `m` of it, it MUST NOT archive past `F` on a branch without that chain, even after re-admitting `B`. A node that saw the two chains within `m` of each other at depth therefore does not archive past `F` at all.
    - It archives past `F` only after the conditions to do so have held without interruption for `H` = 12 s, at least twice the block propagation bound.
    - With one contested block the fork point is `B`'s parent; with several, it can lie below `h(B)`, for example when the node's branch lacks an earlier block of the chain through `B` that the node accepts. A node that holds its archiving point keeps producing blocks on the heaviest valid chain and keeps sampling.
  - **Reconstruction before archiving depth.** Safety and finality assume that, when data is recoverable, reconstruction (Section 5) delivers it to every honest node before the chain through `B` reaches archiving depth (`K` = 100 blocks, about 600–770 s in simulation). PoC-4 measured 137–335 s.
  - Safety comes from the guard, not from `T_retry < K`. An event simulation ([`aip-7-analysis/fork_choice`](./aip-7-analysis/fork_choice/)) shows the reason. Without the guard, when the nodes that have the data are about as heavy as the rest, convinced nodes archive `B` and unconvinced nodes archive their own chain: in 12% of runs with no adversary and half of honest nodes convinced, and in 42% with a quarter of block production adversarial and 40% of honest nodes convinced, whatever `T_retry` between 20 and 300 blocks. With re-admission and the guard, no run split in 312,000. A second simulation with each of 64 honest nodes modelled on its own (its own delay, verdict time and archiving), the convinced shares measured in PoC-4, and three contested blocks at once found that a guard keyed to `h(B)` rather than to the fork point still splits: in 333 of 10,800 runs with three contested blocks. Keyed to the fork point, no run split in 52,800, with one or three contested blocks, against a static and a balancing adversary. A third simulation used the healing times measured in PoC-4 and adaptive adversaries that deliver their own blocks to chosen nodes and give out data at chosen instants. With data healed by reconstruction, no rule split and no node stalled for `α` ≤ 0.33 (108,000 runs). With data withheld from part of the network past archiving depth, a guard that protects only nodes lacking the data split in 2 of 8,000 runs at `α` = 0.25 and 21 at 0.33: the adversary keeps the two chains level to depth and hands each half of the convinced nodes a different side in the same instant, and each archives its own. Applying the guard to every node, to both chains, and only after the hold `H` closed every split found (0 of 100,600 runs, one contested block); a guard lifted on re-admission split in 351 of 1,600 runs. `T_retry` only bounds how long a block can stay pending.
- **Light clients** that enable DAS apply the same rule to headers, and MUST verify that the segment commitment derives from `extend_commitments` over the 128 source record commitments (the 6 KiB manifest per segment, or a succinct validity proof thereof) so a malicious writer cannot commit to inconsistent parity rows; AIP-6's fraud proof removes such a blob if one is found later. Light clients that do not enable DAS trust the chain's weight as today, plus AIP-6's `Recoverable` for value-bearing data.
- **Dropped blobs.** A blob not marked `Live` by `T_live` becomes `Dropped` (AIP-6, Section 5.1).

### 5. Custody and serving

- **Rows, not columns.** PeerDAS has nodes custody columns because there a column crosses every blob of a block. Here every segment is its own two-dimensional code, so no unit crosses segments, and a Subspace row is a piece: the unit the DSN already caches by key and plotters fetch. AIP-7 therefore has nodes custody rows. Recovery needs any 128 of 256 rows, and no cell-level reconstruction.
- **Strata.** Segments are split into `S_e` strata by `t = H(data_index) mod S_e`. `S_e` is a power of two, set each era by the runtime from `n̂_e`, the number of distinct farmer keys that signed blocks or votes in the previous era: `S_e = max(1, 2^⌊log2(n̂_e · c_t / (256 · r_c))⌋)`, so that each node custodies about `c_t` = 2 topics.
- **Custodians.** For row `r` of a segment in stratum `t`, the custody key is `H("aip7-custody", r, t, era)`. Its custodians are the `r_c` nodes closest to the key in the DSN's XOR metric, as for piece caches. Each node checks the keys of the `256 · S_e` topics against its routing table once per era. With `n` nodes, each custodies about `256 · S_e · r_c / n` topics (one to two). It holds about one row of each segment in its strata, which are about one segment in `n / (256 · r_c)`.
- **What a custodian holds.** For each `Pending` segment of its strata, the custodian fetches its rows: the record (1 MiB) and the record's proof set (192 KiB). It checks the record commitment against the segment's checked manifest, extends the record, and checks the proof set against the record commitment with one random linear combination. Since that check opens the extended record's values, it also binds the record to its commitment, so no separate commitment of the record is computed (0.36 s per row on one core instead of about 0.6 s, measured in PoC-4). It keeps them until the blob is `Live` or `Dropped`, and then, if the blob is `Live`, keeps the records as piece-cache entries until it is `Recoverable` (AIP-6), so custody also seeds plotting.
- **Publication.** AIP-6's publication of `Pending` pieces goes to the custodians: the writer pushes each row and its proof set once to one custodian, and custodians of a topic replicate among themselves. The writer uploads about 2.4 times the source data, as before.
- **Reconstructors.** A node MAY custody whole strata (piece caches, Data Domain operators, writers, archival nodes). A node holding 128 rows of a segment SHOULD extend it to 256 and re-seed rows whose custodians lack them. Samples whose custodians all fail (Section 3) MAY be sent to reconstructors. When selective serving convinced only some honest nodes, the archiving guard keeps the rest from finalizing until the data reaches them, so their liveness rests on reconstruction (Security considerations). Reconstruction therefore starts on its own:
  - **Trigger.** A reconstructor SHOULD reconstruct a segment when its own sampling of the segment failed and it has not found the segment available since, or when at least 2 distinct peers asked it for samples of rows it does not hold. Samplers ask reconstructors only after a row's custodians failed, so such requests are evidence that needs no new message, and they also cover an adversary that serves the reconstructor itself. It SHOULD start as soon as either holds, and no later than a block marking the blob `Live`.
  - **Attempts.** A reconstructor collects the missing rows in passes, while a pass still yields rows. With 128 or more it decodes, recomputes proof sets for its share of the missing rows, re-seeds custodians, and serves the recovered rows. With fewer it keeps what it collected, backs off (60 s, then 120 s), and gives up after 3 attempts. It runs at most one reconstruction at a time.
  - **Several reconstructors** split the missing rows by rendezvous hashing over (segment, row, reconstructor's peer ID), the highest hash owning the row, then fetch each other's shares. Rows whose custodians are all adversarial have clustered custody keys, so a split by closeness to the custody key gave whole clusters to one reconstructor in PoC-4.
  - **Measured** (PoC-4 step 4, 64 nodes, 16 adversarial, recoverable data served to a favoured half of honest nodes, `c` rows with all custodians adversarial). Triggered at the `Live` block, one reconstructor (2 cores) made all 48 honest nodes find the segment available in 141 s at `c` = 8 and 315–334 s at `c` = 30–40; two reconstructors took 239–240 s at `c` = 30–33; the request-based trigger alone gave the same times. Started as soon as the trigger held, it healed 139–234 s after the verdicts, before any `Live` block could exist (`D_s` = 100 blocks). Without a reconstructor, 40 captured rows were not healed in 300 s. Recomputing proof sets took most of the time (about 193 s and 386 of 490 core-s at `c` = 40). Healing comes from the reconstructor serving samples: re-seeding to adversarial custodians is refused. In an honest network the trigger never fired and no node re-sampled; with unrecoverable data each reconstructor held 127 rows in each of 3 attempts, spent about 50 core-s, gave up, and convinced no further node ([`das_testnet/step4`](./aip-7-analysis/das_testnet/step4/)).
  - Earlier, a reconstructor holding 160 rows recovered the other 96 by erasure decoding in 7.7 s on 3 threads; recomputing their proof sets by FK20 took 97% of the work (8.7 s per row per core, about 0.31 core-hours for half a segment). All rows had `r_c` holders again within 48 s. With 127 rows nothing can be recovered, and every node found the segment unavailable.
- **Era handover.** Custody keys include the era, so at an era change every row moves to new custodians. For an overlap of `T_h` after the change:
  - New custodians pull the rows they lack from the row's previous-era custodians first, then from other new custodians, then from reconstructors. The writer is not needed.
  - Previous-era custodians keep their rows and keep serving samples and rows; they MAY drop rows they no longer custody when the overlap ends.
  - Samplers ask a row's previous-era custodians after its new custodians.
  - The custody condition of a segment's availability (Section 3) applies to the rows the node custodied in the previous era. Pulling new rows does not delay the verdict.
  - In PoC-4 (64 nodes), all 1,916 pulled rows came from previous-era custodians. With samplers asking them, all 64 nodes verified their samples within 18 s; without that, none did. 4 of 64 nodes did not yet hold their new rows at `T_s`, which is why the custody condition stays on the previous era's rows.
- **Churn.** A node that joins pulls the rows it now custodies. A node cannot learn from its routing table that it moved into a row's `r_c` closest after a departure, since departed peers stay there until dials fail, so nodes SHOULD refresh custody from lookups during the era. In PoC-4 (32 nodes, 78% replaced in 300 s), no row lost all holders, and a row below `r_c` holders was back at `r_c` after a median of 41 s.
- **Finding custodians.** A sampler looks up the custodians of each topic once per era and caches them: `256 · S_e` lookups an era, about 16 per block with 100,000 nodes. A node SHOULD keep the addresses a lookup returns and dial custodians with them, since most custodians are outside its routing table. Background lookups (custody refresh, era handover) SHOULD run one batch at a time within a budget of request slots that leaves room for sample requests, and SHOULD replace cached results rather than clear them first; in PoC-4, refreshes that piled up caused 11% false alarms under churn (Section 5, *Churn*).
- **The writer computes the proofs.** For a blob opened with `availability_stage = 2`, the writer computes, for every record, the multi-proofs of all `G` cell groups with FK20 (Feist and Khovratovich). It publishes them to the DSN with the pieces, as one **proof set** per record: `G` × 48 bytes, 192 KiB for `c` = 16, or 19% of the record.
- **Who serves.** A row's custodians, and reconstructors when they fail, serve its samples. A server extends the row by FFT (about 21 ms per record on one core) and looks up the proof. It computes nothing expensive. A custodian of a row in a segment serves about `n · k / (256 · r_c)` samples of it, but custodies rows of only one segment in `n / (256 · r_c)`, so per day each node serves, on average, as many samples as it requests. Per node the load is uneven, because XOR placement gives nodes uneven numbers of topics: measured in PoC-4, served plus answered from own custody ranged from 0.5 to 2.2 times what a node sampled (mean 1.00), with a correlation of 0.97 to its topics.
- **Server capacity.** A custodian SHOULD keep the row extension its intake check computed while the segment is `Pending`, and SHOULD answer sample requests concurrently with a queue sized for `n · k / (256 · r_c)` requests per row in a burst. In PoC-4, the DSN's generic request handler, which answers one request at a time and drops requests beyond a queue of 50, caused timeouts and false alarms when all nodes sampled at once.
- **Wrong proofs hurt only the writer.** Samplers check every proof. A missing or wrong proof makes the group look unavailable, and the blob then fails sampling and is `Dropped`. Servers MAY compute a missing proof on demand, at the cost of one 2^15-point MSM, about 0.3 s on one core.
- **Proof sets are temporary.** Custodians keep proof sets while the blob is `Pending`, and after it becomes `Live` until the block that marked it `Live` is archived or the blob is `Recoverable`, since nodes that were not convinced keep sampling it. They MAY drop them afterwards, and once the blob is `Dropped`.
- **Space.** A custodian holds its rows for at most `T_live` while `Pending`. AIP-6's quota `Q` bounds the space needed.

### 6. Privacy (optional)

- **Without privacy.** An adversary that can tell samplers' requests apart can answer some nodes' samples and not others. A node that has received all its samples is convinced. AIP-6's `Recoverable` and demotion still protect plotters and value-bearing data, so privacy is not required.
- **With privacy.** Nodes MAY route sample requests through relays, so that one peer sees requests from many nodes for few cells each. This raises the number of samplers an adversary must serve before a blob looks available to the network.

### 7. Parameters

| Parameter | Proposed | Note |
|---|---|---|
| `c` (cells per group) | 16 | writer 0.57 core-hours per segment (0.56 measured in PoC-4); 568-byte samples; at most 64 with the embedded parameters |
| `k` (groups sampled per segment per node) | 75 | false acceptance `4.3 × 10^-10` per node per segment |
| `D_s` (delay before `mark_live`) | 100 blocks | aligned with the archiving depth |
| `T_s` (per-request retry window) | 30 s | from the start of a segment's sampling; a withholding writer's segment is judged unavailable at `T_s` (31 s measured in PoC-4); honest segments took 0.15 s for one node alone and up to about 8 s with a quarter of custodians silent |
| `T_h` (era handover overlap) | 100 blocks (proposed) | previous-era custodians keep serving, and the custody condition applies to their rows; in PoC-4 a node pulled its new rows in about 5 s of work, and the whole 64-node refill on 3 shared cores took about 130 s |
| `T_retry` (pending validity of a `mark_live` block) | 60 blocks | then the block is invalid for fork choice until its blob becomes available; a liveness parameter, not a safety one |
| `m` (archiving-guard margin) | 6 blocks | Section 4; no split in simulation with 3 s propagation delay, even at `m` = 0, against non-adaptive adversaries |
| `H` (archiving hold) | 12 s | Section 4; at least twice the block propagation bound; without it a guard with margin still split in 4 of 8,000 adaptive runs at `α` = 0.33 |
| `T_live` | `D_s` + one era | from AIP-6; `Dropped` afterwards |
| `r_c` (custodians per row and stratum) | 4 | rows lost with all custodians bad or offline: `β^4`; recovery fails below `10^-80` even at `β` = 0.5 |
| `c_t` (target custody topics per node) | 2 | sets `S_e` |
| `S_e` (strata) | `max(1, 2^⌊log2(n̂_e · c_t / (256 · r_c))⌋)` | per era; 1 at 1,000 nodes, 128 at 100,000 |
| `A_blk` (segments made `Pending` per block) | `max(8, ⌈4 × Q_e / (segment × 14,400)⌉)` | four times the quota's average rate |
| `f` (light-client sampling share) | client's choice | detection `f (1 − 4.3 × 10^-10)` per segment |

## Rationale

- **Sampling only detects.** Sampling shows that a segment is recoverable from the network as a whole. It cannot show that plotters obtain whole pieces, because samples (568 bytes) and piece fetches (1 MiB) can be told apart. AIP-6's `Recoverable` and demotion cover that. AIP-7 therefore needs neither anonymity nor indistinguishable requests.
- **Fork choice, not attestation.** An attestation committee would reintroduce stake or a quorum. Making availability a condition of validity for each node is what Danksharding does. It costs each node a fixed amount of sampling.
- **The native code.** Reusing the archiver's two-dimensional code keeps the data segment format of AIP-3 and AIP-6 unchanged. The stage switch is then a runtime and client upgrade only.
- **The writer computes the proofs, not the servers.** An opening on demand is a full 2^15-point MSM: 292 ms on one core (measured with Subspace's KZG library). With 1,000 sampling nodes, that is 6.0 core-hours per segment and 106 busy cores at AIP-6's target rate, growing with the number of samplers. FK20 computed once by the writer costs a fixed amount per segment, whatever the number of samplers. It is cheaper above about 95 samplers.
- **Groups of 16 cells, not single cells.** Single-cell FK20 costs 5.4 core-hours per segment, three times the CPU cost of plotting the data at replication 25, and its proofs are three times the data's size. Groups of 16 cut the writer's cost to 0.57 core-hours per segment (31% of the CPU plotting cost) and the proofs to 19% of the data. Samples grow from 88 to 568 bytes. Groups of 64 would cut the writer's cost by another 30%, but nearly quadruple the samplers' bandwidth (154 KiB per segment), which weighs on light clients.
- **Custody, so that serving scales.** In the first version the writer and piece caches served every sample, so their load grew with the number of samplers: 33 times the source data per segment at 100,000 nodes. With custody every node serves, and on average serves what it samples. Total custody is `r_c` copies of each row with its proof set, about 9.8 times the source data, but it is the same pieces that AIP-6 publishes to caches for plotting.
- **Strata, so that custody per node falls as nodes join.** Without strata, each topic would have `r_c` custodians at any network size, and the rest of the nodes would hold nothing. With `S_e` growing with `n̂_e`, every node custodies, and a node's custody is about `r_c × 2.4 × W / n` of the write rate `W`.
- **Sampling stays with every full node.** Sharing segments among full nodes would cut sampling, but a node that did not sample a segment would build on blocks that mark it `Live` without any check of its own. Fork choice would then rest on other nodes' reports, which is an attestation. AIP-7 keeps full sampling for block authors and gives the saving only to light clients.
- **Pending validity with re-admission and an archiving guard.** Sampling can fail transiently, and a node that sees the data late must still be able to follow the chain. Re-admission lets it do so after `T_retry`. A bound `T_retry < K` alone does not prevent an irreversible split: simulation shows splits whenever the convinced side is competitive in block production. The archiving guard does. Adaptive adversaries showed that it must apply to every node and to both chains, not only to nodes lacking the data, and must hold for a propagation interval `H` before archiving: otherwise convinced nodes, archiving by plain depth, can be handed different sides of a level race at the same instant. The cost is a finality stall when the two chains stay level to depth, which, if the chain without `B` wins, does not end on its own (Security considerations).

## Backward compatibility

- **Client upgrade:** sampling, serving, and the fork-choice rule.
- **Runtime upgrade:** the `mark_live` inherent, and switching AIP-6's verifier for new blobs.
- **Unchanged:** data segment format and status flow.
- **Coexistence with stage 1.** Blobs opened with `availability_stage = 1` keep Data Domain attestation, and blobs opened with stage 2 use AIP-7. Stage 1 MAY be retired once AIP-7 has run on mainnet for a period set by governance.

## Security considerations

- **Unrecoverable segment marked `Live`.** Each honest sampling node detects it with probability `1 − 4.3 × 10^-10`. A block marking it `Live` stays pending for every such node, and then becomes invalid. The chain cannot advance with it among honest nodes.
- **Selective serving.** An adversary that serves enough samples to convince some nodes, but not all, splits nodes' views until the blob reaches the unconvinced nodes or the chain without it wins clearly.
  - Samples now go to custodians. To answer some samplers and not others, the adversary must be among a row's custodians, or make all of them unreachable so that samplers fall back to reconstructors it runs. Custody does not stop this; privacy (Section 6) does.
  - Every honest custodian that accepted the blob holds its rows. If honest custodians of 128 rows accept, the segment is recoverable from honest nodes alone, without the writer.
  - The archiving guard (Section 4) prevents an irreversible archiving split. In simulation, AIP-7 without the guard split permanently in 12–99% of runs once the convinced side was about as heavy as the rest. With the guard keyed to the fork point, no run split against static and balancing adversaries: none of 312,000 runs with two classes of nodes, and none of 52,800 runs with 64 nodes simulated one by one, measured convinced shares and up to three contested blocks. Against adaptive adversaries that deliver blocks and data to chosen nodes at chosen instants, a guard that protects only nodes lacking the data split when data was withheld past archiving depth (21 of 8,000 runs at `α` = 0.33); the guard of Section 4, for every node with the hold `H`, split in none of 100,600 runs with one contested block ([`aip-7-analysis/fork_choice`](./aip-7-analysis/fork_choice/)). Safety assumes block propagation within `H`/2.
  - The guard's cost is a finality stall. A stall ends when the data reaches the node and the chain through `B` leads by more than `m`. If the chain without `B` wins after the guard fired, the node does not finalize past the fork point at all, and recovering it needs an out-of-band decision (operators or social consensus). If the data is withheld from part of the honest nodes until archiving depth, an adversary with a third of block production forced such a halt on every node in 347 of 8,000 adaptive runs (4%); with the data healed by reconstruction before depth, no node stalled for `α` ≤ 0.33. In the earlier, non-adaptive simulations stalls happened only when the convinced side was competitive and the data did not arrive: in 4 of 140,000 runs when it arrived within 20 minutes, and in none of the per-node runs. When the data never arrives and at least half of honest nodes were convinced, 25–87% of per-node runs stalled, with 7–35% of nodes not finalizing. Reconstruction (Section 5) before archiving depth is what prevents such stalls and halts: in PoC-4 the automatic trigger healed every honest node 141–334 s after the `Live` block, or 139–234 s after the verdicts, before any `Live` block, when started early. An adversary acting almost alone (a convinced honest share of at most 10%, an adversarial share of block production of at most 33%) caused it in at most 0.7% of runs. A large convinced share needs the adversary to hold all custodians of the rows those nodes sample.
  - Transient sampling delays of the size measured in PoC-4 (8–31 s) caused no split under any rule simulated.
  - **Measured convinced share.** In PoC-4 (64 nodes), selective custodians split views only on rows whose `r_c` custodians were all adversarial. Two cases differ:
    - **Recoverable data served selectively.** Adversarial custodians that answer only a favoured half of honest nodes convinced 50–88% of honest nodes: the favoured half, and 6 of 208 others. This is the range in which AIP-7 without the guard splits. The data is recoverable, and an honest reconstructor healed every split.
    - **Unrecoverable data (a colluding writer** that gave 129 rows only to adversaries). Honest custodians of the withheld rows refused the segment even when their samples verified, and 0–17% of honest verdicts were convinced. Without the guard, the per-node simulation still split in 5% of runs at that share when a third of block production was adversarial.
  - Block authors that include `mark_live` for such a blob risk orphaned blocks, which deters them.
  - AIP-6's `Recoverable` still gates value-bearing data.
- **Answering samplers, withholding pieces from plotters.** Not detectable by sampling. It is handled by AIP-6's demotion with fee forfeiture.
- **Custody capture.** Custody keys depend on the era and on hashes the adversary does not choose, as for piece caches. An adversary that controls a share `β` of nodes is all `r_c` custodians of a row with probability about `β^4`. Recovery from honest custodians fails only if that happens for 129 of 256 rows: below `10^-80` at `β` = 0.5. Placing node identities near custody keys is the same attack as on DSN piece caches, and the same defences apply.
- **Withholding and false alarms, measured.** In PoC-4's test networks (16 and 32 nodes, `r_c` = 4), writers that withheld 129 whole rows, or half the groups of 129 rows, were found unavailable by every node, and no node raised a false alarm in 400 honest node-segments, including rounds with a quarter of custodians silent. At 64 nodes the same held (128 of 128 honest node-segments available, both withholding patterns found unavailable by every node). Under heavy churn, 11% of verdicts were at first false alarms: custody refreshes piled up and held every outgoing-request permit, so sample requests timed out unsent. With one refresh at a time, a separate budget for background lookups, and cached lookups replaced rather than cleared, 0 of 254 verdicts were false alarms while 78% of nodes were replaced in 300 s. At 128 nodes, custodians found by lookup but absent from the sampler's routing table could not be dialled; passing on the addresses the lookup returns removed every failed request. Overload of one machine still limits networks of 128 nodes and more.
- **Denial of service on servers.** Serving is a lookup and an FFT, and servers MAY rate-limit per peer. Writers have an incentive to serve their own blobs, because an unsampleable blob is `Dropped`.
- **Wrong or missing proofs.** A writer that publishes wrong proofs, or none, only makes its own blob fail sampling. A server cannot forge a proof for a cell it does not hold.
- **Light clients without DAS.** They rely on the chain's weight for availability, as for any non-sampling client. Value-bearing data still waits for `Recoverable`.

## Costs

| Item | Cost |
|---|---|
| Writer: proofs | FK20 for 4,096 multi-proofs per record, 8.0 s on one core (2.7 s on four): 0.57 core-hours per segment, 4,829 per TiB of source data (31% of the CPU cost of plotting it at replication 25); 10 cores keep up with AIP-6's target rate at today's plotting (0.05 TiB a day) |
| Proof sets in caches | 192 KiB per record (19%), only while `Pending` and until the `Live` block is archived |
| Sampling bandwidth per node | 75 × 568 B = 41.6 KiB per segment; about 17 MiB a day at AIP-6's target rate at today's plotting; about 343 MiB per TiB, so about 21 GiB a day (2.1 Mbit/s) at the target rate of late 2024's plotting (64 TiB a day, the fastest 30 days after launch) |
| Sample verification | a multi-proof check per sample (1.49 ms on one core, measured) and one manifest check per segment (about 0.1 s): about 0.21 s per segment, under two minutes a day at today's target rate, about 31 core-hours a day at late 2024's ([`aip-7-analysis/das_costs`](./aip-7-analysis/das_costs/)) |
| Serving | an FFT of the row (21 ms per record, kept from the intake check) and a lookup per sample; per node, on average, as much as it samples (0.5–2.2 times per node in PoC-4) |
| Custodian intake | one batched proof-set check per row, 0.36 s on one core |
| Custody per node | about `r_c × 2.4 × W / n` received, and as much again forwarded to other custodians: at 5 TiB a day of writes, 1.0 GiB a day with 100,000 nodes, 10 GiB with 10,000, and 100 GiB with 1,000 ([`aip-7-analysis/custody`](./aip-7-analysis/custody/)) |
| Chain | one `mark_live` inherent per blob |

The daily costs above scale linearly with AIP-6's quota, which follows the network's measured plotting rate. Custody falls with the number of nodes; sampling and serving do not depend on it. With few nodes and high write rates, custody dominates: at 1,000 nodes and 5 TiB a day it is about 10 Mbit/s per node, so writes 100 times today's need the network to grow too, or nodes to custody less with a smaller `r_c`. At the rates of late 2024, per-node sampling bandwidth becomes the main cost for light clients, who may sample a share (Section 3a).

## Reference implementation (plan)

A code-level design of the proof of concept, on the DSN with synthetic segments, adversaries, and a fork-choice simulation, is in [`aip-7-analysis/poc-4-design.md`](./aip-7-analysis/poc-4-design.md). Built so far: the grid, FK20, samples and their checks (`crates/subspace-das`); the sample, row and row-offer protocols in `subspace-networking`; custody, sampling and the writer's push with an in-process test network (`crates/sc-das`, results in [`aip-7-analysis/das_testnet`](./aip-7-analysis/das_testnet/)). Step 3 added the reconstructor, era handover, churn, selective custodians, and networks of 64 and 128 nodes ([`das_testnet/step3`](./aip-7-analysis/das_testnet/step3/)). Step 4 added the automatic reconstruction trigger, re-sampling, and several reconstructors sharing the work ([`das_testnet/step4`](./aip-7-analysis/das_testnet/step4/)). Not yet: recovery of proof sets by decoding over G1, multi-machine networks, and fork choice in the node.

1. **Sample protocol in `subspace-networking`:** request, response, and advertisement under `data_index`-derived keys.
2. **Sampler and custody:** secret randomness, routing to custodians, retries, and an availability cache per blob; strata, custody keys, row fetch and checks, replication among custodians, and reconstructors.
3. **Fork-choice and archiving integration in `sc-consensus-subspace`:** pending validity, re-admission after `T_retry` = 60, and the archiving guard.
4. **Writer and server:** FK20 multi-proofs and proof-set publication (writer); row extension, proof lookup, and rate limiting (server).
5. **Runtime:** the `mark_live` inherent, the AIP-6 verifier switch, `S_e` from `n̂_e` per era, and the `A_blk` cap.
6. **Rollout:** testnet with withholding writers, wrong proofs, and selective servers; then an audit; then mainnet alongside stage 1.

## Open questions

1. **The cost of serving.** **Answered:** writer-side FK20 with 16-cell groups (`analysis/das_serving/`; measured on CPU). Open: GPU acceleration of FK20, and batched checking for samplers.
2. **Relay-based privacy:** its cost and whether it is worth adding.
3. **`T_retry` and fork choice** under adversarial selective serving. **Answered** by event simulation ([`aip-7-analysis/fork_choice`](./aip-7-analysis/fork_choice/)): `T_retry < K` is not enough; re-admission and the archiving guard (Section 4), keyed to the fork point, applied by every node to both chains, and held for `H`, are safe in every case simulated, including per-node timing, the convinced shares and healing times measured in PoC-4, three overlapping contested blocks, and adaptive adversaries that deliver blocks and data to chosen nodes at chosen instants. The automatic reconstruction trigger, on which liveness and the absence of halts rest, is built and measured (Section 5). Open: the adaptive strategies are heuristics, not an optimal adversary, and were run with one contested block; the hold `H` must exceed the real network's propagation tail; recovery from a finality halt after the chain without `B` wins is out of band; how samplers find reconstructors and their addresses (they are DHT clients that lookups do not return); a per-node budget for re-sampling many unrecoverable segments; and requests from Sybil peers, 2 of which can force one collect-and-decode (about 120 core-s) per `Live` segment, bounded to once per segment.
4. **Custody.** **Answered:** row custody by stratum (Section 5), so that serving scales and the network can reconstruct segments without the writer. A static multi-node test (16 and 32 nodes, `S_e` up to 4) placed every row with exactly `r_c` holders, and lookups agreed with nodes' own assignment for every topic. Era handover and churn were tested in step 3 and led to the handover rules (Section 5). False alarms under heavy churn were traced to background lookups and fixed. Open: whether `n̂_e` from farmer keys tracks the number of DSN nodes closely enough, and networks larger than 64 nodes.
5. **Light-client sampling budgets** on mobile connections: Section 3a allows a share `f`; the right default is open.

## References

- AIP-3 (retention predicates), AIP-6 (blob ingestion and availability), drafts; research proposal Section 7.2.
- `autonomys/subspace` `main`: `subspace-archiving` (`erasure_coding.extend`, `extend_commitments`), `subspace-kzg`, solution chunk witnesses, read on 2026-12-05.
- M. Al-Bassam, A. Sonnino, V. Buterin, and I. Khoffi, Fraud and Data Availability Proofs, 2018.
- Ethereum Danksharding and PeerDAS (EIP-7594).
- D. Feist and D. Khovratovich, Fast amortized KZG proofs, Cryptology ePrint Archive 2023/033.

---

## 中文摘要

**AIP-7：数据段的数据可用性抽样（草案）**

- **定位**：原来 AIP-6 的二期单独成为提案。AIP-6 把 `Pending → Live` 交给一个可替换的验证方式，一期由 Data Domain 运营者证明。AIP-7 把它换成抽样，从此可用性不再需要质押，只依赖存储（AIP-6 的 Recoverable）和诚实的抽样节点。
- **网格**：
  - 数据段本来就是二维纠删码：256 行（128 条源记录 + 128 条校验记录）× 65,536 列（2^15 个 chunk 扩展到 2^16），每格 32 字节，每行有一个 KZG 承诺（内置 `subspace-kzg` SRS 仅含 `2^15` 个 G1 幂次，天然强制多项式次数 `< 2^15`）；
  - 每行再按陪集分成 4,096 组，每组 16 格，抽样以组为单位；
  - 至少 3/4 的组可用就能恢复，所以要让一个段无法恢复，至少得扣留约 1/4。
- **抽样**：
  - 每个节点对每个 Pending 段（按 `data_index` 寻址）随机抽 75 组，每组附带对行承诺的多点证明，共 568 字节（行承诺取自已校验的承诺清单，样本里不再附行承诺及其见证；`data_index` 用 40 位）；
  - 段承诺由写入者计算，所以节点还要用每段 6 KiB 的承诺清单检查校验行确实是源行的扩展（AIP-6 第 5.1a 节），否则“取到 3/4 就能恢复”不成立；
  - 无法恢复的段骗过一个节点的概率不超过 (3/4)^75 = 4.3 × 10^-10。
- **分叉选择与归档深度安全边界**：
  - blob 由区块里的 `mark_live` 标为 Live；
  - 节点自己的抽样没通过之前，这个区块处于“有效性待定”，节点不在它之上出块、不计入它的权重，也不越过它推进本地不可逆归档（`K = 100` 块）；超过 `T_retry` = 60 块仍未通过，就在分叉选择中视为无效，但继续抽样，数据到达后重新接纳；
  - 归档保护：设 `F` 为含 `B` 的链与不含 `B` 的分支的分叉点。每个节点（无论数据对它是否可用）都对这个分叉执行保护：另一条链更重或相差不到 `m` = 6 块时，不越过 `F` 归档；一旦见过任一条链在归档深度、且当时不比另一条轻 6 块以上，就永不在不含这条链的分支上越过 `F` 归档，重新接纳 `B` 之后也一样；允许越过 `F` 归档的条件须连续成立 `H` = 12 秒（至少两倍于区块传播上限）才归档。第三轮仿真中，自适应攻击者（可在指定时刻把区块和数据交给指定节点）在数据扣留到归档深度时，让只保护缺数据节点的规则在 α = 0.33 下 8,000 次中分叉 21 次：两条链保持持平到归档深度，再同时把不同的一边分别交给已被说服的两半节点；上述对所有节点、对两条链、带等待 `H` 的规则在 100,600 次中从不分叉，代价是另一条链获胜时全网最终确定停止（8,000 次中 347 次），须链外恢复；数据在归档深度前经重建送达时，α ≤ 0.33 下没有分叉也没有停顿，所以重建须在归档深度前完成。只有一个争议区块时分叉点就是 `B` 的父块；有多个时分叉点可能低于 `h(B)`，逐节点仿真表明按 `h(B)` 判断在三个争议区块时仍有 333/10,800 次分叉，按分叉点则 52,800 次中 0 次；
  - 仿真表明，只靠 `T_retry` < `K` 挡不住不可逆分叉（被说服一方势均力敌时 12%–99% 的运行分叉，与 `T_retry` 取 20–300 块无关），加上重新接纳和归档保护后 312,000 次运行中分叉 0 次（静态攻击者），代价是最终确定暂停；数据永远不到且一半以上诚实节点被说服时，25–87% 的逐节点运行出现停顿，停顿靠重建来结束，所以重建自动触发：重建者在自己抽样失败、或至少 2 个对等节点向它要自己没有的行的样本时就开始（最晚在区块标记 `Live` 时），收集到 ≥ 128 行就解码、重算证明集、重新播种并提供样本，不足则退避，3 次后放弃；多个重建者按 rendezvous 哈希分行；判定不可用的节点每 10–60 秒用新样本重抽。PoC-4 中在 `Live` 区块时触发，一个重建者 141–334 秒让所有诚实节点通过（随被俘行数增长），两个 239–240 秒；提前触发则在裁决后 139–234 秒治愈，早于任何 `Live` 区块；数据不可恢复时尝试 3 次后放弃，不多说服任何节点；
  - 启用 DAS 的轻客户端同样须校验 128 个源记录承诺（每段 6 KiB 的承诺清单）经 `extend_commitments` 导出的段承诺一致性，事后发现不一致可由 AIP-6 的欺诈证明移除；不需要链上可用性投票，做法与 Danksharding 相同。
- **证明由写入者预先计算**：
  - 写入者用 FK20 为每条记录算出全部 4,096 个组证明（单核 8.0 秒，每段 0.57 核时，约为按复制度 25 绘图所需 CPU 的 31%），随 piece 一起发布，每条记录 192 KiB，保留到标记 Live 的区块被归档；
  - 提供样本的节点只需对行做一次 FFT 再查表，不做昂贵计算；
  - 如果改由提供方临时计算，每个样本都要一次 2^15 点的 MSM（单核 292 ms），1,000 个抽样节点在目标写入速率下要占用 106 个核，而且随节点数增长；
  - 证明写错或缺失，只会让写入者自己的 blob 抽样失败、被丢弃；
  - 未被说服的节点在 Live 之后仍会抽样，所以保管者须保留证明集直到标记 Live 的区块被归档或 blob 进入 Recoverable；
  - Pending 段的 piece 必须一直缓存到 Live 或 Dropped。
- **抽样分配与保管（应对 100 倍规模）**：
  - 抽样仍由各节点私下随机选取，全节点仍抽每一段：分叉选择要求出块者自己检查，所以每个节点的抽样量约为写入量的 0.04%，与节点数无关；轻客户端可以只抽一部分段，并按比例 `f` 报告可信度；
  - 保管按行（即 piece）而不是按列：这里每段是独立的二维码，没有跨段的列，而行正是 DSN 已经按键缓存、绘图者要拉取的单位；任意 128 行即可恢复；
  - 段按 `H(data_index) mod S_e` 分层，`S_e` 每个 era 由上一 era 签名出块或投票的农民数推出；每行每层由 DSN 中离保管键最近的 `r_c` = 4 个节点保管；
  - 抽样请求发给该行的保管者，不再发给写入者；失败（连不上、超时或回答没有该行）时按轮重试（先保管者后重建者），带退避、超时逐轮加倍，失败一轮后重新查一次保管者；
  - 保管者用一次批量证明集校验同时确认记录与记录承诺一致，不再单独计算记录承诺（每行 0.36 秒，原约 0.6 秒）；并保留校验时算出的行扩展用于提供样本，请求须并发处理（DSN 现有的通用请求处理器一次只处理一个、队列超过 50 就丢弃，测试中造成了误报）；每个节点平均提供的样本量等于自己的抽样量，提供方负载不再随抽样节点数增长（原先 10 万节点时每段约为数据的 38 倍）；
  - 节点只有拿齐自己保管的行才认为 blob 可用；
  - 换 era 时所有行换保管者：在交接期 `T_h`（建议 100 块）内，新保管者先从上一 era 的保管者拉行（不需要写入者），上一 era 的保管者继续提供服务，抽样也问它们，“拿齐保管的行”这一条件按上一 era 的行计算，避免拉新行拖慢判定（PoC-4 中 64 个节点有 4 个到 `T_s` 时还没拿到新行）；节点加入后拉取自己新保管的行，并在 era 内通过查找刷新保管；诚实保管者覆盖 128 行时，不需要写入者也能恢复；
  - 每个节点接收的保管数据约为 `r_c × 2.4 × W / n`，再转发同样多，节点越多越少：每天 5 TiB 写入时，收发合计 10 万节点约 1.0 GiB/天，1,000 节点约 100 GiB/天，所以写入涨 100 倍时网络也要跟着变大；
  - 每块进入 Pending 的段数以 `A_blk` 封顶，节点从段进入 Pending 时就开始抽样，避免突发。
- **多节点测试（PoC-4）**：16 和 32 节点的进程内网络中，每行恰有 4 个保管者，查找结果与节点自己的分配全部一致；诚实网络中每个节点都判定每段可用，单节点抽一段中位 0.15 秒；四分之一保管者沉默时靠重试仍全部可用（约 8 秒）；写入者扣留 129 整行或其中一半组时，所有节点都判定不可用（在 `T_s` ≈ 31 秒时给出结论）；400 次诚实判定中没有误报；每个节点提供的样本量平均等于抽样量，但按节点在 0.5 到 2.2 倍之间，随所分到的保管主题数变化。第 3 步：64 节点同样全部可用、扣留全部被发现；重建者拿到 160 行时 7.7 秒解码出其余 96 行（重算证明集占 97% 的工作量），48 秒内每行恢复 4 个保管者，127 行时无法恢复、所有节点判定不可用；节点频繁进出（300 秒换掉 78%）时没有行丢失全部保管者，起初有 11% 的误报：保管刷新堆积、占满所有出站请求名额，抽样请求来不及发出就超时；改为一次只跑一轮刷新、后台查找单独限额、缓存逐条替换而不先清空后，300 秒换掉 78% 节点时 254 次判定无一误报；128 节点时查找到的保管者不在路由表里、无法拨号，改为沿用查找结果附带的地址后失败请求全部消失；选择性保管者只能在 4 个保管者全是对手的行上造成分裂：数据可恢复但只服务一半诚实节点时，被说服的比例为 50–88%，正落在没有归档保护时会分裂的区间，诚实重建者能修复所有分裂；与写入者合谋、数据不可恢复时为 0–17%。128 节点已到单机上限，更大规模需要多台机器。
- **隐私可选**：抽样只负责检测；“回应抽样但不给绘图者 piece”的攻击由 AIP-6 的 Recoverable 和降级处理，所以不需要匿名。
- **成本**：每个节点每段约 41.6 KiB，按 AIP-6 的目标写入速率约每天 17 MiB，校验 CPU 每天不到两分钟；平均再提供同样多的样本，外加上面的保管量。
- **兼容**：数据段格式不变；一期和二期可以并存，由每个 blob 自己选择验证方式。
- **待定**：提供样本的成本已回答（写入者用 FK20、16 格一组），剩下 GPU 加速和批量校验；中继隐私；选择性提供样本下的分叉选择已由仿真回答（需要归档保护），选择性保管者能说服的比例已实测，按节点的时序和多个争议区块已仿真（归档保护须按分叉点判断），节点内自动触发重建已实现并实测，自适应攻击者已仿真（归档保护须对所有节点生效并加等待 `H`），剩下抽样节点如何找到重建者及其地址、大量不可恢复段时的重抽预算、女巫节点触发重建的开销；保管已回答（按层按行），换 era 交接和节点流动已测试，节点频繁进出时的误报已查明并修复，剩下 `n̂_e` 的估计是否可靠，以及 64 节点以上的网络；轻客户端抽样比例的默认值。
