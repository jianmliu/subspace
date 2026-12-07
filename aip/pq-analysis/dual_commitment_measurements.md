# Dual commitments: measurements

Machine: 4 rayon threads; one segment archived from 140 MiB of random data (1 segments produced).

| Item | KZG (today) | Hash (dual) |
|---|---|---|
| Archiving one segment | 15700 ms (whole add_block, 1 segments: 15700 ms each) | + 2553 ms for record roots, segment root and paths (16.3% more) |
| One record tree, one thread | – | 39.1 ms (erasure extension and 2^17 BLAKE3 calls) |
| Per-piece commitment data | 96 B (record commitment + witness) | + 288 B (record root + 8-level path); piece 1048672 B → 1048960 B (+0.027%) |
| Per-segment header | 48 B segment commitment | + 32 B segment root |
| Proving one audited chunk | 827.6 ms (recover polynomial + witness) | 543.7 ms (recover chunks + record tree + path) |
| Proof in a solution | 176 B (chunk, record commitment, two witnesses) | 832 B (chunk, 16-level path, record root, 8-level path) |
| Verifying one solution's storage proof | 1.757 ms (two openings) | 0.0032 ms (two paths, 26 BLAKE3 calls) |
| Checking one archived piece (`is_piece_valid`, one thread) | 303 ms (record commitment recomputed, one opening) | – |

segment root: 9f9d5f93b98231c90902b233a2e3ed89693a30e38ec08a1fa5a601341b8316c0
