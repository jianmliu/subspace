//! Regtest headers mined on the spot, replay sources, and mock HTTP servers for the Core and
//! Esplora backends (no Bitcoin Core binary is available here).

use super::*;
use crate::testing::*;
use sp_bitcoin_anchor::AnchorError;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const T0: u32 = 1_700_000_000;

fn config() -> Config {
    Config {
        anchor_lag: 3_600,
        poll_interval: Duration::from_millis(10),
        ..Config::regtest()
    }
}

/// Checkpoint (heights 0..=10) and `n` more headers on it, 600 s apart.
fn regtest_main(n: usize) -> (Checkpoint, Vec<BtcHeader>) {
    let cp = regtest_checkpoint(T0);
    let tip = cp.headers.last().unwrap();
    let rest = regtest_chain(tip.block_hash(), n, tip.time + 600, 600, 0);
    (cp, rest)
}

fn all_headers(cp: &Checkpoint, rest: &[BtcHeader]) -> Vec<BtcHeader> {
    cp.headers.iter().chain(rest).copied().collect()
}

fn follower(cp: Checkpoint, sources: Vec<Arc<dyn HeaderSource>>) -> BitcoinFollower {
    BitcoinFollower::new(config(), cp, sources).unwrap()
}

#[test]
fn header_rules_regtest() {
    let (cp, rest) = regtest_main(5);
    let mut chain = HeaderChain::new(Network::Regtest, cp.clone()).unwrap();
    let now = u64::from(T0) + 100_000;
    for h in &rest {
        assert!(matches!(
            chain.insert(*h, now),
            Ok(chain::Inserted::Added(_))
        ));
    }
    assert_eq!(chain.insert(rest[0], now), Ok(chain::Inserted::Known));
    let parent = rest.last().unwrap();
    let good = mine_regtest(parent.block_hash(), parent.time + 600, 9);

    let mut bad = good;
    bad.bits = 0x1d00_ffff;
    assert_eq!(chain.insert(bad, now), Err(HeaderError::BadBits));

    let mut bad = good;
    bad.version = 0;
    assert_eq!(chain.insert(bad, now), Err(HeaderError::BadVersion));

    // A nonce whose hash misses regtest's target.
    let mut bad = good;
    while has_pow(&bad) {
        bad.nonce += 1;
    }
    assert_eq!(chain.insert(bad, now), Err(HeaderError::InsufficientWork));

    // MTP of the parent is the parent's time minus 5 × 600: equal is too old.
    let mtp = parent.time - 5 * 600;
    let old = mine_regtest(parent.block_hash(), mtp, 9);
    assert_eq!(chain.insert(old, now), Err(HeaderError::TimeTooOld));
    let ok = mine_regtest(parent.block_hash(), mtp + 1, 9);
    assert!(chain.insert(ok, now).is_ok());

    let future = mine_regtest(parent.block_hash(), (now + 7_201) as u32, 10);
    assert_eq!(chain.insert(future, now), Err(HeaderError::TimeTooNew));
    let future = mine_regtest(parent.block_hash(), (now + 7_200) as u32, 10);
    assert!(chain.insert(future, now).is_ok());

    let orphan = mine_regtest(BlockHash([7; 32]), parent.time + 600, 0);
    assert_eq!(chain.insert(orphan, now), Err(HeaderError::UnknownParent));

    // A fork inside the checkpoint.
    let below = mine_regtest(cp.headers[5].block_hash(), cp.headers[5].time + 1, 3);
    assert_eq!(
        chain.insert(below, now),
        Err(HeaderError::ForksBelowCheckpoint)
    );
}

fn has_pow(h: &BtcHeader) -> bool {
    chain::has_proof_of_work(Network::Regtest, h)
}

