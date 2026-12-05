# Plotting throughput and what it implies for beacon challenges

Supports proposal Section 5.4.4 ("Beacon collusion", "Bitcoin anchor rule", "Offline forgery under beacon challenges").

## Measured: CPU plotting (subspace `main` at `b677d26b4`, plus the AIP-1 simulation commit)

`crates/subspace-farmer-components/benches/plotting.rs` plots one sector in memory with the CPU records encoder (`ChiaV2Table`, eight table generators). Built with `cargo bench -p subspace-farmer-components --bench plotting --no-run` (pinned toolchain `nightly-2026-08-25`, about 6 minutes), run on this machine (4 vCPU, 15 GB, no GPU) with `--sample-size 10`:

| `PIECES_IN_SECTOR` | Time per sector (criterion 95% interval) | Throughput |
|---|---|---|
| 50 | 12.63–12.85 s | 3.96 MiB/s |
| 100 | 25.65–26.03 s | 3.90 MiB/s |

Time is linear in pieces (+102.8% for twice the pieces): **0.258 s per piece**, so a full mainnet sector of 1,000 pieces takes about 4.3 minutes on 4 vCPU. The full-sector benchmark was not run (it would need about 45 minutes for ten samples).

## Published: GPU plotting

Autonomys documentation: a high-end GPU plots a sector "in under five seconds" (an earlier version said under six), against under two minutes on many newer CPUs ([GPU Plotter](https://docs.autonomys.xyz/farming/guides/gpu-plotter)). A community report cites an RTX 4090 at 5.7 sectors per minute and two at about 10 ([hakedev](https://hakedev.substack.com/p/gpu-plotter-available)). We use 5.7 to 12 sectors per minute per high-end GPU. Not measured here.

## Network size (on chain)

`network_space.py` reads `Subspace.SolutionRanges` from mainnet (2026-12-05: `current = 893,762,794`) and inverts `pieces_to_solution_range`: about **6.9 × 10^9 pieces, 6.4 PiB (7,200 TB)**, or 6.9 million sectors. This is far below the 150–500 PB announced in 2024–2025; it is the protocol's own estimate from the current solution range.

## Implications

| Task | Sectors | High-end GPU-hours (12 to 5.7 sectors/min) | 4-vCPU machine-hours |
|---|---|---|---|
| Plot the whole network once | 6.9 million | 9,600–20,000 | about 490,000 |
| Plot half of it once | 3.4 million | 4,800–10,000 | about 250,000 |
| Replot the whole network every 4 hours | 6.9 million per 4 h | 2,400–5,000 GPUs running continuously | — |

For illustration only, at an assumed $0.40 per GPU-hour and $15 per TB of disk: plotting the whole network once costs about $4,000–8,000 of GPU time, holding it costs about $110,000 of disks, and replotting it every four hours about $24,000–48,000 a day.

Limitations: CPU figures from one small virtual machine; GPU figures published, not measured; the network size is an estimate from the solution range; prices are assumptions.
