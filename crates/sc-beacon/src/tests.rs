//! Mock relays serving the recorded real quicknet rounds, with delays and faults.

use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

fn recorded() -> Vec<BeaconEntry> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../aip/aip-2-analysis/drand_sp1/quicknet_34537000_300.jsonl"
    );
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            let sig = hex::decode(v["signature"].as_str().unwrap()).unwrap();
            BeaconEntry {
                round: v["round"].as_u64().unwrap(),
                signature: sig.try_into().unwrap(),
            }
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Behaviour {
    Honest,
    /// Serves another round's signature.
    Forged,
    /// Serves the next round when asked for a round.
    WrongRound,
    Down,
}

struct Mock {
    name: String,
    delay: Duration,
    behaviour: Behaviour,
    entries: Vec<BeaconEntry>,
    calls: AtomicU64,
}

impl Mock {
    fn relay(name: &str, delay_ms: u64, behaviour: Behaviour) -> Arc<dyn Relay> {
        Arc::new(Self {
            name: name.into(),
            delay: Duration::from_millis(delay_ms),
            behaviour,
            entries: recorded(),
            calls: AtomicU64::new(0),
        })
    }
}

#[async_trait::async_trait]
impl Relay for Mock {
    fn name(&self) -> &str {
        &self.name
    }

    async fn fetch(&self, round: Option<u64>) -> Result<BeaconEntry, RelayError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        tokio::time::sleep(self.delay).await;
        let r = round.unwrap_or(self.entries.last().unwrap().round);
        let first = self.entries[0].round;
        let get = |r: u64| self.entries.get(r.checked_sub(first)? as usize).copied();
        match self.behaviour {
            Behaviour::Down => Err(RelayError::Transport("down".into())),
            Behaviour::Honest => get(r).ok_or(RelayError::NotYet),
            Behaviour::Forged => {
                let mut e = get(r).ok_or(RelayError::NotYet)?;
                e.signature = get(r + 1).ok_or(RelayError::NotYet)?.signature;
                Ok(e)
            }
            Behaviour::WrongRound => get(r + 1).ok_or(RelayError::NotYet),
        }
    }
}

fn client(relays: Vec<Arc<dyn Relay>>) -> BeaconClient {
    BeaconClient::new(Config::quicknet(), relays)
}

const R: u64 = 34_537_010;

#[tokio::test(start_paused = true)]
async fn fastest_valid_relay_wins() {
    let c = client(vec![
        Mock::relay("slow", 500, Behaviour::Honest),
        Mock::relay("fast", 50, Behaviour::Honest),
    ]);
    let e = c.fetch(Some(R)).await.unwrap();
    assert_eq!(e.round, R);
    assert_eq!(c.entry(R), Some(e));
    tokio::time::sleep(Duration::from_secs(1)).await;
    let s = c.relay_stats();
    assert_eq!(s["fast"].first, 1);
    assert_eq!(s["slow"].first, 0);
    assert_eq!(s["slow"].valid, 1);
}

#[tokio::test(start_paused = true)]
async fn forged_and_wrong_round_entries_are_skipped() {
    let c = client(vec![
        Mock::relay("forger", 10, Behaviour::Forged),
        Mock::relay("confused", 20, Behaviour::WrongRound),
        Mock::relay("down", 5, Behaviour::Down),
        Mock::relay("honest", 300, Behaviour::Honest),
    ]);
    let e = c.fetch(Some(R)).await.unwrap();
    assert_eq!(
        sp_beacon::verify_entry(&sp_beacon::QUICKNET.public_key, &e),
        Ok(())
    );
    let s = c.relay_stats();
    assert_eq!(s["forger"].invalid, 1);
    assert_eq!(s["confused"].invalid, 1);
    assert_eq!(s["down"].errors, 1);
    assert_eq!(s["honest"].first, 1);
}

#[tokio::test(start_paused = true)]
async fn all_relays_bad_is_an_error() {
    let c = client(vec![
        Mock::relay("forger", 10, Behaviour::Forged),
        Mock::relay("down", 5, Behaviour::Down),
    ]);
    match c.fetch(Some(R)).await {
        Err(FetchError::AllFailed(f)) => assert_eq!(f.len(), 2),
        other => panic!("{other:?}"),
    }
    assert_eq!(c.entry(R), None);
    // not out yet anywhere
    let c = client(vec![Mock::relay("honest", 10, Behaviour::Honest)]);
    assert!(c.fetch(Some(R + 10_000)).await.is_err());
    assert!(
        c.fetch_with_retry(R + 10_000, Duration::from_secs(1))
            .await
            .is_none()
    );
}

#[tokio::test(start_paused = true)]
async fn imports_are_verified_and_broadcast() {
    let c = client(vec![]);
    let mut sub = c.subscribe();
    let entries = recorded();
    assert_eq!(c.import(entries[3]), Ok(true));
    assert_eq!(c.import(entries[3]), Ok(false));
    assert_eq!(sub.recv().await.unwrap(), entries[3]);
    let mut forged = entries[4];
    forged.signature = entries[5].signature;
    assert_eq!(c.import(forged), Err(BeaconError::VerificationFailed));
    assert_eq!(c.entry(forged.round), None);
    assert_eq!(c.latest_round(), Some(entries[3].round));
}

#[tokio::test(start_paused = true)]
async fn cache_is_bounded() {
    let mut config = Config::quicknet();
    config.cache_capacity = 10;
    let c = BeaconClient::new(config, vec![]);
    for e in recorded().into_iter().take(25) {
        c.import(e).unwrap();
    }
    let first = recorded()[0].round;
    assert_eq!(c.entry(first + 14), None);
    assert!(c.entry(first + 15).is_some());
    assert_eq!(c.latest_round(), Some(first + 24));
}

mod gossip;