#[test]
fn checkpoint_errors() {
    let cp = regtest_checkpoint(T0);
    let mut short = cp.clone();
    short.headers.truncate(10);
    assert_eq!(
        HeaderChain::new(Network::Regtest, short).err(),
        Some(CheckpointError::TooShort)
    );
    let mut unlinked = cp.clone();
    unlinked.headers.swap(3, 4);
    assert_eq!(
        HeaderChain::new(Network::Regtest, unlinked).err(),
        Some(CheckpointError::NotLinked)
    );
    // Regtest headers do not meet mainnet's limit.
    assert_eq!(
        HeaderChain::new(Network::Mainnet, cp).err(),
        Some(CheckpointError::InsufficientWork)
    );
}

#[tokio::test]
async fn sync_then_reorg() {
    let (cp, rest) = regtest_main(30);
    let src = Arc::new(ReplaySource::new("replay", 0, &all_headers(&cp, &rest)));
    src.set_visible_tip(25);
    let f = follower(cp, vec![src.clone()]);
    let mut events = f.subscribe();

    let r = f.poll_once().await;
    assert_eq!(r.added, 15);
    assert_eq!(f.best_tip().0, 25);
    assert_eq!(events.try_recv().unwrap().disconnected, vec![]);
    src.set_visible_tip(40);
    f.poll_once().await;
    assert_eq!(f.best_tip(), (40, rest[29].block_hash()));
    assert!(matches!(
        f.status(u64::from(T0)),
        Status::Synced { height: 40, .. }
    ));
    events.try_recv().unwrap();

    // Bitcoin reorganizes: 5 blocks above 35 replaced by 8 (more work).
    let fork = &rest[24]; // height 35
    let new = regtest_chain(fork.block_hash(), 8, fork.time + 601, 600, 1);
    src.reorg(35, &new);
    let r = f.poll_once().await;
    let c = r.change.unwrap();
    assert_eq!(c.fork_height, 35);
    assert_eq!(c.reorg_depth(), 5);
    assert_eq!(c.old_tip.0, 40);
    assert_eq!(c.new_tip, (43, new[7].block_hash()));
    assert_eq!(
        c.disconnected.iter().map(|d| d.0).collect::<Vec<_>>(),
        vec![36, 37, 38, 39, 40]
    );
    assert_eq!(events.try_recv().unwrap(), c);
    // The old branch is kept; 5 blocks is not a split.
    assert_eq!(f.chain_tips().len(), 1);
    assert!(f.splits().is_empty());
    assert!(f.header_by_hash(&rest[29].block_hash()).is_some());
    assert_eq!(f.header_at(36), Some(new[0]));

    // An anchor on the replaced branch is invalid for this node, but only that.
    let t = u64::from(rest[25].time) + 3_600 + 1_000_000;
    let e = f
        .check_anchor(
            AnchorRef {
                height: 36,
                hash: rest[25].block_hash(),
            },
            t,
            true,
        )
        .unwrap_err();
    assert_eq!(e, AnchorCheckError::NotOnBestChain);
    assert!(!e.is_hold());
}

