//! Header sources (backends): Bitcoin Core's JSON-RPC, an Esplora REST API, and a replay of
//! recorded headers.

use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use sp_bitcoin_anchor::{BlockHash, BtcHeader};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Why a source did not deliver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    /// The height or hash is not known to the source.
    NotFound,
    /// The source is not ready (for example, Bitcoin Core in initial block download).
    NotReady(String),
    /// Transport or HTTP error.
    Transport(String),
    /// The response could not be parsed, or did not match the request.
    Malformed(String),
}

/// Status of a chain tip, as Bitcoin Core's `getchaintips` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TipStatus {
    /// The source's best chain.
    Active,
    /// Fully validated, but not the best chain.
    ValidFork,
    /// Headers valid, blocks not (fully) validated.
    ValidHeaders,
    /// Headers only; blocks not downloaded.
    HeadersOnly,
    /// The branch contains an invalid block.
    Invalid,
}

impl TipStatus {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "active" => Self::Active,
            "valid-fork" => Self::ValidFork,
            "valid-headers" => Self::ValidHeaders,
            "headers-only" => Self::HeadersOnly,
            "invalid" => Self::Invalid,
            _ => return None,
        })
    }
}

/// A chain tip a source knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChainTip {
    /// Height of the tip.
    pub height: u32,
    /// Hash of the tip.
    pub hash: BlockHash,
    /// Blocks between the tip and the active chain (0 for the active tip).
    pub branch_len: u32,
    /// Validation status.
    pub status: TipStatus,
}

/// A backend the follower reads Bitcoin headers from. Headers are always re-checked by the
/// follower (proof of work, linkage, retargeting, MTP); a source is trusted only for whether
/// blocks are valid, and only if [`HeaderSource::is_validating`].
#[async_trait::async_trait]
pub trait HeaderSource: Send + Sync {
    /// Name for logs and statistics.
    fn name(&self) -> &str;
    /// Whether the source validates blocks in full (Bitcoin Core): its best chain is then the
    /// most-work *valid* chain, which header checks alone cannot establish.
    fn is_validating(&self) -> bool;
    /// The source's best tip.
    async fn tip(&self) -> Result<(u32, BlockHash), SourceError>;
    /// The hash at `height` on the source's best chain.
    async fn hash_at(&self, height: u32) -> Result<BlockHash, SourceError>;
    /// The header with `hash`, on any branch the source has.
    async fn header(&self, hash: &BlockHash) -> Result<BtcHeader, SourceError>;
    /// Competing tips with their status, for split detection. Sources that do not know them
    /// return an empty list.
    async fn chain_tips(&self) -> Result<Vec<ChainTip>, SourceError> {
        Ok(Vec::new())
    }
}

fn parse_hash(s: &str) -> Result<BlockHash, SourceError> {
    let b: [u8; 32] = hex::decode(s.trim())
        .map_err(|e| SourceError::Malformed(e.to_string()))?
        .try_into()
        .map_err(|_| SourceError::Malformed("hash length".into()))?;
    Ok(BlockHash::from_display_bytes(b))
}

/// A hash as explorers and Bitcoin Core's RPC display it.
pub fn display_hash(h: &BlockHash) -> String {
    hex::encode(h.to_display_bytes())
}

fn parse_header(s: &str, expected: &BlockHash) -> Result<BtcHeader, SourceError> {
    let b: [u8; 80] = hex::decode(s.trim())
        .map_err(|e| SourceError::Malformed(e.to_string()))?
        .try_into()
        .map_err(|_| SourceError::Malformed("header length".into()))?;
    let h = BtcHeader::from_bytes(&b);
    if h.block_hash() != *expected {
        return Err(SourceError::Malformed(
            "header does not hash to the hash asked".into(),
        ));
    }
    Ok(h)
}

fn client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .user_agent("autonomys-bitcoin-follower-poc/0.1")
        .build()
        .expect("static client configuration")
}

