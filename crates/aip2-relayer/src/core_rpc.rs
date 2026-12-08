//! [`Bitcoin`] over Bitcoin Core's JSON-RPC.
//!
//! Needs Bitcoin Core 28 or later (JSON-RPC 2.0 replies) and a loaded wallet: give the wallet's
//! endpoint, `http://host:port/wallet/<name>`. Transactions are funded with
//! `fundrawtransaction` (change last, replace-by-fee), signed with
//! `signrawtransactionwithwallet`, broadcast with `sendrawtransaction`, and replaced with
//! `bumpfee`.

use crate::bitcoin::{
    Bitcoin, Output, Txid, WalletTx, from_display_hex, to_display_hex, unfunded_transaction,
};
use anyhow::{Context, anyhow};
use jsonrpsee::core::client::{ClientT, Error as RpcError};
use jsonrpsee::core::params::ArrayParams;
use jsonrpsee::http_client::{HeaderMap, HeaderValue, HttpClient, HttpClientBuilder};
use jsonrpsee::rpc_params;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sp_bitcoin_anchor::BlockHash;
use std::path::Path;

/// Bitcoin Core's error code for an unknown block height (`getblockhash`).
const RPC_INVALID_PARAMETER: i32 = -8;
/// Bitcoin Core's error code for an unknown transaction (`gettransaction`).
const RPC_INVALID_ADDRESS_OR_KEY: i32 = -5;

/// A Bitcoin Core node with a wallet.
pub struct BitcoinCore {
    client: HttpClient,
}

/// Credentials for Bitcoin Core's RPC.
pub enum Auth {
    /// `rpcuser` and `rpcpassword`
    UserPass(String, String),
    /// The `.cookie` file in Bitcoin Core's data directory
    Cookie(std::path::PathBuf),
}

impl Auth {
    fn user_pass(&self) -> anyhow::Result<String> {
        match self {
            Auth::UserPass(user, pass) => Ok(format!("{user}:{pass}")),
            Auth::Cookie(path) => Ok(std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?
                .trim()
                .to_string()),
        }
    }
}

fn base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[derive(Deserialize)]
struct ChainInfo {
    blocks: u32,
    bestblockhash: String,
}

#[derive(Deserialize)]
struct Block {
    tx: Vec<String>,
}

#[derive(Deserialize)]
struct GetTransaction {
    confirmations: i64,
    blockhash: Option<String>,
    blockheight: Option<u32>,
}

#[derive(Deserialize)]
struct Funded {
    hex: String,
}

#[derive(Deserialize)]
struct Signed {
    hex: String,
    complete: bool,
}

#[derive(Deserialize)]
struct GetTransactionHex {
    hex: String,
}

#[derive(Deserialize)]
struct Psbt {
    psbt: String,
}

#[derive(Deserialize)]
struct Finalized {
    hex: Option<String>,
    complete: bool,
}

#[derive(Deserialize)]
struct FeeEstimate {
    feerate: Option<f64>,
}

fn rpc_code(error: &RpcError) -> Option<i32> {
    match error {
        RpcError::Call(e) => Some(e.code()),
        _ => None,
    }
}

impl BitcoinCore {
    /// A client of the wallet endpoint `url`.
    pub fn new(url: &str, auth: &Auth) -> anyhow::Result<Self> {
        let mut headers = HeaderMap::new();
        headers.insert(
            "Authorization",
            HeaderValue::from_str(&format!("Basic {}", base64(auth.user_pass()?.as_bytes())))?,
        );
        let client = HttpClientBuilder::default()
            .set_headers(headers)
            .build(url)
            .with_context(|| format!("Bitcoin Core at {url}"))?;
        Ok(Self { client })
    }

    /// A client authenticated by the cookie file in `datadir` (`<datadir>/.cookie`, or the
    /// network's subdirectory).
    pub fn with_cookie(url: &str, cookie: &Path) -> anyhow::Result<Self> {
        Self::new(url, &Auth::Cookie(cookie.to_path_buf()))
    }

    /// Any RPC, with positional parameters (for tools and tests).
    pub async fn request(&self, method: &str, params: Vec<Value>) -> anyhow::Result<Value> {
        let mut array = ArrayParams::new();
        for param in params {
            array.insert(param)?;
        }
        self.call_ctx(method, array).await
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: ArrayParams,
    ) -> Result<T, RpcError> {
        self.client.request(method, params).await
    }

    async fn call_ctx<T: DeserializeOwned>(
        &self,
        method: &str,
        params: ArrayParams,
    ) -> anyhow::Result<T> {
        self.call(method, params)
            .await
            .with_context(|| format!("Bitcoin Core {method}"))
    }
}

impl BitcoinCore {
    async fn send(&self, hex: String) -> anyhow::Result<Txid> {
        let txid: String = self
            .call_ctx("sendrawtransaction", rpc_params![hex])
            .await?;
        from_display_hex(&txid)
    }
}

/// What a commitment transaction names: its commitment and reward key.
type Named = (sp_bitcoin_anchor::TimestampCommitment, Option<[u8; 32]>);