#[tokio::test]
async fn anchor_service_regtest() {
    let (cp, rest) = regtest_main(30); // tip 40, MTP(h) = T0 + 600 (h − 5) for h ≥ 10
    let src = Arc::new(ReplaySource::new("replay", 0, &all_headers(&cp, &rest)));
    let f = follower(cp, vec![src]);
    f.poll_once().await;
    let mtp = |h: u32| u64::from(T0) + 600 * u64::from(h - 5);
    let lag = 3_600;
    let hash = |h: u32| f.chain().best_hash_at(h).unwrap();

    // T − Δ just above MTP(20): the anchor is 21.
    let t = mtp(20) + 1 + lag;
    let a = AnchorRef {
        height: 21,
        hash: hash(21),
    };
    assert_eq!(f.anchor(t), AnchorStatus::Usable(a));
    assert_eq!(f.check_anchor(a, t, true), Ok(()));
    // The same claim, but with a mismatched hash or height.
    let e = f
        .check_anchor(
            AnchorRef {
                height: 22,
                hash: hash(21),
            },
            t,
            true,
        )
        .unwrap_err();
    assert_eq!(e, AnchorCheckError::WrongHeight);
    let e = f
        .check_anchor(
            AnchorRef {
                height: 22,
                hash: hash(22),
            },
            t,
            true,
        )
        .unwrap_err();
    assert_eq!(e, AnchorCheckError::Rule(AnchorError::NotLowest));
    let e = f
        .check_anchor(
            AnchorRef {
                height: 20,
                hash: hash(20),
            },
            t,
            true,
        )
        .unwrap_err();
    assert_eq!(e, AnchorCheckError::Rule(AnchorError::DoesNotCross));
    let e = f
        .check_anchor(
            AnchorRef {
                height: 5,
                hash: BlockHash([1; 32]),
            },
            t,
            true,
        )
        .unwrap_err();
    assert!(e.is_hold());

    // Anchor at 39 with tip 40: two confirmations, so producers wait; verifiers hold.
    let t = mtp(38) + 1 + lag;
    let a = AnchorRef {
        height: 39,
        hash: hash(39),
    };
    assert_eq!(f.anchor(t), AnchorStatus::Unconfirmed(a));
    let e = f.check_anchor(a, t, true).unwrap_err();
    assert_eq!(e, AnchorCheckError::Rule(AnchorError::Unconfirmed));
    assert!(e.is_hold());
    // Archived blocks skip the confirmation condition.
    assert_eq!(f.check_anchor(a, t, false), Ok(()));

    // Nothing crosses yet.
    assert_eq!(f.anchor(mtp(40) + lag), AnchorStatus::NotYet);
    // Below the store's first MTP.
    assert_eq!(f.anchor(mtp(10) - 1 + lag), AnchorStatus::WindowTooShort);
}

/// Two header-only sources on branches that fork at height 20.
fn split_setup(
    best_len: usize,
    branch_len: usize,
) -> (BitcoinFollower, Vec<BtcHeader>, Vec<BtcHeader>, Checkpoint) {
    let (cp, rest) = regtest_main(10 + best_len); // fork point: height 20 = rest[9]
    let fork = rest[9];
    let branch = regtest_chain(fork.block_hash(), branch_len, fork.time + 601, 600, 7);
    let mut b_headers = all_headers(&cp, &rest[..10]);
    b_headers.extend(&branch);
    let a = Arc::new(ReplaySource::new("a", 0, &all_headers(&cp, &rest)));
    let b = Arc::new(ReplaySource::new("b", 0, &b_headers));
    let f = follower(cp.clone(), vec![a, b]);
    (f, rest, branch, cp)
}

#[tokio::test]
async fn split_thresholds() {
    // 5 blocks past the fork point: not a split, whatever the work.
    let (f, ..) = split_setup(10, 5);
    f.poll_once().await;
    assert_eq!(f.chain_tips().len(), 1);
    assert!(f.splits().is_empty());
    // 6 blocks against 30: 1/5 of the work: not a split.
    let (f, ..) = split_setup(30, 6);
    f.poll_once().await;
    assert!(f.splits().is_empty());
    // 8 blocks against 30: above 1/4.
    let (f, ..) = split_setup(30, 8);
    f.poll_once().await;
    let s = f.splits();
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].branch.fork_height, 20);
    assert_eq!(s[0].branch.length, 8);
    assert!((s[0].work_ratio - 8.0 / 30.0).abs() < 1e-9);
}

