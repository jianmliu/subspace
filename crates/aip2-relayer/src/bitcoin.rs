//! What the relayer needs from Bitcoin, and the transaction and Merkle helpers around it.
//!
//! Hashes are in internal byte order (as in headers and the pallet); Bitcoin Core shows them
//! reversed.

use sp_bitcoin_anchor::{BlockHash, TimestampCommitment, sha256d};

/// A transaction id, internal byte order.
pub type Txid = [u8; 32];

/// Dust limit of a Taproot output, in satoshis.
pub const TAPROOT_DUST: u64 = 330;

/// A transaction of the wallet, as the wallet sees it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalletTx {
    /// Confirmations: 0 in the mempool, negative if it conflicts with a confirmed transaction
    pub confirmations: i64,
    /// The block that includes it, with its height
    pub block: Option<(BlockHash, u32)>,
}

/// A transaction output to create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// Value in satoshis
    pub value: u64,
    /// Locking script
    pub script_pubkey: Vec<u8>,
}

/// A Bitcoin node with a wallet.
#[allow(async_fn_in_trait)]
pub trait Bitcoin {
    /// Best block: hash and height.
    async fn tip(&self) -> anyhow::Result<(BlockHash, u32)>;
    /// Hash of the best chain's block at `height`, if any.
    async fn block_hash(&self, height: u32) -> anyhow::Result<Option<BlockHash>>;
    /// Serialized header.
    async fn header(&self, hash: BlockHash) -> anyhow::Result<[u8; 80]>;
    /// Transaction ids of a block, in order.
    async fn block_txids(&self, hash: BlockHash) -> anyhow::Result<Vec<Txid>>;
    /// A transaction of a block, serialized (with witnesses if it has any).
    async fn raw_transaction(&self, txid: Txid, block: BlockHash) -> anyhow::Result<Vec<u8>>;
    /// A wallet transaction; `None` if the wallet does not know it.
    async fn wallet_transaction(&self, txid: Txid) -> anyhow::Result<Option<WalletTx>>;
    /// Funds `outputs` (in this order, change after them), signals replace-by-fee, signs and
    /// broadcasts at `fee_rate` sat/vB.
    async fn post(&self, outputs: &[Output], fee_rate: f64) -> anyhow::Result<Txid>;
    /// Replaces a wallet transaction by one paying `fee_rate` sat/vB; returns the new id.
    async fn bump_fee(&self, txid: Txid, fee_rate: f64) -> anyhow::Result<Txid>;
    /// Fee rate estimated to confirm within `blocks`, in sat/vB.
    async fn fee_estimate(&self, blocks: u32) -> anyhow::Result<Option<f64>>;
}

impl<B: Bitcoin> Bitcoin for std::sync::Arc<B> {
    async fn tip(&self) -> anyhow::Result<(BlockHash, u32)> {
        (**self).tip().await
    }
    async fn block_hash(&self, height: u32) -> anyhow::Result<Option<BlockHash>> {
        (**self).block_hash(height).await
    }
    async fn header(&self, hash: BlockHash) -> anyhow::Result<[u8; 80]> {
        (**self).header(hash).await
    }
    async fn block_txids(&self, hash: BlockHash) -> anyhow::Result<Vec<Txid>> {
        (**self).block_txids(hash).await
    }
    async fn raw_transaction(&self, txid: Txid, block: BlockHash) -> anyhow::Result<Vec<u8>> {
        (**self).raw_transaction(txid, block).await
    }
    async fn wallet_transaction(&self, txid: Txid) -> anyhow::Result<Option<WalletTx>> {
        (**self).wallet_transaction(txid).await
    }
    async fn post(&self, outputs: &[Output], fee_rate: f64) -> anyhow::Result<Txid> {
        (**self).post(outputs, fee_rate).await
    }
    async fn bump_fee(&self, txid: Txid, fee_rate: f64) -> anyhow::Result<Txid> {
        (**self).bump_fee(txid, fee_rate).await
    }
    async fn fee_estimate(&self, blocks: u32) -> anyhow::Result<Option<f64>> {
        (**self).fee_estimate(blocks).await
    }
}

/// The outputs of a commitment transaction: the commitment, then a Taproot output whose x-only
/// key is the reward account (the pallet pays the first Taproot output after the commitment).
pub fn commitment_outputs(
    commitment: &TimestampCommitment,
    reward_account: [u8; 32],
) -> [Output; 2] {
    let mut reward_script = vec![0x51, 0x20];
    reward_script.extend_from_slice(&reward_account);
    [
        Output {
            value: 0,
            script_pubkey: commitment.to_script().to_vec(),
        },
        Output {
            value: TAPROOT_DUST,
            script_pubkey: reward_script,
        },
    ]
}

/// Appends Bitcoin's CompactSize encoding of `n`.
pub fn push_compact_size(out: &mut Vec<u8>, n: u64) {
    match n {
        0..=0xfc => out.push(n as u8),
        0xfd..=0xffff => {
            out.push(0xfd);
            out.extend_from_slice(&(n as u16).to_le_bytes());
        }
        0x1_0000..=0xffff_ffff => {
            out.push(0xfe);
            out.extend_from_slice(&(n as u32).to_le_bytes());
        }
        _ => {
            out.push(0xff);
            out.extend_from_slice(&n.to_le_bytes());
        }
    }
}

