//! The relayer's step: headers, commitments, proofs. See the crate documentation.

use crate::bitcoin::{Bitcoin, Txid, commitment_outputs, merkle_branch, to_display_hex};
use crate::encode;
use crate::node::Node;
use anyhow::{Context, anyhow, bail};
use pallet_bitcoin_timestamps::{EraEnd, RawHeader, StoredHeader, TimestampProof, TimestampRecord};
use serde::{Deserialize, Serialize};
use sp_bitcoin_anchor::{BlockHash, Network, TimestampCommitment};
use sp_core::H256;
use std::collections::BTreeMap;
use std::path::PathBuf;
use tracing::{debug, info, warn};

/// Bitcoin Core's default `incrementalrelayfee`, sat/vB: a replacement pays at least this much
/// more per vbyte than the transaction it replaces (BIP 125 rule 4).
pub const INCREMENTAL_RELAY_FEE: f64 = 1.0;

/// How much to pay Bitcoin miners.
#[derive(Debug, Clone)]
pub struct FeePolicy {
    /// Target, in Bitcoin blocks, of the first bid's fee estimate
    pub estimate_blocks: u32,
    /// Lowest rate, sat/vB; also the first bid when there is no estimate
    pub min_rate: f64,
    /// Highest rate, sat/vB (AIP-2 Section 6: relayers must be willing to pay about 1,500)
    pub max_rate: f64,
    /// A transaction still unconfirmed after this many new Bitcoin blocks is replaced
    pub bump_after_blocks: u32,
    /// Each replacement multiplies the rate by this, and adds at least
    /// [`INCREMENTAL_RELAY_FEE`]
    pub bump_factor: f64,
}

impl Default for FeePolicy {
    fn default() -> Self {
        Self {
            // About 6 h, the timeliness slack
            estimate_blocks: 36,
            min_rate: 1.0,
            max_rate: 1_500.0,
            bump_after_blocks: 1,
            bump_factor: 1.5,
        }
    }
}

/// What the relayer does.
#[derive(Debug, Clone)]
pub struct Config {
    /// Index of `pallet-bitcoin-timestamps` in the runtime
    pub pallet_index: u8,
    /// The pallet's `ConfirmationDepth`
    pub confirmation_depth: u32,
    /// The pallet's `MaxReorgDepth`: a timestamp this deep is final
    pub max_reorg_depth: u32,
    /// Most headers per `submit_headers`
    pub headers_per_call: u32,
    /// Autonomys blocks after an era's last block before committing it (the archiving point)
    pub era_depth: u32,
    /// First era to timestamp
    pub first_era: u32,
    /// Reward account (raw 32 bytes), named in the commitment transaction
    pub reward_account: [u8; 32],
    /// The pallet's `MaxTimestampsPerBitcoinBlock`. At most this many commitments are
    /// unconfirmed at once, so that one Bitcoin block cannot get more of them than the pallet
    /// records; a confirmed commitment whose block is full anyway is posted again.
    pub max_timestamps_per_block: u32,
    /// Fees
    pub fee: FeePolicy,
    /// Where to keep [`State`]; `None` keeps it in memory only
    pub state_path: Option<PathBuf>,
}

/// One era's commitment transaction, and its replacements.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Post {
    /// Current transaction id (display hex)
    pub txid: String,
    /// Earlier ids, replaced by fee bumps; one of them may still be mined
    pub replaced: Vec<String>,
    /// Current fee rate, sat/vB
    pub fee_rate: f64,
    /// Bitcoin height when it was posted or last bumped
    pub bumped_at: u32,
}

/// What the relayer has posted, kept across restarts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// Posts by era
    pub posts: BTreeMap<u32, Post>,
    /// Every era below this one has a final timestamp
    pub next_era: u32,
}

/// What one step did, for logs and tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Headers submitted
    pub headers_submitted: u32,
    /// Eras whose commitment was posted
    pub posted: Vec<u32>,
    /// Eras whose commitment transaction was replaced with a higher fee
    pub bumped: Vec<u32>,
    /// Eras whose proof was submitted
    pub proved: Vec<u32>,
    /// Eras posted again: their confirmed commitment's Bitcoin block already had the most
    /// timestamps the pallet records
    pub reposted: Vec<u32>,
}

/// The relayer.
pub struct Relayer<B> {
    config: Config,
    node: Node,
    bitcoin: B,
    state: State,
}

fn parse_txid(s: &str) -> anyhow::Result<Txid> {
    crate::bitcoin::from_display_hex(s)
}

