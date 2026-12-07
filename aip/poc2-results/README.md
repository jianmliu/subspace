# PoC-2 development-chain run (implementation plan Section 5.2)

Raw output of the run reported in `../implementation-plan.md` Section 5.2.

- Code: commit `c2ca834fb` (branch `claude/poc2-stage3-old-liveset`), the earlier live set (list and Merkle root per version), before the sum tree of Section 5.1.
- Platform: Mac mini M4 (Mac16,10; 4 performance and 6 efficiency cores; 32 GB), macOS 27.2, aarch64, release builds. Node, farmer and second node on the same machine.
- Date: 2026-12-05.

| File | What |
|---|---|
| `lifecycle.log` | `poc2-tools lifecycle` output: per-block PoC-2 activity and the milestone timeline |
| `farmer-poc2.log` | farmer PoC-2 lines: H, version changes, refills (time per sector), passes that rewrote sectors |
| `node1-invalid-solutions.log` | every solution node 1 rejected, and the import of block #140 (hard expiry) for timing |
| `import-times.csv` / `.log` | import times on node 2 while it caught up (most data-slot blocks arrived in batches and could not be attributed; not used for the comparison) |
| `import-times-live.csv` / `.log` | import times on node 2 synced live, version 3 active: 74 history-slot and 46 data-slot blocks |
| `bench.log`, `bench2.log` | two runs of `poc2-bench --iterations 1000` (release) |
