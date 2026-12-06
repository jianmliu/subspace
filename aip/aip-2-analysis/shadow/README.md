# AIP-2 shadow mode (PoC-3, first step)

AIP-2 replaces proof of time with drand quicknet challenges, Bitcoin anchors, and Bitcoin timestamps. Before any node change, this directory checks those inputs against **real data**: live drand relays, 60 days of real Bitcoin headers, and two years of Autonomys mainnet slots. Nothing here touches node code.

## Contents

| Script | What it checks | Data |
|---|---|---|
| `drand_live.py`, `drand_live_report.py` | drand availability, relay latency, relay agreement, and the margin AIP-2's slot mapping leaves before a slot needs its round | 4 relays polled every 0.25 s for 60 minutes (`data/drand_live.jsonl`) |
| `btc_headers.py`, `anchor_replay.py` | the anchor rule `anchor(r) = lowest h with MTP(h) > T(r) − Δ`, replayed for every drand round: anchor depth, colluding lookahead, rounds that would wait | 8,745 real Bitcoin headers, heights 970,171–978,915, 60.2 days (`data/btc_headers_60d.json`, from mempool.space) |
| `timestamp_timeliness.py` | whether each era's Bitcoin timestamp can be included in time: Bitcoin blocks that arrive after posting and still satisfy `MTP ≤ T + S` | same headers |
| `btc_reorg_rates.md` | how often Bitcoin reorganizes by depth, to set `k`: stale-block rates since 2012, documented depth-2 reorganizations, deep forks with special causes, and the probability that an anchor used at `k` confirmations is replaced | bitcoin-data/stale-blocks (to height 977,329), papers, incident reports |
| `pot_slot_drift.py`, `slot_drift_report.py` | how today's PoT slots relate to wall-clock time, and the offset AIP-2's wall-clock slots would introduce | 124 mainnet samples of the slot (Subspace pre-digest) and `Timestamp.Now`, blocks 1 to 10,708,888 (`data/pot_slots.json`) |

```bash
python3 -I drand_live.py 60 data/drand_live.jsonl && python3 -I drand_live_report.py data/drand_live.jsonl
```

```bash
python3 -I btc_headers.py 60 data/btc_headers_60d.json && python3 -I anchor_replay.py data/btc_headers_60d.json && python3 -I timestamp_timeliness.py data/btc_headers_60d.json
```

```bash
python3 -I pot_slot_drift.py 120 43200 data/pot_slots.json && python3 -I slot_drift_report.py data/pot_slots.json
```

The slot drift fetch needs `substrate-interface`. Everything else uses the Python standard library.

## Results (5 December 2026)

### drand quicknet (`drand_live_output.txt`)

Four relays (`api`, `api2`, `api3.drand.sh`, `drand.cloudflare.com`) were polled for 60 minutes, 1,199 rounds:

| | Missing rounds | Latency after emission: median, 99th percentile, maximum | Minimum slot margin |
|---|---|---|---|
| first seen at any relay | 0 | 1.11 s, 1.25 s, 1.31 s | **1.69 s** |
| worst single relay (`api3`) | 0 | 1.54 s, 1.99 s, 2.12 s | 0.88 s |

- **No round was missing, and no slot would have waited.** AIP-2 maps slot `s` to round `⌊(t(s) − g)/3⌋`, so the first slot using a round starts 3 s after its emission. Taking the first relay to deliver, every round was available at least 1.69 s before that.
- **Relays never disagreed** on a signature, and every randomness equalled SHA-256 of its signature.
- **One transient HTTP error** occurred in an hour (`api2`). Fetching from several relays, as AIP-2 specifies (with gossip on top), hides single-relay faults.

### Bitcoin anchor, replayed on real headers (`anchor_replay_output.txt`)

Every drand round of the 60 days (1,721,466 rounds) was replayed:

| `Δ` | Anchor depth: median, 1st percentile, minimum | Colluding lookahead: median, 99th percentile, maximum | Rounds that would wait for the anchor |
|---|---|---|---|
| 2 h | 7, 1, 1 | 1.08 h, 1.70 h, 1.92 h | 2.7% (longest 108 min) |
| **4 h (AIP-2)** | **19, 7, 1** | **3.07 h, 3.70 h, 3.92 h** | **0** |
| 6 h | 31, 17, 10 | 5.07 h, 5.70 h, 5.92 h | 0 |