impl<B: Bitcoin> Relayer<B> {
    /// A relayer, with the state from `config.state_path` if it exists.
    pub fn new(config: Config, node: Node, bitcoin: B) -> anyhow::Result<Self> {
        let state = match &config.state_path {
            Some(path) if path.exists() => serde_json::from_slice(
                &std::fs::read(path).with_context(|| format!("reading {}", path.display()))?,
            )
            .with_context(|| format!("parsing {}", path.display()))?,
            _ => State {
                next_era: config.first_era,
                ..State::default()
            },
        };
        Ok(Self {
            config,
            node,
            bitcoin,
            state,
        })
    }

    /// The state.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// The node.
    pub fn node(&self) -> &Node {
        &self.node
    }

    /// The Bitcoin backend.
    pub fn bitcoin(&self) -> &B {
        &self.bitcoin
    }

    fn save(&self) -> anyhow::Result<()> {
        if let Some(path) = &self.config.state_path {
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, serde_json::to_vec_pretty(&self.state)?)
                .with_context(|| format!("writing {}", tmp.display()))?;
            std::fs::rename(&tmp, path)?;
        }
        Ok(())
    }

    /// The pallet's canonical tip: hash and height.
    pub async fn pallet_best(&self) -> anyhow::Result<(BlockHash, u32)> {
        let hash: BlockHash = self
            .node
            .storage(&encode::best_header_key())
            .await?
            .ok_or_else(|| anyhow!("the Bitcoin relay is not initialized"))?;
        let header: StoredHeader = self
            .node
            .storage(&encode::header_key(&hash))
            .await?
            .ok_or_else(|| anyhow!("the best Bitcoin header is not stored"))?;
        Ok((hash, header.height))
    }

    /// The pallet's canonical block at `height`.
    pub async fn pallet_canonical(&self, height: u32) -> anyhow::Result<Option<BlockHash>> {
        self.node.storage(&encode::canonical_key(height)).await
    }

    /// The recorded end of `era`.
    pub async fn era_end(&self, era: u32) -> anyhow::Result<Option<EraEnd<u32, H256>>> {
        self.node.storage(&encode::era_end_key(era)).await
    }

    /// The recorded timestamp of `era`.
    pub async fn timestamp(&self, era: u32) -> anyhow::Result<Option<TimestampRecord>> {
        self.node.storage(&encode::timestamp_key(era)).await
    }

    /// One pass: headers, then every era from the first without a final timestamp.
    pub async fn step(&mut self) -> anyhow::Result<Report> {
        let mut report = Report::default();
        let (_, tip_height) = self.bitcoin.tip().await?;
        report.headers_submitted = self.sync_headers().await?;
        let (_, pallet_height) = self.pallet_best().await?;
        let best_number = self.node.best_number().await?;
        let genesis = self.node.genesis_hash().await?;

        let mut era = self.state.next_era;
        loop {
            let Some(end) = self.era_end(era).await? else {
                break;
            };
            if best_number < end.block_number.saturating_add(self.config.era_depth) {
                break;
            }
            if let Some(record) = self.timestamp(era).await? {
                // Final once the pallet would no longer revert it
                if era == self.state.next_era
                    && pallet_height.saturating_sub(record.bitcoin_height)
                        >= self.config.max_reorg_depth
                {
                    self.state.next_era += 1;
                    self.state.posts.remove(&era);
                    self.save()?;
                }
                era += 1;
                continue;
            }
            match self.state.posts.get(&era).cloned() {
                None => {
                    if self.unconfirmed().await? >= self.config.max_timestamps_per_block {
                        // Later eras wait for a confirmation
                        break;
                    }
                    self.post(era, &end, genesis).await?;
                    report.posted.push(era);
                }
                Some(post) => {
                    self.follow(era, post, tip_height, pallet_height, &mut report)
                        .await?;
                }
            }
            era += 1;
        }
        Ok(report)
    }

    /// Posted commitments with no version in a block.
    async fn unconfirmed(&self) -> anyhow::Result<u32> {
        let mut count = 0;
        for post in self.state.posts.values() {
            let mut confirmed = false;
            for id in std::iter::once(&post.txid).chain(post.replaced.iter()) {
                if let Some(tx) = self.bitcoin.wallet_transaction(parse_txid(id)?).await? {
                    confirmed |= tx.block.is_some();
                }
            }
            if !confirmed {
                count += 1;
            }
        }
        Ok(count)
    }

    /// Submits the headers the pallet lacks, up to `headers_per_call`; returns how many.
    pub async fn sync_headers(&self) -> anyhow::Result<u32> {
        let (tip_hash, tip_height) = self.bitcoin.tip().await?;
        let (pallet_hash, pallet_height) = self.pallet_best().await?;
        if pallet_hash == tip_hash {
            return Ok(0);
        }
        // Highest height where both chains have the same block
        let mut height = pallet_height.min(tip_height);
        loop {
            let ours = self.pallet_canonical(height).await?;
            if ours.is_some() && ours == self.bitcoin.block_hash(height).await? {
                break;
            }
            if ours.is_none() || pallet_height - height > self.config.max_reorg_depth {
                bail!(
                    "Bitcoin Core's chain leaves the relay's below height {height}, deeper than \
                     the relay follows"
                );
            }
            height -= 1;
        }
        // Past headers of Bitcoin Core's branch the pallet already stores without making them
        // canonical (a branch relayed in several batches has less work than the old tip until
        // its last batch)
        while height < tip_height {
            let Some(next) = self.bitcoin.block_hash(height + 1).await? else {
                break;
            };
            if self
                .node
                .storage_raw(&encode::header_key(&next))
                .await?
                .is_none()
            {
                break;
            }
            height += 1;
        }
        if height == tip_height {
            // Everything is stored: the pallet's chain has at least as much work, or a
            // submission is in the pool
            return Ok(0);
        }
        let last = tip_height.min(height + self.config.headers_per_call);
        let mut headers = Vec::with_capacity((last - height) as usize);
        for h in height + 1..=last {
            let hash = self
                .bitcoin
                .block_hash(h)
                .await?
                .ok_or_else(|| anyhow!("Bitcoin block {h} went away"))?;
            headers.push(RawHeader(self.bitcoin.header(hash).await?));
        }
        let count = headers.len() as u32;
        match self
            .node
            .submit(&encode::submit_headers(self.config.pallet_index, &headers))
            .await
        {
            Ok(_) => {
                info!(from = height + 1, to = last, "submitted Bitcoin headers");
                Ok(count)
            }
            // Typically: the same submission is still in the pool
            Err(e) => {
                debug!("headers {}..={last} not submitted: {e}", height + 1);
                Ok(0)
            }
        }
    }

    async fn post(
        &mut self,
        era: u32,
        end: &EraEnd<u32, H256>,
        genesis: H256,
    ) -> anyhow::Result<()> {
        let mut genesis_prefix = [0; 4];
        genesis_prefix.copy_from_slice(&genesis[..4]);
        let commitment = TimestampCommitment {
            genesis_prefix,
            block_number: end.block_number.into(),
            block_hash: end.block_hash.0,
            segment_header_prefix: end
                .segment_header_hash
                .map(|hash| {
                    let mut prefix = [0; 24];
                    prefix.copy_from_slice(&hash[..24]);
                    prefix
                })
                .unwrap_or_default(),
        };
        let fee = &self.config.fee;
        let fee_rate = self
            .bitcoin
            .fee_estimate(fee.estimate_blocks)
            .await?
            .unwrap_or(fee.min_rate)
            .clamp(fee.min_rate, fee.max_rate);
        let outputs = commitment_outputs(&commitment, self.config.reward_account);
        let txid = self.bitcoin.post(&outputs, fee_rate).await?;
        let (_, tip_height) = self.bitcoin.tip().await?;
        info!(
            era,
            block = end.block_number,
            txid = to_display_hex(&txid),
            fee_rate,
            "posted commitment"
        );
        self.state.posts.insert(
            era,
            Post {
                txid: to_display_hex(&txid),
                replaced: Vec::new(),
                fee_rate,
                bumped_at: tip_height,
            },
        );
        self.save()
    }

    /// Follows a posted commitment: prove it once deep enough, bump its fee while unconfirmed,
    /// post again if every version of it conflicts with the chain.
    async fn follow(
        &mut self,
        era: u32,
        post: Post,
        tip_height: u32,
        pallet_height: u32,
        report: &mut Report,
    ) -> anyhow::Result<()> {
        let mut pending = false;
        for id in std::iter::once(&post.txid).chain(post.replaced.iter()) {
            let txid = parse_txid(id)?;
            let Some(tx) = self.bitcoin.wallet_transaction(txid).await? else {
                continue;
            };
            if let Some((block, height)) = tx.block {
                if (tx.confirmations as u32) < self.config.confirmation_depth {
                    return Ok(());
                }
                let in_pallet = self.pallet_canonical(height).await? == Some(block);
                if !in_pallet
                    || pallet_height.saturating_sub(height) + 1 < self.config.confirmation_depth
                {
                    // The header relay catches up first
                    return Ok(());
                }
                let recorded: Vec<u32> = self
                    .node
                    .storage(&encode::timestamps_at_height_key(height))
                    .await?
                    .unwrap_or_default();
                if recorded.len() as u32 >= self.config.max_timestamps_per_block
                    && !recorded.contains(&era)
                {
                    // The pallet records no more timestamps in this block: post again
                    warn!(
                        era,
                        height, "Bitcoin block full of timestamps, posting again"
                    );
                    self.state.posts.remove(&era);
                    self.save()?;
                    report.reposted.push(era);
                    return Ok(());
                }
                self.prove(era, txid, block).await?;
                report.proved.push(era);
                return Ok(());
            }
            pending |= tx.confirmations == 0;
        }
        if !pending {
            // Every version conflicts with the chain (or the wallet lost them): post again
            warn!(era, "commitment transaction gone, posting again");
            self.state.posts.remove(&era);
            self.save()?;
            return Ok(());
        }
        let fee = &self.config.fee;
        if tip_height >= post.bumped_at + fee.bump_after_blocks && post.fee_rate < fee.max_rate {
            // A replacement must also pay Bitcoin Core's incremental relay fee more
            let rate = (post.fee_rate * fee.bump_factor)
                .max(post.fee_rate + INCREMENTAL_RELAY_FEE)
                .min(fee.max_rate);
            match self.bitcoin.bump_fee(parse_txid(&post.txid)?, rate).await {
                Ok(new) => {
                    info!(
                        era,
                        txid = to_display_hex(&new),
                        rate,
                        "replaced commitment"
                    );
                    let mut replaced = post.replaced.clone();
                    replaced.push(post.txid.clone());
                    self.state.posts.insert(
                        era,
                        Post {
                            txid: to_display_hex(&new),
                            replaced,
                            fee_rate: rate,
                            bumped_at: tip_height,
                        },
                    );
                    self.save()?;
                    report.bumped.push(era);
                }
                Err(e) => warn!(era, "fee bump failed: {e:#}"),
            }
        }
        Ok(())
    }

    async fn prove(&self, era: u32, txid: Txid, block: BlockHash) -> anyhow::Result<()> {
        let txids = self.bitcoin.block_txids(block).await?;
        let index = txids
            .iter()
            .position(|t| *t == txid)
            .ok_or_else(|| anyhow!("transaction not in its block"))?;
        let proof = TimestampProof {
            block_hash: block,
            transaction: self.bitcoin.raw_transaction(txid, block).await?,
            index: index as u32,
            merkle_branch: merkle_branch(&txids, index),
        };
        match self
            .node
            .submit(&encode::submit_timestamp(self.config.pallet_index, &proof))
            .await
        {
            Ok(_) => info!(era, block = to_display_hex(&block.0), "submitted proof"),
            Err(e) => debug!(era, "proof not submitted: {e}"),
        }
        Ok(())
    }
}

