# drand availability seen by the node client (`sc-beacon`)

PoC-3 step 2. The node-side drand client [`crates/sc-beacon`](../../../crates/sc-beacon) followed quicknet on the four public relays for 30 minutes on 5 December 2026, from one cloud machine.

```bash
cargo run --release -p sc-beacon --example live_rounds -- 30
```

Output: [`live_rounds_output.txt`](./live_rounds_output.txt).

## Method

- For each round, the client asks all four relays **by round number** 0.3 s after drand emits it, then retries every 50 ms. The first entry that verifies (BLS, against the quicknet key) is cached. Latecomers are still checked, for the per-relay counts.
- "Available after emission" is when the verified entry was cached, minus the round's emission time `genesis + 3·(r − 1)`.

## Results

| | |
|---|---|
| Rounds followed | 600 of 600, none missing |
| Available after emission | min 0.32 s, median 0.33 s, 99th percentile 0.36 s, max 0.55 s |
| Slot margin (first slot using the round starts 3 s after emission) | minimum **2.45 s**; no round later than 3 s |
| First to deliver | `drand.cloudflare.com` 594, `api.drand.sh` 4, `api2.drand.sh` 2 |
| Invalid entries | 0 at every relay |
| Errors | 1 (`api2.drand.sh`) |
| Catch-up | 100 past rounds fetched and verified one by one in 3.3 s (33 ms each) |

- **Rounds were already available at the first request.** The median, 0.33 s, is the 0.3 s request delay plus one round trip, so it is an upper bound; the true availability is earlier.
- **Shadow mode's 1.11 s was the `latest` endpoint.** The shadow-mode probe polled `/public/latest` four times a second and found rounds a median of 1.11 s after emission ([`../shadow`](../shadow/)). Asking by round number is about 0.8 s faster, and the `latest` endpoint has served stale rounds in past incidents ([`../drand_outages.md`](../drand_outages.md)). AIP-2 therefore fetches by round number.
- **One cloud machine, 30 minutes, one region.** Relay behaviour elsewhere, and during incidents, can differ; the client tolerates any single relay failing.
