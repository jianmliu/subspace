//! Follows drand quicknet on the four public relays for a number of minutes and reports when
//! each round became available to the node (verified), relative to its emission, and the slot
//! margin AIP-2 leaves: the first slot using round r starts 3 s after its emission.
//!
//! To measure when relays actually have a round, the first request goes out 0.3 s after
//! emission and retries every 50 ms (the node's default is 0.8 s and 100 ms).
//!
//! cargo run --release -p sc-beacon --example live_rounds -- MINUTES

use sc_beacon::*;
use std::time::{Duration, Instant};

fn q(xs: &[f64], p: f64) -> f64 {
    let mut s = xs.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    s[((p * s.len() as f64) as usize).min(s.len() - 1)]
}

#[tokio::main]
async fn main() {
    let minutes: u64 = std::env::args()
        .nth(1)
        .map(|a| a.parse().unwrap())
        .unwrap_or(5);
    let mut config = Config::quicknet();
    config.first_poll_delay = Duration::from_millis(300);
    config.retry_interval = Duration::from_millis(50);
    let relays = PUBLIC_RELAYS
        .iter()
        .map(|b| {
            std::sync::Arc::new(HttpRelay::new(
                b,
                &config.params.chain_hash,
                config.request_timeout,
            )) as std::sync::Arc<dyn Relay>
        })
        .collect();
    let client = BeaconClient::new(config, relays);
    let p = *client.params();

    // Catch-up: fetch the 100 rounds before the latest one, one after another.
    let latest = client.fetch(None).await.expect("a relay answers").round;
    let start = Instant::now();
    for r in latest - 100..latest {
        client
            .fetch_with_retry(r, Duration::from_secs(10))
            .await
            .expect("past round");
    }
    let catch_up = start.elapsed().as_secs_f64();
    println!(
        "catch-up: 100 past rounds fetched and verified one by one in {catch_up:.1} s ({:.0} ms each)",
        catch_up * 10.0
    );
    let before = client.arrivals().len();
    let run_start = unix_now();

    let run = client.clone();
    let stop = tokio::time::sleep(Duration::from_secs(minutes * 60));
    run.run(stop).await;

    let arrivals: Vec<Arrival> = client
        .arrivals()
        .into_iter()
        .skip(before)
        .filter(|a| a.round > latest && p.emission_time(a.round) as f64 >= run_start)
        .collect();
    let first = arrivals.first().map(|a| a.round).unwrap_or(0);
    let last = arrivals.last().map(|a| a.round).unwrap_or(0);
    let expected = (last + 1).saturating_sub(first);
    let delays: Vec<f64> = arrivals.iter().map(|a| a.delay_secs).collect();
    println!(
        "followed {} rounds ({first}..={last}, {expected} expected) over {minutes} min; missing {}",
        arrivals.len(),
        expected - arrivals.len() as u64
    );
    if !delays.is_empty() {
        println!(
            "available after emission: min {:.2} s, median {:.2} s, 99th percentile {:.2} s, max {:.2} s",
            q(&delays, 0.0),
            q(&delays, 0.5),
            q(&delays, 0.99),
            q(&delays, 1.0)
        );
        println!(
            "slot margin (3 s minus delay): minimum {:.2} s; rounds later than 3 s: {}",
            3.0 - q(&delays, 1.0),
            delays.iter().filter(|d| **d > p.period as f64).count()
        );
    }
    let mut by_source = std::collections::BTreeMap::<String, u64>::new();
    for a in &arrivals {
        *by_source.entry(a.source.clone()).or_default() += 1;
    }
    println!("first to deliver: {by_source:?}");
    for (name, s) in client.relay_stats() {
        println!(
            "{name}: valid {}, invalid {}, errors {}, first {}",
            s.valid, s.invalid, s.errors, s.first
        );
    }
}