#[tokio::test]
async fn split_halts_authoring_until_checkpoint() {
    let (f, rest, _branch, _) = split_setup(12, 10);
    f.poll_once().await;
    // Header-only: the best chain is the one with more work.
    assert_eq!(f.best_tip(), (32, rest[21].block_hash()));
    let s = match f.status(0) {
        Status::Split(s) => s,
        other => panic!("{other:?}"),
    };
    assert_eq!(s.branch.fork_height, 20);
    // While T − Δ is below the fork point's MTP, anchors lie on the shared chain.
    let lag = f.config().anchor_lag;
    let t_split = u64::from(s.fork_mtp) - 1 + lag;
    assert!(matches!(f.status(t_split), Status::Split(_)));
    assert!(matches!(f.anchor(t_split), AnchorStatus::Usable(a) if a.height <= 20));
    // Header-only without the opt-out never authors.
    assert_eq!(
        f.authoring_allowed(t_split),
        Err(AuthoringBlocked::HeaderOnly)
    );
    let t_halt = u64::from(s.fork_mtp) + lag;
    assert!(matches!(f.status(t_halt), Status::Halted(_)));
    assert!(matches!(f.anchor(t_halt), AnchorStatus::Halted(_)));

    let mut cfg = f.config().clone();
    cfg.unsafe_header_only = true;
    let f2 = BitcoinFollower::from_chain(cfg, f.chain().clone(), vec![]);
    assert_eq!(f2.authoring_allowed(t_split), Ok(()));
    assert!(matches!(
        f2.authoring_allowed(t_halt),
        Err(AuthoringBlocked::Halted(_))
    ));

    // Governance picks the best chain's branch.
    assert!(f.set_checkpoint(25, rest[14].block_hash()).await);
    assert!(f.splits().is_empty());
    assert!(matches!(f.status(t_halt), Status::Synced { .. }));
    assert!(matches!(f.anchor(t_halt), AnchorStatus::Usable(_)));
    assert!(f.chain_tips()[0].excluded);
}

#[tokio::test]
async fn checkpoint_can_pick_the_lighter_branch() {
    let (f, _rest, branch, _) = split_setup(12, 10);
    f.poll_once().await;
    assert!(f.set_checkpoint(23, branch[2].block_hash()).await);
    assert_eq!(f.best_tip(), (30, branch[9].block_hash()));
    assert!(f.splits().is_empty());
    // Polling again does not move back to the heavier, excluded branch.
    f.poll_once().await;
    assert_eq!(f.best_tip(), (30, branch[9].block_hash()));
}

#[tokio::test]
async fn validating_source_overrides_most_work() {
    // Core's active chain: 10 blocks past height 20. A branch with more work that Core found
    // invalid: 14 blocks past 20.
    let (cp, rest) = regtest_main(20);
    let fork = rest[9];
    let invalid = regtest_chain(fork.block_hash(), 14, fork.time + 601, 600, 5);
    let core = Arc::new(ReplaySource::new("core", 0, &all_headers(&cp, &rest)));
    core.set_validating(true);
    core.add_branch(20, &invalid, TipStatus::Invalid);
    let f = follower(cp.clone(), vec![core.clone()]);
    f.poll_once().await;
    assert!(f.is_validating());
    assert_eq!(f.best_tip(), (30, rest[19].block_hash()));
    let tips = f.chain_tips();
    assert_eq!(tips.len(), 1);
    assert!(tips[0].invalid);
    assert_eq!(tips[0].length, 14);
    // An invalid branch with more work is a split (AIP-2 Section 3).
    let s = f.splits();
    assert_eq!(s.len(), 1);
    assert!(s[0].work_ratio > 1.0);
    // Without the validating source's view, header-only would follow the invalid branch.
    let mut header_only = HeaderChain::new(Network::Regtest, cp).unwrap();
    for h in rest[..10].iter().chain(&invalid).chain(&rest[10..]) {
        header_only.insert(*h, u64::MAX).unwrap();
    }
    header_only.select_best();
    assert_eq!(header_only.best_tip(), (34, invalid[13].block_hash()));
}

#[tokio::test]
async fn behind_and_down() {
    let (cp, rest) = regtest_main(30);
    let src = Arc::new(ReplaySource::new("replay", 0, &all_headers(&cp, &rest)));
    let mut cfg = config();
    cfg.max_headers_per_poll = 10;
    let f = BitcoinFollower::new(cfg, cp, vec![src.clone()]).unwrap();
    assert_eq!(
        f.status(0),
        Status::Behind {
            local: 10,
            remote: None
        }
    );
    f.poll_once().await;
    assert_eq!(
        f.status(0),
        Status::Behind {
            local: 20,
            remote: Some(40)
        }
    );
    f.poll_once().await;
    f.poll_once().await;
    assert!(matches!(f.status(0), Status::Synced { height: 40, .. }));
    src.set_down(true);
    let r = f.poll_once().await;
    assert_eq!(r.errors.len(), 1);
    assert_eq!(
        f.status(0),
        Status::Behind {
            local: 40,
            remote: None
        }
    );
    assert_eq!(f.source_stats()["replay"].errors, 1);
}

