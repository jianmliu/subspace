//! Follows Bitcoin mainnet header-only through two public Esplora APIs (mempool.space and
//! blockstream.info) for a number of minutes, from a checkpoint in the embedded real headers
//! (the retarget height 977,760), and reports sync time, new tips, reorganizations, status, and
//! the AIP-2 anchor (Δ = 4 h, k = 3) of the current drand quicknet round.
//!
//! cargo run --release -p sc-bitcoin-follower --example follow_live -- MINUTES [STORE_FILE]

use sc_bitcoin_follower::*;
use sp_bitcoin_anchor::BtcHeader;
use std::sync::Arc;
use std::time::{Duration, Instant};

const DRAND_GENESIS: u64 = 1_692_803_367;
const DRAND_PERIOD: u64 = 3;
const FILE_FIRST: u32 = 975_734;

fn checkpoint() -> Checkpoint {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../pallet-bitcoin-timestamps/testdata/headers_975734_977800.bin"
    );
    let raw = std::fs::read(path).expect("embedded headers");
    let hs: Vec<BtcHeader> = raw
        .as_chunks::<80>()
        .0
        .iter()
        .map(BtcHeader::from_bytes)
        .collect();
    // 977,750 ..= 977,760: the last is a retarget height.
    let first = 977_750;
    let i = (first - FILE_FIRST) as usize;
    Checkpoint::at_retarget(first, hs[i..i + 11].to_vec())
}

/// `T(r)` of the round whose first slot is in progress.
fn current_round_time(now: u64) -> (u64, u64) {
    let r = (now - DRAND_GENESIS) / DRAND_PERIOD;
    (r, DRAND_GENESIS + DRAND_PERIOD * r)
}

fn describe(f: &BitcoinFollower, now: u64) -> String {
    let (r, t) = current_round_time(now);
    let tip = f.best_tip().0;
    let anchor = match f.anchor(t) {
        AnchorStatus::Usable(a) => {
            let mtp = f.chain().best_at(a.height).and_then(|e| e.mtp).unwrap_or(0);
            format!(
                "anchor {} (depth {}, MTP(h) − (T − Δ) = {} s) {}",
                a.height,
                tip - a.height + 1,
                i64::from(mtp) - (t as i64 - f.config().anchor_lag as i64),
                &display_hash(&a.hash)[..16]
            )
        }
        other => format!("{other:?}"),
    };
    let status = match f.status(t) {
        Status::Synced { height, .. } => format!("Synced at {height}"),
        other => format!("{other:?}"),
    };
    format!("round {r}: {status}; {anchor}")
}

#[tokio::main]
async fn main() {
    let minutes: u64 = std::env::args()
        .nth(1)
        .map(|a| a.parse().unwrap())
        .unwrap_or(5);
    let store = std::env::args().nth(2);
    let sources: Vec<Arc<dyn HeaderSource>> = vec![
        Arc::new(EsploraSource::new(
            "https://mempool.space/api",
            Duration::from_secs(20),
        )),
        Arc::new(EsploraSource::new(
            "https://blockstream.info/api",
            Duration::from_secs(20),
        )),
    ];
    let mut config = Config::mainnet();
    config.poll_interval = Duration::from_secs(30);
    config.fetch_concurrency = 4;
    let cp = checkpoint();
    println!(
        "checkpoint: heights {}..={} (retarget height), header-only, sources: {}",
        cp.height,
        cp.tip_height(),
        sources
            .iter()
            .map(|s| s.name().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let f = match &store {
        Some(p) => {
            BitcoinFollower::with_file_store(config, cp, sources, std::path::Path::new(p)).unwrap()
        }
        None => BitcoinFollower::new(config, cp, sources).unwrap(),
    };
    println!(
        "is_validating: {}; authoring allowed: {:?}",
        f.is_validating(),
        f.authoring_allowed(unix_now())
    );

    // Initial sync, poll after poll until synced.
    let start = Instant::now();
    let base = f.best_tip().0;
    let mut polls = 0;
    loop {
        let r = f.poll_once().await;
        polls += 1;
        if !r.errors.is_empty() {
            println!("  poll {polls}: errors {:?}", r.errors);
        }
        if matches!(f.status(unix_now()), Status::Synced { .. }) || polls >= 20 {
            break;
        }
    }
    let (tip, hash) = f.best_tip();
    println!(
        "initial sync: {} headers ({} -> {}) in {:.1} s over {polls} poll(s); tip {}",
        tip - base,
        base,
        tip,
        start.elapsed().as_secs_f64(),
        display_hash(&hash)
    );
    let now = unix_now();
    let tip_time = f.header_at(tip).unwrap().time;
    println!(
        "tip timestamp {} s before now; {}",
        now as i64 - i64::from(tip_time),
        describe(&f, now)
    );

    // Follow.
    let mut events = f.subscribe();
    let run = f.clone();
    let follow = tokio::spawn(async move {
        run.run(tokio::time::sleep(Duration::from_secs(minutes * 60)))
            .await
    });
    let deadline = Instant::now() + Duration::from_secs(minutes * 60);
    let mut last_report = Instant::now();
    let (mut new_tips, mut reorgs) = (0, 0);
    while Instant::now() < deadline {
        tokio::select! {
            ev = events.recv() => {
                let Ok(c) = ev else { continue };
                let now = unix_now();
                let t = f.header_at(c.new_tip.0).map(|h| h.time).unwrap_or(0);
                if c.disconnected.is_empty() {
                    new_tips += 1;
                    println!(
                        "[{}] new tip {} {} (header time {} s ago); {}",
                        now,
                        c.new_tip.0,
                        &display_hash(&c.new_tip.1)[..20],
                        now as i64 - i64::from(t),
                        describe(&f, now)
                    );
                } else {
                    reorgs += 1;
                    println!(
                        "[{}] REORG depth {} at fork {}: {:?} -> {}",
                        now,
                        c.reorg_depth(),
                        c.fork_height,
                        c.disconnected.iter().map(|d| d.0).collect::<Vec<_>>(),
                        c.new_tip.0
                    );
                }
            }
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        if last_report.elapsed() >= Duration::from_secs(300) {
            last_report = Instant::now();
            println!("[{}] {}", unix_now(), describe(&f, unix_now()));
        }
    }
    follow.await.unwrap();
    println!(
        "followed {minutes} min: {new_tips} new tip(s), {reorgs} reorganization(s), branches known: {}, splits: {}",
        f.chain_tips().len(),
        f.splits().len()
    );
    for (name, s) in f.source_stats() {
        println!(
            "source {name}: tip {:?}, headers added {}, rejected {}, failed requests {}, last error {:?}",
            s.tip.map(|t| t.0),
            s.added,
            s.rejected,
            s.errors,
            s.last_error
        );
    }
    println!("final: {}", describe(&f, unix_now()));
    if store.is_some() {
        f.save().unwrap();
        println!("store: {} headers saved", f.chain().len());
    }
}
