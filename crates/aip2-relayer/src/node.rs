//! The Autonomys node over JSON-RPC (WebSocket): storage reads and unsigned extrinsics.

use anyhow::Context;
use jsonrpsee::core::client::ClientT;
use jsonrpsee::rpc_params;
use jsonrpsee::ws_client::{WsClient, WsClientBuilder};
use parity_scale_codec::Decode;
use serde::Deserialize;
use sp_core::H256;

/// A node's JSON-RPC client.
pub struct Node {
    client: WsClient,
}

#[derive(Deserialize)]
struct Header {
    number: String,
}

fn from_hex(s: &str) -> anyhow::Result<Vec<u8>> {
    hex::decode(s.trim_start_matches("0x")).context("hex")
}

impl Node {
    /// Connects to `url` (`ws://...`).
    pub async fn connect(url: &str) -> anyhow::Result<Self> {
        let client = WsClientBuilder::default()
            .max_request_size(16 * 1024 * 1024)
            .build(url)
            .await
            .with_context(|| format!("connecting to {url}"))?;
        Ok(Self { client })
    }

    /// Genesis hash.
    pub async fn genesis_hash(&self) -> anyhow::Result<H256> {
        let hash: H256 = self
            .client
            .request("chain_getBlockHash", rpc_params![0u32])
            .await
            .context("chain_getBlockHash")?;
        Ok(hash)
    }

    /// Best block number.
    pub async fn best_number(&self) -> anyhow::Result<u32> {
        let header: Header = self
            .client
            .request("chain_getHeader", rpc_params![])
            .await
            .context("chain_getHeader")?;
        u32::from_str_radix(header.number.trim_start_matches("0x"), 16).context("block number")
    }

    /// Raw storage at the best block.
    pub async fn storage_raw(&self, key: &[u8]) -> anyhow::Result<Option<Vec<u8>>> {
        let value: Option<String> = self
            .client
            .request(
                "state_getStorage",
                rpc_params![format!("0x{}", hex::encode(key))],
            )
            .await
            .context("state_getStorage")?;
        value.as_deref().map(from_hex).transpose()
    }

    /// Decoded storage at the best block.
    pub async fn storage<T: Decode>(&self, key: &[u8]) -> anyhow::Result<Option<T>> {
        self.storage_raw(key)
            .await?
            .map(|bytes| T::decode(&mut bytes.as_slice()).context("decoding storage"))
            .transpose()
    }

    /// Submits an encoded extrinsic to the node's pool; returns its hash.
    pub async fn submit(&self, extrinsic: &[u8]) -> anyhow::Result<H256> {
        let hash: H256 = self
            .client
            .request(
                "author_submitExtrinsic",
                rpc_params![format!("0x{}", hex::encode(extrinsic))],
            )
            .await?;
        Ok(hash)
    }
}
