//! Gossip on the in-memory network, with the recorded real quicknet rounds.

use super::*;
use crate::gossip::memory::{MemoryNetwork, NodeId};
use crate::gossip::{BeaconGossip, GossipConfig, PeerReport, Verdict, encode};
use std::sync::atomic::AtomicU64;

/// A clock the test can move: seconds as `f64` bits.
fn clock(t: f64) -> (Arc<AtomicU64>, Arc<dyn Fn() -> f64 + Send + Sync>) {
    let cell = Arc::new(AtomicU64::new(t.to_bits()));
    let c = cell.clone();
    (
        cell,
        Arc::new(move || f64::from_bits(c.load(Ordering::Relaxed))),
    )
}

fn set(cell: &AtomicU64, t: f64) {
    cell.store(t.to_bits(), Ordering::Relaxed);
}

/// Just after drand emitted `round`.
fn after(round: u64) -> f64 {
    sp_beacon::QUICKNET.emission_time(round) as f64 + 0.5
}

struct Node {
    client: BeaconClient,
    gossip: Arc<BeaconGossip<NodeId>>,
}

/// A node on `net`: its gossip handles its inbox and announces its own relay entries.
fn node(
    net: &Arc<MemoryNetwork>,
    id: NodeId,
    relays: Vec<Arc<dyn Relay>>,
    config: GossipConfig,
) -> Node {
    let client = BeaconClient::new(Config::quicknet(), relays);
    let (transport, mut rx) = net.join(id);
    let gossip = BeaconGossip::new(client.clone(), transport, config);
    let g = gossip.clone();
    tokio::spawn(async move {
        while let Some((from, bytes)) = rx.recv().await {
            g.on_message(&from, &bytes);
        }
    });
    tokio::spawn(gossip.clone().run(futures::future::pending()));
    Node { client, gossip }
}

