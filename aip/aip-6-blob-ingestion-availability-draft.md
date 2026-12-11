# AIP-6: Blob Ingestion and Data Availability for Data Segments

| | |
|---|---|
| **AIP** | 6 (draft number) |
| **Title** | Blob ingestion and data availability for data segments |
| **Author** | Jianming Liu |
| **Status** | Draft; revised 2026-12-08 to hash-based commitments ([proposal](./pq-analysis/hash_da/aip-6-7-revision-proposal.md)) |
| **Category** | Consensus, storage |
| **Requires** | AIP-3 (retention predicates and data segments). Stage 1 also requires AIP-4 (Data Domain). Stage 2 is AIP-7 (data availability sampling). Independent of AIP-1, AIP-2 and AIP-5 |
| **Created** | 2026-12-05 |
| **Research and data** | WE storage chain research proposal, Section 7.2; Durable gate analysis, Sections 3, 6; `analysis/blob_da/`, `analysis/plot_throughput/`, `analysis/poas_deletion/`; [`aip-6-analysis/space_history`](./aip-6-analysis/space_history/) (public); [`pq-analysis/hash_da`](./pq-analysis/hash_da/) (hash-based consistency) |

## Abstract

AIP-3 adds data segments to Autonomys but leaves open how their bytes enter the network and how the network learns that they are available. AIP-6 specifies both.

**Writing.** A writer submits a **blob**: a byte string with a retention predicate. Blocks carry only 64 bytes per data segment: the segment root (AIP-8's BLAKE3 Merkle root over the segment's record roots) and a digest of two random-combination vectors. The bytes and the record roots never enter blocks. Every node derives the data segment headers from these extrinsics. The writer publishes the segments' pieces and a segment manifest to the DSN. Whoever holds a record checks that it is consistent with the two-dimensional erasure code. A failed check is a fraud proof, which removes the blob. All commitments are hash-based; nothing rests on elliptic curves ([`pq-analysis/hash_da`](./pq-analysis/hash_da/)).

**Availability.** A data segment moves `Pending → Live → Plotted → Recoverable`, and the roles are split:
- **`Pending → Live` detects withholding.** It is decided by a replaceable verifier: attestation by Data Domain operators in stage 1, and data availability sampling on the segment's native two-dimensional code in stage 2, which is specified separately in AIP-7.
- **`Live → Plotted` shows replication.** It is decided by solutions and storage tickets on the blob's pieces as a whole, which only farmers who obtained and encoded the pieces can produce.
- **`Plotted → Recoverable` proves recoverability, segment by segment.** Every segment must show enough evidence that at least half of its pieces are held, the minimum for reconstruction. Storage tickets, audits at a range set each era, keep this evidence from shrinking as the network grows. Value-bearing data waits for `Recoverable`, and until then it stays in the custody of Data Domain replicas or of the writer.
- **Demotion.** A blob that is clearly under-replicated at its deadline leaves the live set, and its writer forfeits the storage escrow.

Plotters never wait for unavailable pieces: a data slot whose piece cannot be fetched stays empty until the farmer refills it. A per-era blob quota, computed from the plotting rate measured on chain, and a congestion price keep writes within what the network actually plots.

## Motivation

- **AIP-3 needs a data path.** Data segments, predicates, and the live set exist only once bytes can be written and confirmed.
- **The goal is capacity.** Ingestion must not be limited by what one node can download. Full download by every node would allow 101–1,006 GiB a day at 10–100 Mbit/s; one TiB would take 1–10 days of a node's full bandwidth (`analysis/blob_da/`).
- **A withheld segment harms the network, not just the writer.** Plotting waits forever for a missing piece today (Durable gate analysis, Section 3.1). A segment marked `Live` while its data is withheld would stall plotters and map data slots to nothing.
- **Sampling alone does not make data recoverable.** A segment has 16.8 million cells. Reconstruction needs a quarter of them, and 1,000 nodes × 75 samples of 16 cells (AIP-7) fetch 1.2 million cells, about 7%. An adversary that answers samplers but withholds whole pieces from plotters defeats sampling, unless sampling is indistinguishable from fetching, which is costly (Rationale). Recoverability must therefore be proven by plotting.

## Specification

### 1. Blobs and bundles

- **Blob.** A byte string written under one AIP-3 predicate instance `(predicate, object, owner_refund)`.
- **Records and canonical scalar chunks.** Arbitrary bytes are packed into 31-byte (`RawRecord::SIZE = 1,015,808` bytes = `32,768 × 31` bytes) chunks so every 32-byte chunk is a canonical BLS12-381 `Fr` scalar with a zero top byte, matching `subspace-archiving` (`RawRecord`). A writer submitting pre-formatted 32-byte scalar chunks directly MUST use canonical `Fr` elements (`< r`); non-canonical chunks cannot correspond to valid polynomial evaluations and make the blob unprovable. The last record is zero-padded.
- **Segments.** Records fill data segments of 128 source records (124 MiB) each. The last segment is padded with zero records. AIP-3 forbids mixing predicate instances in a segment, so a blob occupies whole segments.
- **Bundles.** Small writes waste most of a segment. Writers that share a predicate instance, for example through an aggregator that holds `OnRelease` rights, MAY combine their writes into one blob. Data below a few MiB without a natural predicate belongs in block history (`Never`) or in the Data Domain (AIP-4), not in data segments.
- **Size limits.** A blob holds 1 to `B_max` segments. Larger objects are written as several blobs with the same predicate instance.

### 2. Submission

A blob is written by these extrinsics:

```text
open_blob    { blob_id, predicate, object, owner_refund, segments: u32, length: u64, availability_stage }
add_segments { blob_id, first_segment: u32, segments: [(segment_root: Blake3Hash, y_digest: Blake3Hash)] }   // up to 1,024 per call
close_blob   { blob_id }
```

- `open_blob` reserves quota (Section 6), charges the fees of Section 7, and fixes the predicate, object, and refund account. The blob is then `Open`.
- `add_segments` carries, for each segment, 64 bytes per 124 MiB segment:
  - **`segment_root`:** the segment's commitment. The writer computes it as AIP-8 Section 1 does for history segments. It extends the 128 source records to 256 across records, extends each record to its `2^16` s-bucket chunks, computes each record's root, and takes the Merkle root over the 256 record roots.
  - **`y_digest`:** `H("aip6/y" ‖ y_1 ‖ y_2)`. Here `y_l = X̃ γ_l` for `l = 1, 2`, with `X̃` the 128 × `2^15` source matrix, and `γ_l = H("aip6/gamma" ‖ segment_root ‖ l)` expanded to `2^15` field elements (BLAKE3's output stream over the tag, the root and `l` as one byte, read 31 bytes per element; `subspace_archiving::hash_da::combination`). Each `y_l` has one field element per source record, 4 KiB. They are the random linear combinations against which holders check consistency (5.1a).

  The runtime stores both values and checks nothing else. One TiB of source data needs about 541 KB over its 8,457 segments.
- `close_blob` checks that every segment has its root. After `close_blob` the blob's content is fixed. A blob not closed within `T_open` blocks is dropped, and its fees, minus the cost of the block space used, are refunded.
- **The record roots and `y_l` stay out of blocks.** An earlier draft put all 128 source record commitments in blocks, 6,144 bytes per segment. Blocks are archived forever and raise `history_size`, so at a write rate of 130 TiB a day that would add 12.7 times today's block-history growth (0.5 GiB a day), so block history would grow about 13.7 times as fast and make every sector expire sooner. At 64 bytes per segment, the same rate adds about 0.07 GiB a day, about a seventh of today's growth ([scale review](./scale-review-100x.md), Section 5). The 256 record roots (8 KiB) and `y_1, y_2` (8 KiB) are published in the segment manifest instead (Section 4).

### 3. Data segment headers

At the next archiving point after `close_blob`, every node derives one data segment header per segment of the blob:

- it assigns the next contiguous `data_index`;
- it forms `DataSegmentHeader { segment_index: data_index, segment_root, y_digest, prev_segment_header_hash, retention, object, owner_refund }` in the data segment chain (AIP-3, Section 1), taking `segment_root` and `y_digest` from `add_segments` and the other fields from `open_blob`;
- the segment's status is `Pending`, and its `segment_root` is kept in runtime state (AIP-8's `SegmentRoot`, in the data namespace) for verifying pieces and solutions, as for history segments.

No node needs the blob's bytes or its record roots to do this. The header is a deterministic function of extrinsics already in block history, so it is not emitted into blocks again.

### 4. Publication

- **The writer publishes the pieces.** After `close_blob`, the writer computes the 128 parity records by erasure coding across records, as the archiver does for history segments. It builds the 256 pieces of each segment and publishes them to the DSN under the data segment's piece indices in the high-bit (`bit 63 = 1`) data `PieceIndex` namespace `(1 << 63) | (data_index * 256 + position)` (AIP-3, Section 1). A data piece holds its record. Its record-commitment and witness fields, which history pieces fill with KZG values, are zero; they keep the piece format unchanged until its next revision.
- **No sample proofs.** Samples are proven by Merkle paths, which any holder of a record computes (AIP-7). The writer computes no per-cell proofs.
- **Segment manifest.** The writer also publishes, for each segment, under a key derived from `data_index`:
  - the 256 record roots (8 KiB), which must hash to `segment_root`;
  - `y_1, y_2` (8 KiB), which must hash to `y_digest`.

  A node that fetches a manifest checks both before using it. The record roots can also be recomputed from the records.
