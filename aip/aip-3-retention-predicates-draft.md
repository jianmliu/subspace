# AIP-3: Retention Predicates: Deletion Conditions Fixed at Write Time

| | |
|---|---|
| **AIP** | 3 (draft number) |
| **Title** | Retention predicates: deletion conditions fixed at write time |
| **Author** | Jianming Liu |
| **Status** | Draft |
| **Category** | Consensus, storage |
| **Requires** | none (independent of AIP-1 and AIP-2) |
| **Created** | 2026-12-05 |
| **Research and data** | WE storage chain research proposal, Sections 7.3–7.4 and 9.3; `analysis/poas_deletion/`, `analysis/plot_throughput/`, `analysis/plotting/`, [`aip-3-analysis/runtime_work/`](./aip-3-analysis/runtime_work/) |

## Abstract

Let data written to Autonomys declare, **at write time**, the condition under which the network may stop storing it. Today's permanent history becomes the special case `Never`.

The AIP introduces three things:
- a second class of archived segments, **data segments**, that carry a retention predicate in their own header chain (`DataSegmentHeader`), separate from block history;
- a **versioned live set** that removes released segments from plotting and verification, under a rate limit;
- **record replacement**, which lets farmers refill dead record slots with newly written data at a fraction of the cost of replotting a sector.

Writes into the data class pay a storage escrow that is refunded in part on release. They also pay a non-refundable replication charge that funds the replotting needed to replicate new data.

Block history, its archiving, and its sector expiry are unchanged.

## Motivation

- **Autonomys can only store forever.** Much valuable data has a natural end of life:
  - pegged-out transfer data (TBV);
  - witness-encryption ciphertexts after their condition is met;
  - rollup or domain data after its challenge period;
  - application data whose owner wants it gone.
  
  Storing it permanently wastes the network's space and overcharges its writers.
- **The network's capacity for such data is small and must be recycled.** Mainnet holds about 6.9 × 10^9 plotted pieces, about 6.4 PiB by the solution range read on 2026-12-05. This is a single reading: space varied between 5 and 7 PiB in December 2026 ([`aip-6-analysis/space_history`](./aip-6-analysis/space_history/)), and the figures below scale with it. Archived history is 1,508 segments (about 377 GiB), so each history piece is held about 17,800 times.
  - If half of each new sector served a data class at replication 25, the network could hold about **64 TiB of live source data** (`analysis/poas_deletion/`).
  - That is a small budget. Without deletion it fills once and stays full.
- **Deletion must be designed together with writing.** In PoAS a piece is replicated only by being plotted into sectors, and existing sectors never change.
  - The network now plots only about 6,000–14,000 sectors a day, roughly one high-end GPU's work (`analysis/plot_throughput/`, from sampled block solutions). This is a low point, not a capacity: while space grew to its peak of 562.5 PiB (February 2025), it added about 1.4 × 10^7 sectors a day over the fastest 30 days, in late 2024 ([`aip-6-analysis/space_history`](./aip-6-analysis/space_history/)). AIP-6 therefore ties its write quota to the measured rate.
  - Without a paid mechanism, newly written data would take more than a year to reach replication.

## Specification

### 1. Segment classes, header chains, and piece-index namespaces

Data segments form **their own header chain and index space**, separate from block history:

```text
// Block history: unchanged
enum SegmentHeader {
    V0 { segment_index, segment_commitment, prev_segment_header_hash, last_archived_block },
}

// Data segments: a separate chain
struct DataSegmentIndex(u64);                       // data_index
enum DataSegmentHeader {
    V0 {
        segment_index: DataSegmentIndex,
        segment_commitment,
        prev_segment_header_hash,                   // previous data segment header
        retention: RetentionPredicate,
        object: [u8; 32],
        owner_refund: AccountId,
    },
}
```

- **Block history is untouched.** Its `SegmentHeader`, `segment_index`, piece indices, and `history_size` keep their meaning, and all existing history keeps retention `Never`.
- **Disjoint `PieceIndex` namespaces.** Where one 64-bit `PieceIndex` must address both classes, for example as DSN keys, the high bit (`bit 63`) selects the class:
  - `0` for `segment_index * 256 + position`, unchanged from today;
  - `1` for `(1 << 63) | (data_index * 256 + position)`.
  
  `derive_piece_index` reduces modulo `history_size * 256` over history only, so history slots can never map onto data segments.