async fn wait_until(mut f: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    while !f() {
        assert!(std::time::Instant::now() < deadline, "timed out");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_node_reaches_relays_all_get_every_round() {
    let entries = recorded();
    let last = entries.last().unwrap().round;
    let (_, clk) = clock(after(last));
    let config = GossipConfig {
        clock: clk,
        // Node 0 announces 300 rounds back to back; peers see them as a burst.
        rate_burst: 1_000.0,
        ..GossipConfig::default()
    };
    let net = MemoryNetwork::new();
    // A ring of six with two chords, so that rounds arrive by several paths.
    for (a, b) in [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 4),
        (4, 5),
        (5, 0),
        (1, 4),
        (2, 5),
    ] {
        net.connect(a, b);
    }
    let relay = Mock::relay("relay", 0, Behaviour::Honest);
    let nodes: Vec<Node> = (0..6)
        .map(|id| {
            let relays = if id == 0 { vec![relay.clone()] } else { vec![] };
            node(&net, id, relays, config.clone())
        })
        .collect();
    // Only node 0 fetches, round by round, as its follower loop would.
    for e in &entries {
        let got = nodes[0].client.fetch(Some(e.round)).await.unwrap();
        assert_eq!(got, *e);
    }
    wait_until(|| {
        nodes
            .iter()
            .all(|n| entries.iter().all(|e| n.client.entry(e.round).is_some()))
    })
    .await;
    // Let in-flight duplicates settle.
    tokio::time::sleep(Duration::from_millis(200)).await;
    for n in &nodes {
        assert!(entries.iter().all(|e| n.client.entry(e.round) == Some(*e)));
        for s in n.gossip.peer_stats().values() {
            assert_eq!((s.invalid, s.malformed, s.rate_limited), (0, 0, 0));
        }
    }
    // Each node sent each round at most once to each neighbour.
    let degrees: usize = (0..6).map(|id| net.degree(id)).sum();
    let sent = net.log().len();
    assert!(sent <= entries.len() * degrees, "{sent}");
    // Every node but 0 accepted each round exactly once, from some peer.
    for n in &nodes[1..] {
        let accepted: u64 = n.gossip.peer_stats().values().map(|s| s.accepted).sum();
        assert_eq!(accepted, entries.len() as u64);
    }
    println!(
        "6 nodes, 8 links, 1 with relays: {} rounds reached every node; {sent} messages ({:.2} per round per link)",
        entries.len(),
        sent as f64 / (entries.len() * 8) as f64
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn forged_entries_are_not_propagated() {
    let entries = recorded();
    let last = entries.last().unwrap().round;
    let (_, clk) = clock(after(last));
    let config = GossipConfig {
        clock: clk,
        ..GossipConfig::default()
    };
    let net = MemoryNetwork::new();
    net.connect(0, 1);
    net.connect(1, 2);
    const ATTACKER: NodeId = 9;
    net.connect(ATTACKER, 1);
    let _attacker_inbox = net.join(ATTACKER);
    let a = node(
        &net,
        0,
        vec![Mock::relay("relay", 0, Behaviour::Honest)],
        config.clone(),
    );
    let b = node(&net, 1, vec![], config.clone());
    let c = node(&net, 2, vec![], config.clone());
    for e in &entries[..10] {
        a.client.fetch(Some(e.round)).await.unwrap();
    }
    wait_until(|| {
        entries[..10]
            .iter()
            .all(|e| c.client.entry(e.round).is_some())
    })
    .await;

    // A valid entry from anyone propagates: entries are self-authenticating.
    assert_eq!(
        b.gossip.on_message(&ATTACKER, &encode(&entries[15])),
        Verdict::Accepted
    );
    wait_until(|| c.client.entry(entries[15].round).is_some()).await;
    assert_eq!(
        b.gossip.on_message(&ATTACKER, &encode(&entries[15])),
        Verdict::Duplicate
    );

    // Another round's signature on an unknown round.
    let mut forged = entries[20];
    forged.signature = entries[21].signature;
    assert_eq!(
        b.gossip.on_message(&ATTACKER, &encode(&forged)),
        Verdict::Invalid
    );
    // A second signature for a known round (rejected without a pairing check).
    let mut conflicting = entries[5];
    conflicting.signature = entries[6].signature;
    assert_eq!(
        b.gossip.on_message(&ATTACKER, &encode(&conflicting)),
        Verdict::Invalid
    );
    // Not an entry.
    assert_eq!(
        b.gossip.on_message(&ATTACKER, &[1, 2, 3]),
        Verdict::Malformed
    );
    // Three strikes: the attacker is ignored, even with a valid entry.
    assert_eq!(
        b.gossip.on_message(&ATTACKER, &encode(&entries[25])),
        Verdict::Banned
    );
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert_eq!(b.client.entry(forged.round), None);
    assert_eq!(c.client.entry(forged.round), None);
    assert_eq!(b.client.entry(entries[25].round), None);
    assert_eq!(c.client.entry(entries[5].round), Some(entries[5]));
    let bad = [encode(&forged), encode(&conflicting), vec![1, 2, 3]];
    for (from, to, bytes) in net.log() {
        if bad.contains(&bytes) {
            panic!("forged message delivered {from} -> {to}");
        }
    }
    let s = &b.gossip.peer_stats()[&ATTACKER];
    assert_eq!(
        (s.accepted, s.invalid, s.malformed, s.banned),
        (1, 2, 1, true)
    );
    let reports: Vec<PeerReport> = net
        .reports()
        .into_iter()
        .filter(|r| r.0 == 1 && r.1 == ATTACKER)
        .map(|r| r.2)
        .collect();
    assert_eq!(
        reports,
        vec![
            PeerReport::InvalidEntry,
            PeerReport::InvalidEntry,
            PeerReport::Malformed,
            PeerReport::Banned
        ]
    );
    // Honest peers were never penalized.
    for n in [&a, &b, &c] {
        for (peer, s) in n.gossip.peer_stats() {
            if peer != ATTACKER {
                assert_eq!((s.invalid, s.malformed, s.banned), (0, 0, false));
            }
        }
    }
}

#[tokio::test]
async fn rounds_far_ahead_or_behind_are_dropped_unverified() {
    let entries = recorded();
    let first = entries[0].round;
    let (cell, clk) = clock(after(first + 100));
    let config = GossipConfig {
        clock: clk,
        max_past_rounds: 50,
        ..GossipConfig::default()
    };
    let net = MemoryNetwork::new();
    let n = node(&net, 0, vec![], config);
    let g = &n.gossip;
    // drand has emitted first + 100 by this clock; one round of tolerance.
    assert_eq!(
        g.on_message(&1, &encode(&entries[102])),
        Verdict::TooFarAhead
    );
    assert_eq!(
        g.on_message(&1, &encode(&entries[150])),
        Verdict::TooFarAhead
    );
    assert_eq!(n.client.entry(entries[150].round), None);
    assert_eq!(g.on_message(&1, &encode(&entries[101])), Verdict::Accepted);
    assert_eq!(g.on_message(&1, &encode(&entries[100])), Verdict::Accepted);
    assert_eq!(g.on_message(&1, &encode(&entries[50])), Verdict::Accepted);
    assert_eq!(g.on_message(&1, &encode(&entries[49])), Verdict::TooOld);
    // Time passes: the round is due now.
    set(&cell, after(first + 150));
    assert_eq!(g.on_message(&1, &encode(&entries[150])), Verdict::Accepted);
    assert_eq!(g.on_message(&1, &encode(&entries[99])), Verdict::TooOld);
    let s = &g.peer_stats()[&1];
    assert_eq!((s.out_of_range, s.accepted, s.invalid), (4, 4, 0));
}

#[tokio::test]
async fn rate_limit_per_peer() {
    let entries = recorded();
    let last = entries.last().unwrap().round;
    let (cell, clk) = clock(after(last));
    let config = GossipConfig {
        clock: clk,
        rate_burst: 3.0,
        rate_per_sec: 1.0,
        ..GossipConfig::default()
    };
    let net = MemoryNetwork::new();
    let n = node(&net, 0, vec![], config);
    let g = &n.gossip;
    for e in &entries[..3] {
        assert_eq!(g.on_message(&7, &encode(e)), Verdict::Accepted);
    }
    assert_eq!(g.on_message(&7, &encode(&entries[3])), Verdict::RateLimited);
    // Another peer has its own bucket.
    assert_eq!(g.on_message(&8, &encode(&entries[3])), Verdict::Accepted);
    // Duplicates cost tokens too.
    assert_eq!(g.on_message(&8, &encode(&entries[3])), Verdict::Duplicate);
    set(&cell, after(last) + 2.0);
    assert_eq!(g.on_message(&7, &encode(&entries[4])), Verdict::Accepted);
    assert_eq!(g.on_message(&7, &encode(&entries[5])), Verdict::Accepted);
    assert_eq!(g.on_message(&7, &encode(&entries[6])), Verdict::RateLimited);
    let s = &g.peer_stats()[&7];
    assert_eq!((s.accepted, s.rate_limited, s.invalid), (5, 2, 0));
    assert!(net.reports().contains(&(0, 7, PeerReport::RateLimited)));
}

#[tokio::test]
async fn each_round_is_forwarded_once() {
    let entries = recorded();
    let last = entries.last().unwrap().round;
    let (_, clk) = clock(after(last));
    let net = MemoryNetwork::new();
    for p in [1, 2, 3] {
        net.connect(0, p);
        let _ = net.join(p);
    }
    let n = node(
        &net,
        0,
        vec![],
        GossipConfig {
            clock: clk,
            ..GossipConfig::default()
        },
    );
    let bytes = encode(&entries[7]);
    assert_eq!(n.gossip.on_message(&1, &bytes), Verdict::Accepted);
    assert_eq!(n.gossip.on_message(&2, &bytes), Verdict::Duplicate);
    assert_eq!(n.gossip.on_message(&3, &bytes), Verdict::Duplicate);
    tokio::time::sleep(Duration::from_millis(50)).await;
    // Forwarded to 2 and 3, not back to 1, and not again when the run loop sees the import.
    let mut to: Vec<NodeId> = net
        .log()
        .into_iter()
        .filter(|d| d.0 == 0 && d.2 == bytes)
        .map(|d| d.1)
        .collect();
    to.sort();
    assert_eq!(to, vec![2, 3]);
    // An entry obtained from relays is announced to every peer once.
    assert!(n.gossip.announce(&entries[8]));
    assert!(!n.gossip.announce(&entries[8]));
    assert_eq!(
        net.log()
            .iter()
            .filter(|d| d.2 == encode(&entries[8]))
            .count(),
        3
    );
}