- **AIP-2's simulated figures hold on real data.** The simulation gave a median depth of 18, a 1st percentile of 7, and a maximum lookahead of 3.95 h. The rejected `Δ` = 2 h would make 2.7% of rounds wait, up to 108 minutes, during long Bitcoin block gaps.
- **MTP never decreased** over 8,745 blocks, although 290 block timestamps were out of order. The rule's monotonicity holds.
- **Finding: shallow anchors.** At `Δ` = 4 h the anchor was only 1–2 blocks below the tip in 2.6 × 10^-4 of rounds, and at most 5 blocks deep in 2.4 × 10^-3. These cases came from two anchor blocks after long Bitcoin gaps. A Bitcoin reorganization of that depth would change those rounds' challenges after the fact, and nodes on different Bitcoin tips would disagree on blocks built on them. Options:
  1. **Require `k` confirmations of the anchor** before a slot may use it. With `k` = 3, about 2.6 × 10^-4 of rounds wait (about 22 seconds of slots a day on average). With `k` = 6, about 2.4 × 10^-3 wait.
  2. **Raise `Δ` to 6 h.** The minimum depth was 10, but colluding lookahead rises to 5.9 h.
  
  Option 1 with `k` = 3 is the smaller change.

### Bitcoin timestamps (`timestamp_timeliness_output.txt`)

For each of the 425 eras in the window, the commitment is posted 10 minutes after the era ends. The Bitcoin blocks that arrive after posting and still satisfy `MTP ≤ T + S` are the chances to get it included.

| `S` | Chances per era: median, 1st percentile, minimum | Eras with no chance | Eras with fewer than 6 chances |
|---|---|---|---|
| 3 h | 22, 13, 10 | 0 | 0 |
| **6 h (AIP-2)** | **40, 27, 24** | 0 | 0 |

The first block after posting arrived after a median of 7.2 minutes, at most 56.5 minutes. With `S` = 6 h, every era had at least 24 blocks in which to be included. That is a wide margin against fee spikes and censorship. `S` = 3 h would also suffice, with at least 10 chances.

### Today's slots against wall-clock time (`slot_drift_output.txt`)

- **PoT slots are not 1 s.** Since block 1 (759 days) a slot has averaged 1.0173 s, and over the last 42,840 blocks 1.0159 s. Between samples it varied from 1.0065 to 1.0261 s. Blocks came every 6.12 s.
- **Wall-clock slots would run 1.6% faster.** At unchanged solution range, block production would rise by about 1.6% until the per-era adjustment absorbs it.
- **Finding: slot numbering at activation.** If slots were wall-clock from block 1, the head would be at slot 65,583,239 rather than 64,471,047, an offset of 1,112,192 slots (12.9 days). AIP-2's `t(s) = chain_genesis_time + s` would make slot numbers jump forward by that much at the fork. AIP-2 should instead anchor wall-clock slots at activation: `t(s) = t_fork + (s − s_fork)`, with `s_fork` the last PoT slot plus one. Slot numbers then stay continuous. (Since adopted in AIP-2, Section 2.)

### Minor: round-time convention

drand emits round `r` at `g + 3·(r − 1)`, with round 1 at genesis `g`. AIP-2 writes `T(r) = g + 3·r`, which is when round `r + 1` is emitted. The slot mapping `r(s) = ⌊(t(s) − g)/3⌋` is still correct, and it leaves at least 3 s between a round's emission and the first slot that uses it. The definition of `T(r)` in AIP-2 Section 1 should say which instant it means. The anchor rule uses it only as a reference time. (Since adopted in AIP-2, Section 1: `T(r)` is the start of the first slot that uses round `r`.)

## Limitations

- **Block arrival times are approximated** by the running maximum of block timestamps, because first-seen times are not public. Timestamps can be off by up to about two hours, so per-round figures are approximate. The distributions over 60 days are what matter.
- **Bitcoin reorganizations** are not in the header data (mempool.space reports the main chain). The shallow-anchor finding is therefore about exposure, not observed events.
- **Signatures were not BLS-verified here.** Relays agreed on every signature, and each randomness equalled SHA-256 of its signature. BLS verification of real quicknet beacons was measured in `../drand_sp1/`.
- **drand was observed for one hour** from one cloud machine. Latency includes the 0.25 s polling interval and HTTP round trips, so it is an upper bound for a node that subscribes to relays or gossip.
