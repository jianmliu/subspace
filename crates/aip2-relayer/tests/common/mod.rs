//! Test harness: a regtest Bitcoin node with a wallet, in memory, and the farmerless development
//! chain (`subspace-test-runtime` in a `MockConsensusNode`) with its JSON-RPC server.
//!
//! The Bitcoin node mines real regtest blocks (proof of work at the regtest limit, Merkle roots,
//! median-time-past rule), so the pallet checks them as it would Bitcoin Core's. Its wallet builds
//! the commitment transactions as Bitcoin Core's would (the outputs given, then change; one input,
//! replace-by-fee), and a fee bump spends the same input again.

#![allow(dead_code)]

use aip2_relayer::bitcoin::{Bitcoin, Output, Txid, WalletTx, merkle_root, push_compact_size};
use aip2_relayer::node::Node;
use aip2_relayer::relayer::checkpoint;
use aip2_relayer::{Config, FeePolicy, Relayer};
use parity_scale_codec::Encode;
use sc_service::BasePath;
use sp_bitcoin_anchor::{BlockHash, BtcHeader, MTP_SPAN, Network, median_time_past, sha256d};
use sp_keyring::Sr25519Keyring;
use std::collections::HashMap;
use std::net::{SocketAddr, TcpListener};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use subspace_runtime_primitives::{AI3, Balance};
use subspace_test_runtime::{Runtime, RuntimeCall, SLOT_DURATION};
use subspace_test_service::{MockConsensusNode, MockConsensusNodeRpcConfig};

/// Regtest compact target: the highest allowed.
const REGTEST_BITS: u32 = 0x207f_ffff;

/// Bitcoin blocks in the relay's checkpoint (heights 0 to 10).
pub const CHECKPOINT_HEADERS: u32 = 11;

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970")
        .as_secs()
}

struct MinedBlock {
    header: BtcHeader,
    txids: Vec<Txid>,
    txs: Vec<Vec<u8>>,
}

struct WalletEntry {
    raw: Vec<u8>,
    /// The input it spends: a fee bump spends the same one
    input: [u8; 36],
    /// Its fee rate, sat/vB
    fee_rate: f64,
}

#[derive(Default)]
struct Inner {
    chain: Vec<MinedBlock>,
    mempool: Vec<(Txid, Vec<u8>)>,
    wallet: HashMap<Txid, WalletEntry>,
    /// Blocks still to be mined without the mempool, counted from when it has a transaction (a
    /// fee too low, or miners ignoring it)
    hold: u32,
    counter: u64,
    posts: u32,
    bumps: u32,
}

/// The in-memory regtest node.
pub struct Regtest {
    inner: Mutex<Inner>,
    start_time: u32,
}

fn transaction(input: &[u8; 36], outputs: &[Output]) -> Vec<u8> {
    let mut tx = 2u32.to_le_bytes().to_vec();
    push_compact_size(&mut tx, 1);
    tx.extend_from_slice(input);
    push_compact_size(&mut tx, 0);
    tx.extend_from_slice(&0xffff_fffdu32.to_le_bytes());
    push_compact_size(&mut tx, outputs.len() as u64);
    for output in outputs {
        tx.extend_from_slice(&output.value.to_le_bytes());
        push_compact_size(&mut tx, output.script_pubkey.len() as u64);
        tx.extend_from_slice(&output.script_pubkey);
    }
    tx.extend_from_slice(&0u32.to_le_bytes());
    tx
}

fn change(value: u64) -> Output {
    let mut script = vec![0x00, 0x14];
    script.extend_from_slice(&[0xcc; 20]);
    Output {
        value,
        script_pubkey: script,
    }
}

impl Inner {
    fn next(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }

    fn mtp(&self) -> u32 {
        let times: Vec<u32> = self.chain.iter().map(|b| b.header.time).collect();
        if times.len() < MTP_SPAN {
            return times.first().copied().unwrap_or(0);
        }
        let mut last = [0; MTP_SPAN];
        last.copy_from_slice(&times[times.len() - MTP_SPAN..]);
        median_time_past(&last)
    }

