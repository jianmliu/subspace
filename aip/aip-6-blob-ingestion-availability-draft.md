# AIP-6: Blob Ingestion and Data Availability for Data Segments

| | |
|---|---|
| **AIP** | 6 (draft number) |
| **Title** | Blob ingestion and data availability for data segments |
| **Author** | Jianming Liu |
| **Status** | Draft |
| **Category** | Consensus, storage |
| **Requires** | AIP-3 (retention predicates and data segments). Stage 1 also requires AIP-4 (Data Domain). Stage 2 is AIP-7 (data availability sampling). Independent of AIP-1, AIP-2 and AIP-5 |
| **Created** | 2026-12-05 |
| **Research and data** | WE storage chain research proposal, Section 7.2; Durable gate analysis, Sections 3, 6; `analysis/blob_da/`, `analysis/plot_throughput/`, `analysis/poas_deletion/`; [`aip-6-analysis/space_history`](./aip-6-analysis/space_history/) (public) |

## Abstract

AIP-3 adds data segments to Autonomys but leaves open how their bytes enter the network and how the network learns that they are available. AIP-6 specifies both.

**Writing.** A writer submits a **blob**: a byte string with a retention predicate. Blocks carry only one 48-byte segment commitment per data segment. The bytes and the record commitments never enter blocks. Every node derives the data segment headers from these extrinsics. The writer publishes the segments' pieces, each holding its record commitment, and a commitment manifest to the DSN. Before a blob goes `Live`, the availability verifier checks that each segment commitment is a consistent erasure code, and a fraud proof removes any blob shown to be inconsistent later.

**Availability.** A data segment moves `Pending → Live → Plotted → Recoverable`, and the roles are split:
- **`Pending → Live` detects withholding.** It is decided by a replaceable verifier: attestation by Data Domain operators in stage 1, and data availability sampling on the segment's native two-dimensional code in stage 2, which is specified separately in AIP-7.
- **`Live → Plotted` shows replication.** It is decided by solutions on the blob's pieces as a whole, which only farmers who obtained the pieces can produce.
- **`Plotted → Recoverable` proves recoverability, segment by segment.** Every segment must show enough hits that at least half of its pieces are held, the minimum for reconstruction. Value-bearing data waits for `Recoverable`, and until then it stays in the custody of Data Domain replicas or of the writer.
- **Demotion.** A blob that is clearly under-replicated at its deadline leaves the live set, and its writer forfeits the storage escrow.

Plotters never wait for unavailable pieces: a data slot whose piece cannot be fetched stays empty until the farmer refills it. A per-era blob quota, computed from the plotting rate measured on chain, and a congestion price keep writes within what the network actually plots.

## Motivation