fn named_by(raw: &[u8]) -> anyhow::Result<Named> {
    let tx = sp_bitcoin_anchor::Transaction::parse(raw)
        .ok_or_else(|| anyhow!("the wallet's transaction does not parse"))?;
    let (index, commitment) = tx
        .commitment()
        .ok_or_else(|| anyhow!("no commitment in the transaction"))?;
    Ok((commitment, tx.reward_key(index)))
}

fn named_by_outputs(outputs: &[Output]) -> anyhow::Result<Named> {
    let raw = crate::bitcoin::unfunded_transaction(outputs);
    // `Transaction::parse` wants an input: add an empty one
    let mut with_input = raw[..4].to_vec();
    with_input.push(1);
    with_input.extend_from_slice(&[0; 36]);
    with_input.push(0);
    with_input.extend_from_slice(&[0xff; 4]);
    with_input.extend_from_slice(&raw[5..]);
    named_by(&with_input)
}

/// Refuses to broadcast a transaction that does not name `expected`'s commitment and reward key.
fn ensure_names(raw: &[u8], expected: &Named) -> anyhow::Result<()> {
    let named = named_by(raw)?;
    if &named != expected {
        return Err(anyhow!(
            "the wallet's transaction names {named:?}, not {expected:?}; not broadcast"
        ));
    }
    Ok(())
}

impl Bitcoin for BitcoinCore {
    async fn tip(&self) -> anyhow::Result<(BlockHash, u32)> {
        let info: ChainInfo = self.call_ctx("getblockchaininfo", rpc_params![]).await?;
        Ok((
            BlockHash(from_display_hex(&info.bestblockhash)?),
            info.blocks,
        ))
    }

    async fn block_hash(&self, height: u32) -> anyhow::Result<Option<BlockHash>> {
        match self
            .call::<String>("getblockhash", rpc_params![height])
            .await
        {
            Ok(hash) => Ok(Some(BlockHash(from_display_hex(&hash)?))),
            Err(e) if rpc_code(&e) == Some(RPC_INVALID_PARAMETER) => Ok(None),
            Err(e) => Err(e).context("Bitcoin Core getblockhash"),
        }
    }

    async fn header(&self, hash: BlockHash) -> anyhow::Result<[u8; 80]> {
        let header: String = self
            .call_ctx(
                "getblockheader",
                rpc_params![to_display_hex(&hash.0), false],
            )
            .await?;
        hex::decode(header)?
            .try_into()
            .map_err(|_| anyhow!("a header is 80 bytes"))
    }

    async fn block_txids(&self, hash: BlockHash) -> anyhow::Result<Vec<Txid>> {
        let block: Block = self
            .call_ctx("getblock", rpc_params![to_display_hex(&hash.0), 1])
            .await?;
        block.tx.iter().map(|t| from_display_hex(t)).collect()
    }

    async fn raw_transaction(&self, txid: Txid, block: BlockHash) -> anyhow::Result<Vec<u8>> {
        let raw: String = self
            .call_ctx(
                "getrawtransaction",
                rpc_params![to_display_hex(&txid), false, to_display_hex(&block.0)],
            )
            .await?;
        Ok(hex::decode(raw)?)
    }

    async fn wallet_transaction(&self, txid: Txid) -> anyhow::Result<Option<WalletTx>> {
        match self
            .call::<GetTransaction>("gettransaction", rpc_params![to_display_hex(&txid)])
            .await
        {
            Ok(tx) => Ok(Some(WalletTx {
                confirmations: tx.confirmations,
                block: match (tx.blockhash, tx.blockheight) {
                    (Some(hash), Some(height)) if tx.confirmations > 0 => {
                        Some((BlockHash(from_display_hex(&hash)?), height))
                    }
                    _ => None,
                },
            })),
            Err(e) if rpc_code(&e) == Some(RPC_INVALID_ADDRESS_OR_KEY) => Ok(None),
            Err(e) => Err(e).context("Bitcoin Core gettransaction"),
        }
    }

    async fn post(&self, outputs: &[Output], fee_rate: f64) -> anyhow::Result<Txid> {
        let unfunded = hex::encode(unfunded_transaction(outputs));
        let options = json!({
            "fee_rate": fee_rate,
            "replaceable": true,
            "changePosition": outputs.len(),
            // Never a Taproot change output: the pallet pays the first Taproot output after the
            // commitment. A fee bump keeps this change address.
            "change_type": "bech32",
        });
        let funded: Funded = self
            .call_ctx("fundrawtransaction", rpc_params![unfunded, options])
            .await?;
        let signed: Signed = self
            .call_ctx("signrawtransactionwithwallet", rpc_params![funded.hex])
            .await?;
        if !signed.complete {
            return Err(anyhow!("the wallet could not sign every input"));
        }
        let raw = hex::decode(&signed.hex)?;
        ensure_names(&raw, &named_by_outputs(outputs)?)?;
        self.send(signed.hex).await
    }

