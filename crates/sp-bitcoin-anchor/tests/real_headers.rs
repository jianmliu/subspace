//! The anchor rule on real Bitcoin data: the genesis header, and a replay of AIP-2's shadow mode
//! (`aip/aip-2-analysis/shadow/anchor_replay.py`) on 8,745 real headers, which must give the
//! same figures as the Python replay.

use sp_bitcoin_anchor::*;

const GENESIS_HEADER: &str = "0100000000000000000000000000000000000000000000000000000000000000000000003ba3edfd7a7b12b27ac72c3e67768f617fc81bc3888a51323a9fb8aa4b1e5e4a29ab5f49ffff001d1dac2b7c";
const GENESIS_HASH: &str = "000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f";
const GENESIS_COINBASE_TXID: &str =
    "4a5e1e4baab89f3a32518a88c31bc87f618f76673e2cc77ab2127b7afdeda33b";

const DRAND_GENESIS: u64 = 1_692_803_367;
const DRAND_PERIOD: u64 = 3;

fn display_hash(hex_str: &str) -> BlockHash {
    BlockHash::from_display_bytes(hex::decode(hex_str).unwrap().try_into().unwrap())
}

#[test]
fn genesis_header() {
    let bytes: [u8; 80] = hex::decode(GENESIS_HEADER).unwrap().try_into().unwrap();
    let h = BtcHeader::from_bytes(&bytes);
    assert_eq!(h.to_bytes(), bytes);
    assert_eq!(h.block_hash(), display_hash(GENESIS_HASH));
    assert_eq!(h.time, 1_231_006_505);
    assert_eq!(h.bits, 0x1d00ffff);
    assert_eq!(h.check_pow(), Ok(()));
    // One transaction: the Merkle root is the coinbase txid, with an empty branch.
    let txid = display_hash(GENESIS_COINBASE_TXID).0;
    assert_eq!(merkle_root_from_branch(txid, 0, &[]), Some(h.merkle_root));
    // A changed nonce fails proof of work.
    let mut bad = h;
    bad.nonce ^= 1;
    assert_eq!(bad.check_pow(), Err(HeaderError::InsufficientWork));
}

struct Row {
    height: u32,
    time: u32,
    mtp: u32,
}

fn load_rows() -> Vec<Row> {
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
            time: r["time"].as_u64().unwrap() as u32,
            mtp: r["mtp"].as_u64().unwrap() as u32,
        })
        .collect()
}

#[test]
fn mtp_matches_bitcoin_core() {
    let rows = load_rows();
    let times: Vec<u32> = rows.iter().map(|r| r.time).collect();
    // mempool.space reports Bitcoin Core's `mediantime`; recompute it from timestamps.
    for (j, m) in median_times_past(&times).enumerate() {
        assert_eq!(
            m,
            rows[j + MTP_SPAN - 1].mtp,
            "height {}",
            rows[j + 10].height
        );
    }
    assert!(rows.windows(2).all(|w| w[1].mtp >= w[0].mtp));
    assert!(rows.windows(2).all(|w| w[1].height == w[0].height + 1));
}

struct Replay {
    rounds: usize,
    depths: Vec<u32>,
    lookahead_secs: Vec<u64>,
    waits: usize,
    unconfirmed_at_k3: usize,
}

/// Same model as `anchor_replay.py`: arrival = running maximum of timestamps; the tip known at
/// `T(r)` is the highest block that has arrived by then.
fn replay(rows: &[Row], delta: u64) -> Replay {
    let mtps: Vec<u32> = rows.iter().map(|r| r.mtp).collect();
    let mut arrival = Vec::with_capacity(rows.len());
    let mut m = 0u64;
    for r in rows {
        m = m.max(u64::from(r.time));
        arrival.push(m);
    }
    let t0 = u64::from(rows[0].time) + 8 * 3600;
    let t1 = u64::from(rows.last().unwrap().time) - 3 * 3600;
    let (r0, r1) = (
        (t0 - DRAND_GENESIS) / DRAND_PERIOD,
        (t1 - DRAND_GENESIS) / DRAND_PERIOD,
    );
    let first_height = rows[0].height;
    let mut out = Replay {
        rounds: 0,
        depths: vec![],
        lookahead_secs: vec![],
        waits: 0,
        unconfirmed_at_k3: 0,
    };
    for r in r0..r1 {
        let t = DRAND_GENESIS + DRAND_PERIOD * r;
        let tip = arrival.partition_point(|&a| a <= t) - 1;
        let window = MtpWindow {
            first_height,
            mtps: &mtps[..=tip],
        };
        out.rounds += 1;
        match anchor_height(window, t, delta, 1) {
            AnchorLookup::Usable(h) => {
                let i = (h - first_height) as usize;
                out.depths.push((tip - i + 1) as u32);
                out.lookahead_secs.push(t - arrival[i]);
                // the verifier's check agrees with the lookup
                assert_eq!(check_anchor(window, h, t, delta, 1, true), Ok(()));
                if let AnchorLookup::Unconfirmed(h3) = anchor_height(window, t, delta, 3) {
                    assert_eq!(h3, h);
                    out.unconfirmed_at_k3 += 1;
                    assert_eq!(
                        check_anchor(window, h, t, delta, 3, true),
                        Err(AnchorError::Unconfirmed)
                    );
                }
            }
            AnchorLookup::NotYet => out.waits += 1,
            other => panic!("round {r}: {other:?}"),
        }
    }
    out
}

fn q<T: Copy + Ord>(xs: &[T], p: f64) -> T {
    let mut s = xs.to_vec();
    s.sort_unstable();
    s[((p * s.len() as f64) as usize).min(s.len() - 1)]
}

#[test]
fn shadow_mode_replay() {
    let rows = load_rows();
    // Python: Δ = 2 h: median depth 7, 1st percentile 1, min 1; max lookahead 1.92 h; 46677 waits
    //         Δ = 4 h: median 19, 1st percentile 7, min 1; 99th pct lookahead 3.70 h, max 3.92 h; no waits
    //         Δ = 6 h: median 31, 1st percentile 17, min 10; no waits
    // all over 1,721,466 rounds
    for (delta_h, median, p1, min, max_look_h, waits) in [
        (2u64, 7u32, 1u32, 1u32, 1.92f64, 46_677usize),
        (4, 19, 7, 1, 3.92, 0),
        (6, 31, 17, 10, 5.92, 0),
    ] {
        let r = replay(&rows, delta_h * 3600);
        assert_eq!(r.rounds, 1_721_466);
        assert_eq!(r.waits, waits, "Δ = {delta_h} h");
        assert_eq!(q(&r.depths, 0.5), median, "Δ = {delta_h} h");
        assert_eq!(q(&r.depths, 0.01), p1, "Δ = {delta_h} h");
        assert_eq!(*r.depths.iter().min().unwrap(), min, "Δ = {delta_h} h");
        let max_look = *r.lookahead_secs.iter().max().unwrap() as f64 / 3600.0;
        assert!(
            (max_look - max_look_h).abs() < 0.005,
            "Δ = {delta_h} h: {max_look}"
        );
        if delta_h == 4 {
            // AIP-2: with k = 3, about 2.6 × 10^-4 of rounds wait for confirmations
            let frac = r.unconfirmed_at_k3 as f64 / r.rounds as f64;
            println!(
                "Δ = 4 h, k = 3: {} rounds wait ({frac:.2e})",
                r.unconfirmed_at_k3
            );
            assert!((2.0e-4..3.2e-4).contains(&frac), "{frac}");
        }
    }
}