- **AIP-3 needs a data path.** Data segments, predicates, and the live set exist only once bytes can be written and confirmed.
- **The goal is capacity.** Ingestion must not be limited by what one node can download. Full download by every node would allow 101–1,006 GiB a day at 10–100 Mbit/s; one TiB would take 1–10 days of a node's full bandwidth (`analysis/blob_da/`).
- **A withheld segment harms the network, not just the writer.** Plotting waits forever for a missing piece today (Durable gate analysis, Section 3.1). A segment marked `Live` while its data is withheld would stall plotters and map data slots to nothing.
- **Sampling alone does not make data recoverable.** A segment has 16.8 million cells. Reconstruction needs a quarter of them, and 1,000 nodes × 75 samples fetch 75,000. An adversary that answers samplers but withholds whole pieces from plotters defeats sampling, unless sampling is indistinguishable from fetching, which is costly (Rationale). Recoverability must therefore be proven by plotting.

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
add_segments { blob_id, first_segment: u32, segment_commitments: [KzgCommitment] }   // up to 1,024 per call
close_blob   { blob_id }
```

- `open_blob` reserves quota (Section 6), charges the fees of Section 7, and fixes the predicate, object, and refund account. The blob is then `Open`.
- `add_segments` carries the segment commitment of each segment, 48 bytes per 124 MiB segment. The writer computes it as the archiver does for history segments: it extends the 128 source record commitments to 256 with `extend_commitments` and commits to the 256 record commitments. The runtime checks only that each value is a valid compressed G1 point. One TiB of source data needs about 406 KB of segment commitments over its 8,457 segments.
- `close_blob` checks that every segment has its commitment. After `close_blob` the blob's content is fixed. A blob not closed within `T_open` blocks is dropped, and its fees, minus the cost of the block space used, are refunded.
- **The record commitments stay out of blocks.** An earlier draft put all 128 source record commitments in blocks, 6,144 bytes per segment. Blocks are archived forever and raise `history_size`, so at a write rate of 130 TiB a day that would grow block history 12.7 times faster than today (0.5 GiB a day) and make every sector expire sooner. At 48 bytes per segment, the same rate adds about 0.05 GiB a day, a tenth of today's growth ([scale review](./scale-review-100x.md), Section 5).

### 3. Data segment headers

At the next archiving point after `close_blob`, every node derives one data segment header per segment of the blob:

- it assigns the next contiguous `data_index`;
- it forms `DataSegmentHeader { segment_index: data_index, segment_commitment, prev_segment_header_hash, retention, object, owner_refund }` in the data segment chain (AIP-3, Section 1), taking `segment_commitment` from `add_segments` and the other fields from `open_blob`;
- the segment's status is `Pending`, and its segment commitment is kept in runtime state for verifying pieces and solutions, as for history segments.

No node needs the blob's bytes or its record commitments to do this. The header is a deterministic function of extrinsics already in block history, so it is not emitted into blocks again.

### 4. Publication

- **The writer publishes the pieces.** After `close_blob`, the writer computes the 128 parity records by erasure coding across records, as the archiver does for history segments. It builds the 256 pieces of each segment (record, record commitment, record witness) and publishes them to the DSN under the data segment's piece indices in the high-bit (`bit 63 = 1`) data `PieceIndex` namespace `(1 << 63) | (data_index * 256 + position)` (AIP-3, Section 1).
- **Sample proofs (stage 2).** For a blob opened with `availability_stage = 2`, the writer also computes and publishes a proof set per record for sampling, as specified in AIP-7: FK20 multi-proofs of 16-cell groups, 192 KiB per record, kept only while the blob is `Pending`.
- **Commitment manifest.** The writer also publishes, for each segment, the 128 source record commitments (6,144 bytes) under a key derived from `data_index`. The manifest is a convenience for checkers. Its content is also in the source pieces, because every piece holds its own record commitment.
- **Checking pieces.** Any node can check a piece against the segment header, as for history pieces today: the piece's record commitment against the segment commitment by its witness, and the record against its record commitment.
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
- `Plotted`: replication shown by solutions, blob-wide (5.4). It does **not** show that every segment can be reconstructed.
- `Recoverable`: every segment shown, by its own hits, to have at least half of its pieces held (5.4). Applications that rely on the data for value, such as WE ciphertexts or AIP-5 slashing ciphertexts, MUST wait for `Recoverable`. `Plotted` and `Recoverable` are milestones of a `Live` blob: its segments keep counting for solutions as `Live` ones do (AIP-3).
- `Dropped`: not confirmed within `T_live`, or shown to be inconsistent while `Pending` (5.1a). It never entered the live set. The storage escrow is refunded, except after a proof of inconsistency, when it is forfeited; the replication charge is kept.
- `Demoted`: shown to be under-replicated at its deadline (5.5). It leaves the live set.

Status is tracked per blob. Every segment of a blob shares its status. Predicate expiry (AIP-3 `SoftExpired`, `HardExpired`) applies from `Live` onward.

#### 5.1a Consistent segment commitments

Because the writer computes the segment commitment, nodes must check that it describes a consistent two-dimensional code. A segment is **consistent** when its segment commitment is the commitment to 256 record commitments whose last 128 are `extend_commitments` of the first 128. Pieces of an inconsistent segment can each pass the piece check, but erasure recovery from them fails, which breaks AIP-7's guarantee that any 3/4 of the cells recover the segment.

- **The check.** Fetch the manifest, or collect the record commitments from the 128 source pieces. Extend them with `extend_commitments` and compute the segment commitment. Compare it with the header. This is the computation the archiver performs for every history segment.
- **Before `Live`.** The check is part of what the availability verifier confirms:
  - in stage 1, each attesting replica checks every segment before it attests (5.2);
  - in stage 2, every sampling node checks every segment before it treats the blob as available (AIP-7, Section 3).
  
  A segment whose manifest cannot be obtained, or does not match, counts as unavailable. A segment commitment that no set of record commitments opens to has no valid pieces, so it fails the same way.
- **After `Live`: fraud proof.** The extrinsic `prove_inconsistent { blob_id, segment, record_commitments: [KzgCommitment; 256] }` (12 KiB) is valid when the 256 record commitments produce the header's segment commitment and the last 128 are not `extend_commitments` of the first 128. The runtime recomputes both, which is the archiver's per-segment work, paid here only on dispute.
  - Anyone may submit it until the blob hard-expires. The record commitments can always be collected from pieces, or recomputed from the records while the segment is recoverable.
  - Effects: a `Pending` blob becomes `Dropped` and a `Live` or `Plotted` blob is `Demoted`; in both cases the storage escrow is forfeited, not refunded. In stage 1, the attesting replicas' `b_avail` is slashed as for a failed availability duty.
  - The first valid proof for a segment receives a share `b_fp` of the forfeited escrow. The share is smaller than the escrow, so a writer gains nothing by proving against its own blob.
- **Why the commitments cannot be lost.** Only the segment commitment must last, and it is in runtime state and derivable from block history. Each record commitment is held in its own pieces and verified against the segment commitment by their witnesses. While a segment is recoverable, its missing records can be decoded and their commitments recomputed. When it is not, its data is lost, and the commitments would not help. The record commitments therefore last as long as the data, under the same guarantees: replication by plotting, `Plotted`, and demotion. Block history already works this way: the chain keeps segment headers, and record commitments live in pieces.

#### 5.2 Stage 1: Data Domain attestation

- `open_blob` with `availability_stage = 1` names a Data Domain object. The writer creates it in the Data Domain as a Sealed object with the same record commitments, so no re-encoding is needed (AIP-4, Section 8).
- Each replica checks that every segment of the blob is consistent (5.1a) before it attests.
- When the object is `Live` in the Data Domain, with `r` replicas each holding it and each having passed a retrieval challenge, the Data Domain sends a consensus-bound attestation naming the blob and its segment commitments.
- The attestation is accepted once the domain's execution receipt is final on the consensus chain. The blob becomes `Live`.
- **What it rests on.** Each attesting replica reserves the per-segment availability bond `b_avail` of AIP-4 Section 8 until `Recoverable` (or `Dropped` / `Demoted`). Operators who attest to data they do not hold fail retrieval challenges and have that bond slashed under AIP-4 (or under AIP-5 for BTC stake). Withholding from the DSN while holding the data is caught by 5.4 and 5.5, which likewise slashes `b_avail`.
- **Application value caps do not apply** to the attestation, because a blob's risk before `Recoverable` is bounded per segment by `b_avail`, not by an application's value at risk. The writer pays the Data Domain lease until `Recoverable`, after which the Data Domain object MAY be released.
- **Custody until `Recoverable`, in both stages.** At large live sets, per-segment evidence takes months (5.4). Value-bearing blobs therefore keep Data Domain replicas, or the writer keeps the data, until `Recoverable`. In stage 2 this custody is the writer's choice and cost. Blobs that carry no value at risk need neither.

#### 5.3 Stage 2: sampling (AIP-7)

- Stage 2 replaces attestation with data availability sampling on the segment's native two-dimensional code. It is specified in **AIP-7**: the grid, sample format, sampling, the `mark_live` inherent, and fork choice.
- **Switching stages.** The verifier switches from stage 1 to stage 2 by a runtime upgrade. The data segment format does not change. During a transition, `availability_stage` selects the verifier per blob.

#### 5.4 Plotted

- **Counting hits.** The chain counts solutions, from blocks and votes, whose audited piece lies in a blob's segments. Solutions reveal the piece they audited, so the count is exact chain state.
- **Only slots filled after the blob became `Live` count as evidence.** Data slots count for as long as their segment counts, with no forced refresh (AIP-3, Section 5). A new blob therefore reaches plots only through newly plotted sectors and refilled dead slots, at whatever pace farmers replot. Comparing its hits with older data would mostly measure that pace. Instead, the chain uses only data-slot solutions whose version `v` is at or after the version `v_b` at which blob `b` became `Live`. Each solution carries its `v`.
- **Expected hits.** Slots map uniformly onto the live list of their version, so each such solution hits blob `b` with probability `n_b / |live_v|`, where `n_b` is the blob's number of segments. Summed over those solutions:

  ```text
  μ_hits(b) = Σ over data-slot solutions with v ≥ v_b of n_b / |live_v|
  relative replication ρ_b = observed hits / μ_hits(b)
  ```

  `ρ_b` is about 1 for an honestly available blob, however fast or slowly farmers replot. Slots left empty because pieces were withheld (Section 5.6) produce no solutions, so withholding lowers `ρ_b`.
- **How fast evidence accrues.** About 72,000 data-slot solutions a day occur at `φ` = 0.5. Only the share `f_b` of them from slots filled since `v_b` counts:

  ```text
  expected hits per day ≈ 72,000 × f_b × n_b / N
  ```

  `f_b` grows with plotting and refills, which the replication charge pays for. At the recent low (6,000–14,000 of 6.88 million sectors a day), `f_b` grows by only 0.1–0.2% a day, so evidence is slow. This is one more reason the quota follows the measured plotting rate (Section 6).

  | Live segments `N` | Per day, 64-segment blob (7.75 GiB), `f_b` = 1 | `f_b` = 0.1 | 1-segment blob, `f_b` = 1 |
  |---|---|---|---|
  | 10,000 | 461 | 46.1 | 7.2 |
  | 100,000 | 46.1 | 4.6 | 0.72 |
  | 541,000 (64 TiB, AIP-3 capacity at `φ` = 0.5) | 8.5 | 0.85 | 0.13 |

- **Plotted (replicated).** A blob is `Plotted` when both hold:
  - the lower confidence bound (`1 − ε_P`) of `ρ_b` is at least `ρ_P`, evaluated in the `no_std` runtime by an exact integer/fixed-point Poisson-binomial bound (no floating-point arithmetic);
  - every segment of the blob has at least `h_seg` hits.
- **Recoverable.** A `Plotted` blob is `Recoverable` when, for every segment `j`, the lower confidence bound (`1 − ε_seg`) of its own relative replication `ρ_j = hits_j / (μ_hits(b) / n_b)` is at least `ρ_seg`. A segment needs 128 of its 256 pieces to be reconstructed, so `ρ_j ≥ 0.5` is the recoverability edge, and `ρ_seg` = 0.6 leaves a margin.
- **Why both, measured.** A Monte Carlo over blob sizes, live-set sizes, and fill rates ([`aip-6-analysis/plotted_stats`](./aip-6-analysis/plotted_stats/)) gave the following.
  - **The blob-wide rule alone lets an unrecoverable segment through.** With one segment 129/256 withheld, blobs of 8 or 64 segments became `Plotted` in 100% of trials, after 5–46 days. Single-segment blobs did so in 1.2–1.9%, because ρ_P = 0.5 sits at the edge and the test repeats every era.
  - **The per-segment bound stops it.** With one segment withheld, no 8- or 64-segment blob became `Recoverable`, and single-segment blobs did so in at most 0.3%.
  - **But per-segment evidence is slow.** Each segment needs about 40 expected hits. For a 64-segment blob at `N` = 10,000 live segments, honest blobs became `Recoverable` after 29 days when slots were filled at 5% a day, and 160 days at the recent realized 0.15% a day, against 5 and 29 days to `Plotted`. At `N` = 541,000 (AIP-3 capacity), 8- and 64-segment blobs essentially do not become `Recoverable` within a year. That is why value-bearing data keeps custody until `Recoverable` (5.2).

#### 5.5 Deadline and demotion

- **The deadline adapts to the evidence available.** Demotion requires evidence of under-replication, not merely missing evidence of replication:
  - At `T_min` after `Live`, and at every era thereafter, the chain tests the blob.
  - If the **upper** confidence bound (`1 − ε_D`, computed by the same deterministic integer bound) of `ρ_b` is below `ρ_D`, the blob is `Demoted`.
  - If that of any one segment is below `ρ_D,seg`, the blob is `Demoted`.
  - Otherwise it stays `Live` until it is `Recoverable` or the next test.
- **Why the upper bound.** Evidence accrues slowly for small blobs, for large live sets, and while few slots have been filled since `v_b`. A 1-segment blob at 541,000 live segments sees at most 0.13 hits a day. Demoting on missing evidence would penalise honest writers of small blobs. Demoting only on positive evidence of under-replication does not.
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

  `R̂` counts whole-sector plotting only; it omits AIP-3 record replacement and sectors plotted with an older `history_size`, so it errs low. Re-plotting of expired sectors counts, and rightly: a newly plotted sector fills its data slots at the current live-set version (AIP-3, Section 5), so it replicates new data whatever the reason it was plotted.
- **Quota.** Each era admits blobs up to a quota `Q_e` of source bytes, with target `Q_e / 2`. `Q_e` is stated as a daily rate, and each era admits its share of it:

  ```text
  Q*_e = 2β × Ŵ_e                                              (target = β × Ŵ_e)
  Q_e  = max( Q_min, clamp( Q*_e, Q_{e−1} × (1 − 1/8), Q_{e−1} × (1 + 1/8) ) )
  ```

  - `β` is the share of the measured data-slot plotting that admitted writes may use at the target. At `β` = 0.5, today's rate gives `Q` ≈ 0.06–0.13 TiB a day, and the rate of early 2025 about 130 TiB a day.
  - The step limit of 12.5% per era lets `Q` grow about 2.3 times a day, so it follows a return of farmers within days, but not a burst of plotting lasting hours.
  - `Q_min` keeps a small write path open when measured plotting collapses.
- **Congestion multiplier.** The replication charge `E` of AIP-3 is multiplied by a factor `μ`. After each era, `μ` rises by up to 12.5% if more than `Q_e / 2` was admitted, falls by up to 12.5% if less, and never falls below 1, as in EIP-1559.
- **Capacity bound.** Whatever `Q_e` and `μ` are, writes beyond the free AIP-3 capacity, `(1 − φ) × space / (2ρ)` of source data minus live data, are refused. At today's space that is about 64 TiB; at the peak of 562.5 PiB it would be about 5.6 PiB.

### 7. Fees

A blob pays, at `open_blob`:

| Part | Amount | Refund |
|---|---|---|
| Storage escrow `P` (AIP-3, Section 8) | per-byte storage fee × padded size | streamed to farmers; remainder refunded at hard expiry; refunded in full if `Dropped` by timeout; forfeited if `Dropped` by a proof of inconsistency or `Demoted` |
| Replication charge `μ · E` (AIP-3, Section 8) | target replication × encoding cost × records × `μ` | never; funds the replotting pool |
| Block space | ordinary transaction fees for the segment commitments (48 bytes per segment) | never |
| Stage 1 only: Data Domain lease | at the operators' prices until `Recoverable` | per AIP-4 |

### 8. Parameters

| Parameter | Proposed | Note |
|---|---|---|
| `B_max` (segments per blob) | 4,096 (about 496 GiB) | larger objects use several blobs |
| `T_open` | one era | |
| `T_live` | 4 eras (stage 1); set by AIP-7 for stage 2 | |
| `ρ_P`, `ε_P` | 0.5, 10^-3 | blob-wide relative replication for `Plotted` (replicated); not a recoverability gate |
| `ρ_seg`, `ε_seg` | 0.6, 10^-3 | per-segment relative replication for `Recoverable`; 0.5 is the reconstruction edge |
| `h_seg` | 1 | every segment seen in a plot |
| `ρ_D`, `ε_D` | 0.25, 10^-6 | blob-wide demotion, only on strong evidence |
| `ρ_D,seg` | 0.6 (at `ε_D`) | per-segment demotion; catches partial withholding that makes a segment unrecoverable |
| `T_min` | 2 eras after `Live` | then tested every era; evidence comes only from slots filled since `v_b` |
| `T_fetch` | 10 minutes | |
| `β` (share of measured data-slot plotting at the target) | 0.5 | target `Q/2` is half of the writes the measured plotting's data slots could replicate; at today's rate `Q` ≈ 0.06–0.13 TiB a day, close to the earlier fixed proposal of 0.1 |
| `K_R` (plotting-rate window) | 48 eras (about a week) | long enough for several segments to be archived, so `history_size` advances within it |
| `Q` step limit | ±12.5% per era | about ×2.3 a day |
| `Q_min` | 0.05 TiB of source data per day, as a per-era share | governance parameter; the only fixed part of the quota |
| `ρ` for `e(ρ)` | 25 | the replication target of AIP-3 |
| `b_fp` (fraud-proof reward) | 10% of the forfeited storage escrow | paid to the first valid `prove_inconsistent` per segment |

## Rationale

- **Commitments on chain, bytes off chain.** The archiver needs only commitments to build segment headers, and pieces verify against them. Keeping bytes out of blocks is what lets ingestion scale beyond one node's bandwidth.
- **Segment commitments on chain, record commitments in pieces.** Pieces carry their record commitments, so putting all of them in blocks as well stored them twice and made block history grow with writes. Keeping one segment commitment per segment in blocks preserves what verification needs. The one thing lost is that every node used to compute the parity commitments itself; the consistency check of 5.1a and the fraud proof replace it.
- **Detection and recoverability are different jobs.** Sampling cheaply detects withholding that would make a segment unrecoverable. It cannot ensure that plotters get whole pieces. Solutions can, because only a farmer that holds the piece can win with it. Splitting `Live` from `Plotted` and `Recoverable` gives each job to the mechanism that can do it. Per-segment solution evidence is slow at scale, so value-bearing data relies on custody until `Recoverable`; a faster recoverability audit is an open question.
- **Indistinguishable sampling was considered and set aside.** Samples (664 bytes in AIP-7) and plotting fetches (1 MiB pieces) differ in size and pattern. Hiding the difference needs either sampling whole pieces (about a quarter of all data, per node) or fetching pieces cell by cell through relays (4.25 times the plotting traffic), on top of an anonymity network. Demotion with fee forfeiture achieves the same deterrence without it.
- **Staged availability.** Stage 1 depends on stake, against the principle of AIP-2 and AIP-3. But the Data Domain is needed anyway, and stage 1 lets AIP-3 ship before a sampling network exists. The verifier is replaceable without changing the segment format, so AIP-7 can follow independently.
- **Empty slots, not substitutes.** Allowing a farmer to replace an unavailable piece with another of its choosing would let farmers steer replication. An empty slot costs the farmer a little and the network nothing.
- **Demote on evidence.** The Durable gate analysis treats `Plotted` as statistical. AIP-6 keeps it that way and makes demotion conservative, so that honest small blobs are never penalised for the network's size.
- **A quota tied to measured plotting.** In PoAS, writing costs encodings. The quota keeps admitted writes within what farmers can replicate, and `μ` prices contention. The rate is measured rather than set, because it has ranged from about 10^4 to 3 × 10^7 sectors a day on mainnet; a governance value would lag either way. The measurement uses only data that solutions already carry, so it needs no reporting by farmers. As demand returns, `μ · E` pays for plotting, measured plotting rises, and `Q` rises with it.

## Backward compatibility

- **Hard fork.** It adds new extrinsics, new archiver behaviour for data segments, and new farmer behaviour (timeouts, empty slots).
- **History segments, their pieces, and existing sectors are unchanged.**
- **Ships with or after AIP-3.** Stage 1 additionally needs AIP-4's consensus-bound attestation.

## Security considerations

- **Withholding before `Live`.**
  - In stage 1, the attesting operators are slashable.
  - In stage 2 (AIP-7), an unrecoverable segment, with at least a quarter of its cells withheld, passes a node's sampling with probability at most `4.3 × 10^-10`, and an honest node does not follow a chain that marks it `Live`.
- **Inconsistent segment commitments.** A writer could commit to parity rows that are not the extension of its source rows. Each piece would still verify, but the segment could not be recovered from any 3/4 of its cells. Availability verifiers check consistency before `Live` (5.1a), and the fraud proof removes such a blob at any later point and forfeits its escrow.
- **Answering samplers while withholding from plotters.** Plotters time out and leave slots empty, so the blob's hits fall below expectation. It is demoted, and the withholder loses its storage escrow. Capacity lost meanwhile is bounded by the per-era quota and the hard-expiry rate limit.
- **Partial withholding of a segment.** A segment withheld just enough to be unrecoverable barely moves the blob-wide statistics, so it can become `Plotted`. The per-segment bound keeps it from becoming `Recoverable`, and the per-segment demotion threshold `ρ_D,seg` eventually demotes it. Applications that wait for `Recoverable`, keeping custody until then, are unaffected ([`aip-6-analysis/plotted_stats`](./aip-6-analysis/plotted_stats/)).
- **Griefing honest writers.** Demotion needs strong statistical evidence (`ε_D` = 10^-6) of under-replication. Farmers cannot cause it cheaply: they would have to refuse to plot a blob's pieces, and then lose those slots' rewards.
- **Selective plotting by farmers.** Data slots are assigned by hash, and the only choice a farmer has is to leave a slot empty, which loses rewards.
- **Spam.** Every blob pays the storage escrow up front, plus `μ · E` and block space. The quota bounds admitted volume per era.
- **Manipulating the measured rate.**
  - *Raising `Q`* requires plotting sectors at a recent `history_size` and winning with them, which is real plotting work. A writer that plots in order to lower `μ` pays for the plotting, and raises `Q` by at most 12.5% per era. If it then discards those sectors, its blobs replicate more slowly, and AIP-6's `Plotted` and demotion apply as for any under-replicated blob. The capacity bound holds regardless.
  - *Lowering `Q`* requires farmers not to plot, which forgoes the rewards of new sectors; `Q_min` bounds the effect.
  - *Statistical noise.* At today's rate about 1% of a week's 10^6 solutions come from fresh sectors, so `f` rests on about 10^4 solutions.
- **Sampler privacy (AIP-7).** Without anonymity, an adversary can serve only the nodes it knows to be samplers. That convinces those nodes but not plotters, and the blob is then demoted. Anonymous sampling would strengthen stage 2 but is not required.
- **DSN load.** Publication puts each piece into piece caches. Cache capacity for `Pending` and `Live` pieces must be sized from `Q`.

## Costs

| Item | Cost |
|---|---|
| Block space | 48 bytes of segment commitment per 124 MiB segment (0.00004%); about 0.05 GiB a day at 130 TiB a day of writes |
| Consistency check (5.1a) | per checking node, a 6 KiB manifest and the archiver's per-segment `extend_commitments` and segment commitment |
| Fraud proof (rare) | 12 KiB extrinsic; the same computation in the runtime |
| Archiver | `extend_commitments` and a segment commitment per data segment, as for history segments |
| Writer | erasure coding and piece witnesses for its segments; DSN upload of 2 × its data; in stage 2, FK20 sample proofs, 0.57 core-hours per segment (31% of the CPU cost of plotting the data at replication 25), and 19% more upload while `Pending` (AIP-7) |
| Sampling (stage 2, AIP-7) | about 48.6 KiB per segment per sampling node: about 400 MiB per TiB of source data |
| Data Domain (stage 1) | `r` replicas until `Recoverable`, at operators' prices; value-bearing blobs in stage 2 keep custody until `Recoverable` by choice |
| Farmers | fetching and encoding pieces for data slots (AIP-3 record replacement); bounded fetch time |
| Runtime state | per blob: status, hit counters per segment, quota accounting; per era: counts of all and of fresh-sector solutions over the last `K_R` eras, and `Q_e` |

## Reference implementation (plan)

1. **`pallet-subspace` (or a new `pallet-blobs`):**
   - `open_blob`, `add_segments`, `close_blob`, and `prove_inconsistent`;
   - blob status and per-segment hit counters;
   - the Plotted, Recoverable, and demotion tests, with per-segment hit counters;
   - the plotting-rate estimator, the quota `Q_e`, and `μ`;
   - the stage 1 attestation handler, and a verifier interface for AIP-7.
2. **`subspace-archiving`:** data segment headers from writer-supplied segment commitments; the consistency check shared by attesters, samplers, and the fraud-proof verifier.
3. **Node:** DSN publication and caching of data pieces.
4. **Farmer:** fetch timeouts, empty slots, refills.
5. **Writer tooling:** erasure coding, segment commitments, piece and witness generation, publication of pieces and manifests, Data Domain object creation for stage 1, and FK20 sample proofs for stage 2.
6. **Rollout:** stage 1 on a testnet with synthetic writers, including withholding writers; then an audit; then mainnet. Stage 2 follows with AIP-7.

## Open questions

1. **Sampling network.** Moved to AIP-7.
2. **Plotted, Recoverable, and demotion statistics.** Simulated ([`aip-6-analysis/plotted_stats`](./aip-6-analysis/plotted_stats/)); the parameters above follow from it. Open: farmer churn and correlation between pieces held by the same farmer, and **a faster recoverability audit** than waiting for solution hits, for example per-segment piece challenges to randomly assigned farmers, so that value-bearing data needs custody for less time.
3. **Partial-segment withholding.** Handled by the per-segment `Recoverable` bound and demotion threshold (5.4, 5.5). Open: whether a cell-level sampling target per segment should also gate `Live` for value-bearing blobs.
4. **`β`, `K_R` and `μ`.** `Q` now follows the measured plotting rate (Section 6). The estimator was checked on one block in 250 of the 2024–2026 history (Section 6). An exact check needs a chain where plotting is known (PoC-2). Also open: whether `β` should rise when data slots are refreshed quickly; and how record replacement under AIP-3 should be counted.
5. **Retrieval.** Addressed in research proposal Section 7.5: consensus cannot reward serving, so readers pay per piece off chain; the recovery bounty guarantees reads of PoAS data; caches stay at 1%, and cold reads from plots cost about 300 CPU core-hours per TiB. Open: the off-chain service protocol.
6. **Bundling.** An aggregator protocol for small writers that share a predicate instance.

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
  - 区块里每个数据段只放一个 48 字节的段承诺（写入者用 `extend_commitments` 算出），字节和记录承诺都不进区块；早先每段 6 KB 的记录承诺进区块，在每天 130 TiB 的写入量下会让区块历史增速变为今天的 12.7 倍、使扇区提前过期，改后约为十分之一；
  - 各节点按独立的 `data_index` 从这些交易推导出段头，段头不再重复写进区块；
  - 记录承诺不会丢：每个 piece 都带着自己的记录承诺和对段承诺的见证；段可恢复时，缺失记录的承诺能解码后重算；段不可恢复时，数据本身已经丢失。区块历史本来就是这样（链上只存段头）；
  - 段承诺由写入者计算，所以 Live 之前必须检查它对应一个一致的二维编码（校验行是源行的扩展）：一期由背书副本检查，二期由每个抽样节点检查，承诺清单（每段 6 KiB）取不到或对不上就算不可用；Live 之后任何人都可以提交 12 KiB 的欺诈证明，Pending 的 blob 变为 Dropped、Live 的 blob 被降级，押金没收（首个有效证明者得 10%），一期同时罚没背书副本的 `b_avail`；
  - 写入者自己做纠删编码，把 256 个 piece 发布到高位命名空间（`bit 63 = 1`）的 DSN 索引下（二期另附每条记录 192 KiB 的 16 格陪集 FK20 证明集，仅在 `Pending` 期间保留）；
  - 小数据应当打包成同一谓词的 bundle，或者放进区块历史或 Data Domain。
- **可用性**（检测扣留与证明可恢复分开）：
  - `Pending → Live` 负责检测扣留，验证方式可以替换：一期由 Data Domain 运营者证明（参与背书的每个副本按段冻结固定可用性质押 `b_avail` 直至 `Recoverable`）；二期是在原生二维编码上抽样，已单独写成 AIP-7；
  - `Live → Plotted` 负责证明可恢复：在 `no_std` 运行时中用确定性整数置信界统计各 blob 的 piece 被 solution 命中的次数。数据槽不再强制刷新，新 blob 只能通过新扇区和重填的槽进入 plot，所以只拿“blob 变成 Live 之后填充的数据槽”产生的 solution 作证据，按每个 solution 的版本算出期望命中数，与实际命中数之比为相对复制度，与 farmer 重绘的快慢无关；整个 blob 的相对复制度置信下界达标、并且每个段都被命中过，才算 Plotted，但这只说明“已复制”；
  - `Plotted → Recoverable` 才证明可恢复：每一段都要用自己的命中数证明相对复制度的置信下界不低于 0.6（一段至少要有一半 piece 才能重建）。模拟显示，只用整块规则时，含一段被扣留 129/256 个 piece（已无法恢复）的 8 段或 64 段 blob 会 100% 被判为 Plotted；加上逐段条件后不会。代价是每段约需 40 次期望命中，活数据集合很大时可能要几个月以上，所以**承担价值的数据要等到 Recoverable，在此之前由 Data Domain 副本或写入者自己保管**；
  - 降级只看证据：只有在置信上界显示复制度明显不足（ε = 10^-6）时才降级，整块阈值 0.25，逐段阈值 0.6（能发现让某段无法恢复的部分扣留）；模拟中诚实的 blob 从未被误降级；被降级的 blob 移出活数据集合，存储押金被没收（一期同步罚没背书副本的 `b_avail`）；
  - 绘图者取不到 piece 时，等待不超过 10 分钟；超时则跳过编码、写入全零占位 chunk 并在 `RecordMetadata` 标记哨兵版本 `v = EMPTY`（保持 `SectorContentsMap` 桶偏移布局不变），该槽位在 farmer 重填之前无法中奖，也不允许拿别的数据替代，以免 farmer 挑选复制哪些数据。
- **配额与拥堵价格**：
  - 写入要靠重绘，复制度 25 时 1 TiB 约需 5,400 万次编码；
  - 全网绘图速率变化超过三个数量级：2024-11 到 2025-02 空间从零涨到 562.5 PiB，最快 30 天每天新增约 1,400 万个扇区（按复制 25 份约够每天 255 TiB 源数据，φ = 0.5 时其中一半落在数据槽）；2026-12 空间只剩 5–7 PiB，每天约 6,000–14,000 个扇区（0.11–0.26 TiB）。固定配额在哪个水平都会出错；
  - 因此配额 Q 按链上实测的绘图速率自动计算：每个 solution 都带有其扇区绘制时的 history_size，统计最近约一周内 history_size 不小于窗口起点历史大小的 solution 个数，按每个 solution 距该段归档的时间加权（直接用占比乘扇区数会因时间平均少算一半，还会漏掉下一段归档前绘制的扇区），得到绘图速率，再按数据槽份额换算成可复制的写入量 Ŵ。用主网每 250 个区块抽一个的历史数据检验过：上线时约每天 1,000–1,800 万个扇区，2026 年底约 5,000–12,000 个，与独立测量一致；
  - Q = 2β·Ŵ（Ŵ 只计数据槽，即乘以 1 − φ；β = 0.5，目标用量 Q/2），每个 era 最多变化 ±12.5%（约每天 2.3 倍），下限 Q_min（每天 0.05 TiB）；按现在的速率 Q 约为每天 0.06–0.13 TiB，按 2025 年初的速率约为每天 130 TiB；
  - 复制费 E 再乘以按 EIP-1559 方式调整的系数 μ；无论 Q 和 μ 是多少，超出 AIP-3 剩余容量的写入都会被拒绝（现在约 64 TiB，按峰值空间约 5.6 PiB）；
  - 抬高实测速率需要真的绘图，压低速率需要放弃新扇区的奖励，所以都难以操纵。
- **费用**：存储押金 P（Dropped 时全额退还，但因段承诺不一致被丢弃时没收；Demoted 时没收）、复制费 μ·E、段承诺占用的区块空间，一期另加 Data Domain 租约；读取由读者在链下按 piece 付费。
- **待定**：比 solution 命中更快的可恢复性审计（缩短保管时间）；farmer 流失和同一 farmer 持有多个 piece 的相关性；β、K_R 和 μ 的校准（估计量已用主网历史 solution 抽样检验，精确检验留给 PoC-2）；链下读取服务协议；小数据打包。