#[tokio::test]
async fn bad_source_is_counted_and_others_used() {
    let (cp, rest) = regtest_main(20);
    let mut forged = all_headers(&cp, &rest);
    // From height 15 on, a chain with a header that misses its target (re-linked so that only
    // proof of work fails).
    let mut prev = forged[14].block_hash();
    for (i, h) in forged.iter_mut().enumerate().skip(15) {
        h.prev_blockhash = prev;
        if i == 15 {
            while has_pow(h) {
                h.nonce += 1;
            }
        } else {
            h.nonce = 0;
            while !has_pow(h) {
                h.nonce += 1;
            }
        }
        prev = h.block_hash();
    }
    let bad = Arc::new(ReplaySource::new("bad", 0, &forged));
    let good = Arc::new(ReplaySource::new("good", 0, &all_headers(&cp, &rest)));
    let f = follower(cp, vec![bad, good]);
    f.poll_once().await;
    assert_eq!(f.best_tip(), (30, rest[19].block_hash()));
    let stats = f.source_stats();
    assert_eq!(stats["bad"].rejected, 1);
    assert_eq!(stats["bad"].added, 4);
    assert_eq!(stats["good"].rejected, 0);
}

#[tokio::test]
async fn store_round_trip_and_pruning() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("btc-headers.scale");
    let (cp, rest) = regtest_main(60);
    let src = Arc::new(ReplaySource::new("replay", 0, &all_headers(&cp, &rest)));
    src.set_visible_tip(50);
    let mut cfg = config();
    cfg.keep_depth = 30;
    let f = BitcoinFollower::with_file_store(cfg.clone(), cp.clone(), vec![src.clone()], &path)
        .unwrap();
    f.poll_once().await;
    assert_eq!(f.best_tip().0, 50);
    assert_eq!(f.chain().base_height(), 20);
    assert_eq!(f.chain().len(), 31);
    // A side branch, so that the snapshot carries one.
    let fork = rest[34]; // height 45
    let side = regtest_chain(fork.block_hash(), 2, fork.time + 601, 600, 3);
    f.chain.write().insert(side[0], u64::MAX).unwrap();
    f.chain.write().insert(side[1], u64::MAX).unwrap();
    f.save().unwrap();

    // Resume with no sources at all.
    let g = BitcoinFollower::with_file_store(cfg.clone(), cp.clone(), vec![], &path).unwrap();
    assert_eq!(g.best_tip(), f.best_tip());
    assert_eq!(g.chain().base_height(), 20);
    assert_eq!(g.chain().len(), f.chain().len());
    assert_eq!(g.chain_tips().len(), 1);
    assert_eq!(g.chain().mtps().1[20..], f.chain().mtps().1[30..]);
    // And keep following.
    let h = BitcoinFollower::with_file_store(cfg, cp, vec![src.clone()], &path).unwrap();
    src.set_visible_tip(70);
    h.poll_once().await;
    assert_eq!(h.best_tip(), (70, rest[59].block_hash()));
    assert!(chain::decode_snapshot(&std::fs::read(&path).unwrap()).is_some());
    assert!(chain::decode_snapshot(&[1, 2, 3]).is_none());
    let (key, value) = h.aux_snapshot();
    assert_eq!(key, AUX_KEY);
    assert!(chain::decode_snapshot(&value).is_some());
}

// ---- Mock HTTP servers ----

type Handler = Arc<dyn Fn(&str, &str, &str, Option<&str>) -> (u16, String) + Send + Sync>;