    fn mine_one(&mut self, start_time: u32) {
        let n = self.next();
        let coinbase = transaction(
            &{
                let mut prevout = [0u8; 36];
                prevout[32..].copy_from_slice(&u32::MAX.to_le_bytes());
                prevout[..8].copy_from_slice(&n.to_le_bytes());
                prevout
            },
            &[change(50)],
        );
        let mut txs = vec![coinbase];
        if self.hold > 0 && !self.mempool.is_empty() {
            self.hold -= 1;
        } else {
            txs.extend(self.mempool.drain(..).map(|(_, raw)| raw));
        }
        let txids: Vec<Txid> = txs
            .iter()
            .map(|raw| {
                sp_bitcoin_anchor::Transaction::parse(raw)
                    .expect("valid")
                    .txid
            })
            .collect();
        let prev = self
            .chain
            .last()
            .map(|b| b.header.block_hash())
            .unwrap_or(BlockHash([0; 32]));
        let height = self.chain.len() as u32;
        let time = (start_time + height * 60)
            .max(now_secs() as u32)
            .max(self.mtp() + 1);
        let mut header = BtcHeader {
            version: 0x2000_0000,
            prev_blockhash: prev,
            merkle_root: merkle_root(&txids),
            time,
            bits: REGTEST_BITS,
            nonce: 0,
        };
        while Network::Regtest.check_pow(&header).is_err() {
            header.nonce += 1;
        }
        self.chain.push(MinedBlock { header, txids, txs });
    }

    fn find(&self, txid: &Txid) -> Option<(usize, usize)> {
        self.chain
            .iter()
            .enumerate()
            .find_map(|(h, b)| b.txids.iter().position(|t| t == txid).map(|i| (h, i)))
    }
}

impl Regtest {
    /// A chain of the checkpoint's 11 blocks, starting an hour ago.
    pub fn new() -> Self {
        let regtest = Self {
            inner: Mutex::new(Inner::default()),
            start_time: now_secs() as u32 - 3_600,
        };
        regtest.mine(CHECKPOINT_HEADERS);
        regtest
    }

    pub fn mine(&self, blocks: u32) {
        let mut inner = self.inner.lock().unwrap();
        for _ in 0..blocks {
            inner.mine_one(self.start_time);
        }
    }

    /// The next `blocks` blocks mined while the mempool has transactions leave them out.
    pub fn hold(&self, blocks: u32) {
        self.inner.lock().unwrap().hold = blocks;
    }

    /// Replaces the blocks from `height` up by a longer branch of `blocks` blocks, the first
    /// `hold` of which leave the mempool out. Transactions of the removed blocks go back to the
    /// mempool.
    pub fn reorganize(&self, height: u32, blocks: u32, hold: u32) {
        let mut inner = self.inner.lock().unwrap();
        let removed = inner.chain.split_off(height as usize);
        assert!(
            blocks as usize > removed.len(),
            "the new branch has more work"
        );
        for block in removed {
            for (txid, raw) in block.txids.into_iter().zip(block.txs).skip(1) {
                inner.mempool.push((txid, raw));
            }
        }
        inner.hold = hold;
        for _ in 0..blocks {
            inner.mine_one(self.start_time);
        }
    }

    pub fn height(&self) -> u32 {
        self.inner.lock().unwrap().chain.len() as u32 - 1
    }

    /// Height of the block including `txid`.
    pub fn height_of(&self, txid: &Txid) -> Option<u32> {
        self.inner.lock().unwrap().find(txid).map(|(h, _)| h as u32)
    }

    /// Transactions the wallet broadcast, and fee bumps.
    pub fn wallet_activity(&self) -> (u32, u32) {
        let inner = self.inner.lock().unwrap();
        (inner.posts, inner.bumps)
    }
}

impl Bitcoin for Regtest {
    async fn tip(&self) -> anyhow::Result<(BlockHash, u32)> {
        let inner = self.inner.lock().unwrap();
        let tip = inner.chain.last().expect("blocks");
        Ok((tip.header.block_hash(), inner.chain.len() as u32 - 1))
    }

    async fn block_hash(&self, height: u32) -> anyhow::Result<Option<BlockHash>> {
        let inner = self.inner.lock().unwrap();
        Ok(inner
            .chain
            .get(height as usize)
            .map(|b| b.header.block_hash()))
    }

    async fn header(&self, hash: BlockHash) -> anyhow::Result<[u8; 80]> {
        let inner = self.inner.lock().unwrap();
        inner
            .chain
            .iter()
            .find(|b| b.header.block_hash() == hash)
            .map(|b| b.header.to_bytes())
            .ok_or_else(|| anyhow::anyhow!("unknown block"))
    }