- A data segment archives no block.
- A segment never mixes the two classes, and a data segment holds one predicate instance. The archiver pads and closes a data segment when the next blob's predicate differs.
- Data segment headers stay in their hash chain forever. Expired ones are only marked expired in runtime state.
- **Why two chains rather than one.** An alternative adds `SegmentHeader::V1 { kind: History | Data }` to one chain, with class-local indices. It works, but it changes the type that every history path matches on. PoC-1 implemented the separate chain (`subspace-data-segments` in `jianmliu/subspace`) and found that no existing `SegmentHeader` user changes: the archiver, the verifier, and the farmer components are untouched.

### 2. Retention predicates

```text
enum RetentionPredicate {
    Never,                                            // index 0
    OnRelease { source: SourceId, object: [u8; 32] }, // index 1
    AtHeight { height: u64 },                         // index 2
}
```

Required properties:
- **Immutable once archived.** Data others rely on cannot be deleted early.
- **Deterministic from consensus-chain state.**
- **Monotone:** once a segment is released, it is released forever.
- **Sources only on the consensus chain.** Domain state is final only after its challenge period, so it cannot authorize deletion.
- **Fail-safe toward retention:** an unknown predicate version or a removed source evaluates as `Never`.
- **Event-driven:** predicates fire on events, never by polling every segment.

Sources:
- **`Owner`:** a release signed by a key fixed at write time. This gives writers a Delete operation. Readers know from the header that the data is owner-deletable.
- **Allow-listed pallets,** for example a transfer pallet releasing pegged-out data, or a witness-encryption registry releasing a ciphertext after its condition is met. A `SourceId` is assigned only by runtime upgrade, since a source can delete data under its predicates.

`Any` and `All` combinators can be added later as new codec indices. Decoders that don't know an index treat it as `Never`.

### 3. Writing

- Blob-ingestion extrinsics carry:
  - the blob's length and, per data segment, its `segment_root` (AIP-8's BLAKE3 Merkle root over the segment's 256 record roots) and a 32-byte digest of two random combinations used to check its encoding (AIP-6, Section 2);
  - its predicate, `object` identifier and refund account.
- Record roots do not enter blocks. Each piece is checked by recomputing its record root and its path to the segment root, as for history pieces after AIP-10; a data piece's KZG fields are zeroed. AIP-6 specifies how nodes check that a writer's segment root commits to a consistent erasure code.
- A data segment starts as `Pending`. It becomes `Live` once data availability is confirmed. A `Pending` segment is not selectable for plotting.
- The submission extrinsics, publication, and the availability mechanism (stage 1 Data Domain attestation, stage 2 sampling, `Plotted`, `Recoverable`, demotion) are specified in AIP-6.

### 4. Status, live set, and rate limit

- **Status:** each data segment moves `Pending → Live → SoftExpired → HardExpired`, only forward.
- **Soft expiry:** happens at time `t_s` when the predicate fires. Escrow billing stops at `t_s` (locking the refundable remainder), and the segment's pieces still count for solutions until hard expiry.
- **Hard expiry:** happens after a grace period `G`, which must exceed the reorganization and archiving depth, and through the rate limiter. The segment then leaves the live set, and the locked refund is paid out.
- **Rate limit:** at most a fraction `x` of live data hard-expires per era of 2,016 blocks, first in, first out. Effective space then falls by at most `(1 − φ) · x` per era, which the solution-range adjustment absorbs.
- **Live-set versions:**
  - The live set changes only at era boundaries, as version `v`, with a commitment stored in runtime state: the root of a sum tree over the live bitvector (Section 4a), which commits to the ordered list of live data segments, alongside a paged rank-select bitvector in runtime storage.
  - **Every version's root is kept**, because a data slot stays valid for as long as its segment counts, whatever version it was filled at (Section 5). That is 32 bytes per era, about 83 KB a year. Paged bitvectors of old versions can be pruned once no live segment's status depends on them; full nodes reconstruct any version's list from the history of status changes.
  - Version `v` applies to verification from `D_v` blocks after its creation (`D_v ≥ 100`, the confirmation and archiving depth; proposed `100` blocks), ensuring `live_v` is final across all unarchived forks and giving farmers time to switch.

### 4a. Spreading the runtime work

At 100 times today's space the live set holds about 55 million segments, and up to 5.5 million may hard-expire in one era. No runtime step may then depend on the number of live segments or of blobs. Every step below costs `O(log N)` or less per event, and events are queued and processed under a per-block budget ([`aip-3-analysis/runtime_work`](./aip-3-analysis/runtime_work/)).

