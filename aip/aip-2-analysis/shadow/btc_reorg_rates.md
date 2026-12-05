# Bitcoin mainnet stale blocks and reorganization depth: data for the AIP-2 confirmation parameter k

Prepared 2026-12-05. **Measured** marks figures taken from a source or computed directly from a published dataset. **Estimate** marks my modelling or extrapolation.

---

## 1. Sources and measured data

### 1.1 Primary dataset: bitcoin-data/stale-blocks (GitHub)

- Repository: https://github.com/bitcoin-data/stale-blocks (dashboard: https://bitcoin-data.github.io/stale-blocks/, DOI 10.5281/zenodo.22667157). Cloned 2026-12-05 at commit `d1db4f1` (last data commit 2026-11-24, newest stale block at height 977329).
- Content: 4,197 stale blocks, one row each, collected from contributors' `getchaintips` output. 3,839 rows include the 80-byte header. The README says known consensus-invalid blocks belong in a separate `invalid-blocks` dataset, and that the checks do not prove full consensus validity.
- Method (mine, run on the CSV): I read `prevhash` and timestamp from each header. A stale block whose parent is also stale extends a stale branch, so a branch of n stale blocks marks a fork of depth n. Block counts per year come from year-boundary heights looked up on mempool.space.
- Exclusions. These are rule-set splits, not ordinary propagation races (see section 2): 478559–478576 (Bitcoin Cash, Aug 2017), 492924–492926 (an unexplained Nov 2017 branch), 961632–961639 (BIP-110 minority chain, Aug 2026).