/// Bitcoin Core over JSON-RPC: `getblockchaininfo`, `getblockhash`, `getblockheader` (raw), and
/// `getchaintips`. Validates blocks in full. New tips are found by polling; ZMQ `hashblock` is
/// not implemented in this PoC.
pub struct CoreRpcSource {
    name: String,
    url: String,
    auth: Option<(String, String)>,
    client: reqwest::Client,
    id: AtomicU64,
}

#[derive(Deserialize)]
struct RpcResponse {
    result: Option<Value>,
    error: Option<RpcError>,
}

#[derive(Deserialize)]
struct RpcError {
    code: i64,
    message: String,
}

impl CoreRpcSource {
    /// Core at `url` (for example `http://127.0.0.1:8332`) with `rpcuser`/`rpcpassword` or a
    /// cookie's contents split at `:`.
    pub fn new(url: &str, auth: Option<(String, String)>, timeout: Duration) -> Self {
        Self {
            name: format!(
                "core:{}",
                url.trim_start_matches("http://")
                    .trim_start_matches("https://")
            ),
            url: url.to_string(),
            auth,
            client: client(timeout),
            id: AtomicU64::new(0),
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, SourceError> {
        let id = self.id.fetch_add(1, Ordering::Relaxed);
        let body = json!({"jsonrpc": "1.0", "id": id, "method": method, "params": params});
        let mut req = self.client.post(&self.url).json(&body);
        if let Some((u, p)) = &self.auth {
            req = req.basic_auth(u, Some(p));
        }
        let resp = req
            .send()
            .await
            .map_err(|e| SourceError::Transport(e.to_string()))?;
        let status = resp.status();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(SourceError::Transport(format!(
                "HTTP {status}: check RPC credentials"
            )));
        }
        // Core answers RPC errors with HTTP 404/500 and a JSON body.
        let text = resp
            .text()
            .await
            .map_err(|e| SourceError::Transport(e.to_string()))?;
        let r: RpcResponse = serde_json::from_str(&text)
            .map_err(|e| SourceError::Malformed(format!("HTTP {status}: {e}")))?;
        if let Some(e) = r.error {
            // -5: block not found; -8: height out of range; -28: warming up
            return Err(match e.code {
                -5 | -8 => SourceError::NotFound,
                -28 => SourceError::NotReady(e.message),
                _ => SourceError::Transport(format!("RPC error {}: {}", e.code, e.message)),
            });
        }
        r.result
            .ok_or_else(|| SourceError::Malformed("no result".into()))
    }
}

#[async_trait::async_trait]
impl HeaderSource for CoreRpcSource {
    fn name(&self) -> &str {
        &self.name
    }

    fn is_validating(&self) -> bool {
        true
    }

    async fn tip(&self) -> Result<(u32, BlockHash), SourceError> {
        let v = self.call("getblockchaininfo", json!([])).await?;
        if v["initialblockdownload"].as_bool() == Some(true) {
            return Err(SourceError::NotReady("initial block download".into()));
        }
        let height = v["blocks"]
            .as_u64()
            .ok_or_else(|| SourceError::Malformed("blocks".into()))?;
        let hash = parse_hash(
            v["bestblockhash"]
                .as_str()
                .ok_or_else(|| SourceError::Malformed("bestblockhash".into()))?,
        )?;
        Ok((height as u32, hash))
    }

    async fn hash_at(&self, height: u32) -> Result<BlockHash, SourceError> {
        let v = self.call("getblockhash", json!([height])).await?;
        parse_hash(
            v.as_str()
                .ok_or_else(|| SourceError::Malformed("hash".into()))?,
        )
    }

    async fn header(&self, hash: &BlockHash) -> Result<BtcHeader, SourceError> {
        let v = self
            .call("getblockheader", json!([display_hash(hash), false]))
            .await?;
        parse_header(
            v.as_str()
                .ok_or_else(|| SourceError::Malformed("header".into()))?,
            hash,
        )
    }

