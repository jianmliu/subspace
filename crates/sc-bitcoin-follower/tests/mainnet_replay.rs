//! The follower on 2,067 real mainnet headers (heights 975,734 to 977,800, the data of
//! `pallet-bitcoin-timestamps`' tests): sync from a checkpoint at the retarget height 975,744,
//! across the retarget at 977,760, with hashes and median times past checked against
//! `aip/aip-2-analysis/shadow/data/btc_headers_60d.json` (from mempool.space), and the anchor
//! service replayed block by block against `sp-bitcoin-anchor` on the shadow-mode data.

use sc_bitcoin_follower::chain::{RETARGET_INTERVAL, retarget_bits};
use sc_bitcoin_follower::*;
use sp_bitcoin_anchor::{AnchorLookup, BlockHash, BtcHeader, MtpWindow};
use std::collections::HashMap;
use std::sync::Arc;

const FIRST: u32 = 975_734;
const LAST: u32 = 977_800;
const DRAND_GENESIS: u64 = 1_692_803_367;
const DRAND_PERIOD: u64 = 3;

fn headers() -> Vec<BtcHeader> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../pallet-bitcoin-timestamps/testdata/headers_975734_977800.bin"
    );
    let raw = std::fs::read(path).unwrap();
    assert_eq!(raw.len(), 80 * (LAST - FIRST + 1) as usize);
    raw.as_chunks::<80>()
        .0
        .iter()
        .map(BtcHeader::from_bytes)
        .collect()
}

struct Row {
    height: u32,
    hash: BlockHash,
    time: u32,
    mtp: u32,
}

fn shadow() -> Vec<Row> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../aip/aip-2-analysis/shadow/data/btc_headers_60d.json"
    );
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    v.as_array()
        .unwrap()
        .iter()
        .map(|r| Row {
            height: r["height"].as_u64().unwrap() as u32,
            hash: BlockHash::from_display_bytes(
                hex::decode(r["hash"].as_str().unwrap())
                    .unwrap()
                    .try_into()
                    .unwrap(),
            ),
            time: r["time"].as_u64().unwrap() as u32,
            mtp: r["mtp"].as_u64().unwrap() as u32,
        })
        .collect()
}

fn setup() -> (BitcoinFollower, Arc<ReplaySource>, Vec<BtcHeader>) {
    let hs = headers();
    let cp = Checkpoint::at_retarget(FIRST, hs[..11].to_vec());
    assert_eq!(cp.tip_height() % RETARGET_INTERVAL, 0);
    let src = Arc::new(ReplaySource::new("mainnet-replay", FIRST, &hs));
    let f = BitcoinFollower::new(Config::mainnet(), cp, vec![src.clone()]).unwrap();
    (f, src, hs)
}