/// A checkpoint for the pallet's genesis or `initialize`: `count` headers ending at `height`.
pub async fn checkpoint<B: Bitcoin>(
    bitcoin: &B,
    network: Network,
    height: u32,
    count: u32,
) -> anyhow::Result<pallet_bitcoin_timestamps::Checkpoint> {
    if count < sp_bitcoin_anchor::MTP_SPAN as u32 || count > height + 1 {
        bail!("a checkpoint has 11 to height + 1 headers");
    }
    let first = height + 1 - count;
    let mut headers = Vec::new();
    for h in first..=height {
        let hash = bitcoin
            .block_hash(h)
            .await?
            .ok_or_else(|| anyhow!("no Bitcoin block at {h}"))?;
        headers.push(RawHeader(bitcoin.header(hash).await?));
    }
    let epoch_start = height - height % sp_bitcoin_anchor::RETARGET_INTERVAL;
    let epoch_start_time = if epoch_start >= first {
        None
    } else {
        let hash = bitcoin
            .block_hash(epoch_start)
            .await?
            .ok_or_else(|| anyhow!("no Bitcoin block at {epoch_start}"))?;
        Some(sp_bitcoin_anchor::BtcHeader::from_bytes(&bitcoin.header(hash).await?).time)
    };
    Ok(pallet_bitcoin_timestamps::Checkpoint {
        network,
        height: first,
        headers,
        epoch_start_time,
    })
}
