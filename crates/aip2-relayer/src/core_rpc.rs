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
struct Bumped {
    txid: String,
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
        let txid: String = self
            .call_ctx("sendrawtransaction", rpc_params![signed.hex])
            .await?;
        from_display_hex(&txid)
    }

    async fn bump_fee(&self, txid: Txid, fee_rate: f64) -> anyhow::Result<Txid> {
        let bumped: Bumped = self
            .call_ctx(
                "bumpfee",
                rpc_params![to_display_hex(&txid), json!({ "fee_rate": fee_rate })],
            )
            .await?;
        from_display_hex(&bumped.txid)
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