- **Checking pieces.** Any node can check a piece against the segment header:
  - compute the record's root (row extension and a `2^17`-hash tree, about 40 ms on one core);
  - find it at the piece's position in the manifest's list;
  - check that the list hashes to `segment_root`.

  This is AIP-8's check for history pieces, applied to data segments.
- **DSN caching.** Piece caches partition capacity between history pieces and data pieces (`Pending` bounded by `Q · T_live`, plus `Live`). Caches drop pieces of `Dropped`, `Demoted`, and hard-expired segments (AIP-3, Section 4).

### 5. Availability

#### 5.1 States

```text
Open → Pending → Live → Plotted → Recoverable
         ↘          ↘
         Dropped     Demoted
```

- `Pending`: archived but not confirmed. **Not selectable for plotting** (AIP-3, Section 3).
- `Live`: confirmed by the stage's verifier. Selectable for data slots.
- `Plotted`: replication shown by solutions and storage tickets, blob-wide (5.4). It does **not** show that every segment can be reconstructed.
- `Recoverable`: every segment shown, by its own tickets, to have at least half of its pieces held (5.4). Applications that rely on the data for value, such as WE ciphertexts or AIP-5 slashing ciphertexts, MUST wait for `Recoverable`. `Plotted` and `Recoverable` are milestones of a `Live` blob: its segments keep counting for solutions as `Live` ones do (AIP-3).
- `Dropped`: not confirmed within `T_live`, or shown to be inconsistent while `Pending` (5.1a). It never entered the live set. The storage escrow is refunded, except after a proof of inconsistency, when it is forfeited; the replication charge is kept.
- `Demoted`: shown to be under-replicated at its deadline (5.5). It leaves the live set.

Status is tracked per blob. Every segment of a blob shares its status. Predicate expiry (AIP-3 `SoftExpired`, `HardExpired`) applies from `Live` onward.

#### 5.1a Consistent segments

Because the writer computes the segment root, nodes must check that the records under it form a consistent two-dimensional code. Pieces of an inconsistent segment can each pass the piece check, but different sets of them decode to different data. A Merkle root, unlike a KZG commitment, cannot show consistency by itself. Consistency is therefore checked by whoever holds a record, against the two random linear combinations the writer committed to in `y_digest`.

- **The record check.** A holder of record `i` (its `2^16` chunks) checks, for `l = 1, 2`:
  - (a) the record's root is at position `i` in the manifest's list, and the list hashes to `segment_root`;
  - (b) the record's parity half is the row extension of its source half;
  - (c) `⟨source_i, γ_l⟩ = (G y_l)_i`, where `G` is the column code (128 → 256 records) and `y_l` comes from the manifest, checked against `y_digest`.

  This takes about 47 ms per record on one core (measured).
- **Consistent.** A segment is consistent when every record passes. The writer chooses `y_l` after seeing `γ_l`, and may withhold records. With two independent combinations, every record that passes is a record of one unique encoding, except with probability at most `(Q + 1) · 2^-258` for a writer making `Q` hash queries ([`pq-analysis/hash_da/hybrid_security.md`](./pq-analysis/hash_da/hybrid_security.md), Section 5; not externally reviewed). One combination would not be enough: its union bound is about 0.11 when the writer withholds selectively. So any honest party that decodes from any 128 passing records obtains the same data.
- **Before `Live`.** Holders check at intake:
  - in stage 1, each attesting replica holds every record and checks all of them before it attests (5.2);
  - in stage 2, each AIP-7 custodian checks the records it custodies, and reconstructors check the records they collect (AIP-7, Section 5).
- **Fraud proof.** A record that fails (b) or (c) proves the segment inconsistent. The proof is `prove_inconsistent { blob_id, segment, record_index, evidence, record_path, y_1, y_2 }`:
  - for a record that fails (c), `evidence` is its `2^15` source chunks (about 1 MiB in all); the runtime recomputes the parity half, and (a) holds for the recomputed record;
  - for a record whose committed chunks are not a row codeword (fails (b)), `evidence` is all `2^16` committed chunks (about 2 MiB). The source half alone cannot prove it: the recomputed parity half gives another root, so (a) would fail;
  - `record_path` is the record root's path in the manifest's tree to `segment_root`.

  It is valid when (a) holds for the record as the evidence gives it, and (b) or (c) fails; the runtime re-runs the record check, membership first, so that no proof can be made about a record that was not committed.
  - Holders receive a record's source half (the piece's record). A holder that finds the recomputed root not the committed one cannot tell a record committed as a non-codeword from a corrupt transfer, so it proves nothing and treats the record as missing; reconstruction recovers the data from other records, but cannot re-serve that row. Proving such a record needs someone who holds its committed chunks, for example from accepted samples (the column fraud proof, an open question of the revision). Holders also gossip the proof (AIP-7, Section 4), so that nodes act on it before any block includes it.
  - Anyone may submit it until the blob hard-expires.
  - **Soundness.** For an honestly encoded segment every record passes deterministically. A valid proof against it would need a second record under `segment_root`, which is a hash collision.
  - **Effects:** a `Pending` blob becomes `Dropped` and a `Live` blob (including one that is `Plotted` or `Recoverable`) is `Demoted`; in both cases the storage escrow is forfeited, not refunded. In stage 1, the attesting replicas' `b_avail` is slashed as for a failed availability duty.
  - The first valid proof for a segment receives a share `b_fp` of the forfeited escrow. The share is smaller than the escrow, so a writer gains nothing by proving against its own blob.
  - **Weight.** Its weight in the Wasm runtime is not yet measured. Natively it takes about 45 ms.
- **Records the adversary keeps.** An inconsistent record that no honest party ever receives cannot be proven wrong and cannot be re-served: honest re-encoding does not match its root. It is then unavailable, exactly as if withheld, and the data decoded from passing records is unaffected (AIP-7 Section 5, *Reconstructors*).
- **Why the commitments cannot be lost.** Only `segment_root` and `y_digest` must last, and they are in runtime state and derivable from block history. Record roots and `y_l` are in the manifest, and both are recomputable from the records while the segment is recoverable. When it is not, its data is lost, and the commitments would not help. Block history works the same way: the chain keeps segment headers, and pieces carry the data.

#### 5.2 Stage 1: Data Domain attestation

- `open_blob` with `availability_stage = 1` names a Data Domain object. The writer creates it in the Data Domain as a Sealed object over the same records, so no re-encoding is needed (AIP-4, Section 8). AIP-4's retrieval challenges still use KZG record commitments, which the writer supplies to the Data Domain only. Until AIP-4 moves to hash-based challenges, stage 1 is the one place where data segments touch KZG, and it carries no consensus weight.
- Each replica holds every record, and checks every record of every segment (5.1a) before it attests.
- When the object is `Live` in the Data Domain, with `r` replicas each holding it and each having passed a retrieval challenge, the Data Domain sends a consensus-bound attestation naming the blob and its segment roots.
- The attestation is accepted once the domain's execution receipt is final on the consensus chain. The blob becomes `Live`.
- **What it rests on.** Each attesting replica reserves the per-segment availability bond `b_avail` of AIP-4 Section 8 until `Recoverable` (or `Dropped` / `Demoted`). Operators who attest to data they do not hold fail retrieval challenges and have that bond slashed under AIP-4 (or under AIP-5 for BTC stake). Withholding from the DSN while holding the data is caught by 5.4 and 5.5, which likewise slashes `b_avail`.
- **Application value caps do not apply** to the attestation, because a blob's risk before `Recoverable` is bounded per segment by `b_avail`, not by an application's value at risk. The writer pays the Data Domain lease until `Recoverable`, after which the Data Domain object MAY be released.
- **Custody until `Recoverable`, in both stages.** At large live sets, per-segment evidence takes months (5.4). Value-bearing blobs therefore keep Data Domain replicas, or the writer keeps the data, until `Recoverable`. In stage 2 this custody is the writer's choice and cost. Blobs that carry no value at risk need neither.

#### 5.3 Stage 2: sampling (AIP-7)

- Stage 2 replaces attestation with data availability sampling on the segment's native two-dimensional code. It is specified in **AIP-7**: the grid, sample format, sampling, the `mark_live` inherent, and fork choice.
- **Switching stages.** The verifier switches from stage 1 to stage 2 by a runtime upgrade. The data segment format does not change. During a transition, `availability_stage` selects the verifier per blob.

#### 5.4 Plotted

`Plotted` and `Recoverable` need evidence that farmers hold encoded copies of a blob's pieces, and `Recoverable` needs it for every segment. Consensus solutions alone cannot supply it at scale. The chain produces about 157,000 solutions a day, about 72,000 of them from data slots, and that number is fixed by the block rate and the expected votes per block. Each live segment receives `72,000 / N` of them a day at most, so the evidence per segment falls in proportion to the live set: a segment needs about 55 days to reach two replicas per piece at today's plotting rate and a full live set (`N` = 541,000), and receives about 4 consensus hits in that time; at 100 times the live set it receives about 0.04 ([`aip-6-analysis/tickets`](./aip-6-analysis/tickets/)). The chain therefore adds **storage tickets**: audits at a wider range, counted only for blobs that are not yet `Recoverable`.

##### 5.4.1 Storage tickets