- **Status per blob, liveness per version.** Status, escrow shares and the refund account are stored per blob, whose segments are a contiguous range of `data_index`. Verification needs no per-segment status: a segment's status changes only through live-set versions (entry, demotion, hard expiry), so a data-slot solution is checked against the bit of `data_index` in the current active version (Section 7). Soft expiry does not change liveness.
- **The live set is a sum tree, updated in place.**
  - The commitment of version `v` is the root of a binary Merkle tree whose leaves are 256-bit words of the live bitvector over `data_index`, and whose inner nodes also carry the number of live segments below them. `live_v[i]` is found, and proved, by descending by counts: about 560 bytes today and 800 bytes at 100 times, against a rebuild of the root over the live list that would take about 55 s of hashing in one block at 100 times.
  - All-zero subtrees take a fixed default hash and no storage, so expired ranges of `data_index` cost nothing.
  - Nodes are stored in groups of four levels, and versions share unchanged groups copy-on-write. The paged rank-select bitvector of recent versions is updated by the same changes.
- **Changes are queued, and applied during the era.**
  - Entries (`Pending → Live`), demotions (AIP-6) and hard expiries go into the queue of changes for the next version, in that order of priority, hard expiries first in, first out.
  - Each block applies at most `B_live` leaf updates to the next version's tree, within what remains of a shared per-block budget for the data-segment work of `on_initialize` (see below). A blob's segments are contiguous, so a change covers `⌈n_b / 256⌉` to `⌈n_b / 256⌉ + 1` leaves. At the era boundary the next version is sealed with the changes applied so far; the rest wait for the following version.
  - At `B_live` = 512, a block reads and writes about 1,000 storage items at 100 times: 59 ms of weight under `ParityDbWeight`, 4% of normal dispatch, measured in PoC-2 (implementation plan, Section 5.1). An era then applies about 1 million leaf updates: 1.9% of the live set if every change were a separate one-segment blob, and about 15% for blobs of 8 segments. The hard-expiry rate is therefore `min(x, B_live budget)`. Waiting costs writers nothing, because billing stops at soft expiry. Honouring `x` = 10% at 100 times with one-segment blobs takes 2,752 updates a block, measured at 15% of normal dispatch, so `B_live` can be raised if the queue grows.
  - **One budget for the per-block work.** Live-set updates are not the only mandatory work at the start of a block: expiry (AIP-6), storage-ticket tests and promotions (AIP-6 Section 5.4) and tree pruning also run there, and their worst cases can coincide. Benchmarked in wasm (PoC-2, implementation plan Section 5.5), the sum of their separate worst cases was 3.1 s against a 2 s block. All of them therefore share one budget, 25% of the block's weight (normal transactions are capped at 75%), consumed in order: ticket work, expiry, live-set updates, pruning. Each takes what remains and resumes in later blocks; each lower part keeps a small guaranteed minimum (64 live-set changes). The worst case is then 0.665 s. `B_live` becomes "up to 512 leaf updates within the remaining budget": on the deepest tree (14 bands) about 262 a block under normal load, 101 with ticket work at its worst, and at least 64. A release of a large blob spans several blocks.
- **Predicate events are queued with their own time.** A predicate fires at a known height: `AtHeight` at its height, `OnRelease` at the release's block. Firing records that height as `t_s`, and billing is computed from `t_s`, not from when the runtime processes the event. Blobs are indexed by `AtHeight` height and by `(source, object)`, so firing touches only the blobs it releases. A height or release that covers many blobs is processed at up to `B_evt` blobs per block.
- **Fees are `O(1)` per event.** The escrow is already tracked in share units (Section 8), and a refund is computed when the blob's hard expiry is applied. The replication pool pays a per-solution amount set at the start of each era, from the pool's streaming rate and the expected number of eligible solutions, with the difference carried to the next era. Settlement per farmer at the era's end is not needed.

### 5. Plotting and piece selection

- **Separate counters.** `history_size` counts block-history segments only; data segments never increase it. If they did, a single large write could expire every sector at once. A write of many times the current history (about 1,500 segments) would multiply `history_size` accordingly and force a whole-network replot.
  - Sector expiry (`derive_expiration_history_size`) and the recent-segment rule stay as today, on block history.
- **Split of each sector.** Offsets `piece_offset < ⌊φ · max_pieces_in_sector⌋` are **history slots**, drawn from block history via `derive_piece_index` with `history_size` (scaling the interleaved recent-history prefix to `⌊φ · max_pieces_in_sector⌋`). Offsets `piece_offset ≥ ⌊φ · max_pieces_in_sector⌋` are **data slots**.
- **Data slots.** Data slot `o` of sector `S`, at live-set version `v`, holds:

  ```text
  live_v[ hash(S, o, v) mod |live_v| ]   → a live data_index, then a piece within it by the same hash
  ```

  `v` is the version the slot was last filled at. It is stored per record in the sector's `RecordMetadata`.
