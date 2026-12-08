# Hybrid hash-based DA on one data segment (128 records of 2^15 scalars, rate 1/2 both ways)

4 threads.

| Item | Hybrid (hash) | KZG today (AIP-7) |
|---|---|---|
| Writer | 3.1 s on 4 threads: column extension 0.5 s, row extension 1.3 s, record and segment trees 1.3 s, `y` 0.03 s | FK20 2,052 core-s, plus record commitments |
| Published with the commitment | `y`: 128 scalars, 4 KiB | 6 KiB manifest |
| Custodian check per record | 42 ms (re-extend, record tree, RLC); honest records accepted: true | batched proof-set check 0.36 s, plus a 192 KiB proof set per record |
| Sample (16-chunk group) | 1184 bytes, verified in 0.012 ms; 75 per segment: 86.7 KiB; all accepted: true | 568 bytes, 1.49 ms; 41.6 KiB |
| Fraud proof (record source half, path, `y`) | 1028 KiB, verified in 42 ms | – |
| Parity record replaced by a valid row codeword of other data | caught by check: RlcMismatch; other records of that segment still pass: true | – |
| One chunk of a record changed (not a row codeword) | caught by check: NotRowCodeword | – |