- **What a ticket is.** At each slot that has a block, farmers audit their sectors exactly as for consensus. A **ticket** is an audit result from a data slot whose chunk lies within the **ticket range** `r_t`, for a piece of a segment whose blob is `Live` and not yet `Recoverable`. It has the fields of a solution (about 500 bytes, with its version `v` and a signature under a ticket-specific signing context, so that it can never be replayed as a block or vote seal) and is verified like one: proof of space with `pos_seed_data`, the Merkle storage proof against the data segment's `segment_root` (AIP-10, Section 1), the data-slot check of AIP-3 Section 7, and the sector checks.
- **No consensus weight.** A ticket adds no fork weight and earns no block or vote reward. A consensus solution on a candidate segment also counts as a ticket.
- **Only slots that have a block.** Verifying a ticket needs the proof-of-time output of its slot, and the runtime cannot recompute proof of time for old slots. It records, for each block of the last `W_t` eras, its slot, its PoT output (checked at block import), the history size and the active live-set version; a ticket must name a recorded slot and carry exactly that output. On today's timing about 1 slot in 6 has a block, so `q_t` (below) is the probability per block, and `r_t` is about 6 times wider than a per-slot range. Each fork sees only its own blocks' slots. A block author can leave a slot empty whose tickets it dislikes; the effect is bounded by its share of blocks.
- **Uniqueness and lifetime.** A ticket is identified by `(public_key, sector_index, piece_offset, slot)` and counted at most once; a consensus solution for the same audit counts as that ticket. It must be included within `W_t` eras of its slot, and only slots after the blob's segments are in an active live-set version count.
- **Tickets after the fact.** The audit challenge of a past slot is public, so a farmer could plot a sector now and prove tickets for every recorded slot of the window, then delete it. A ticket is therefore rejected if its sector's `history_size` or its witness version is newer than the history size and active version recorded at its slot. A sector plotted later at an old history size and a still-valid version passes that check, so `W_t` must stay short: it bounds how far back such a sector can collect tickets.
- **Why tickets prove storage.** The audit challenge is unpredictable until its slot, and a sector can be audited only from its stored encoding, as in consensus. Producing tickets without storing a replica means re-encoding whole sectors at every slot, which is the cost that already protects consensus. Tickets do not show that independent parties hold the replicas; nothing in a permissionless system can. The replication floor below makes faking `Plotted` cost as much as actually storing the copies.
- **Prover cost.** Proving a ticket costs the farmer as much as proving a solution: the sector's proof-of-space table and the Merkle storage proof. PoC-2 measured about 3 s per proof on one Apple M4 (two threads), with KZG witnesses; the Merkle proof is cheaper to produce (about 0.5 s against 0.8 s on a cloud VM, AIP-8). The runtime reads tickets a farmer cannot or does not prove as lower replication, which is the safe direction, but `Plotted` then depends on prover capacity: `r_t` must keep each farm's expected tickets per block within what it can prove in a block time. A sector's 500 data slots yield at most `500 λ_e` tickets a day, if every slot held a candidate segment. At today's plotting rate (about 10,000 sectors a day) and `E_P` = 200 that is about 7 a day at a full live set (`N` = 541,000): about 0.5 tickets and 1.5 s of proving per block for a farm of 1,000 sectors. At `N` = 10,000 it is about 380 a day: 26 tickets and about 80 s of proving per 6-second block for the same farm. Usually only a small share of data slots hold candidate segments, but `r_t` should also be capped by a prover budget per sector (Open question 9).
- **Ticket range, set per era.** The range is chosen so that a segment collects about `E_P` tickets by the time its replication reaches `R_min` copies per piece, whatever the size of the network:

  ```text
  F_e = (1 − φ) × R̂_e × pieces per sector          data-slot fills a day (R̂_e from Section 6)
  a_e = F_e / N_e                                   new replica-pieces per live segment a day
  λ_e = 2 × E_P × a_e / (256 × R_min)²              tickets per stored replica-piece a day
  r_t,e = the range at which one stored piece yields λ_e tickets a day,
          clamped to at least the consensus solution range and at most SolutionRange::MAX
  ```

  `r_t,e` follows from `λ_e` by the same per-piece probability that `pieces_to_solution_range` uses, and is fixed for the era. `R̂_e` is used only once its window holds all `K_R` eras; before that, `r_t` is its lower clamp. On a young chain, or right after the estimator is introduced, a partial window reads the space plotted before it as fresh and overstates `R̂` roughly in proportion to 1/age; on a development chain that made `r_t` about 20 times too wide in the first era (PoC-2, [implementation plan 5.4](./implementation-plan.md)). Because both `a_e` and the consensus rate per piece fall as the network grows, `r_t` stays roughly constant in absolute terms while its ratio to the consensus range grows: about 625 times the consensus rate per piece at today's plotting rate and a full live set, about 62,500 times at 100 times that network. `R̂` errs low (Section 6), which makes evidence slower, not looser.
- **Volume follows writes, not stored data.** Tickets stop when a blob is `Recoverable`, so each segment uses about `2 E_P` tickets in all, and the network's ticket volume is proportional to the write rate, which the quota bounds. It does not grow with the data already stored.

##### 5.4.2 Counting

- **Relative replication.** As before, only data slots filled at a version `v ≥ v_b` can hold blob `b`. Consensus solutions sample the network's data slots uniformly, and tickets are audits at a wider range, so the expected number of tickets on `b` is the expected number of consensus hits scaled by each era's range ratio:

  ```text
  μ_tickets(b) = n_b × Σ over consensus data-slot solutions s with v_s ≥ v_b of (r_t / r_c)_era(s) / |live_{v_s}|
  ρ_b          = tickets on b / μ_tickets(b)
  ```

  The runtime keeps, per live-set version, the running sum of `(r_t / r_c) / |live_v|` over consensus data-slot solutions, in a Fenwick tree over versions. `μ_tickets(b)` is then a suffix sum from `v_b`, in `O(log V)` per solution and per test, independent of the number of blobs.
- **Absolute replication.** Each stored replica-piece yields tickets at the known rate `q_t` per slot, so the mean replicas per piece since `Live` is estimated as

  ```text
  R̄_b = tickets on b / (256 × n_b × Σ over ticket slots since v_b became active of q_t,era(slot))
  ```

  The sum starts when the first live-set version listing the blob becomes active for verification, not at `Live`: before that no slot can hold the blob, and counting those slots made the floor need hundreds of tickets on the development chain. Only tickets and consensus solutions at slots that have a block enter the numerator, to match `q_t`. With replication growing steadily from zero, `R̄_b` is about half the current replication. The same counts per segment give `ρ_j = tickets_j / (μ_tickets(b) / n_b)`.

##### 5.4.3 Rules

Each bound is evaluated in the `no_std` runtime by an exact integer/fixed-point Poisson bound (no floating-point arithmetic).

- **Plotted (replicated).** A blob is `Plotted` when all hold:
  - the lower confidence bound (`1 − ε_P`) of `ρ_b` is at least `ρ_P`;
  - the lower confidence bound of `R̄_b` is at least `R̄_P` (`= R_min / 2`). Without this floor, a writer could reach `ρ_P` with a few sectors of its own while the network's fresh fills are still few;
  - every segment of the blob has at least `h_seg` tickets.
- **Recoverable.** A `Plotted` blob is `Recoverable` when, for every segment `j`, the lower confidence bound (`1 − ε_seg`) of its own relative replication `ρ_j` is at least `ρ_seg`. A segment needs 128 of its 256 pieces to be reconstructed, so `ρ_j ≥ 0.5` is the recoverability edge, and `ρ_seg` = 0.6 leaves a margin. Every segment must also have tickets from at least 128 distinct positions (piece indices within the segment): counts alone can be raised by over-ticketing the pieces that are available while the rest are withheld. The position is known at verification, and a 256-bit map per segment is kept until `Recoverable`. Covering 128 of 256 positions at random takes 177 tickets per segment on average (standard deviation 8.8; 199 at the 99th percentile, 208 at the 99.9th), so `E_P` is set to 200 and `r_t` is calibrated for it. The threshold stays a hard count of observed positions: a confidence bound on the number of positions held would be unsound, because farmers choose which tickets to submit, and a party holding 127 positions could submit only tickets that land on new ones and so look like it holds many more. PoC-2 measured about 210 tickets for a one-segment blob, against 19 without the rule. The figures come from [`aip-6-analysis/positions`](./aip-6-analysis/positions/). `E_P` is a per-segment 99th percentile, so a blob is covered within `E_P` tickets per segment with probability 0.99 for one segment, 0.95 for 8, 0.64 for 64 and almost never for 4,096; but the shortfall is small: a 4,096-segment blob needs about 213 tickets per segment at the median and 224 at the 99th percentile, so large blobs wait about 7–12% longer than `E_P` implies. The rule does not catch a writer that plots the withheld pieces itself and then refuses to serve them.
- **Why both, measured.** A Monte Carlo over blob sizes, live-set sizes, and fill rates, counting consensus hits ([`aip-6-analysis/plotted_stats`](./aip-6-analysis/plotted_stats/)), gave the following.
  - **The blob-wide rule alone lets an unrecoverable segment through.** With one segment 129/256 withheld, blobs of 8 or 64 segments became `Plotted` in 100% of trials, after 5–46 days. Single-segment blobs did so in 1.2–1.9%, because ρ_P = 0.5 sits at the edge and the test repeats every era.
  - **The per-segment bound stops it.** With one segment withheld, no 8- or 64-segment blob became `Recoverable`, and single-segment blobs did so in at most 0.3%.
  - **But per-segment evidence from consensus hits alone is slow.** Each segment needs about 40 expected hits. For a 64-segment blob at `N` = 10,000 live segments, honest blobs became `Recoverable` after 29 days when slots were filled at 5% a day, and 160 days at the recent realized 0.15% a day, against 5 and 29 days to `Plotted`. At `N` = 541,000 (AIP-3 capacity), 8- and 64-segment blobs essentially did not become `Recoverable` within a year.