- **A data slot counts while its segment counts.** A slot filled at version `v` counts for solutions as long as its `data_index` is `Live` (including its `Plotted` and `Recoverable` milestones) or `SoftExpired`, however old `v` is. There is no forced refresh.
- **Dead slots.** A slot whose segment has hard-expired, been demoted (AIP-6), or which was left empty, stops counting. The farmer may **refill** it at the current version (Section 6), when the slot's expected rewards justify the encoding.
- **How new data is replicated.** New data reaches plots through newly plotted sectors, whose data slots use the current version, and through refilled dead slots. Both are paid for by the replication charge `E` (Section 8). Replication speed is thus bounded by the network's plotting capacity, which AIP-6's write quota follows.
- **Why no forced refresh.** An earlier draft let a slot count only within `L` versions of the current one. A slot's piece and its `pos_seed_data` depend on `v`, so every data slot would then be re-encoded every `L + 1` versions.
  - PoC-1 measured 0.31 s per record on 4 vCPU, the same as plotting under the same conditions (0.307 s with one table generator; the existing benchmark's 0.264 s uses more).
  - At `L` = 8 this costs about 17 s per sector per era, about 230 times the plotting the network realized at its recent low (6,000–14,000 sectors a day).
  - Each refresh also rewrites the whole sector, about 1 GiB, so a farmer with 10 TiB of plots would write about 8 TiB a day.

### 6. Record replacement and version-bound encoding

- **Version- and commitment-bound `PosSeed`.** For history slots, `derive_evaluation_seed(sector_id, piece_offset)` is unchanged. For data slots, the proof-of-space seed binds the live-set version and record commitment:

  ```text
  pos_seed_data = blake3("autonomys-data-slot-v2" ‖ sector_id ‖ piece_offset ‖ v ‖ record_root)
  ```

  The record root (AIP-8) replaced the KZG record commitment in the revision of 2026-12-08 ([`pq-analysis/hash_da`](./pq-analysis/hash_da/aip-6-7-revision-proposal.md)); the `-v2` domain separates the two. The root is as specific to the record as the commitment was, so the argument below is unchanged.

  Because Subspace masks chunks by XOR (`chunk ⊕ H(pos_proof)`), leaving `pos_seed` independent of `v` and `record_root` would let a farmer plot pure PoSpace masks once onto disks, hold a single unencoded copy of the live data set on fast storage, XOR on the fly at audit time without ever replotting, collect replotting rewards without encoding, and fake `Plotted` replicas.
- **Single-record locality.** Each data slot's `pos_seed_data` still depends only on that slot's `(S, o, v, record_root)`, so a farmer re-encodes just the records it refills (`WgpuDevice` on GPU already takes a per-record `PosSeed` without shader changes).
- **Crash-safe sector rewrite.** After re-encoding the refilled records, the farmer writes the updated s-bucket layout to a spare staging sector slot (copy-on-write, about 1 GiB sequential write) before atomically swapping metadata. The rewrite costs the same whatever the number of records refilled, so farmers should batch refills per sector.
- **Measured in PoC-1** (`subspace-farmer-components::replacement`, 4 vCPU):
  - 0.31 s per refilled record, the same as plotting with one table generator (0.307 s; 0.264 s with several);
  - extracting the kept records and rewriting takes about 0.5 s per 200-record sector, in memory;
  - for a 1,000-record sector, refilling 10%, 25%, or 50% of its records costs about 34, 80, or 158 s, against about 270–310 s to plot it.
  
  PoC-1 used today's `derive_evaluation_seed` for data slots. The version- and commitment-bound seed above changes no cost: it is one more hash per record.
- Writing and deleting share this one operation: a dead slot is refilled with a newly written piece, so one encoding both reclaims space and adds a replica.

### 7. Verification

- A solution for a data slot carries the slot's version `v`.
- The verifier:
  - checks that version `v` is active, i.e. its root is known and it is not newer than the current active version;
  - recomputes `(data_index, position)` from `(sector, offset, v)` using version `v`'s live list;
  - checks that `data_index` is `Live` (including its `Plotted` and `Recoverable` milestones) or `SoftExpired` at the block's height;
  - verifies the proof of space against `pos_seed_data` (which uses `v` and the record root carried in the solution's Merkle proof (AIP-10), adding zero extra inputs to `verify_solution`);
  - then verifies the record against that segment's commitment, as today.
- History slots verify exactly as today.
- **Where the checks run.**
  - Because `D_v ≥ 100`, recent `live_v` lists are finalized and cached in the client's auxiliary store; liveness at the block's height runs in stateful block import.
  - For votes it runs in `pallet-subspace`. For recent versions it uses two storage reads against version `v`'s paged rank-select bitvector (4 KiB bit pages plus a 2 KiB superblock prefix-sum index). Slots filled at older versions stay valid (Section 5), so for a version whose bitvector has been pruned, the solution carries a proof of `live_v[index]` against the kept sum-tree root (Section 4a): about 560 bytes today and 800 bytes at 100 times the live set. PoC-1 measured 1.6 µs to verify a plain Merkle proof of 640 bytes.
  - Liveness at the block's height is the bit of `data_index` in the current active version: two storage reads, independent of the number of segments.
  - Light clients and SNARKs check liveness and index selection with Merkle proofs against the version roots.

### 8. Fees

A write into the data class pays two parts.

**1. Storage escrow `P`.** `P` is the current data-class per-byte storage fee times the padded size, i.e. the permanent price, because the predicate might never fire.
- The escrow streams to farmers as a decaying perpetuity with annual discount factor `δ` (tracked in `O(1)` runtime work via share units `P / δ^t0`). Between times `t1` and `t2` before soft expiry it pays `P · (δ^(t1−t0) − δ^(t2−t0))`.
- Billing stops at soft expiry `t_s`, locking the remainder `P · δ^(t_s−t0)` (minus a minimum fee) so a congested hard-expiry rate-limit queue cannot overcharge released data; the locked remainder is refunded to the refund account when the segment reaches hard expiry.
- Proposed `δ = 0.95` per year. Drive prices fell about 14.3% a year from 2009 to 2022 (Backblaze), and `δ = 0.95` leaves about ten points of margin below that trend.

**2. Replication charge `E`, non-refundable.** `E` is the target replication times the cost of encoding one record, times the number of records.
- `E` goes to a replotting pool and streams uniformly over the next `W_E` eras, paying farmers in proportion to their solutions from data slots filled at versions at or after the write.
- Without `E`, a write-then-release cycle would make the network re-encode at almost no cost to the writer: holding data for a month refunds about 99.6% of `P`.
- At replication 25, one TiB of source data needs about 54 million record encodings (about 75–156 high-end GPU-hours; 88 million at replication 41).

**Fee split in `pallet-transaction-fees`.** `TotalSpacePledged` is partitioned into `φ · TotalSpacePledged` for block history and `(1 − φ) · TotalSpacePledged` for the data class (with live data size in place of `history_size`), so neither class double-counts pledged space and data prices fall as data is released.

### 9. Parameters

| Parameter | Proposed | Note |
|---|---|---|
| `φ` (history share of a sector) | 0.5 | history replication stays above 8,900× today; data capacity about 64 TiB at replication 25 |
| `x` (hard-expiry rate) | 10% of live data per era | effective space falls at most 5% per era. It also caps how many data slots can die per era: refilling all of them at 10% would cost about 15 s per sector per era, so `x` should be lowered as live data approaches capacity. Refills are optional, and actual expiry is expected far below the cap |
| `G` (grace before hard expiry) | one era | above reorganization and archiving depth |
| Live-set version period | one era | |
| `D_v` (version activation delay) | 100 blocks | matches confirmation and archiving depth |
| `δ` | 0.95 per year | escrow discount; stops accruing at soft expiry |
| Replication target for `E` | 25 | the storage fee's `MIN_REPLICATION_FACTOR` |
| `W_E` (streaming window of `E`) | 8 eras | about 27 hours |
| `B_live` | up to 512 leaf updates per block, within the shared per-block budget; at least 64 | about 1,000 storage reads and writes per block at 100 times: 4% of normal dispatch under `ParityDbWeight` (PoC-2, native); on the deepest tree in wasm, 262 a block fit the budget under normal load |
| Per-block budget | 25% of the block's weight, shared by live-set updates, expiry, ticket work and pruning | worst case 0.665 s of a 2 s block with the guaranteed minimums (PoC-2) |
| `B_evt` | 1,024 blobs per block | predicate firings and refunds processed per block |

## Rationale

- **Write-time predicates, not deletion transactions.** Data that others rely on stays safe, and data meant to expire cannot be kept at the network's expense. Permanence remains the default, as `Never`.
- **Segment granularity.** Erasure-coded parity spans a whole segment, so expiring part of one breaks its coding. Large objects waste little to padding: an 8 GiB object wastes under 1.5%. Small objects should use `Never` or be batched under one predicate instance.
- **Separate counters and a fixed `φ`.** These keep block history's replication and sector expiry independent of how much data is written. They also prevent the expiration storm described in Specification 5.
- **Versioned live set without forced refresh.** Plots change only when farmers replot. Released data drops out of plots when its segment hard-expires and the slot stops counting. New data enters through new sectors and refilled dead slots, paid for by `E`. Forcing every slot to be refreshed within a lag was measured to cost far more than the network's plotting capacity (Section 5).
- **A non-refundable replication charge.** It prices the real cost of writing in PoAS, the encodings, and removes the cheap write-then-release cycle.

## Backward compatibility

- **Hard fork:** both the runtime and the client change.
- **Existing segments** are ordinary block-history `SegmentHeader::V0` segments, unchanged, with implicit retention `Never`. Existing sectors hold only history pieces and stay valid until they expire as today.
- **New sectors** after activation use the `φ` split. Farmers who plot no data slots lose only the data share of their sectors' value.
- **Farmers** must upgrade to plot data slots and to replace records. The node keeps live-set roots and version history.

## Security considerations

- **Capacity.** Live data is bounded by `(1 − φ)` × network space / replication target. The storage fee rises as free capacity shrinks, as it does today.
- **Expiration storm.** Avoided by the separate counters and disjoint `PieceIndex` namespaces (Specification 1 and 5).
- **Mask reuse and lazy XOR.** Excluded by binding `(v, record_root)` into `pos_seed_data` (Specification 6): a farmer cannot precompute PoSpace masks once and XOR them at audit time against a single unencoded copy of the live data set.
- **Space drops.** Bounded by the rate limit `x`, plus the grace period `G`. The firing of a predicate is chain state and can be reverted by a reorganization; hard expiry waits until it cannot be, while billing stops at soft expiry so rate-limiter queues never overcharge writers.
- **Known expiry schedules.** `AtHeight` predicates are public, and an attacker knows when its own `OnRelease` objects will fire.
  - It can choose sector identities, without plotting, whose data slots avoid soon-expiring segments.
  - The edge is at most the data share times the fraction expiring over a sector's life.
  - Honest farmers can use public schedules too, so the asymmetry is limited to an attacker's own objects.
- **Data availability.** A withheld blob would create segments that no farmer can plot. Segments therefore stay `Pending`, unselectable, until availability is confirmed. The confirmation mechanism is specified in AIP-6.
- **Deletion is not erasure.** Released data may persist in farmers' plots and caches until replaced. The protocol stops requiring and rewarding its storage; it does not guarantee it is gone. Data that must become unreadable must be encrypted with keys managed off chain.

## Costs

| Item | Cost |
|---|---|
| Runtime state | status per blob; the live-set sum tree (about 0.4 MiB today, 26 MiB at 100 times, versions sharing unchanged nodes); a root per version, kept forever (32 bytes per era); paged rank-select bitvectors for recent versions (~68 KiB each at 541,000 segments, 2 storage reads per vote check) |
| Runtime work per block | at most `B_live` leaf updates and `B_evt` blob events; nothing proportional to the number of live segments or blobs |
| Verification | one liveness lookup and one version check per data-slot solution (`pos_seed_data` adds zero extra inputs); for pruned older versions, a live-set proof (about 560 bytes today; PoC-1 verified a plain 640-byte Merkle proof in 1.6 µs); measured total piece check 0.86 ms (PoC-1); on a development chain (PoC-2, implementation plan Section 5.2) a data-slot solution verifies in the same time as a history-slot one (`verify_solution` 1.13 vs 1.14 ms; the data-slot witness check adds 1.3–2.8 µs) and block import time does not change |
| Farmers | refilling dead slots: 0.31 s per record on 4 vCPU (PoC-1; about 5–10 ms on a high-end GPU, no GPU shader changes) plus a copy-on-write sector rewrite of about 1 GiB, batched per sector |
| Writers | storage escrow `P` (billing stops at soft expiry; remainder refunded at hard expiry) plus replication charge `E` (non-refundable) |

## Reference implementation (plan)

1. **`subspace-core-primitives`:**
   - `DataSegmentHeader`, `DataSegmentIndex`, `RetentionPredicate`, disjoint `PieceIndex` high-bit namespace (prototyped in PoC-1 as `subspace-data-segments`);
   - data-slot piece derivation and `pos_seed_data`;
   - the data-slot check (prototyped in PoC-1).
2. **`subspace-archiving`:**
   - data segments built from blobs;
   - padding by predicate instance; data segments built from commitments alone (PoC-1), used by writers and by AIP-6's consistency check.
3. **`pallet-subspace`:**
   - segment status;
   - live-set versions as a copy-on-write sum tree updated under `B_live`, roots, `D_v` activation delay, and paged rank-select bitvectors;
   - queues of entries, demotions and hard expiries, and of predicate firings under `B_evt`;
   - the rate limiter and grace period;
   - liveness checks for votes;
   - release sources (`Owner`, plus an interface for allow-listed pallets).
4. **`pallet-transaction-fees`:**
   - share-unit escrow with `δ` streaming, soft-expiry lock, and hard-expiry refund;
   - the replication charge and `W_E`-era streaming replotting pool;
   - `φ` / `(1 − φ)` pledged-space split and live-size fee formula.
5. **`sc-consensus-subspace`:** auxiliary-store cache of finalized `live_v` lists and liveness/version checks in block import.
6. **Farmer:**
   - data slots in plotting;
   - record metadata with versions;
   - copy-on-write record replacement and sector rewrite;
   - caches dropping released pieces.
7. **Rollout:** shipped together with AIP-6 as a storage hard fork after AIP-2; local testnet with synthetic writes and releases (rate limit, refills, capacity), then a public testnet, an audit, and mainnet activation.

## Open questions

1. **Data availability** of blobs before `Live`: addressed by AIP-6 (Data Domain attestation, then sampling; `Plotted` and per-segment `Recoverable` by solutions; demotion).
2. **`φ`:** history replication against data capacity. Should it adjust with demand?
3. **The replotting pool:** attributing replotting rewards to new sectors and refilled slots, the streaming window `W_E`, and the hard-expiry rate `x` against refill capacity.
4. **The network's plotting capacity,** as opposed to its realized rate. It decides how fast `E` can buy replication. History shows a realized rate of up to about 1.4–1.8 × 10^7 sectors a day in late 2024 (30-day net growth of space, and plotting measured from solutions; AIP-6 analysis); AIP-6 measures the rate on chain rather than assuming it.
5. **Escrow pricing scale and AI3 price exposure** (research proposal Section 7.3.7): using the full `CreditSupply` in `pallet-transaction-fees` over 64 TiB prices `P` at about 15,250 AI3 per GiB upfront, so the data class may warrant its own numerator scale.
6. **Composition of predicates** (`Any`, `All`), and the governance of source allow-listing.
7. **Runtime budgets.** **Partly answered:** PoC-2 measured `B_live` = 512 at 4% of normal dispatch at 100 times, natively with an in-memory trie (implementation plan, Section 5.1). Wasm benchmarks (implementation plan, Section 5.5) led to one shared per-block budget (Section 4a). Open: a benchmark at a realistic tree depth rather than the deepest, ParityDb on a running chain, and `B_evt`.

## References

- Code facts from `autonomys/subspace` `main` (`derive_piece_index`, `derive_expiration_history_size`, `verify_solution`, `write_sector`, `pallet-transaction-fees`, runtime constants), read on 2026-12-05.
- Mainnet data read on 2026-12-05 through `rpc-0.mainnet.autonomys.xyz`: solution range, segment headers, block solutions.
- EthStorage, [storage-contracts-v1](https://github.com/ethstorage/storage-contracts-v1): storage priced as a discounted perpetuity.
- Backblaze, hard-drive cost per gigabyte, 2009–2022.

---

## 中文摘要

**AIP-3：保留谓词——写入时约定删除条件（草案）**

- **改什么**：
  - 写入 Autonomys 的数据可以在写入时声明“何时可以不再保存”：`Never`、`OnRelease`（由数据所有者或白名单 pallet 释放）、`AtHeight`。现在的永久历史就是 `Never` 这个特例。
  - 新增“数据段”类别，有独立的头链和编号（`DataSegmentHeader`、`data_index`），删除条件写在数据段头里；区块历史的段头、编号和 piece 编号完全不变（PoC-1 已验证）；需要用一个 64 位 `PieceIndex` 同时寻址两类时，用最高位区分命名空间。
  - 新增“带版本的活数据集合”，每个 era 更新一次（延迟 `D_v = 100` 块确认后激活），带 Merkle 根与分页位图索引，并对硬过期限速。
  - 新增“绑定版本与承诺的单条记录替换”，让 farmer 只重编码需要重填的记录，并以写时复制方式安全落盘。
  - 区块历史的归档和扇区过期都不变。
- **为什么**：
  - 很多数据有自然的终点：已 peg-out 的数据、条件已满足的 WE 密文、过了挑战期的数据、所有者想删除的数据。
  - 网络能容纳的这类数据很少：按当前约 6.4 PiB 的规模（2026-12-05 的单次读数，当月在 5–7 PiB 之间波动），复制 25 倍时约 64 TiB。
  - PoAS 里只有绘图才能复制数据，而全网现在每天只绘约 6,000–14,000 个扇区（这是低谷，不是上限：2024 年底空间增长期最快 30 天平均每天约 1,400 万个），没有付费机制，新数据要一年以上才能复制到位。
- **关键规则**：
  - 数据段不计入 `history_size`，否则一次大写入会让全部扇区同时过期。
  - 每个扇区前 `⌊φ · max_pieces_in_sector⌋`（建议 φ = 0.5）的槽位取自区块历史，其余是数据槽位，映射到当时版本的活数据集合。
  - 数据槽位的 PoSpace 种子绑定 `(sector_id, piece_offset, v, record_root)`，防止攻击者在机械盘存一次性纯掩码、单块 SSD 存明文实时异或来逃避重绘并伪造 `Plotted`；GPU 端无需修改着色器即可支持。
  - 数据槽只要所指的段还计分（Live，包括 Plotted 和 Recoverable 阶段，以及 SoftExpired）就一直有效，**不强制刷新**；段硬过期、被降级或槽为空时才失效，由 farmer 自行决定是否重填。原来“落后 L 个版本就失效”的规则被 PoC-1 实测否定：它等于每个数据槽每 L+1 个版本重编码一次，成本约为全网近期实际绘图量的 230 倍。
  - 重填只重编码这些记录（实测每条 0.31 秒，与相同条件下的绘图相同：单个表生成器 0.307 秒），但每次都要重写整个扇区（约 1 GiB），应按扇区批量进行。写入和删除共用这一个操作。
  - 运行时永久保留每个 era 的活数据集合根（每年约 83 KB）；位图已裁剪的较旧版本的数据槽 solution 携带活集合证明（今天约 560 字节，100 倍时约 800 字节）。
  - **运行时工作按事件分摊（第 4a 节）**：状态按 blob 存，验证只看当前版本位图中的一位；活集合承诺改为位图上的“计数和树”，按事件增量更新，各版本写时复制共享节点，证明约 560–800 字节（100 倍时每个 era 重建一次根约需 55 秒）；进入、降级、硬过期排队，每块最多 `B_live` = 512 次叶子更新（100 倍时每块约 5 ms 哈希、约 1,000 次存储写）；wasm benchmark 显示过期、ticket 检验、live-set 更新的最坏情况叠加会超出区块（3.1 秒对 2 秒），所以它们共用每块 25% 的预算，按 ticket → 过期 → live-set → 清理的顺序消耗，未完成的部分下一块继续，最坏 0.665 秒；B_live 因此变为“预算内最多 512 次”，最深的树上正常负载约 262 次，至少 64 次，硬过期实际速率为 `min(x, 预算)`，等待不多收费；谓词触发按自己的高度记 `t_s`，每块最多处理 `B_evt` 个 blob；复制池按每个解预先定价，不在 era 末逐个农民结算。
  - 验证时检查该版本是否已激活、数据段是否仍然计分；区块在区块导入时检查，投票在 runtime 里通过分页 rank-select 位图（2 次存储读）检查。
- **费用**：
  - 存储托管 P：按 δ = 0.95/年（份额记账 `O(1)` 结算）逐步付给 farmer，**软过期时刻立即停止计费**并锁定退款额，硬过期移出集合时退还，防止限速队列拥堵多扣费；`TotalSpacePledged` 按 φ 与 `1 − φ` 分别计入历史类与数据类费率公式；
  - 复制费 E = 目标复制倍数 × 编码成本，不退款，在随后 W_E（8）个 era 内均匀释放进重绘奖励池。没有 E，“写入后再释放”几乎不花成本就能让全网重编码。
- **兼容性**：硬分叉（建议与 AIP-6 合并在 AIP-2 之后实施）。现有段是普通的区块历史段（`SegmentHeader::V0`），保持不变，隐含保留条件为 `Never`；现有扇区照常有效，直到按现有规则过期。
- **待定**：写入数据在变成 Live 之前如何确认可用（见 AIP-6）；φ 的取值；硬过期限速 x 与重填能力的关系；全网实际的绘图能力；数据类押金分子系数校准及计价币种。
