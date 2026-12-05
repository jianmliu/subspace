# AIP-2 analysis: measurements and simulations

Supporting material for **AIP-2: Replace Proof of Time with beacon challenges, Bitcoin anchoring, and Bitcoin timestamps** (draft). Each directory reproduces one set of figures quoted in the AIP. References inside the files to "the proposal" or "proposal Section 5.4.4" mean the author's research proposal on Autonomys and witness encryption, which is not public; the AIP summarizes the parts it relies on.

| Directory | AIP-2 claim it supports | Kind |
|---|---|---|
| [`drand_sp1/`](./drand_sp1/) | One era (4,032 rounds) of real drand quicknet beacons verifies in SP1 for `9.78 × 10^8` prover gas with BLS12-381 precompiles (`2.84 × 10^7` for one beacon in software, `3.20 × 10^6` with precompiles) | measured, SP1 6.10.0 executor; real beacons included |
| [`btc_anchor/`](./btc_anchor/) | The anchor rule "lowest Bitcoin height with MTP > T − Δ" is deterministic, and with `Δ` = 4 h bounds colluding lookahead to about 3.95 h; the rejected "highest height" rule changes past anchors | simulated (Poisson model of Bitcoin blocks) |
| [`plotting/`](./plotting/) | CPU plotting at 0.258 s per piece on 4 vCPU (linear in sector size); network size about 6.4 PiB from the current solution range; plotting and storage economics | measured (Subspace's own plotting benchmark) and read from mainnet |
| [`pot_speed/`](./pot_speed/) | Without a depth limit, any proof-of-time speed advantage lets a minority fork overtake under near-block-count fork weight; within the 100-block archiving window it wins essentially only when `q · v ≥ 1` | modelled and Monte Carlo |
| [`fork_weight/`](./fork_weight/) | Fork weight `(2^96 − 1) / max(solution_range, 1)` stays proportional to implied space (rounding below 2^-32) and needs at least 2^32 blocks to saturate the `u128` sum; the earlier `u128::MAX / solution_range` saturates after about 1.7 years at 100× today's space | calculated |
| [`shadow/`](./shadow/) | Real-data shadow mode (PoC-3, step 1): drand relays live for an hour (no missing rounds, slot margin at least 1.69 s); the anchor rule on 60 days of real Bitcoin headers (`Δ` = 4 h: median depth 19, lookahead at most 3.92 h, no waits; shallow anchors motivate `k` = 3); timestamp margins (at least 24 inclusion chances per era at `S` = 6 h); mainnet PoT slots average 1.017 s, so wall-clock slots are anchored at activation | measured on live and historical data |
| [`vdf_sp1/`](./vdf_sp1/), [`vdf_proto/`](./vdf_proto/) | The alternative, a class-group VDF verified in SP1: `4.7 × 10^7` gas per proof and `9.9 × 10^8`–`2.3 × 10^9` per aggregated 300-output segment at 1,024–2,048 bits (measured), about `3.0 × 10^11` per era at 4,096 bits (extrapolated) | measured, SP1 6.10.0 executor |

All SP1 figures are from executing guests (prover gas), not from generated proofs, and the guests were built with a stock Rust nightly emulating SP1's target; each README states its build commands and limitations. Python scripts need only the standard library except where a README says otherwise (`substrate-interface` for reading mainnet).

```bash
python3 -I btc_anchor/anchor_sim.py
```

```bash
python3 -I pot_speed/race_sim.py
```

```bash
python3 -I fork_weight/fork_weight.py
```