- **What tickets change.** The ticket range gives each segment about `E_P` tickets, enough for the per-segment bound, by the time it holds `R_min` copies per piece. The wait for `Recoverable` then becomes the time the network takes to replicate the segment, not the time to observe it. At the recent fill rate that is about 1 day at `N` = 10,000 and about 55 days at `N` = 541,000, and it does not grow with the network ([`aip-6-analysis/tickets`](./aip-6-analysis/tickets/)). Value-bearing data still keeps custody until `Recoverable` (5.2), for that shorter time.

`E_P` is the number of tickets per segment that `Recoverable` needs for an honestly replicated segment. The per-segment bound alone needs about 40 (Monte Carlo), but 128 distinct positions need about 177, so `E_P` = 200, the 99th percentile.

##### 5.4.4 Carrying tickets

- **Stage E1: tickets in blocks.** Tickets are unsigned extrinsics, verified in `pallet-subspace` as votes are, up to `T_blk` per block, below every signed transaction in the pool. At `T_blk` = 32 they add about 0.22 GiB a day to block history (0.44 times today's growth) and support about 1,150 segments a day (`T_blk × 14,400 / (2 E_P)`), about 0.14 TiB a day of writes: about today's quota, with little headroom at its top (0.13 TiB a day). A burst of writes beyond it ages tickets out of the pool (64 blocks) and slows `Plotted` and `Recoverable`; it does not make them easier to reach. At `T_blk` = 16 it would be 576 segments, 0.07 TiB a day, below it.
- **Stage E2: tickets off chain.** Above that rate, tickets are gossiped and kept in the DSN until their blob is `Recoverable`, and blocks carry only, per era, a count of new tickets per candidate segment and a Merkle root over their identifiers. A block with such a report has **pending validity** for each node, as in AIP-7 Section 4: the node builds on it only once it holds every ticket under the root, each valid and not counted before, within `T_retry` blocks. Per node, at 10 TiB a day of writes (100 times today's quota), this is about 16 GiB of tickets a day and 4–29 core-hours of verification (`2 E_P` = 400 tickets per segment). At the rate of late 2024 (the fastest 30 days after launch) (130 TiB a day) it would be about 200 GiB a day per node. That needs sampled verification with fraud proofs, or an aggregated proof of many tickets, together with AIP-7's own sample assignment (AIP-7, Open question 4).
- **Quota.** While stage E1 is in force, the write quota `Q` (Section 6) is also capped at the ticket capacity, `T_blk × 14,400 / (2 E_P)` segments a day, so writes never outrun the evidence for them.
- **Incentive.** Each ticket included pays a fixed reward `p_t` from the replotting pool of AIP-3 (the replication charge `E`), with a share to the block author who includes it. Tickets are evidence of exactly what `E` pays for: fresh replicas of new data. A farmer that does not submit tickets only delays `Plotted` and `Recoverable`; it cannot cause a demotion (5.5).

#### 5.5 Deadline and demotion

- **The deadline adapts to the evidence available.** Demotion requires evidence of under-replication, not merely missing evidence of replication:
  - At `T_min` after `Live`, and at every era thereafter, the chain tests the blob.
  - If the **upper** confidence bound (`1 − ε_D`, computed by the same deterministic integer bound) of `ρ_b` is below `ρ_D`, the blob is `Demoted`.
  - If that of any one segment is below `ρ_D,seg`, the blob is `Demoted`.
  - Otherwise it stays `Live` until it is `Recoverable` or the next test.
- **Why the upper bound.** Evidence accrues slowly for small blobs, for large live sets, and while few slots have been filled since `v_b`. A 1-segment blob at 541,000 live segments sees at most 0.13 hits a day. Demoting on missing evidence would penalise honest writers of small blobs. Demoting only on positive evidence of under-replication does not.
- **Consensus solutions only.** The demotion tests count consensus solutions, as `μ_hits(b)` with ratio 1, not tickets. Tickets are submitted voluntarily, so a missing ticket cannot be told apart from a farmer that did not bother, or from a block author that left it out; and because a demoted blob's escrow goes to the farmers' reward pool, block authors would gain from leaving tickets out. Tickets therefore only promote a blob to `Plotted` and `Recoverable`.
- **At scale, demotion is slow, and that is safe.** With a large live set, consensus solutions may take a long time to show under-replication. A withheld blob still never becomes `Recoverable`, so applications that wait for `Recoverable` are unaffected; its writer keeps paying the storage escrow, and the capacity it holds is bounded by the quota and AIP-3's hard-expiry rate.
- **Segment-level test.** Withholding part of a segment, for example 129 of its 256 pieces so that it cannot be reconstructed, roughly halves its hit rate, to `ρ_j` ≈ 0.5.
  - A per-segment demotion threshold of `ρ_D` = 0.25 would never fire on it, so segments use `ρ_D,seg` = 0.6.
  - In simulation, a blob with one such segment was demoted after a median of about 160 days at fast filling. It was not demoted within a year at the recent realized fill rate.
  - Honest blobs, including ones with 20% of fetches failing (`ρ` = 0.8), were never demoted ([`aip-6-analysis/plotted_stats`](./aip-6-analysis/plotted_stats/)).
  - Until demotion, such a blob never becomes `Recoverable`, so applications that wait for `Recoverable` are unaffected.
- **Effects of demotion:**
  - the blob's segments leave the live set at the next version, counted against AIP-3's hard-expiry rate limit `x`;
  - the storage escrow is forfeited to the farmers' reward pool, and the replication charge is kept;
  - in stage 1, the Data Domain records a failed availability duty against the attesting operators, slashing their `b_avail` reservation as a failed challenge under AIP-4.

#### 5.6 Plotting timeouts

- **Bounded fetches.** A farmer filling a data slot fetches the piece from the DSN, reconstructing it from the segment if needed, for at most `T_fetch`.
- **Empty slots.** If the fetch fails, the slot stays **empty**: to preserve the fixed per-offset layout of `SectorContentsMap` (`Record::NUM_S_BUCKETS` s-buckets across all `pieces_in_sector` offsets so later record replacement and s-bucket chunk offsets never shift), the farmer skips Table encoding for that offset, writes zero-filled dummy chunks, and records a sentinel version `v = EMPTY` (`u32::MAX`) in `RecordMetadata`. Solutions from `EMPTY` offsets are never generated (and are invalid on chain), so the slot cannot win until the farmer refills it at a later version (AIP-3, Section 6). The slot is not refilled from another segment, because a choice of replacement would let farmers grind which data they replicate.
- **Bounded loss.** A farmer loses only the empty slots' share of the sector's value, until it refills them (AIP-3, Section 6).

#### 5.7 Runtime work

The tests of 5.4 and 5.5 are stated per era over every `Live` blob. At 100 times today's space that is about 7 million blobs an era. The runtime instead does work only when evidence arrives or a threshold is crossed, and gets the same outcomes as the per-era scan ([`aip-3-analysis/runtime_work`](./aip-3-analysis/runtime_work/)).

- **Per-segment counters only until `Recoverable`.** Ticket and hit counters per segment are kept while a blob is `Live` and not yet `Recoverable`, and then deleted; the blob keeps its totals. Consensus solutions on segments of `Recoverable` blobs update no per-segment counter. The counters then cover the writes of the last weeks, not the whole live set: about 2.3 million segments, 36 MiB, at 5 TiB a day of writes and 55 days to `Recoverable`, against 850 MiB for every live segment at 100 times.
- **One number decides each per-segment rule.** All segments of a blob share the same expectation, `μ / n_b`, and a Poisson confidence bound is monotone in the count. So "every segment passes" is the test on the segment with the fewest tickets, and "some segment fails" is the test on the segment with the fewest hits. Each blob keeps a histogram of its segments' counts, capped at 256, so the minimum is updated in `O(1)` per ticket or hit; when the minimum sits at the cap, the test reads the exact minimum from the per-segment counters (at most `B_max` reads). The cap is 256, not `2 E_P`: an honest segment passes with about 177–225 tickets (the distinct-position rule binds before the count bound, which needs about 83 for 8 segments, 117 for 64 and 171 for 4,096), so 256 is above what any segment reaches when its blob can pass, and the exact minimum is read when it is reached.
- **Test work is budgeted by weight.** A test costs a Poisson bound (a number of tail terms that grows with the count) and, when it passes, a status change for every segment of the blob. The runtime stops testing in a block once a weight budget is used, and applies status changes from a queue at a fixed number of segments per block.
- **Promotion only after new tickets.** Without new tickets, the lower bounds of `ρ_b`, `ρ_j` and `R̄_b` can only fall, because their expectations keep growing. At each era boundary the runtime therefore tests only blobs that received tickets during the era, once each, as the full scan would have. These are at most the number of tickets in the era.
- **Demotion by thresholds, not scans.**
  - For fixed counts, the upper bound of `ρ_b` falls below `ρ_D` exactly when `μ_hits(b)` exceeds a threshold, and the same holds for the segment with the fewest hits against `ρ_D,seg`. Write `μ_hits(b) = n_b × S(v_b)`, where `S(v)` is the sum of `1 / |live_{v_s}|` over consensus data-slot solutions with `v_s ≥ v`, kept in a second Fenwick tree beside that of 5.4.2. `S(v)` only grows, so both thresholds are reached when `S(v_b)` passes a value `T_b` computed from the blob's counts.
  - Blobs are kept in one priority queue per entry version, keyed by `T_b`, and re-keyed in `O(log)` when they receive a hit. At each era boundary the runtime reads `S(v)` for each version that still has queued blobs, from the Fenwick tree, and pops the blobs whose `T_b` it has passed. A popped blob before `T_min` waits until `T_min`.
  - Versions with queued blobs are the eras since the oldest blob not yet `Recoverable`: a few hundred at most.
  - A blob that becomes `Recoverable` or `Dropped`, or is demoted, leaves the queue.
- **Same outcomes as the scan.** A blob is promoted or demoted at the first era boundary at which the scan would have done so, with the counts and expectations of that boundary. Tests are no more frequent than once per era per blob, so the error rates measured in [`plotted_stats`](./aip-6-analysis/plotted_stats/) still apply.
- **Deadlines are queued.** `T_open` and `T_live` deadlines, promotions and demotions are processed at up to `B_test` blobs per block from the era boundary, each taking effect as of that boundary. Demotions then enter AIP-3's queue of live-set changes (AIP-3, Section 4a).

### 6. Quota and congestion price

- **Why a quota.** Writing needs plotting. At replication `ρ`, one TiB of source data needs `e(ρ) = 2ρ × 2^40 / 1,015,808` record encodings: about 1.08 million source records, doubled by parity, times `ρ`. That is about 54 million at `ρ` = 25.
- **Why the quota follows a measurement.** The network's plotting rate has varied by more than three orders of magnitude ([`aip-6-analysis/space_history`](./aip-6-analysis/space_history/)):
  - space grew from zero to 562.5 PiB between November 2024 and February 2025, adding about 1.4 × 10^7 sectors a day over the fastest 30 days. The solutions' `history_size` confirm plotting at that scale: about 1.8 × 10^7 sectors a day in late November 2024, and 8.9 × 10^6 a day on average over the 30 days to 2024-12-20 ([`aip-6-analysis/solution_history`](./aip-6-analysis/solution_history/)). 1.4 × 10^7 sectors a day is enough encodings for about 255 TiB of source data a day at replication 25, half of which lands in data slots at `φ` = 0.5;
  - by December 2026 space had fallen to 5–7 PiB, and the realized rate to about 6,000–14,000 sectors a day (`analysis/plot_throughput/`), or 0.11–0.26 TiB a day by the same conversion.

  A fixed quota set at either level would be wrong at the other: at the low it would forbid writes the network can replicate, and at the high it would admit writes nobody plots. The quota is therefore computed from the plotting rate measured on chain.
- **Measuring the plotting rate.** Every solution carries the `history_size` at which its sector was plotted (`Solution::history_size`), and contents depend on it, so a sector cannot claim a later one without being plotted at it. Over a window of the last `K_R` eras:

  ```text
  h0   = the history size at the window's start; a0 = the block at which segment h0 was archived
  N    = solutions (blocks and votes) in the window whose history_size ≥ h0
  τ_i  = days from a0 to solution i;  S_i = sectors implied by the solution range at solution i
  R̂    = N / Σ_i (τ_i / S_i), summed over all solutions in the window  (sectors plotted per day)
  Ŵ    = (1 − φ) × R̂ × pieces per sector / e(ρ)                 (TiB of source data per day that the data slots of this plotting could replicate)
  ```

  Winning is uniform over sectors. So a solution at `τ_i` comes from a sector plotted since `a0` with probability `R × τ_i / S_i`, and `R̂` is the rate that makes the expected `N` equal the observed one. The runtime keeps two running sums per window, with `τ_i / S_i` in fixed point.
  - **Why not `f × S / days`.** An earlier version used `f × S / days`, where `f` is the share of the window's solutions with `history_size` above the history size at the window's start. It has two biases:
    - A sector plotted during the window can win only after it is plotted. So at a steady rate `f` sees about half of the window's plotting, and the estimate reads half the rate.
    - Mainnet archives a segment only every 9–29 hours. A sector plotted before the next segment carries the window's starting `history_size` and is missed.
  - **Mainnet check.** The weighted form, anchored at `a0`, was checked on one block in 250 of mainnet's history ([`aip-6-analysis/solution_history`](./aip-6-analysis/solution_history/)).
    - Weighting matched twice the old estimate (median ratio 1.00).
    - It agreed with an age profile of the solutions' `history_size`, and with the separately measured realized rate: about 1–1.8 × 10^7 sectors a day at launch, and 5,000–12,000 in late 2026.
    - Net growth of space is no check after launch, because plots go online and offline: in one week of January 2026 space rose by 4 × 10^6 sectors a day while about 3 × 10^4 a day were plotted.
    - At today's rate the full chain gives about 330 new block solutions per window, plus votes, so a standard error of about 5%.

  `R̂` counts whole-sector plotting only; it omits AIP-3 record replacement and sectors plotted with an older `history_size`, so it errs low.
  - **Known biases** (from the PoC-2 implementation and its review):
    - **Partial windows.** A window with fewer than `K_R` eras reads the space plotted before it as fresh, roughly in proportion to 1/age; `R̂` is used only once the window is full (5.4.1). The first full window after a chain starts, or after the estimator is introduced, still counts that space once, spread over `K_R` eras.
    - **The anchor `a0`.** It should be the block at which segment `h0` was archived. An implementation that takes the first block whose state shows history size `h0` (the commitment's inclusion) gets a slightly later `a0`, which shortens every `τ_i` and makes `R̂` slightly high.
    - **Time units.** `τ_i` is in days. Measured in blocks it must be converted with the mean block time; PoC-2 assumes 6-second blocks (14,400 a day), exact only at that mean. Slots times the slot duration would be exact.
    - **Votes are optional.** Block authors choose which votes to include, and farmers choose whether to vote. Leaving out votes from old sectors raises `R̂` by about `1 / (1 − f × v)` (`f` the share of old-sector solutions, `v` the votes' share of solutions); leaving out fresh-sector votes lowers it. Counting block solutions only removes the authors' choice at the cost of fewer samples. Re-plotting of expired sectors counts, and rightly: a newly plotted sector fills its data slots at the current live-set version (AIP-3, Section 5), so it replicates new data whatever the reason it was plotted.
- **Quota.** Each era admits blobs up to a quota `Q_e` of source bytes, with target `Q_e / 2`. `Q_e` is stated as a daily rate, and each era admits its share of it:

  ```text
  Q*_e = 2β × Ŵ_e                                              (target = β × Ŵ_e)
  Q_e  = max( Q_min, clamp( Q*_e, Q_{e−1} × (1 − 1/8), Q_{e−1} × (1 + 1/8) ) )
  ```

  - `β` is the share of the measured data-slot plotting that admitted writes may use at the target. At `β` = 0.5, today's rate gives `Q` ≈ 0.06–0.13 TiB a day, and the rate of late 2024 (the fastest 30 days after launch) about 130 TiB a day.
  - The step limit of 12.5% per era lets `Q` grow about 2.3 times a day, so it follows a return of farmers within days, but not a burst of plotting lasting hours.
  - `Q_min` keeps a small write path open when measured plotting collapses.
- **Congestion multiplier.** The replication charge `E` of AIP-3 is multiplied by a factor `μ`. After each era, `μ` rises by up to 12.5% if more than `Q_e / 2` was admitted, falls by up to 12.5% if less, and never falls below 1, as in EIP-1559.
- **Capacity bound.** Whatever `Q_e` and `μ` are, writes beyond the free AIP-3 capacity, `(1 − φ) × space / (2ρ)` of source data minus live data, are refused. At today's space that is about 64 TiB; at the peak of 562.5 PiB it would be about 5.5 PiB.

### 7. Fees

A blob pays, at `open_blob`:

| Part | Amount | Refund |
|---|---|---|
| Storage escrow `P` (AIP-3, Section 8) | per-byte storage fee × padded size | streamed to farmers; remainder refunded at hard expiry; refunded in full if `Dropped` by timeout; forfeited if `Dropped` by a proof of inconsistency or `Demoted` |
| Replication charge `μ · E` (AIP-3, Section 8) | target replication × encoding cost × records × `μ` | never; funds the replotting pool |
| Block space | ordinary transaction fees for the segment roots and digests (64 bytes per segment) | never |
| Stage 1 only: Data Domain lease | at the operators' prices until `Recoverable` | per AIP-4 |

### 8. Parameters

| Parameter | Proposed | Note |
|---|---|---|
| `B_max` (segments per blob) | 4,096 (about 496 GiB) | larger objects use several blobs |
| `T_open` | one era | |
| `T_live` | 4 eras (stage 1); set by AIP-7 for stage 2 | |
| `ρ_P`, `ε_P` | 0.5, 10^-3 | blob-wide relative replication for `Plotted` (replicated); not a recoverability gate |
| `ρ_seg`, `ε_seg` | 0.6, 10^-3 | per-segment relative replication for `Recoverable`; 0.5 is the reconstruction edge |
| `h_seg` | 4 tickets | every segment seen in plots |
| `R_min`, `R̄_P` | 2 copies per piece; `R̄_P = R_min / 2` | absolute replication floor for `Plotted` |
| `E_P` | 200 tickets per segment | 99th percentile of the tickets that cover 128 distinct positions (mean 177); sets the ticket range `r_t` each era |
| `T_blk` | 32 tickets per block | stage E1 budget, about 1,150 segments (0.14 TiB) a day of writes |
| `W_t` | 4 eras | inclusion window of a ticket; also how far back a late-plotted sector can collect tickets, so keep it short |
| Segment-count cap of the histogram | 256 | above the 177–225 tickets an honest segment has when its blob passes (5.7) |
| `p_t` | governance-set, from the replotting pool | reward per included ticket, with a share to the block author |
| `ρ_D`, `ε_D` | 0.25, 10^-6 | blob-wide demotion, only on strong evidence; consensus solutions only |
| `ρ_D,seg` | 0.6 (at `ε_D`) | per-segment demotion; catches partial withholding that makes a segment unrecoverable |
| `T_min` | 2 eras after `Live` | then tested every era; evidence comes only from slots filled since `v_b` |
| `T_fetch` | 10 minutes | |
| `β` (share of measured data-slot plotting at the target) | 0.5 | target `Q/2` is half of the writes the measured plotting's data slots could replicate; at today's rate `Q` ≈ 0.06–0.13 TiB a day, close to the earlier fixed proposal of 0.1 |
| `K_R` (plotting-rate window) | 48 eras (about a week) | long enough for several segments to be archived, so `history_size` advances within it |
| `Q` step limit | ±12.5% per era | about ×2.3 a day |
| `Q_min` | 0.05 TiB of source data per day, as a per-era share | governance parameter; the only fixed part of the quota |
| `ρ` for `e(ρ)` | 25 | the replication target of AIP-3 |
| `B_test` | 1,024 blobs per block | promotions, demotions and deadlines processed per block from the era boundary |
| `b_fp` (fraud-proof reward) | 10% of the forfeited storage escrow | paid to the first valid `prove_inconsistent` per segment |
| `t` (random combinations for consistency) | 2 | one is not enough when the writer may withhold records after seeing them ([`hybrid_security.md`](./pq-analysis/hash_da/hybrid_security.md)) |

## Rationale

- **Commitments on chain, bytes off chain.** The archiver needs only commitments to build segment headers, and pieces verify against them. Keeping bytes out of blocks is what lets ingestion scale beyond one node's bandwidth.
- **Segment roots on chain, record roots in the manifest.** Putting every record's commitment in blocks made block history grow with writes. One root per segment preserves what verification needs, because the manifest's list is checked against it.
- **Hash commitments, not KZG.** KZG commitments rest on BLS12-381 pairings and a trusted setup, which a quantum computer breaks (AIP-8). They also cost the writer 0.57 core-hours of FK20 proofs per segment in stage 2. Hash commitments cost about 12 core-seconds per segment.
- **Consistency checked by holders, not proven up front.** A Merkle root cannot show that parity records extend the source records. Proving it up front would take a STARK, about as costly as FK20 ([`pq-analysis/hash_da`](./pq-analysis/hash_da/README.md), Section 8). Holders already have the records, so they check them with two random combinations, at 47 ms a record, and fraud proofs carry the result to everyone else. This is the model of Celestia's L1, which commits with Merkle roots and removes bad encodings by fraud proofs. The cost is a network assumption: fraud proofs must arrive while the blob is `Pending`.
- **Storage tickets for `Plotted` and `Recoverable`.** Consensus solutions are a fixed number a day, so evidence per segment from them shrinks as the live set grows. Tickets reuse the consensus audit at a range set each era, so each segment gets the same evidence whatever the network's size, and the total stays proportional to the write rate. They only promote, never demote, because missing tickets prove nothing.
- **Detection and recoverability are different jobs.** Sampling cheaply detects withholding that would make a segment unrecoverable. It cannot ensure that plotters get whole pieces. Solutions and tickets can, because only a farmer that holds the encoded piece can produce them. Splitting `Live` from `Plotted` and `Recoverable` gives each job to the mechanism that can do it. Value-bearing data keeps custody until `Recoverable`, which tickets bring down to the time the network takes to replicate it.
- **Indistinguishable sampling was considered and set aside.** Samples (568 bytes in AIP-7) and plotting fetches (1 MiB pieces) differ in size and pattern. Hiding the difference needs either sampling whole pieces (about a quarter of all data, per node) or fetching pieces cell by cell through relays (4.25 times the plotting traffic), on top of an anonymity network. Demotion with fee forfeiture achieves the same deterrence without it.
- **Staged availability.** Stage 1 depends on stake, against the series principle ([overview](./aip-series-overview.md), Section 3). But the Data Domain is needed anyway, and stage 1 lets AIP-3 ship before a sampling network exists. The verifier is replaceable without changing the segment format, so AIP-7 can follow independently.
- **Empty slots, not substitutes.** Allowing a farmer to replace an unavailable piece with another of its choosing would let farmers steer replication. An empty slot costs the farmer a little and the network nothing.
- **Storage tickets rather than a sampled-position audit.** An alternative audit was simulated ([`aip-6-analysis/recoverability_audit`](./aip-6-analysis/recoverability_audit/)).
  - **How it works.** The beacon picks 64 piece positions per segment each era. Sectors holding them submit audit proofs, and a segment passes when 56 of the 64 positions reach a copy threshold tied to expected replication.
  - **It reaches the same conclusion as tickets.** The wait for `Recoverable` becomes the time to replicate (0.4–7.9 days where consensus hits needed 29 days to over a year), with no false passes. Faking it costs about as much as storing the copies.
  - **But it needs 0.8–3.4 MiB of proofs per segment, against about 48 KB of tickets**, so tickets are specified.
  - **Its one lesson carries over.** The copy threshold that makes faking expensive (`R_min` here) protects against the writer, so the relying application, not the writer, should be able to require more.
- **Demote on evidence.** The Durable gate analysis treats `Plotted` as statistical. AIP-6 keeps it that way and makes demotion conservative, so that honest small blobs are never penalised for the network's size.
- **A quota tied to measured plotting.** In PoAS, writing costs encodings. The quota keeps admitted writes within what farmers can replicate, and `μ` prices contention. The rate is measured rather than set, because it has ranged from about 10^4 to about 1.8 × 10^7 sectors a day on mainnet; a governance value would lag either way. The measurement uses only data that solutions already carry, so it needs no reporting by farmers. As demand returns, `μ · E` pays for plotting, measured plotting rises, and `Q` rises with it.

## Backward compatibility

- **Hard fork.** It adds new extrinsics, new archiver behaviour for data segments, and new farmer behaviour (timeouts, empty slots).
- **History segments, their pieces, and existing sectors are unchanged.**
- **Ships with or after AIP-3.** Stage 1 additionally needs AIP-4's consensus-bound attestation.

## Security considerations

- **Withholding before `Live`.**
  - In stage 1, the attesting operators are slashable.
  - In stage 2 (AIP-7), an unrecoverable segment, with at least a quarter of its cells withheld, passes a node's sampling with probability at most `4.3 × 10^-10`, and an honest node does not follow a chain that marks it `Live`.
- **Inconsistent segments.** A writer could commit to records that are not one consistent encoding. With two random combinations, all records that pass the check belong to one encoding, whatever the writer withholds (5.1a). Holders check at intake, and a failing record is a fraud proof that removes the blob and forfeits its escrow. The added assumptions:
  - fraud proofs reach nodes before a block marking the blob `Live` reaches archiving depth: at least `D_s` + `K` blocks against seconds of gossip (AIP-7, Section 4);
  - the hash (BLAKE3) is collision-resistant, and Fiat–Shamir is modelled as a random oracle.

  An inconsistent record that only the adversary holds is equivalent to a withheld one ([`hybrid_security.md`](./pq-analysis/hash_da/hybrid_security.md), Sections 7–8). The security argument has not been externally reviewed.
- **Answering samplers while withholding from plotters.** Plotters time out and leave slots empty, so the blob's hits fall below expectation. It is demoted, and the withholder loses its storage escrow. Capacity lost meanwhile is bounded by the per-era quota and the hard-expiry rate limit.
- **Partial withholding of a segment.** A segment withheld just enough to be unrecoverable barely moves the blob-wide statistics, so it can become `Plotted`. The per-segment bound keeps it from becoming `Recoverable`, and the per-segment demotion threshold `ρ_D,seg` eventually demotes it. Applications that wait for `Recoverable`, keeping custody until then, are unaffected ([`aip-6-analysis/plotted_stats`](./aip-6-analysis/plotted_stats/)).
- **Griefing honest writers.** Demotion needs strong statistical evidence (`ε_D` = 10^-6) of under-replication. Farmers cannot cause it cheaply: they would have to refuse to plot a blob's pieces, and then lose those slots' rewards.
- **Storage tickets.** A ticket needs a stored encoding of the piece at an unpredictable slot, as a solution does, so tickets cannot be produced without storing replicas short of re-encoding whole sectors at every slot. A writer can grind sector identities so that its own sectors hold its blob's pieces, but then it stores real encoded copies, and the floor `R̄_P` makes it store as many as `Plotted` claims. Withholding or omitting tickets only delays `Plotted` and `Recoverable`; demotion does not use them (5.5).
- **Selective plotting by farmers.** Data slots are assigned by hash, and the only choice a farmer has is to leave a slot empty, which loses rewards.
- **Spam.** Every blob pays the storage escrow up front, plus `μ · E` and block space. The quota bounds admitted volume per era.
- **Manipulating the measured rate.**
  - *Raising `Q`* requires plotting sectors at a recent `history_size` and winning with them, which is real plotting work. A writer that plots in order to lower `μ` pays for the plotting, and raises `Q` by at most 12.5% per era. If it then discards those sectors, its blobs replicate more slowly, and AIP-6's `Plotted` and demotion apply as for any under-replicated blob. The capacity bound holds regardless.
  - *Lowering `Q`* requires farmers not to plot, which forgoes the rewards of new sectors; `Q_min` bounds the effect.
  - *Statistical noise.* At today's rate `R̂` rests on about 330 new block solutions per window, plus votes, so its standard error is about 5% (Section 6).
- **Sampler privacy (AIP-7).** Without anonymity, an adversary can serve only the nodes it knows to be samplers. That convinces those nodes but not plotters, and the blob is then demoted. Anonymous sampling would strengthen stage 2 but is not required.
- **DSN load.** Publication puts each piece into piece caches. Cache capacity for `Pending` and `Live` pieces must be sized from `Q`.

## Costs

| Item | Cost |
|---|---|
| Block space | 64 bytes per 124 MiB segment (0.00005%); about 0.07 GiB a day at 130 TiB a day of writes |
| Consistency check (5.1a) | per record holder, about 47 ms per record; manifest 16 KiB per segment |
| Fraud proof (rare) | about 1 MiB extrinsic (a record's source half); the record check in the runtime (45 ms natively; Wasm weight not measured) |
| Storage tickets | about 2 `E_P` = 400 tickets of about 500 bytes per segment written, verified like votes (1.3 ms each in wasm, PoC-2); proving about 3 s per ticket on one Apple M4 (PoC-2); stage E1: at most `T_blk` per block, about 0.22 GiB a day of block history at `T_blk` = 32; stage E2: per node about 16 GiB a day and 4–29 core-hours at 10 TiB a day of writes |
| Archiver | none for data segments: their headers come from `add_segments` |
| Writer | erasure coding, record roots, the segment root and `y_1, y_2`: about 12 core-seconds per segment, measured; DSN upload of 2 × its data, plus the 16 KiB manifest |
| Sampling (stage 2, AIP-7) | about 86.7 KiB per segment per sampling node: about 0.7 GiB per TiB of source data |
| Data Domain (stage 1) | `r` replicas until `Recoverable`, at operators' prices; value-bearing blobs in stage 2 keep custody until `Recoverable` by choice |
| Farmers | fetching and encoding pieces for data slots (AIP-3 record replacement); bounded fetch time |
| Runtime state | per blob: status, totals, histograms of segment counts, quota accounting; per segment, only until `Recoverable`: ticket and hit counters; per entry version: a priority queue of demotion thresholds; per era: counts of all and of fresh-sector solutions over the last `K_R` eras, and `Q_e` |
| Runtime work | `O(1)` per ticket and per hit, `O(log)` to re-key a blob, and at each era boundary one test per blob with new tickets and one per crossed threshold, at up to `B_test` per block; nothing proportional to the number of `Live` blobs |

## Reference implementation (plan)

1. **`pallet-subspace` (or a new `pallet-blobs`):**
   - `open_blob`, `add_segments`, `close_blob`, and `prove_inconsistent`;
   - blob status and per-segment hit and ticket counters;
   - storage tickets (stage E1), the per-era ticket range, and the Fenwick tree of expected tickets per version;
   - the Plotted, Recoverable, and demotion tests;
   - the plotting-rate estimator, the quota `Q_e`, and `μ`;
   - the stage 1 attestation handler, and a verifier interface for AIP-7.
2. **`subspace-archiving`:** data segment headers from writer-supplied segment roots; the record check (5.1a) shared by attesters, custodians, reconstructors and the fraud-proof verifier. A benchmark of the record check, the samples and the fraud proof is in `crates/pq-das-bench` (`das-hybrid-bench`).
3. **Node:** DSN publication and caching of data pieces.
4. **Farmer:** fetch timeouts, empty slots, refills, and ticket proving for data slots of candidate segments.
5. **Writer tooling:** erasure coding, record and segment roots, `y_1, y_2`, publication of pieces and manifests, and Data Domain object creation for stage 1.
6. **Rollout:** stage 1 on a testnet with synthetic writers, including withholding writers; then an audit; then mainnet. Stage 2 follows with AIP-7.

## Open questions

1. **Sampling network.** Moved to AIP-7.
2. **Plotted, Recoverable, and demotion statistics.** Simulated with consensus hits ([`aip-6-analysis/plotted_stats`](./aip-6-analysis/plotted_stats/)); the parameters above follow from it. Storage tickets (5.4) are the faster recoverability audit it called for. PoC-2 ran tickets end to end on a development chain (one farmer, one segment): `Plotted` and `Recoverable` were reached, after far more tickets than `E_P` because of the two issues now fixed above (a partial `R̂` window, and `R̄_b` counted from `Live`) and because one farmer proved fewer tickets than existed. Open: the same simulation with tickets, `R_min` and `E_P`; farmer churn; and correlation between pieces held by the same farmer.
3. **Partial-segment withholding.** Handled by the per-segment `Recoverable` bound and demotion threshold (5.4, 5.5). Open: whether a cell-level sampling target per segment should also gate `Live` for value-bearing blobs.
4. **`β`, `K_R` and `μ`.** `Q` now follows the measured plotting rate (Section 6). The estimator was checked on one block in 250 of the 2024–2026 history (Section 6). An exact check needs a chain where plotting is known (PoC-2). Also open: whether `β` should rise when new sectors are plotted and dead slots are refilled quickly; and how record replacement under AIP-3 should be counted.
5. **Retrieval.** Addressed in research proposal Section 7.5: consensus cannot reward serving, so readers pay per piece off chain; the recovery bounty guarantees reads of PoAS data; caches stay at 1%, and cold reads from plots cost about 300 CPU core-hours per TiB. Open: the off-chain service protocol.
6. **Bundling.** An aggregator protocol for small writers that share a predicate instance.
7. **Stage E2 of storage tickets.** Off-chain tickets with pending validity are outlined in 5.4.4. Open: the report format and deduplication across blocks, and, above about 10 TiB a day of writes, sampled verification with fraud proofs or an aggregated proof of many tickets.
8. **Ticket reward `p_t`.** It must cover proving and inclusion. Whether the replotting pool should pay by tickets rather than by consensus solutions (AIP-3 Open question 3).
9. **Prover capacity.** The ticket range is set from network-wide rates, but each farm must prove its own tickets, at about 3 s each with two threads of an Apple M4 (PoC-2). With a small live set and many candidate segments, a large farm's expected tickets per block can exceed what it can prove in a block. Open: a cap on `λ_e` per sector from a prover budget, and how the replication estimates should account for it.
10. **Distinct positions.** **Decided:** `Recoverable` needs 128 observed distinct positions per segment (5.4.3), a hard count, since farmers choose which tickets to submit; `E_P` = 200 and `T_blk` = 32 follow from it. Open: whether the 4-fold ticket volume per segment is acceptable for stage E2, or whether positions should be attested more cheaply (for example, one ticket per position per era).

## References

- Research proposal Section 7.2 (blob availability) and Section 7.4 (measured constraints on writing and deletion); Durable gate analysis Sections 3 (Available) and 6 (Plotted).
- AIP-3 (retention predicates), AIP-4 (Data Domain), drafts.
- `autonomys/subspace` `main`: `subspace-archiving` (`erasure_coding.extend`, `extend_commitments`), piece verification, read on 2026-12-05.
- Ethereum, [EIP-4844](https://eips.ethereum.org/EIPS/eip-4844) (blob transactions and their fee market) and Danksharding data availability sampling.
- EIP-1559, base fee adjustment.

---

## 中文摘要

**AIP-6：数据段的 blob 写入与数据可用性（草案）**

- **定位**：AIP-3 定义了数据段，但没有规定数据怎么写进来、网络怎么确认它可用。AIP-6 补上这两件事。依赖 AIP-3；一期还依赖 AIP-4；二期见 AIP-7。不依赖 AIP-2 和 AIP-5。
- **写入**：
  - blob 是一段带保留谓词的字节，按 `RawRecord` 规则每 31 字节装入一个规范 BLS12-381 `Fr` 标量 chunk（切成 1,015,808 字节的源记录），每 128 条组成一个数据段，一个 blob 占用整数个数据段；
  - 区块里每个数据段只放 64 字节：AIP-8 的 BLAKE3 段根，加两个随机组合向量的摘要。字节、记录根和组合向量都不进区块，而是放在 DSN 的段清单里（每段 16 KiB）。早先每段 6 KB 的记录承诺进区块，在每天 130 TiB 的写入量下会额外增加今天区块历史增量的 12.7 倍、使扇区提前过期；改后约为七分之一。所有承诺都只依赖哈希，不再用椭圆曲线；
  - 各节点按独立的 `data_index` 从这些交易推导出段头，段头不再重复写进区块；
  - 记录根不会丢：可以从记录重新算出；段可恢复时，缺失的记录能解码后重算；段不可恢复时，数据本身已经丢失。区块历史本来就是这样（链上只存段头）；
  - 段根由写入者计算，所以要检查各条记录构成一个一致的二维编码。持有记录的一方（一期背书副本、二期保管者和重建者）在接收时逐条检查：Merkle 路径、行编码、两个随机组合（每条约 47 ms）。两个独立组合保证：无论写入者扣留哪些记录，所有通过检查的记录都属于同一份编码（安全论证尚未外部审阅）。检查失败的记录本身就是约 1 MiB 的欺诈证明，在网络上广播，也可以上链：Pending 的 blob 变为 Dropped，Live 的 blob 被降级，押金没收（首个有效证明者得 10%），一期同时罚没背书副本的 `b_avail`；新增的假设是欺诈证明须在待定期内送达；
  - 写入者自己做纠删编码，把 256 个 piece 发布到高位命名空间（`bit 63 = 1`）的 DSN 索引下，不再计算 FK20 证明集（每段约 12 核秒，原来二期要 0.57 核时）；
  - 小数据应当打包成同一谓词的 bundle，或者放进区块历史或 Data Domain。
- **可用性**（检测扣留与证明可恢复分开）：
  - `Pending → Live` 负责检测扣留，验证方式可以替换：一期由 Data Domain 运营者证明（参与背书的每个副本按段冻结固定可用性质押 `b_avail` 直至 `Recoverable`）；二期是在原生二维编码上抽样，已单独写成 AIP-7；
  - **存储票据**：共识解每天固定约 15.7 万个（数据槽约 7.2 万），活数据段越多，每段分到的证据越少，到 100 倍规模时一个段从变成 Live 到每片 2 份副本只能见到约 0.04 次命中。因此增加“存储票据”：与共识相同的审计，但使用更宽、每个 era 重新设定的范围，只对尚未 Recoverable 的 blob 计数，不计分叉权重、不拿出块奖励。范围按实测绘图速率和活数据段数设定，使每段在副本达到 `R_min = 2` 时恰好攒够约 200 张票据（逐段检验本身只需约 40 张，但 Recoverable 还要求每段至少 128 个不同位置，随机覆盖平均需 177 张，取 99% 分位 200；不能改用对位置数的置信界，因为 farmer 可以只提交落在新位置上的票据），所以每段证据量与网络规模无关，等待 Recoverable 的时间变成“网络复制这段数据所需的时间”（按近期速率，N = 1 万时约 1 天，N = 54.1 万时约 55 天），保管期随之缩短；全网票据量只与写入速率成正比（每写入一段约 400 张）。Plotted 另加按票据估计的平均副本数下界 ≥ `R_min/2`，防止写入者靠少量自绘扇区达标；这个下界的期望从 blob 所在版本生效时开始累计，而不是从 Live 开始。票据只能用有区块的 slot（运行时无法重算旧 slot 的 PoT，只记录每个区块的 PoT 输出），用单独的签名上下文；票据的扇区 history_size 和版本不能新于该 slot 记录的值，但事后按旧 history_size 绘制的扇区仍能补交 `W_t` 内的票据，所以 `W_t` 要短。绘图速率 R̂ 的窗口满 `K_R` 个 era 之前不用（新链上偏大约 1/链龄倍），期间 r_t 取下限。farmer 证明一张票据约 3 秒（PoC-2，M4），证明不过来的票据被读成复制度偏低（方向安全）。一期票据直接进区块，在交易池中排在所有签名交易之后（每块最多 32 张，约每天 0.22 GiB，支撑每天约 1,150 段、0.14 TiB 写入，期间配额以此为上限）；二期票据走 gossip 和 DSN，区块只放计数和根，节点按 AIP-7 的“有效性待定”自行校验，每天 10 TiB 时每个节点约每天 16 GiB、4–29 核时，更高速率需要抽样校验或聚合证明。票据由复制费池付奖励；票据只能促成 Plotted 和 Recoverable，不能导致降级（缺票据不能证明什么，且降级没收的押金进奖励池，出块者会有漏收票据的动机），降级仍只看共识解；
  - `Live → Plotted` 负责证明已复制（整块）：在 `no_std` 运行时中用确定性整数置信界统计各 blob 的 piece 被 solution 命中的次数。数据槽不再强制刷新，新 blob 只能通过新扇区和重填的槽进入 plot，所以只拿“blob 变成 Live 之后填充的数据槽”产生的 solution 作证据，按每个 solution 的版本算出期望命中数（现在 solution 之外还计入存储票据），与实际命中数之比为相对复制度，与 farmer 重绘的快慢无关；整个 blob 的相对复制度置信下界达标、并且每个段都被命中过，才算 Plotted，但这只说明“已复制”；
  - `Plotted → Recoverable` 才证明可恢复：每一段都要用自己的命中数证明相对复制度的置信下界不低于 0.6（一段至少要有一半 piece 才能重建）。模拟显示，只用整块规则时，含一段被扣留 129/256 个 piece（已无法恢复）的 8 段或 64 段 blob 会 100% 被判为 Plotted；加上逐段条件后不会。只靠共识命中时每段约需 40 次期望命中，活数据集合很大时可能要几个月以上（存储票据解决了这一点）；**承担价值的数据要等到 Recoverable，在此之前由 Data Domain 副本或写入者自己保管**；
  - 降级只看证据：只有在置信上界显示复制度明显不足（ε = 10^-6）时才降级，整块阈值 0.25，逐段阈值 0.6（能发现让某段无法恢复的部分扣留）；模拟中诚实的 blob 从未被误降级；被降级的 blob 移出活数据集合，存储押金被没收（一期同步罚没背书副本的 `b_avail`）；
  - 绘图者取不到 piece 时，等待不超过 10 分钟；超时则跳过编码、写入全零占位 chunk 并在 `RecordMetadata` 标记哨兵版本 `v = EMPTY`（保持 `SectorContentsMap` 桶偏移布局不变），该槽位在 farmer 重填之前无法中奖，也不允许拿别的数据替代，以免 farmer 挑选复制哪些数据。
- **配额与拥堵价格**：
  - 写入要靠重绘，复制度 25 时 1 TiB 约需 5,400 万次编码；
  - 全网绘图速率变化超过三个数量级：2024-11 到 2025-02 空间从零涨到 562.5 PiB，最快 30 天每天新增约 1,400 万个扇区（按复制 25 份约够每天 255 TiB 源数据，φ = 0.5 时其中一半落在数据槽）；2026-12 空间只剩 5–7 PiB，每天约 6,000–14,000 个扇区（0.11–0.26 TiB）。固定配额在哪个水平都会出错；
  - 因此配额 Q 按链上实测的绘图速率自动计算：每个 solution 都带有其扇区绘制时的 history_size，统计最近约一周内 history_size 不小于窗口起点历史大小的 solution 个数，按每个 solution 距该段归档的时间加权（直接用占比乘扇区数会因时间平均少算一半，还会漏掉下一段归档前绘制的扇区），得到绘图速率，再按数据槽份额换算成可复制的写入量 Ŵ。用主网每 250 个区块抽一个的历史数据检验过：上线时约每天 1,000–1,800 万个扇区，2026 年底约 5,000–12,000 个，与独立测量一致；
  - Q = 2β·Ŵ（Ŵ 只计数据槽，即乘以 1 − φ；β = 0.5，目标用量 Q/2），每个 era 最多变化 ±12.5%（约每天 2.3 倍），下限 Q_min（每天 0.05 TiB）；按现在的速率 Q 约为每天 0.06–0.13 TiB，按 2024 年底（上线后最快 30 天）的速率约为每天 130 TiB；
  - 复制费 E 再乘以按 EIP-1559 方式调整的系数 μ；无论 Q 和 μ 是多少，超出 AIP-3 剩余容量的写入都会被拒绝（现在约 64 TiB，按峰值空间约 5.5 PiB）；
  - 抬高实测速率需要真的绘图，压低速率需要放弃新扇区的奖励，所以都难以操纵。
- **费用**：存储押金 P（Dropped 时全额退还，但因段不一致被丢弃时没收；Demoted 时没收）、复制费 μ·E、段根和摘要占用的区块空间，一期另加 Data Domain 租约；读取由读者在链下按 piece 付费。
- **运行时工作（第 5.7 节）**：按段计数只保留到 Recoverable；同一 blob 的各段期望相同、置信界随计数单调，所以“每段都通过”只需看票最少的段（段计数直方图上限取 256，高于诚实的段在 blob 通过时的 177–225 张），“有段不通过”只需看命中最少的段；没有新票就不可能升级，所以每个 era 只测收到新票的 blob；降级改为按入集版本分组的阈值优先队列，命中时 `O(log)` 更新，era 边界弹出越过阈值的 blob；结果与逐个扫描完全相同，处理按 `B_test` 分摊到 era 开头的若干块。
- **待定**：比 solution 命中更快的可恢复性审计（缩短保管时间）；farmer 流失和同一 farmer 持有多个 piece 的相关性；β、K_R 和 μ 的校准（估计量已用主网历史 solution 抽样检验，精确检验留给 PoC-2）；链下读取服务协议；小数据打包。