    async fn block_txids(&self, hash: BlockHash) -> anyhow::Result<Vec<Txid>> {
        let inner = self.inner.lock().unwrap();
        inner
            .chain
            .iter()
            .find(|b| b.header.block_hash() == hash)
            .map(|b| b.txids.clone())
            .ok_or_else(|| anyhow::anyhow!("unknown block"))
    }

    async fn raw_transaction(&self, txid: Txid, block: BlockHash) -> anyhow::Result<Vec<u8>> {
        let inner = self.inner.lock().unwrap();
        let b = inner
            .chain
            .iter()
            .find(|b| b.header.block_hash() == block)
            .ok_or_else(|| anyhow::anyhow!("unknown block"))?;
        let i = b
            .txids
            .iter()
            .position(|t| *t == txid)
            .ok_or_else(|| anyhow::anyhow!("not in block"))?;
        Ok(b.txs[i].clone())
    }

    async fn wallet_transaction(&self, txid: Txid) -> anyhow::Result<Option<WalletTx>> {
        let inner = self.inner.lock().unwrap();
        let Some(entry) = inner.wallet.get(&txid) else {
            return Ok(None);
        };
        let tip = inner.chain.len() as i64 - 1;
        if let Some((h, _)) = inner.find(&txid) {
            return Ok(Some(WalletTx {
                confirmations: tip - h as i64 + 1,
                block: Some((inner.chain[h].header.block_hash(), h as u32)),
            }));
        }
        // A mined transaction spending the same input makes this one conflicted
        let conflict = inner.wallet.iter().find_map(|(other, e)| {
            (other != &txid && e.input == entry.input)
                .then(|| inner.find(other))
                .flatten()
        });
        Ok(Some(WalletTx {
            confirmations: conflict.map_or(0, |(h, _)| -(tip - h as i64 + 1)),
            block: None,
        }))
    }

    async fn post(&self, outputs: &[Output], fee_rate: f64) -> anyhow::Result<Txid> {
        let mut inner = self.inner.lock().unwrap();
        let mut input = [0u8; 36];
        input[..8].copy_from_slice(&(inner.next() | 1 << 63).to_le_bytes());
        let mut all = outputs.to_vec();
        all.push(change(1_000_000 - (fee_rate * 200.0) as u64));
        let raw = transaction(&input, &all);
        let txid = sp_bitcoin_anchor::Transaction::parse(&raw)
            .expect("valid")
            .txid;
        inner.mempool.push((txid, raw.clone()));
        inner.wallet.insert(
            txid,
            WalletEntry {
                raw,
                input,
                fee_rate,
            },
        );
        inner.posts += 1;
        Ok(txid)
    }

    async fn bump_fee(&self, txid: Txid, fee_rate: f64) -> anyhow::Result<Txid> {
        let mut inner = self.inner.lock().unwrap();
        anyhow::ensure!(
            inner.mempool.iter().any(|(t, _)| *t == txid),
            "not in the mempool"
        );
        let entry = inner.wallet.get(&txid).expect("wallet transaction");
        // BIP 125 rule 4, at Bitcoin Core's default incremental relay fee of 1 sat/vB
        anyhow::ensure!(
            fee_rate >= entry.fee_rate + 1.0,
            "insufficient fee: {fee_rate} after {}",
            entry.fee_rate
        );
        let input = entry.input;
        let parsed_outputs = {
            let tx = sp_bitcoin_anchor::Transaction::parse(&entry.raw).expect("valid");
            tx.outputs
        };
        let mut outputs: Vec<Output> = parsed_outputs
            .iter()
            .take(parsed_outputs.len() - 1)
            .map(|o| Output {
                value: o.value,
                script_pubkey: o.script_pubkey.clone(),
            })
            .collect();
        outputs.push(change(1_000_000 - (fee_rate * 200.0) as u64));
        let raw = transaction(&input, &outputs);
        let new = sp_bitcoin_anchor::Transaction::parse(&raw)
            .expect("valid")
            .txid;
        inner.mempool.retain(|(t, _)| *t != txid);
        inner.mempool.push((new, raw.clone()));
        inner.wallet.insert(
            new,
            WalletEntry {
                raw,
                input,
                fee_rate,
            },
        );
        inner.bumps += 1;
        Ok(new)
    }

    async fn fee_estimate(&self, _blocks: u32) -> anyhow::Result<Option<f64>> {
        // Like a fresh regtest node: no estimate
        Ok(None)
    }
}

pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("address")
        .port()
}

