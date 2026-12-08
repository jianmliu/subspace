//! The relayer with Bitcoin Core: a `bitcoind -regtest` started by the test, its wallet funding
//! and signing the commitments, and the farmerless development chain over JSON-RPC.
//!
//! Needs a Bitcoin Core 28 or later binary:
//!
//! ```bash
//! AIP2_BITCOIND=/path/to/bitcoind cargo test -p aip2-relayer --test bitcoin_core -- --ignored
//! ```

mod common;

use aip2_relayer::bitcoin::{Bitcoin, from_display_hex, to_display_hex};
use aip2_relayer::core_rpc::{Auth, BitcoinCore};
use common::{DevNode, free_port};
use serde_json::{Value, json};
use sp_keyring::Sr25519Keyring;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use subspace_runtime_primitives::AI3;

const USER: &str = "relayer";
const PASSWORD: &str = "relayer";

/// A `bitcoind -regtest` in a temporary directory, stopped on drop.
struct Bitcoind {
    child: Child,
    port: u16,
    _dir: tempfile::TempDir,
}

impl Bitcoind {
    fn start() -> Self {
        let path = std::env::var("AIP2_BITCOIND")
            .expect("AIP2_BITCOIND: path of a Bitcoin Core 28+ bitcoind");
        let dir = tempfile::tempdir().expect("temporary directory");
        let port = free_port();
        let child = Command::new(path)
            .args([
                "-regtest".to_string(),
                format!("-datadir={}", dir.path().display()),
                format!("-rpcport={port}"),
                format!("-port={}", free_port()),
                "-listen=0".into(),
                "-server".into(),
                format!("-rpcuser={USER}"),
                format!("-rpcpassword={PASSWORD}"),
                "-fallbackfee=0.0002".into(),
                "-printtoconsole=0".into(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("bitcoind starts");
        Self {
            child,
            port,
            _dir: dir,
        }
    }

    fn client(&self, path: &str) -> BitcoinCore {
        BitcoinCore::new(
            &format!("http://127.0.0.1:{}{path}", self.port),
            &Auth::UserPass(USER.into(), PASSWORD.into()),
        )
        .expect("client")
    }
}

impl Drop for Bitcoind {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn call(core: &BitcoinCore, method: &str, params: Vec<Value>) -> Value {
    core.request(method, params)
        .await
        .unwrap_or_else(|e| panic!("{method}: {e:#}"))
}

#[test]
#[ignore = "needs a Bitcoin Core binary: set AIP2_BITCOIND and run with --ignored"]
fn timestamps_with_bitcoin_core() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");
    rt.block_on(async {
        let bitcoind = Bitcoind::start();
        let admin = bitcoind.client("");
        let deadline = Instant::now() + Duration::from_secs(60);
        while admin.request("getblockchaininfo", vec![]).await.is_err() {
            assert!(Instant::now() < deadline, "bitcoind did not start");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        call(&admin, "createwallet", vec![json!("relayer")]).await;
        let wallet = Arc::new(bitcoind.client("/wallet/relayer"));
        let address = call(&wallet, "getnewaddress", vec![]).await;
        let mine = async |n: u32| {
            call(
                &wallet,
                "generatetoaddress",
                vec![json!(n), address.clone()],
            )
            .await;
        };
        // Spendable coinbase outputs
        mine(101).await;

        let mut dev = DevNode::start_at(&*wallet, 101).await;
        let bob = Sr25519Keyring::Bob.to_account_id();
        let before = dev.free_balance(&bob);
        let dir = tempfile::tempdir().unwrap();
        let mut relayer = dev
            .relayer(
                wallet.clone(),
                Sr25519Keyring::Bob,
                Some(dir.path().join("state.json")),
            )
            .await;

        // Until the commitment is posted; miners then leave it out of one block (a fee delta
        // that keeps it below the block's minimum), so the relayer bumps the fee with `bumpfee`
        let mut withheld = None;
        let mut bumps = 0;
        for round in 0.. {
            assert!(round < 80, "not timestamped: {:?}", relayer.state());
            let report = relayer.step().await.expect("step");
            bumps += report.bumped.len();
            if withheld.is_none()
                && let Some(post) = relayer.state().posts.get(&0)
            {
                call(
                    &wallet,
                    "prioritisetransaction",
                    vec![json!(post.txid), json!(0), json!(-100_000_000)],
                )
                .await;
                withheld = Some(post.txid.clone());
            }
            dev.produce(1).await;
            mine(1).await;
            if relayer.timestamp(0).await.unwrap().is_some() {
                break;
            }
        }
        assert_eq!(bumps, 1);
        let post = relayer.state().posts[&0].clone();
        assert_eq!(post.replaced, vec![withheld.unwrap()]);
        assert!(post.fee_rate >= 2.0, "{post:?}");
        let record = relayer.timestamp(0).await.unwrap().unwrap();
        assert_eq!(record.txid, from_display_hex(&post.txid).unwrap());
        assert!(record.timely);
        assert_eq!(record.reward_key, Some(Sr25519Keyring::Bob.public().0));

        // What Bitcoin Core mined: the commitment, then Bob's key in a 330-sat Taproot output
        let tx = call(
            &wallet,
            "getrawtransaction",
            vec![
                json!(post.txid),
                json!(true),
                json!(to_display_hex(&record.bitcoin_block_hash.0)),
            ],
        )
        .await;
        let outputs = tx["vout"].as_array().unwrap();
        let script_type = |o: &Value| o["scriptPubKey"]["type"].as_str().unwrap().to_string();
        let commitment = outputs
            .iter()
            .position(|o| script_type(o) == "nulldata")
            .expect("the commitment");
        let taproot: Vec<&Value> = outputs
            .iter()
            .filter(|o| script_type(o) == "witness_v1_taproot")
            .collect();
        // One Taproot output, Bob's, after the commitment, at 330 sats; the change is not Taproot
        assert_eq!(taproot.len(), 1, "{tx:#}");
        assert!(taproot[0]["n"].as_u64().unwrap() as usize > commitment);
        assert_eq!(
            taproot[0]["scriptPubKey"]["hex"],
            format!("5120{}", hex::encode(Sr25519Keyring::Bob.public().0))
        );
        let sats = (taproot[0]["value"].as_f64().unwrap() * 1e8).round();
        assert_eq!(sats, 330.0);
        dev.produce(1).await;
        assert_eq!(dev.free_balance(&bob), before + 10 * AI3);

        // Bitcoin reorganization: the commitment's block is invalidated and the transaction mined
        // again on a longer branch
        let (_, tip) = wallet.tip().await.unwrap();
        let height = record.bitcoin_height;
        call(
            &wallet,
            "invalidateblock",
            vec![json!(to_display_hex(&record.bitcoin_block_hash.0))],
        )
        .await;
        // To another address: a block identical to the invalidated one would be refused
        let other = call(&wallet, "getnewaddress", vec![]).await;
        call(
            &wallet,
            "generatetoaddress",
            vec![json!(tip - height + 2), other],
        )
        .await;
        let moved = wallet
            .wallet_transaction(record.txid)
            .await
            .unwrap()
            .unwrap();
        let (new_block, _) = moved.block.expect("mined again");
        assert_ne!(new_block, record.bitcoin_block_hash);
        for round in 0.. {
            assert!(round < 40, "not proved again");
            relayer.step().await.expect("step");
            dev.produce(1).await;
            mine(1).await;
            if relayer
                .timestamp(0)
                .await
                .unwrap()
                .is_some_and(|t| t.bitcoin_block_hash == new_block)
            {
                break;
            }
        }
        dev.produce(1).await;
        assert_eq!(dev.free_balance(&bob), before + 10 * AI3, "paid once");
    });
    rt.shutdown_timeout(Duration::from_secs(2));
}
