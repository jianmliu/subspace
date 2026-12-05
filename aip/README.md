# Autonomys improvement proposals: research drafts

Draft AIPs from research on witness encryption as a base primitive and on storage with deletion (CRUD) for Autonomys. They are drafts for discussion, not adopted proposals.

| AIP | Title | Requires | Analysis |
|---|---|---|---|
| 1 | [Stake-weighted vote rewards (revision reply)](./aip-1-revision-draft.md) | — | [`aip-1-sim`](./aip-1-sim/) |
| 2 | [Beacon challenges: replacing proof of time with drand and Bitcoin timestamps](./aip-2-beacon-challenges-draft.md) | — | [`aip-2-analysis`](./aip-2-analysis/) |
| 3 | [Retention predicates: deletion conditions fixed at write time](./aip-3-retention-predicates-draft.md) | — | |
| 4 | [Data Domain: stake-secured off-chain storage with CRUD](./aip-4-data-domain-draft.md) | — | |
| 5 | [Native BTC stake for Data Domain operators, slashed by witness encryption](./aip-5-btc-stake-we-slashing-draft.md) | 4, and 2 or the Bitcoin-only path | |
| 6 | [Blob ingestion and data availability for data segments](./aip-6-blob-ingestion-availability-draft.md) | 3 (stage 1 also 4) | |
| 7 | [Data availability sampling for data segments](./aip-7-data-availability-sampling-draft.md) | 6 | |

Notes:

- References in the drafts to the research proposal, the Durable gate analysis, `analysis/...` directories, and the specifications `aigg:storage:kzg-we-challenge:v1` and `aigg:staking:we-slash-btc:v1` point to working documents that are not yet published. Only the AIP-1 and AIP-2 analyses are in this repository.
- Mainnet figures were read on 2026-12-05 and are a snapshot; the drafts state the relationships that the designs follow as the network changes.