#[tokio::test]
async fn sync_from_checkpoint_across_a_retarget() {
    let (f, _src, hs) = setup();
    let start = std::time::Instant::now();
    let r1 = f.poll_once().await;
    // One poll fetches at most 2,016 headers: exactly up to the next retarget height.
    assert_eq!(r1.added, 2_016);
    assert_eq!(f.best_tip().0, 977_760);
    let r2 = f.poll_once().await;
    assert_eq!(r2.added, 40);
    println!(
        "synced {} real headers in {:.2} s (debug build)",
        r1.added + r2.added,
        start.elapsed().as_secs_f64()
    );
    let rows: HashMap<u32, Row> = shadow().into_iter().map(|r| (r.height, r)).collect();
    let (tip, hash) = f.best_tip();
    assert_eq!(tip, LAST);
    assert_eq!(hash, rows[&LAST].hash);
    assert!(matches!(f.status(0), Status::Synced { height: LAST, .. }));
    assert!(f.chain_tips().is_empty());
    assert!(f.splits().is_empty());

    // Every hash on the best chain and every MTP equal mempool.space's (Bitcoin Core's
    // `mediantime`).
    let chain = f.chain();
    let (first_mtp, mtps) = chain.mtps();
    assert_eq!(first_mtp, FIRST + 10);
    for h in FIRST..=LAST {
        let e = chain.best_at(h).unwrap();
        assert_eq!(e.hash, rows[&h].hash, "height {h}");
        assert_eq!(e.header.time, rows[&h].time);
        if h >= first_mtp {
            assert_eq!(mtps[(h - first_mtp) as usize], rows[&h].mtp, "MTP at {h}");
        }
    }

    // The retarget at 977,760: new bits, equal to Core's rule applied to the period.
    let i = |h: u32| (h - FIRST) as usize;
    let (parent, at) = (hs[i(977_759)], hs[i(977_760)]);
    assert_ne!(at.bits, parent.bits);
    assert_eq!(
        retarget_bits(
            Network::Mainnet,
            parent.bits,
            parent.time,
            hs[i(975_744)].time
        ),
        at.bits
    );
    let period = parent.time - hs[i(975_744)].time;
    println!(
        "retarget at 977,760: bits {:#010x} -> {:#010x}; period took {:.2} days (target 14)",
        parent.bits,
        at.bits,
        f64::from(period) / 86_400.0
    );
    // Work per block at the new difficulty, and over the synced range.
    let work = chain::work_from_bits(at.bits);
    println!(
        "work per block ≈ 2^{:.2}; chain work over the range ≈ 2^{:.2}",
        (work.low_u128() as f64).log2(),
        (chain.best_at(LAST).unwrap().chain_work.low_u128() as f64).log2()
    );
}

#[test]
fn tampered_real_headers_are_rejected() {
    let hs = headers();
    let mut chain = HeaderChain::new(
        Network::Mainnet,
        Checkpoint::at_retarget(FIRST, hs[..11].to_vec()),
    )
    .unwrap();
    let now = u64::MAX;
    let idx = |h: u32| (h - FIRST) as usize;
    for h in &hs[11..idx(977_760)] {
        chain.insert(*h, now).unwrap();
    }
    // The retarget header with the old bits.
    let mut bad = hs[idx(977_760)];
    bad.bits = hs[idx(977_759)].bits;
    assert_eq!(chain.insert(bad, now), Err(HeaderError::BadBits));
    // A changed nonce.
    let mut bad = hs[idx(977_760)];
    bad.nonce ^= 1;
    assert_eq!(chain.insert(bad, now), Err(HeaderError::InsufficientWork));
    // A changed timestamp (the hash changes, so proof of work fails first).
    let mut bad = hs[idx(977_760)];
    bad.time = 1;
    assert_eq!(chain.insert(bad, now), Err(HeaderError::InsufficientWork));
    // A non-retarget height with changed bits.
    let mut chain2 = chain.clone();
    chain2.insert(hs[idx(977_760)], now).unwrap();
    let mut bad = hs[idx(977_761)];
    bad.bits = hs[idx(977_759)].bits;
    assert_eq!(chain2.insert(bad, now), Err(HeaderError::BadBits));
    // The real header is accepted.
    assert!(chain.insert(hs[idx(977_760)], now).is_ok());
    // The clock: header 977,760 is "from the future" for a clock two hours and a second before
    // it.
    let mut chain3 = chain.clone();
    let h = hs[idx(977_761)];
    assert_eq!(
        chain3.insert(h, u64::from(h.time) - 7_201),
        Err(HeaderError::TimeTooNew)
    );
}