/// A version-2 transaction with no inputs and these outputs, for the wallet to fund.
pub fn unfunded_transaction(outputs: &[Output]) -> Vec<u8> {
    let mut tx = 2u32.to_le_bytes().to_vec();
    push_compact_size(&mut tx, 0);
    push_compact_size(&mut tx, outputs.len() as u64);
    for output in outputs {
        tx.extend_from_slice(&output.value.to_le_bytes());
        push_compact_size(&mut tx, output.script_pubkey.len() as u64);
        tx.extend_from_slice(&output.script_pubkey);
    }
    tx.extend_from_slice(&0u32.to_le_bytes());
    tx
}

/// Bitcoin's Merkle root of transaction ids (the last one paired with itself on odd levels).
pub fn merkle_root(txids: &[Txid]) -> Txid {
    assert!(!txids.is_empty(), "a block has a coinbase");
    let mut level = txids.to_vec();
    while level.len() > 1 {
        level = parents(&level);
    }
    level[0]
}

/// The sibling hashes from transaction `index` up to the root, as
/// `sp_bitcoin_anchor::merkle_root_from_branch` takes them.
pub fn merkle_branch(txids: &[Txid], mut index: usize) -> Vec<[u8; 32]> {
    assert!(index < txids.len());
    let mut branch = Vec::new();
    let mut level = txids.to_vec();
    while level.len() > 1 {
        let sibling = if index ^ 1 < level.len() {
            index ^ 1
        } else {
            index
        };
        branch.push(level[sibling]);
        level = parents(&level);
        index /= 2;
    }
    branch
}

fn parents(level: &[Txid]) -> Vec<Txid> {
    level
        .chunks(2)
        .map(|pair| {
            let mut buf = [0u8; 64];
            buf[..32].copy_from_slice(&pair[0]);
            buf[32..].copy_from_slice(pair.get(1).unwrap_or(&pair[0]));
            sha256d(&buf)
        })
        .collect()
}

/// Display (reversed) hex of a hash.
pub fn to_display_hex(hash: &[u8; 32]) -> String {
    let mut b = *hash;
    b.reverse();
    hex::encode(b)
}

/// A hash from display (reversed) hex.
pub fn from_display_hex(s: &str) -> anyhow::Result<[u8; 32]> {
    let mut b: [u8; 32] = hex::decode(s)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("a hash is 32 bytes: {s}"))?;
    b.reverse();
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sp_bitcoin_anchor::merkle_root_from_branch;

    fn ids(n: usize) -> Vec<Txid> {
        (0..n).map(|i| sha256d(&(i as u32).to_le_bytes())).collect()
    }

    #[test]
    fn branches_lead_to_the_root() {
        for n in 1..=17 {
            let txids = ids(n);
            let root = merkle_root(&txids);
            for (i, txid) in txids.iter().enumerate() {
                let branch = merkle_branch(&txids, i);
                assert_eq!(
                    merkle_root_from_branch(*txid, i as u32, &branch),
                    Some(root),
                    "{n} transactions, index {i}"
                );
            }
        }
    }

    #[test]
    fn real_block_merkle_root() {
        // Block 100,000: four transactions.
        let txids: Vec<Txid> = [
            "8c14f0db3df150123e6f3dbbf30f8b955a8249b62ac1d1ff16284aefa3d06d87",
            "fff2525b8931402dd09222c50775608f75787bd2b87e56995a7bdd30f79702c4",
            "6359f0868171b1d194cbee1af2f16ea598ae8fad666d9b012c8ed2b79a236ec4",
            "e9a66845e05d5abc0ad04ec80f774a7e585c6e8db975962d069a522137b80c1d",
        ]
        .iter()
        .map(|s| from_display_hex(s).unwrap())
        .collect();
        assert_eq!(
            to_display_hex(&merkle_root(&txids)),
            "f3e94742aca4b5ef85488dc37c06c3282295ffec960994b2c0d5ac2a25a95766"
        );
    }

    #[test]
    fn unfunded_transaction_layout() {
        let commitment = TimestampCommitment {
            genesis_prefix: [1, 2, 3, 4],
            block_number: 20,
            block_hash: [7; 32],
            segment_header_prefix: [9; 24],
        };
        let outputs = commitment_outputs(&commitment, [5; 32]);
        let tx = unfunded_transaction(&outputs);
        // version, no inputs, two outputs, 8 + 1 + 74 and 8 + 1 + 34 bytes, lock time
        assert_eq!(tx.len(), 4 + 1 + 1 + 83 + 43 + 4);
        assert_eq!(&tx[..6], &[2, 0, 0, 0, 0, 2]);
        assert_eq!(&tx[6..14], &[0; 8]);
        assert_eq!(tx[14], 74);
        assert_eq!(
            TimestampCommitment::from_script(&tx[15..89]),
            Some(commitment)
        );
        assert_eq!(&tx[89..97], &TAPROOT_DUST.to_le_bytes());
        assert_eq!(&tx[97..100], &[34, 0x51, 0x20]);
        assert_eq!(&tx[100..132], &[5; 32]);
    }
}