/// A minimal HTTP/1.1 server: handler(method, path, body, authorization header).
async fn serve(handler: Handler) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let handler = handler.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                loop {
                    let head_end = loop {
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                        let mut chunk = [0u8; 4096];
                        let n = sock.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    };
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                    let mut lines = head.lines();
                    let mut first = lines.next().unwrap().split(' ');
                    let (method, path) = (first.next().unwrap(), first.next().unwrap());
                    let mut len = 0;
                    let mut auth = None;
                    for l in lines {
                        let lower = l.to_ascii_lowercase();
                        if let Some(v) = lower.strip_prefix("content-length:") {
                            len = v.trim().parse().unwrap();
                        }
                        if lower.starts_with("authorization:") {
                            auth = Some(l["authorization:".len()..].trim().to_string());
                        }
                    }
                    while buf.len() < head_end + len {
                        let mut chunk = [0u8; 4096];
                        let n = sock.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let body = String::from_utf8_lossy(&buf[head_end..head_end + len]).to_string();
                    buf.drain(..head_end + len);
                    let (code, out) = handler(method, path, &body, auth.as_deref());
                    let resp = format!(
                        "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{out}",
                        out.len()
                    );
                    if sock.write_all(resp.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    format!("http://{addr}")
}

/// Bitcoin Core's RPC over a set of headers: `chain` is the active chain from height 0.
fn core_handler(
    chain: Vec<BtcHeader>,
    branch: Vec<(u32, BtcHeader)>,
    ibd: Arc<AtomicBool>,
) -> Handler {
    Arc::new(move |method, _path, body, auth| {
        // user:pass base64
        if auth != Some("Basic dXNlcjpwYXNz") {
            return (401, String::new());
        }
        assert_eq!(method, "POST");
        let req: serde_json::Value = serde_json::from_str(body).unwrap();
        let id = req["id"].clone();
        let ok = |v: serde_json::Value| (200, json(&id, v, None));
        let err =
            |code: i64, msg: &str| (500, json(&id, serde_json::Value::Null, Some((code, msg))));
        let find = |hash: &str| {
            chain
                .iter()
                .copied()
                .chain(branch.iter().map(|b| b.1))
                .find(|h| display_hash(&h.block_hash()) == hash)
        };
        match req["method"].as_str().unwrap() {
            "getblockchaininfo" => ok(serde_json::json!({
                "chain": "regtest",
                "blocks": chain.len() - 1,
                "bestblockhash": display_hash(&chain.last().unwrap().block_hash()),
                "initialblockdownload": ibd.load(Ordering::Relaxed),
            })),
            "getblockhash" => match chain.get(req["params"][0].as_u64().unwrap() as usize) {
                Some(h) => ok(display_hash(&h.block_hash()).into()),
                None => err(-8, "Block height out of range"),
            },
            "getblockheader" => {
                assert_eq!(req["params"][1], false);
                match find(req["params"][0].as_str().unwrap()) {
                    Some(h) => ok(hex::encode(h.to_bytes()).into()),
                    None => err(-5, "Block not found"),
                }
            }
            "getchaintips" => {
                let mut tips = vec![serde_json::json!({
                    "height": chain.len() - 1,
                    "hash": display_hash(&chain.last().unwrap().block_hash()),
                    "branchlen": 0,
                    "status": "active",
                })];
                if let Some((h, last)) = branch.last() {
                    tips.push(serde_json::json!({
                        "height": h,
                        "hash": display_hash(&last.block_hash()),
                        "branchlen": branch.len(),
                        "status": "invalid",
                    }));
                }
                ok(serde_json::Value::Array(tips))
            }
            m => err(-32601, &format!("Method not found: {m}")),
        }
    })
}

fn json(id: &serde_json::Value, result: serde_json::Value, error: Option<(i64, &str)>) -> String {
    serde_json::json!({
        "result": result,
        "error": error.map(|(code, message)| serde_json::json!({"code": code, "message": message})),
        "id": id,
    })
    .to_string()
}

#[tokio::test]
async fn core_rpc_backend_on_a_mock_server() {
    let (cp, rest) = regtest_main(30);
    let fork = rest[14]; // height 25
    let invalid = regtest_chain(fork.block_hash(), 8, fork.time + 601, 600, 4);
    let branch = invalid
        .iter()
        .enumerate()
        .map(|(i, h)| (26 + i as u32, *h))
        .collect();
    let ibd = Arc::new(AtomicBool::new(true));
    let url = serve(core_handler(all_headers(&cp, &rest), branch, ibd.clone())).await;
    let auth = Some(("user".to_string(), "pass".to_string()));
    let core = Arc::new(CoreRpcSource::new(&url, auth, Duration::from_secs(5)));
    assert!(core.is_validating());
    assert!(matches!(core.tip().await, Err(SourceError::NotReady(_))));
    ibd.store(false, Ordering::Relaxed);
    assert_eq!(core.tip().await.unwrap(), (40, rest[29].block_hash()));
    assert_eq!(core.hash_at(41).await, Err(SourceError::NotFound));
    assert_eq!(
        core.header(&BlockHash([3; 32])).await,
        Err(SourceError::NotFound)
    );
    let tips = core.chain_tips().await.unwrap();
    assert_eq!(tips[1].status, TipStatus::Invalid);

    let f = follower(cp, vec![core]);
    let r = f.poll_once().await;
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!(f.best_tip(), (40, rest[29].block_hash()));
    let b = f.chain_tips();
    assert_eq!(b.len(), 1);
    assert!(b[0].invalid);
    // 8 invalid blocks past the fork, 15 valid: 8/15 > 1/4.
    assert_eq!(f.splits().len(), 1);
    assert_eq!(f.authoring_allowed(0), Ok(()));

    let wrong = Arc::new(CoreRpcSource::new(
        &url,
        Some(("user".into(), "nope".into())),
        Duration::from_secs(5),
    ));
    assert!(matches!(wrong.tip().await, Err(SourceError::Transport(_))));
}

#[tokio::test]
async fn esplora_backend_on_a_mock_server() {
    let (cp, rest) = regtest_main(20);
    let chain = all_headers(&cp, &rest);
    let handler: Handler = Arc::new(move |method, path, _body, _auth| {
        assert_eq!(method, "GET");
        let tip = chain.len() - 1;
        if path == "/api/blocks/tip/hash" {
            return (200, display_hash(&chain[tip].block_hash()));
        }
        if let Some(h) = path.strip_prefix("/api/block-height/") {
            return match chain.get(h.parse::<usize>().unwrap()) {
                Some(h) => (200, display_hash(&h.block_hash())),
                None => (404, "Block not found".into()),
            };
        }
        if let Some(rest) = path.strip_prefix("/api/block/") {
            let (hash, what) = rest.split_once('/').unwrap();
            return match chain
                .iter()
                .position(|h| display_hash(&h.block_hash()) == hash)
            {
                Some(i) if what == "header" => (200, hex::encode(chain[i].to_bytes())),
                Some(i) if what == "status" => (
                    200,
                    format!(r#"{{"in_best_chain":true,"height":{i},"next_best":null}}"#),
                ),
                _ => (404, "Block not found".into()),
            };
        }
        (404, String::new())
    });
    let url = serve(handler).await;
    let esplora = Arc::new(EsploraSource::new(
        &format!("{url}/api/"),
        Duration::from_secs(5),
    ));
    assert!(!esplora.is_validating());
    assert_eq!(esplora.hash_at(99).await, Err(SourceError::NotFound));
    let f = follower(cp, vec![esplora]);
    let r = f.poll_once().await;
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!(f.best_tip(), (30, rest[19].block_hash()));
    assert!(matches!(f.status(0), Status::Synced { height: 30, .. }));
    assert_eq!(f.authoring_allowed(0), Err(AuthoringBlocked::HeaderOnly));
}