/// Replays Bitcoin block arrivals (arrival = running maximum of timestamps, as
/// `anchor_replay.py`), polling the follower at each new block, and compares its anchor for
/// every 30th drand round with `sp_bitcoin_anchor::anchor_height` on the shadow data.
#[tokio::test]
async fn anchor_matches_shadow_replay() {
    let (f, src, hs) = setup();
    let rows = shadow();
    let first_row = rows[0].height;
    let mtps: Vec<u32> = rows.iter().map(|r| r.mtp).collect();
    let mut arrival = HashMap::new();
    let mut m = 0;
    for (i, h) in hs.iter().enumerate() {
        m = m.max(h.time);
        arrival.insert(FIRST + i as u32, u64::from(m));
    }
    let delta = f.config().anchor_lag;
    let k = f.config().confirmations;
    // Rounds whose anchor lies above the follower's first MTP, up to the last header's arrival.
    let t_start = u64::from(hs[400].time) + delta;
    let t_end = arrival[&LAST];
    let r0 = (t_start - DRAND_GENESIS) / DRAND_PERIOD;
    let r1 = (t_end - DRAND_GENESIS) / DRAND_PERIOD;
    let mut visible = 0;
    let (mut usable, mut unconfirmed, mut not_yet) = (0, 0, 0);
    let mut depths = Vec::new();
    for r in (r0..r1).step_by(30) {
        let t = DRAND_GENESIS + DRAND_PERIOD * r;
        // tip known at T(r)
        let mut tip = visible.max(FIRST + 10);
        while tip < LAST && arrival[&(tip + 1)] <= t {
            tip += 1;
        }
        if tip != visible {
            src.set_visible_tip(tip);
            f.poll_once().await;
            assert_eq!(f.best_tip().0, tip);
            visible = tip;
        }
        let window = MtpWindow {
            first_height: first_row,
            mtps: &mtps[..=(tip - first_row) as usize],
        };
        let expected = sp_bitcoin_anchor::anchor_height(window, t, delta, k);
        let got = f.anchor(t);
        match (expected, &got) {
            (AnchorLookup::Usable(h), AnchorStatus::Usable(a)) => {
                assert_eq!(a.height, h, "round {r}");
                assert_eq!(a.hash, rows[(h - first_row) as usize].hash);
                assert_eq!(f.check_anchor(*a, t, true), Ok(()));
                depths.push(tip - h + 1);
                usable += 1;
            }
            (AnchorLookup::Unconfirmed(h), AnchorStatus::Unconfirmed(a)) => {
                assert_eq!(a.height, h, "round {r}");
                assert!(f.check_anchor(*a, t, true).unwrap_err().is_hold());
                assert_eq!(f.check_anchor(*a, t, false), Ok(()));
                unconfirmed += 1;
            }
            (AnchorLookup::NotYet, AnchorStatus::NotYet) => not_yet += 1,
            other => panic!("round {r}: {other:?}"),
        }
    }
    depths.sort_unstable();
    println!(
        "{} rounds (every 30th of {}): usable {usable}, unconfirmed (k = 3) {unconfirmed}, not yet {not_yet}; \
         anchor depth median {}, 1st percentile {}, min {}",
        usable + unconfirmed + not_yet,
        r1 - r0,
        depths[depths.len() / 2],
        depths[depths.len() / 100],
        depths[0],
    );
    assert_eq!(not_yet, 0);
    assert!(usable > 10_000);
}

#[tokio::test]
async fn lagging_and_disagreeing_sources() {
    let hs = headers();
    let cp = Checkpoint::at_retarget(FIRST, hs[..11].to_vec());
    let a = Arc::new(ReplaySource::new("a", FIRST, &hs));
    let b = Arc::new(ReplaySource::new("b", FIRST, &hs));
    b.set_visible_tip(977_000);
    let f = BitcoinFollower::new(Config::mainnet(), cp, vec![a.clone(), b.clone()]).unwrap();
    f.poll_once().await;
    f.poll_once().await;
    // A source that lags is not a disagreement.
    assert!(matches!(f.status(0), Status::Synced { height: LAST, .. }));
    assert!(f.splits().is_empty());
    // A source that serves a header with a broken proof of work is counted, never followed.
    let mut forged = hs.clone();
    forged.truncate((977_790 - FIRST) as usize);
    let mut h = hs[(977_790 - FIRST) as usize];
    h.nonce ^= 1;
    forged.push(h);
    let c = Arc::new(ReplaySource::new("forger", FIRST, &forged));
    let g = BitcoinFollower::from_chain(Config::mainnet(), f.chain().clone(), vec![c]);
    g.poll_once().await;
    assert_eq!(g.source_stats()["forger"].rejected, 1);
    assert_eq!(g.best_tip().0, LAST);
    assert!(matches!(g.status(0), Status::Behind { .. }));
}