/// The development chain with its RPC server, the relay initialized from `regtest`'s
/// checkpoint, and the treasury funded for rewards.
pub struct DevNode {
    pub node: MockConsensusNode,
    pub url: String,
    nonce: u32,
    _dir: tempfile::TempDir,
}

impl DevNode {
    pub async fn start(regtest: &Regtest) -> Self {
        Self::start_at(regtest, CHECKPOINT_HEADERS - 1).await
    }

    /// The same, with the relay's checkpoint ending at `base` (11 headers).
    pub async fn start_at(bitcoin: &impl Bitcoin, base: u32) -> Self {
        let dir = tempfile::tempdir().expect("temporary directory");
        let port = free_port();
        let mut node = MockConsensusNode::run_with_rpc_options(
            tokio::runtime::Handle::current(),
            Sr25519Keyring::Alice,
            MockConsensusNodeRpcConfig {
                base_path: BasePath::new(dir.path().join("alice")),
                finalize_block_depth: None,
                private_evm: false,
                evm_owner: None,
                rpc_addr: Some(SocketAddr::from(([127, 0, 0, 1], port))),
                rpc_port: Some(port),
            },
        );
        // The chain's clock is the slot times the slot duration: start at the present, so that
        // the relay's future-time rule sees real regtest times
        node.set_next_slot(now_secs() * 1_000 / SLOT_DURATION);
        let mut dev = Self {
            node,
            url: format!("ws://127.0.0.1:{port}"),
            nonce: 0,
            _dir: dir,
        };
        let checkpoint = checkpoint(bitcoin, Network::Regtest, base, 11)
            .await
            .expect("checkpoint");
        dev.submit_signed(RuntimeCall::Sudo(pallet_sudo::Call::sudo {
            call: Box::new(RuntimeCall::BitcoinTimestamps(
                pallet_bitcoin_timestamps::Call::initialize { checkpoint },
            )),
        }))
        .await;
        dev.submit_signed(RuntimeCall::Balances(
            pallet_balances::Call::transfer_keep_alive {
                dest: subspace_test_runtime::TreasuryAccount::get().into(),
                value: 1_000 * AI3,
            },
        ))
        .await;
        dev.produce(1).await;
        dev
    }

    /// Signs `call` with Alice (sudo) and puts it in the pool.
    pub async fn submit_signed(&mut self, call: RuntimeCall) {
        let xt = self.node.construct_extrinsic(self.nonce, call);
        self.nonce += 1;
        self.node
            .submit_transaction(xt.into())
            .await
            .expect("pool accepts");
    }

    /// Produces `n` blocks with what is in the pool.
    pub async fn produce(&mut self, n: u64) {
        self.node.produce_blocks(n).await.expect("blocks");
    }

    pub fn free_balance(&self, who: &subspace_runtime_primitives::AccountId) -> Balance {
        self.node.free_balance(who.clone())
    }

    /// A relayer of this chain paying `reward_to`, with era depth 2.
    pub async fn relayer<B: Bitcoin>(
        &self,
        bitcoin: B,
        reward_to: Sr25519Keyring,
        state_path: Option<std::path::PathBuf>,
    ) -> Relayer<B> {
        self.relayer_with(bitcoin, reward_to, state_path, |_| {})
            .await
    }

    /// The same, with `tweak` applied to the configuration.
    pub async fn relayer_with<B: Bitcoin>(
        &self,
        bitcoin: B,
        reward_to: Sr25519Keyring,
        state_path: Option<std::path::PathBuf>,
        tweak: impl FnOnce(&mut Config),
    ) -> Relayer<B> {
        let mut config = Config {
            pallet_index: 15,
            confirmation_depth: 6,
            max_reorg_depth: 144,
            max_timestamps_per_block: 16,
            headers_per_call: 500,
            era_depth: 2,
            first_era: 0,
            reward_account: reward_to.public().0,
            fee: FeePolicy::default(),
            state_path,
        };
        tweak(&mut config);
        let node = Node::connect(&self.url).await.expect("node RPC");
        Relayer::new(config, node, bitcoin).expect("relayer")
    }
}

/// Encoded `RuntimeCall`, for comparing with the relayer's own encoding.
pub fn bare(call: RuntimeCall) -> Vec<u8> {
    subspace_test_runtime::UncheckedExtrinsic::new_bare(call).encode()
}

pub type TestRuntime = Runtime;

/// `sha256d`, re-exported for tests.
pub fn hash(data: &[u8]) -> [u8; 32] {
    sha256d(data)
}
