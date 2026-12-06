//! drand's HTTP API: `GET {relay}/{chain_hash}/public/{round|latest}`.

use crate::{Relay, RelayError};
use sp_beacon::BeaconEntry;
use std::time::Duration;

#[derive(serde::Deserialize)]
struct Response {
    round: u64,
    signature: String,
}

/// A drand HTTP relay.
pub struct HttpRelay {
    name: String,
    url_prefix: String,
    client: reqwest::Client,
}

impl HttpRelay {
    /// A relay at `base` (for example `https://api.drand.sh`) for the chain `chain_hash`.
    pub fn new(base: &str, chain_hash: &[u8; 32], timeout: Duration) -> Self {
        let name = base
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .to_string();
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .user_agent("autonomys-beacon-poc/0.1")
            .build()
            .expect("static client configuration");
        Self {
            name,
            url_prefix: format!(
                "{}/{}/public/",
                base.trim_end_matches('/'),
                hex::encode(chain_hash)
            ),
            client,
        }
    }
}

#[async_trait::async_trait]
impl Relay for HttpRelay {
    fn name(&self) -> &str {
        &self.name
    }

    async fn fetch(&self, round: Option<u64>) -> Result<BeaconEntry, RelayError> {
        let url = match round {
            Some(r) => format!("{}{r}", self.url_prefix),
            None => format!("{}latest", self.url_prefix),
        };
        let resp = self
            .client
            .get(&url)
            .send()
            .await
            .map_err(|e| RelayError::Transport(e.to_string()))?;
        let status = resp.status();
        // drand answers a future round with 425 Too Early (older relays: 404 or 500)
        if status.as_u16() == 425 || status.as_u16() == 404 {
            return Err(RelayError::NotYet);
        }
        if !status.is_success() {
            return Err(RelayError::Transport(format!("HTTP {status}")));
        }
        let body: Response = resp
            .json()
            .await
            .map_err(|e| RelayError::Malformed(e.to_string()))?;
        let sig = hex::decode(&body.signature).map_err(|e| RelayError::Malformed(e.to_string()))?;
        let signature: [u8; 48] = sig
            .try_into()
            .map_err(|_| RelayError::Malformed("signature length".into()))?;
        Ok(BeaconEntry {
            round: body.round,
            signature,
        })
    }
}