    async fn chain_tips(&self) -> Result<Vec<ChainTip>, SourceError> {
        let v = self.call("getchaintips", json!([])).await?;
        let arr = v
            .as_array()
            .ok_or_else(|| SourceError::Malformed("getchaintips".into()))?;
        let mut out = Vec::new();
        for t in arr {
            let (Some(height), Some(hash), Some(branch_len), Some(status)) = (
                t["height"].as_u64(),
                t["hash"].as_str(),
                t["branchlen"].as_u64(),
                t["status"].as_str().and_then(TipStatus::parse),
            ) else {
                // unknown statuses (for example `unknown`) are skipped
                continue;
            };
            out.push(ChainTip {
                height: height as u32,
                hash: parse_hash(hash)?,
                branch_len: branch_len as u32,
                status,
            });
        }
        Ok(out)
    }
}

/// An Esplora REST API (as served by mempool.space and blockstream.info): `/blocks/tip/hash`,
/// `/block/{hash}/status`, `/block-height/{h}`, `/block/{hash}/header`. Header-only: it does not validate for us.
pub struct EsploraSource {
    name: String,
    base: String,
    client: reqwest::Client,
}

impl EsploraSource {
    /// An Esplora API at `base`, for example `https://mempool.space/api`.
    pub fn new(base: &str, timeout: Duration) -> Self {
        Self {
            name: base
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_end_matches('/')
                .to_string(),
            base: base.trim_end_matches('/').to_string(),
            client: client(timeout),
        }
    }

    async fn get(&self, path: &str) -> Result<String, SourceError> {
        let resp = self
            .client
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .map_err(|e| SourceError::Transport(e.to_string()))?;
        let status = resp.status();
        if status.as_u16() == 404 {
            return Err(SourceError::NotFound);
        }
        if !status.is_success() {
            return Err(SourceError::Transport(format!("HTTP {status}")));
        }
        resp.text()
            .await
            .map_err(|e| SourceError::Transport(e.to_string()))
    }
}

#[async_trait::async_trait]
impl HeaderSource for EsploraSource {
    fn name(&self) -> &str {
        &self.name
    }

    fn is_validating(&self) -> bool {
        false
    }

    async fn tip(&self) -> Result<(u32, BlockHash), SourceError> {
        // The tip's hash, then its height from the block's status: `/blocks/tip/height`
        // followed by `/block-height/{h}` can race with a new block's indexing.
        let hash = parse_hash(&self.get("/blocks/tip/hash").await?)?;
        let status: serde_json::Value = serde_json::from_str(
            &self
                .get(&format!("/block/{}/status", display_hash(&hash)))
                .await?,
        )
        .map_err(|e| SourceError::Malformed(format!("block status: {e}")))?;
        let height = status["height"]
            .as_u64()
            .ok_or_else(|| SourceError::Malformed("block status: no height".into()))?;
        Ok((height as u32, hash))
    }

    async fn hash_at(&self, height: u32) -> Result<BlockHash, SourceError> {
        parse_hash(&self.get(&format!("/block-height/{height}")).await?)
    }

    async fn header(&self, hash: &BlockHash) -> Result<BtcHeader, SourceError> {
        let text = self
            .get(&format!("/block/{}/header", display_hash(hash)))
            .await?;
        parse_header(&text, hash)
    }
}

struct ReplayState {
    /// Every header the source has, any branch.
    headers: HashMap<BlockHash, (u32, BtcHeader)>,
    /// Active chain: `active[i]` at `first_height + i`.
    active: Vec<BlockHash>,
    first_height: u32,
    /// Highest visible height of the active chain.
    visible: u32,
    extra_tips: Vec<ChainTip>,
    validating: bool,
    down: bool,
}

/// Recorded headers served as a source, for tests and replays. The visible tip can be moved
/// forward to replay time, the active chain replaced to model a reorganization, and competing
/// tips added to model `getchaintips`.
pub struct ReplaySource {
    name: String,
    state: Mutex<ReplayState>,
}

impl ReplaySource {
    /// A source whose active chain is `headers`, starting at `first_height`, all visible.
    pub fn new(name: &str, first_height: u32, headers: &[BtcHeader]) -> Self {
        let mut map = HashMap::new();
        let mut active = Vec::new();
        for (i, h) in headers.iter().enumerate() {
            let hash = h.block_hash();
            map.insert(hash, (first_height + i as u32, *h));
            active.push(hash);
        }
        Self {
            name: name.to_string(),
            state: Mutex::new(ReplayState {
                headers: map,
                visible: first_height + headers.len() as u32 - 1,
                active,
                first_height,
                extra_tips: Vec::new(),
                validating: false,
                down: false,
            }),
        }
    }