**Measured: stale blocks per year in the dataset (a lower bound, since coverage depends on contributors' nodes)**

| Year | Main-chain blocks | Stale blocks in dataset | per 1,000 blocks | stale branches of length ≥ 2 |
|---|---|---|---|---|
| 2014 | 58,865 | 597 | 10.14 | 2 |
| 2015 | 54,321 | 588 | 10.82 | 5 |
| 2016 | 54,851 | 181 | 3.30 | 1 |
| 2017 | 55,928 | 174 | 3.11 | 2 |
| 2018 | 54,498 | 90 | 1.65 | 0 |
| 2019 | 54,232 | 68 | 1.25 | 0 |
| 2020 | 53,222 | 123 | 2.31 | 1 |
| 2021 | 52,687 | 83 | 1.58 | 0 |
| 2022 | 53,187 | 28 | 0.53 | 0 |
| 2023 | 53,999 | 70 | 1.30 | 2 |
| 2024 | 53,474 | 49 | 0.92 | 0 |
| 2025 | 53,190 | 93 | 1.75 | 0 |
| 2026 (to 24 Nov) | 46,880 | 56 | 1.19 | 1 |

**Measured: aggregate windows (heights; exclusions applied)**

| Window | Blocks | Stale blocks | Distinct fork heights | Depth ≥ 2 branches | Depth ≥ 3 (natural) | Stale per 1,000 |
|---|---|---|---|---|---|---|
| 2020-01 → 2026-11 (610000–977400) | 367,400 | 502 | 487 | 4 | 0 | 1.37 |
| 2024-04 → 2026-11 (840000–977400) | 137,400 | 183 | 177 | 1 | 0 | 1.33 |
| 2016-07 → 2026-11 (420000–977400) | 557,400 | 902 | 883 | 5 natural (+1 unexplained 3-block branch, excluded) | 0 | 1.62 |
| 2015-01 → 2026-11 (340000–977400) | 637,400 | 1,565 | 1,536 | ≈ 11 | 0 | 2.46 |

### 1.2 Literature and other sources

- **Decker & Wattenhofer, "Information Propagation in the Bitcoin Network", IEEE P2P 2013.** Measured: "There were 169 blockchain forks in the observed 10'000 block interval, resulting in an observed blockchain fork rate r = 1.69%" (heights 180,000–190,000, 2012). Read from the PDF at https://sites.cs.ucsb.edu/~rich/class/cs293b-cloud/papers/bitcoin-delay.
- **Gervais et al., "On the Security and Performance of Proof of Work Blockchains", CCS 2016** (https://eprint.iacr.org/2016/555). Their Scaling Bitcoin Milan 2016 talk gives a Bitcoin stale-block rate of 0.41%, against 6.8% for Ethereum (transcript: https://scalingbitcoin.org/transcript/milan2016/on-the-security-and-performance-of-proof-of-work-blockchains). I did not confirm the figure in the paper's own table.
- **Neudecker & Hartenstein, "Short Paper: An Empirical Analysis of Blockchain Forks in Bitcoin", FC 2019** (data page: https://www.dsn.kastel.kit.edu/bitcoin/forks/). Covers forks from Oct 2015 to Mar 2018. Per secondary summaries, the paper finds that "the fork rate decreased substantially" and that the gap between competing block announcements fell from several seconds (late 2015) to under 2 s (mid-2017). **I could not fetch the PDF, so I give no fork count or rate from this paper.**
- **b10c / Bitcoin Node Operations Collective thread "Two-block reorg at height 941880", 2026-03-23** (https://mirror.b10c.me/bnoc-xyz/2026-03-23-two-block-reorg-at-height-941880-id97.html). In it, Anthony Towns lists the prior two-block stale chains from the stale-blocks repo: 788686/7 (2023-05-08), 656477/8 (2020-11-12), 358998/9 (2015-06-02), 261198/9 (2013-10-02). He suggests roughly "every ~3 years or 150k blocks". He notes that a naive model with about 1 one-block reorg per 1,000 blocks would predict far fewer two-block reorgs, and that one-block stales may be more common than the data shows.
- **Fork Monitor (forkmonitor.info):** reachable, but it is a JavaScript app and I extracted no numbers from it. **mempool.space:** used only for main-chain heights and timestamps. **blockchain.com orphan charts:** not used.

### 1.3 Effect of compact blocks and FIBRE (2016+)

Compact blocks (BIP152) shipped in Bitcoin Core 0.13.0, August 2016, around height 425k. FIBRE and the earlier relay network ran alongside.

Measured from the dataset: about 10–11 stale blocks per 1,000 in 2014–2015, about 3.1–3.3 in 2016–2017, and about 0.5–2.3 (median about 1.3) in 2018–2026. That is a drop of roughly 3× in 2016 and roughly 8× overall from 2014–2015 to now. The decline is consistent with Neudecker & Hartenstein's qualitative finding, and with Gervais's 0.41% figure for early 2016.

Caveat: dataset coverage differs between eras, so this is evidence of a trend, not a precise ratio. Pool consolidation and SPV-mining practices also changed over the same period.

---

## 2. Documented deep reorganizations and stale branches

### 2.1 Natural depth-2 events (propagation or mining races; no rule disagreement), since 2013

From the dataset; branch parents checked against main-chain hashes on mempool.space.

| Date (UTC) | Stale heights | Notes |
|---|---|---|
| 2013-10-02 | 261198–261199 | listed by Towns |
| 2014-06-13 | 305609–305610 | dataset |
| 2014-12-23 | 335464–335465 | dataset |
| 2015-02-12 | 343149–343150 | dataset |
| 2015-03-19 | 348322–348323 | dataset |
| 2015-06-01/02 | 358998–358999 | listed by Towns |
| 2015-10-07 | 377868–377869 | dataset |
| 2015-10 | 378185–378186 | dataset (378185 header missing) |
| 2016-01-21 | 394334–394335 | dataset |
| 2017-11-11 | 493972–493973 | dataset; cause not investigated (SegWit2x/BCH period) |
| 2017-11-18 | 494892–494893 | dataset; cause not investigated (SegWit2x/BCH period) |
| 2020-11-11/12 | 656477–656478 | listed by Towns |
| 2023-02-10 | 775827–775828 | **in the dataset and linked to main-chain block 775826, but I found no public report and Towns' list omits it.** Whether most nodes ever had it as their tip is unverified. |
| 2023-05-07/08 | 788686–788687 | listed by Towns; widely reported |
| 2026-03-23 | 941881–941882 | AntPool and ViaBTC blocks replaced by a Foundry branch (b10c thread; The Block: https://www.theblock.co/post/394861/) |

**No natural depth ≥ 3 reorganization appears in the dataset since 2012.** The last natural 3-block branches are at 170060 and 171132 in March 2012.

### 2.2 Deep forks with special causes (rule-set disagreement or invalid blocks; not bounded by k)

| Date | Depth | Cause | Source |
|---|---|---|---|
| 2013-03-11/12 | about 24 blocks (commonly cited); the dataset has stale entries at every height 225430–225459, mostly without headers | BIP50: 0.8 / pre-0.8 database lock-limit incompatibility at height 225430. Nodes running 0.8 really did reorg about 24 blocks deep. | https://bitcoin.org/en/alert/2013-03-11-chain-fork ; BIP50 |
| 2015-07-04 | 6 blocks | BIP66 activation: SPV-mining pools built on an invalid block. Fully validating nodes rejected it; SPV wallets and non-validating miners followed it. | https://bitcoin.org/en/alert/2015-07-04-spv-mining |
| 2015-07-05 | 3 blocks | Same cause | same |
| 2017-08-01 | 18 blocks in the dataset (478559–478576) | Bitcoin Cash split (blocks over 1 MB, invalid under BTC rules). The BTC chain was never overtaken. | dataset |
| 2017-11-03 | 3 blocks (492924–492926) | Unexplained. The stale headers are timestamped 13:09–13:52, while the main chain was already at 492927 by 12:51, so the branch was never the most-work chain. Most likely a miner on a stale tip or a fork-coin test; cause unverified. | dataset + mempool.space |
| 2026-08-08 | 8 blocks in the dataset (961632–961639) | BIP-110 mandatory-signaling split (Roughnecks vs AntPool at 961632). The minority chain fell 18, later 88, blocks behind. Not a reorg for Core-rule nodes. | e.g. https://news.bitcoin.com/bip-110-splits-bitcoin-as-rival-miners-clash-at-block-961632/ ; https://www.kucoin.com/news/flash/bip-110-enforcing-branch-stalls-widening-bitcoin-chain-gap-to-88-blocks |

---

## 3. Estimate for k = 1, 2, 3

### 3.1 Assumptions

- "Used with k confirmations" means the verifier's node sees the anchor block with k−1 blocks on top. The anchor is replaced only if a reorganization disconnects at least k blocks at the anchor's height.
- Reorg events are independent of the deterministic anchor rule, so each used anchor is exposed to the per-block rate of reorgs of depth ≥ k.
- I use the stale rate as a proxy for the depth-1 reorg rate. This overstates the chance that a given node reorgs, because nodes that saw the winning block first never switch. It may also understate the true rate, because the dataset misses some stales. Both effects are within a factor of a few.
- Recent window: 2020-01 → 2026-11, 367,400 blocks. One year is about 52,600 blocks.
- The rates only cover nodes that follow Bitcoin Core consensus rules. Rule splits (section 2.2) are a separate risk.

### 3.2 Expected reorganizations per year at recent rates

| Depth | Measured count (2020–2026, 367k blocks) | Rate per block | Per year | Basis |
|---|---|---|---|---|
| exactly 1 | about 483 fork heights (502 stale blocks) | about 1.3 × 10⁻³ (yearly range 0.5–2.3 × 10⁻³) | about 70 (range 28–123) | measured, lower bound |
| exactly 2 | 4 (3 publicly reported) | 1.1 × 10⁻⁵ (Poisson 95% CI 3.0 × 10⁻⁶ – 2.8 × 10⁻⁵) | about 0.57 (0.43 if 775827 is not counted); about one every 1.7–2.3 years | measured |
| ≥ 3 | 0 (also 0 natural since 2013, about 700k blocks) | measured upper bound (95%, rule of three): 8.2 × 10⁻⁶ (2020+), 5.4 × 10⁻⁶ (2016-07+), 4.7 × 10⁻⁶ (2015+) | upper bound 0.25–0.43 | measured 0 events plus statistical bound |
| ≥ 3 | – | model: about 1 × 10⁻⁷ (plausible range 1 × 10⁻⁸ to 1 × 10⁻⁶) | about 0.005 (one per about 200 years); range 0.0005–0.05 | **estimate**: depth-2/depth-1 ratio is about 4/483 ≈ 0.8%, applied once more. Pool concentration (one pool winning several races in a row) could make the tail fatter, hence the wide range. |

### 3.3 Probability that an anchor used at k confirmations is later replaced

| k | P(replaced) per used anchor | Expected replaced anchors per year (one new anchor per block) | Type |
|---|---|---|---|
| 1 | about 1.3 × 10⁻³ (up to about 2–3 × 10⁻³ in bad years) | about 70 | measured stale rate |
| 2 | about 1.1 × 10⁻⁵ (95% CI 3 × 10⁻⁶ – 3 × 10⁻⁵) | about 0.4–0.6 | measured |
| 3 | about 1 × 10⁻⁷ (model); no more than about 5 × 10⁻⁶ (95% empirical bound, 2015+) | about 0.005 (model); 95% bound about 0.25 | estimate / bound |

If several AIP-2 rounds share one anchor, the per-anchor probability is what matters, not the per-round probability. The AIP-2 header study only shows how often the k-gate binds: the anchor sat 1–2 blocks below the tip in 2.6 × 10⁻⁴ of rounds and at most 5 deep in 2.4 × 10⁻³. It does not change the reorg risk.

---

## 4. Recommendation on k

**Keep k = 3. Do not go below 3.**

- **k = 1 is unsafe.** Measured replacement risk is about 10⁻³, or dozens of events per year.
- **k = 2 is marginal.** Real depth-2 reorgs happen about every 2 years (2020-11, 2023-05, 2026-03, plus an unreported 2023-02 branch). Over a multi-year deployment at least one replaced anchor is likely.
- **k = 3 is above every natural reorg in the dataset since 2013.** It costs little: the gate binds in only about 2.6 × 10⁻⁴ of rounds. The estimated residual risk is about 10⁻⁷ per anchor, and empirically no more than about 5 × 10⁻⁶ at 95%.
- **Going higher.** k = 4 would add margin for about one more order of magnitude of rounds delayed: from the AIP-2 data the anchor is within 5 of the tip in no more than 2.4 × 10⁻³ of rounds, so k = 4–6 would gate up to about that fraction. That is worth it only if replacing an anchor is catastrophic and irreversible. k = 6 is not justified by natural reorg data.
- **Separate risks that k does not cover.** Rule-set splits produced the deepest historical forks: 24 blocks in 2013 (BIP50), 6 in 2015 (SPV mining), and the BCH and BIP-110 minority chains. The draft should require verifiers to follow the most-work chain valid under Bitcoin Core consensus rules (no SPV/header-only anchoring), and define what happens if an anchor is ever reorged out (re-derive, or invalidate the affected rounds). That keeps an extremely rare event from becoming a safety failure.

---

## 5. Limitations

- The stale-blocks dataset is crowd-sourced and incomplete. Coverage changes over time (gaps in 2022 are possible; 2014–2015 may be overrepresented), and 358 rows have no header. All stale rates are lower bounds. Towns (2026) notes that one-block stales may be under-counted.
- A stale branch of length n is not the same as every node reorganizing n blocks. Many nodes never adopted the losing branch. For a single verifier the replacement probability is at most the figures above.
- The 2023-02-10 branch (775827–775828) and the two Nov-2017 branches are in the dataset but I could not find a public account of them. Their causes, and whether they were ever the most-work tip for most nodes, are unverified.
- Depth-≥3 risk rests on zero observed events. The model estimate (about 10⁻⁷) depends on a geometric-tail assumption that hashrate concentration could break, since one pool can win several races in a row (as Foundry did in the 2026-03 event).
- Not fetched or not used: the Neudecker & Hartenstein 2019 PDF (no numbers quoted from it), the Gervais 2016 table (0.41% taken from the talk transcript), Fork Monitor numbers (JavaScript app), and blockchain.com orphan charts.
- Year boundaries are main-chain heights whose timestamps fall nearest to 1 January (from mempool.space). The 2026 boundary is approximately height 930450.