    async fn bump_fee(&self, txid: Txid, fee_rate: f64) -> anyhow::Result<Txid> {
        // `psbtbumpfee` rather than `bumpfee`, which broadcasts at once: the replacement is
        // checked first, because the wallet puts its change output at a random position
        let original: GetTransactionHex = self
            .call_ctx("gettransaction", rpc_params![to_display_hex(&txid)])
            .await?;
        let named = named_by(&hex::decode(original.hex)?)?;
        let bumped: Psbt = self
            .call_ctx(
                "psbtbumpfee",
                rpc_params![to_display_hex(&txid), json!({ "fee_rate": fee_rate })],
            )
            .await?;
        let processed: Psbt = self
            .call_ctx("walletprocesspsbt", rpc_params![bumped.psbt])
            .await?;
        let finalized: Finalized = self
            .call_ctx("finalizepsbt", rpc_params![processed.psbt])
            .await?;
        let hex = match (finalized.complete, finalized.hex) {
            (true, Some(hex)) => hex,
            _ => return Err(anyhow!("the wallet could not sign the replacement")),
        };
        ensure_names(&hex::decode(&hex)?, &named)?;
        self.send(hex).await
    }

    async fn fee_estimate(&self, blocks: u32) -> anyhow::Result<Option<f64>> {
        let estimate: FeeEstimate = self
            .call_ctx("estimatesmartfee", rpc_params![blocks])
            .await?;
        // BTC per 1000 vB to sat/vB
        Ok(estimate.feerate.map(|rate| rate * 100_000.0))
    }
}

/// Reads a value from a reply (for tests).
#[doc(hidden)]
pub fn parse<T: DeserializeOwned>(value: Value) -> serde_json::Result<T> {
    serde_json::from_value(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_a_transaction_that_names_another_reward_key() {
        use crate::bitcoin::{commitment_outputs, unfunded_transaction};
        let commitment = sp_bitcoin_anchor::TimestampCommitment {
            genesis_prefix: [1; 4],
            block_number: 20,
            block_hash: [2; 32],
            segment_header_prefix: [3; 24],
        };
        let [commit, reward] = commitment_outputs(&commitment, [5; 32]);
        let mut taproot_change = vec![0x51, 0x20];
        taproot_change.extend_from_slice(&[6; 32]);
        let taproot_change = Output {
            value: 1_000,
            script_pubkey: taproot_change,
        };
        let expected = named_by_outputs(&[commit.clone(), reward.clone()]).unwrap();
        assert_eq!(expected, (commitment, Some([5; 32])));
        let signed = |outputs: &[Output]| {
            let raw = unfunded_transaction(outputs);
            let mut tx = raw[..4].to_vec();
            tx.push(1);
            tx.extend_from_slice(&[9; 36]);
            tx.push(0);
            tx.extend_from_slice(&[0xfd, 0xff, 0xff, 0xff]);
            tx.extend_from_slice(&raw[5..]);
            tx
        };
        // Change before the commitment, or after the reward output: fine
        let ok = [
            vec![taproot_change.clone(), commit.clone(), reward.clone()],
            vec![commit.clone(), reward.clone(), taproot_change.clone()],
        ];
        for outputs in ok {
            ensure_names(&signed(&outputs), &expected).unwrap();
        }
        // A Taproot change output between them would take the reward
        let wrong = signed(&[commit, taproot_change, reward]);
        assert!(ensure_names(&wrong, &expected).is_err());
    }

    #[test]
    fn base64_matches_rfc_4648() {
        for (input, output) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
            ("__cookie__:abc", "X19jb29raWVfXzphYmM="),
        ] {
            assert_eq!(base64(input.as_bytes()), output);
        }
    }

    #[test]
    fn wallet_transaction_replies() {
        // `gettransaction` in the mempool, confirmed, and conflicted (abridged Core replies)
        let mempool: GetTransaction = parse(json!({
            "amount": 0, "confirmations": 0, "txid": "00", "walletconflicts": [],
            "bip125-replaceable": "yes", "time": 1, "timereceived": 1, "details": [], "hex": ""
        }))
        .unwrap();
        assert_eq!(mempool.confirmations, 0);
        assert!(mempool.blockhash.is_none());
        let confirmed: GetTransaction = parse(json!({
            "amount": 0, "confirmations": 6,
            "blockhash": "0f9188f13cb7b2c71f2a335e3a4fc328bf5beb436012afca590b1a11466e2206",
            "blockheight": 120, "blockindex": 1, "txid": "00"
        }))
        .unwrap();
        assert_eq!(confirmed.blockheight, Some(120));
        let conflicted: GetTransaction = parse(json!({
            "amount": 0, "confirmations": -2, "txid": "00", "walletconflicts": ["11"]
        }))
        .unwrap();
        assert_eq!(conflicted.confirmations, -2);
    }

    #[test]
    fn fee_estimate_reply() {
        let estimate: FeeEstimate = parse(json!({ "feerate": 0.00012, "blocks": 36 })).unwrap();
        assert!((estimate.feerate.unwrap() * 100_000.0 - 12.0).abs() < 1e-9);
        let none: FeeEstimate =
            parse(json!({ "errors": ["Insufficient data or no feerate found"], "blocks": 0 }))
                .unwrap();
        assert!(none.feerate.is_none());
    }
}