    /// Makes the source claim full validation (to model Bitcoin Core in tests).
    pub fn set_validating(&self, v: bool) {
        self.state.lock().validating = v;
    }

    /// Makes every request fail, or work again.
    pub fn set_down(&self, down: bool) {
        self.state.lock().down = down;
    }

    /// Shows the active chain up to `height` only.
    pub fn set_visible_tip(&self, height: u32) {
        let mut s = self.state.lock();
        let max = s.first_height + s.active.len() as u32 - 1;
        s.visible = height.min(max);
    }

    /// Replaces the active chain above `fork_height` with `headers` (a reorganization). The old
    /// headers stay known by hash.
    pub fn reorg(&self, fork_height: u32, headers: &[BtcHeader]) {
        let mut s = self.state.lock();
        let keep = (fork_height + 1 - s.first_height) as usize;
        s.active.truncate(keep);
        for (i, h) in headers.iter().enumerate() {
            let hash = h.block_hash();
            s.headers.insert(hash, (fork_height + 1 + i as u32, *h));
            s.active.push(hash);
        }
        s.visible = s.first_height + s.active.len() as u32 - 1;
    }

    /// Adds a competing branch after `fork_height` that the source knows with `status`.
    pub fn add_branch(&self, fork_height: u32, headers: &[BtcHeader], status: TipStatus) {
        let mut s = self.state.lock();
        for (i, h) in headers.iter().enumerate() {
            s.headers
                .insert(h.block_hash(), (fork_height + 1 + i as u32, *h));
        }
        if let Some(last) = headers.last() {
            s.extra_tips.push(ChainTip {
                height: fork_height + headers.len() as u32,
                hash: last.block_hash(),
                branch_len: headers.len() as u32,
                status,
            });
        }
    }
}

#[async_trait::async_trait]
impl HeaderSource for ReplaySource {
    fn name(&self) -> &str {
        &self.name
    }

    fn is_validating(&self) -> bool {
        self.state.lock().validating
    }

    async fn tip(&self) -> Result<(u32, BlockHash), SourceError> {
        let s = self.state.lock();
        if s.down {
            return Err(SourceError::Transport("down".into()));
        }
        Ok((s.visible, s.active[(s.visible - s.first_height) as usize]))
    }

    async fn hash_at(&self, height: u32) -> Result<BlockHash, SourceError> {
        let s = self.state.lock();
        if s.down {
            return Err(SourceError::Transport("down".into()));
        }
        if height > s.visible || height < s.first_height {
            return Err(SourceError::NotFound);
        }
        Ok(s.active[(height - s.first_height) as usize])
    }

    async fn header(&self, hash: &BlockHash) -> Result<BtcHeader, SourceError> {
        let s = self.state.lock();
        if s.down {
            return Err(SourceError::Transport("down".into()));
        }
        s.headers
            .get(hash)
            .map(|(_, h)| *h)
            .ok_or(SourceError::NotFound)
    }

    async fn chain_tips(&self) -> Result<Vec<ChainTip>, SourceError> {
        let s = self.state.lock();
        if s.down {
            return Err(SourceError::Transport("down".into()));
        }
        let mut out = vec![ChainTip {
            height: s.visible,
            hash: s.active[(s.visible - s.first_height) as usize],
            branch_len: 0,
            status: TipStatus::Active,
        }];
        out.extend(s.extra_tips.iter().copied());
        Ok(out)
    }
}
