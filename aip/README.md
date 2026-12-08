# Autonomys improvement proposals: research drafts

Draft AIPs for storage that can be written, released, and scaled on succinctly verifiable history (CRUD) for Autonomys. They are drafts for discussion, not adopted proposals.

See also the [implementation plan and proofs of concept](./implementation-plan.md), and the [100× scale review](./scale-review-100x.md).

Start with the [series overview](./aip-series-overview.md): the main line (AIP-2, 3, 4, 6, 7) does not depend on witness encryption; AIP-5 is the series' only bet on it; AIP-1 and a WE Bitcoin bridge are outside the series.

| AIP | Title | Requires | Analysis |
|---|---|---|---|
| 1 | [Stake-weighted vote rewards (revision reply)](./aip-1-revision-draft.md) | — | [`aip-1-sim`](./aip-1-sim/) |
| 2 | [Beacon challenges: replacing proof of time with drand and Bitcoin timestamps](./aip-2-beacon-challenges-draft.md) | — | [`aip-2-analysis`](./aip-2-analysis/) |
| 3 | [Retention predicates: deletion conditions fixed at write time](./aip-3-retention-predicates-draft.md) | — | [`runtime_work`](./aip-3-analysis/runtime_work/) |
| 4 | [Data Domain: stake-secured off-chain storage with CRUD](./aip-4-data-domain-draft.md) | — | |
| 5 | [Native BTC stake for Data Domain operators, slashed by witness encryption](./aip-5-btc-stake-we-slashing-draft.md) | 3, 4, 6 (`Recoverable`), verifiable WE; 2 only for the Autonomys slashing path (bounded MVP: 4 + Bitcoin path + `Burn`, shipped after 2) | |
| 6 | [Blob ingestion and data availability for data segments](./aip-6-blob-ingestion-availability-draft.md) | 3 (stage 1 also 4) | [`space_history`](./aip-6-analysis/space_history/), [`solution_history`](./aip-6-analysis/solution_history/), [`tickets`](./aip-6-analysis/tickets/), [`plotted_stats`](./aip-6-analysis/plotted_stats/), [`recoverability_audit`](./aip-6-analysis/recoverability_audit/) |
| 7 | [Data availability sampling for data segments](./aip-7-data-availability-sampling-draft.md) | 6 | [`custody`](./aip-7-analysis/custody/) |
| 8 | [Hash commitments to archived history, ahead of quantum attacks](./aip-8-pq-history-commitments-draft.md) | — | [`pq-analysis`](./pq-analysis/) |
| 9 | [Post-quantum backup keys for accounts and farmers, registered ahead of need](./aip-9-pq-backup-keys-draft.md) | — (pairs with 8) | [`pq-analysis`](./pq-analysis/) |
| 10 | [Merkle proofs of archival storage, switched ahead of quantum attacks](./aip-10-merkle-poas-draft.md) | 8 | [`pq-analysis`](./pq-analysis/) |

Cross-cutting analysis: [post-quantum analysis, and dual (KZG and hash) commitments to history](./pq-analysis/README.md).

Notes:

- References in the drafts to the research proposal, the Durable gate analysis, `analysis/...` directories, and the specifications `aigg:storage:kzg-we-challenge:v1` and `aigg:staking:we-slash-btc:v1` point to working documents that are not yet published. Only the AIP-1, AIP-2, AIP-3, AIP-6 and AIP-7 analyses, and the scale review's check (`scale-review/`), are in this repository.
- Mainnet figures were read on 2026-12-05 and are a snapshot; the drafts state the relationships that the designs follow as the network changes.
