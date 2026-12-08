//! PoC-4 step 5: reconstructor discovery and the confirmed trigger (b), with no reconstructor
//! list from the test.
//!
//! - Every node runs its availability loop; the reconstructor (a Kademlia client) announces
//!   itself to the registry of its stratum, and every node finds it there, with an address.
//! - An available segment is marked `Live`. Two distinct peers ask the reconstructor for samples
//!   of rows it does not hold (as Sybils would). Its own sampling succeeded, so only trigger (b)
//!   could start it: it confirms by pulling the rows asked for, obtains them, and does not
//!   reconstruct.
//!
//! - With admission (step 6): only announcements signed by an eligible farmer key are kept and
//!   returned; a node that announces itself unsigned, or with a key that is not eligible, is not
//!   found.
//!
//! Uses the all-zero segment (identity proofs, no FK20).

mod support;

use sc_das::metrics::MetricsSnapshot;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use subspace_das::{DataIndex, RowIndex};
use subspace_networking::libp2p::identity::Keypair;
use subspace_networking::protocols::request_response::handlers::das::DasSampleRequest;
use support::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "multi-node network run with 2 s request timeouts: fails under machine load (CI runners); run with `cargo test -p sc-das --release -- --ignored` on an idle machine"]
async fn discovery_and_confirmed_evidence() {
    let net = start().await;
    let recon = net.reconstructor.id();
    let d = DataIndex(0);
    let all: Vec<u8> = (0..=u8::MAX).collect();
    push_and_leave(&net, d, &all).await;

    let everyone: Vec<_> = net
        .nodes
        .iter()
        .chain([&net.reconstructor])
        .cloned()
        .collect();
    let drivers: Vec<_> = everyone.iter().map(|n| n.start_driver()).collect();

    // Discovery: every node knows the reconstructor and an address for it. (180 s: a debug
    // build on a loaded Windows CI runner did not get there in 60 s.)
    let deadline = Instant::now() + Duration::from_secs(180);
    while !net.nodes.iter().all(|n| {
        n.reconstructors_for(d).contains(&recon) && !n.custody.addresses(&recon).is_empty()
    }) {
        assert!(
            Instant::now() < deadline,
            "nodes did not find the reconstructor: {}",
            discovery_state(&net, d)
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let found = net.nodes[0].discovered(0);
    assert!(
        found.peers.contains(&recon) && found.queries >= 1,
        "{found:?}"
    );
    let announces: u64 = net
        .nodes
        .iter()
        .map(|n| n.metrics.snapshot().registry_announces)
        .sum();
    assert!(announces >= 1, "the reconstructor announced itself");

    // Everyone finds the segment available.
    let deadline = Instant::now() + Duration::from_secs(90);
    while !everyone.iter().all(|n| {
        n.segment_status(d)
            .is_some_and(|s| s.available_at.is_some())
    }) {
        assert!(Instant::now() < deadline, "segment not found available");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    net.feed.mark_live(d);
    let before: MetricsSnapshot = net.reconstructor.metrics.snapshot();

    // Two distinct peers ask the reconstructor for rows it does not hold.
    let asked: Vec<u8> = (0..=u8::MAX)
        .filter(|&r| !net.reconstructor.store.contains(&(d, RowIndex(r))))
        .take(3)
        .collect();
    assert_eq!(asked.len(), 3);
    let address = net.nodes[0].custody.addresses(&recon);
    for requester in [&net.writer, &net.nodes[1]] {
        for &row in &asked {
            let response = requester
                .node()
                .send_generic_request(
                    recon,
                    address.clone(),
                    DasSampleRequest {
                        data_index: d.0,
                        row,
                        groups: vec![0],
                    },
                )
                .await
                .expect("the reconstructor answers");
            assert_eq!(response.groups, vec![None]);
        }
    }
    // The reconstructor's loop may already have taken the evidence (it removes it when it
    // starts confirming).
    let r = net.reconstructor.segment_status(d).unwrap().reconstruction;
    assert!(
        net.reconstructor.fallback_evidence(d) >= 2 || r.confirming || r.confirmations >= 1,
        "{r:?}"
    );

    // The reconstructor confirms by pulling the rows, obtains them, and does not reconstruct.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let st = net.reconstructor.segment_status(d).unwrap();
        if st.reconstruction.dismissed >= 1 && !st.reconstruction.confirming {
            break;
        }
        assert!(Instant::now() < deadline, "no confirmation: {st:?}");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    let st = net.reconstructor.segment_status(d).unwrap();
    assert_eq!(st.reconstruction.attempts, 0, "{st:?}");
    assert!(!st.reconstruction.evidence_confirmed);
    assert!(st.reconstruction.trigger.is_none());
    for &row in &asked {
        assert!(net.reconstructor.store.contains(&(d, RowIndex(row))));
    }
    let delta = net.reconstructor.metrics.snapshot().since(&before);
    assert_eq!(delta.reconstruction_attempts, 0);
    assert_eq!(delta.decode_core_micros, 0);
    assert!(delta.evidence_rows_pulled >= 3);
    for dr in drivers {
        dr.abort();
    }
}

/// What each node knows of the reconstructor, and the reconstructor's registry traffic, for the
/// failure message.
fn discovery_state(net: &Net, d: DataIndex) -> String {
    let recon = net.reconstructor.id();
    let nodes: Vec<String> = net
        .nodes
        .iter()
        .map(|n| {
            let found = n.discovered(0);
            format!(
                "(knows {}, addresses {}, queries {}, last answer {:?})",
                n.reconstructors_for(d).contains(&recon),
                n.custody.addresses(&recon).len(),
                found.queries,
                found.peers.len()
            )
        })
        .collect();
    let m = net.reconstructor.metrics.snapshot();
    let announces: u64 = net
        .nodes
        .iter()
        .map(|n| n.metrics.snapshot().registry_announces)
        .sum();
    format!(
        "nodes {nodes:?}; reconstructor: discovery requests {}, lookups {}; announcements \
         received by registry nodes {announces}",
        m.discovery_requests, m.discovery_lookups
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "multi-node network run with a 60 s discovery deadline: fails under machine load (CI runners); run with `cargo test -p sc-das --release -- --ignored` on an idle machine"]
async fn signed_admission() {
    let net = start().await;
    let recon = net.reconstructor.id();
    let d = DataIndex(0);
    let all: Vec<u8> = (0..=u8::MAX).collect();
    push_and_leave(&net, d, &all).await;
    let farmer = Keypair::generate_ed25519();
    let eligible: Arc<HashSet<Vec<u8>>> = Arc::new([farmer.public().encode_protobuf()].into());
    let everyone: Vec<_> = net
        .nodes
        .iter()
        .chain([&net.reconstructor, &net.writer])
        .cloned()
        .collect();
    for n in &everyone {
        n.set_eligible_farmers(Some(Arc::clone(&eligible)));
    }
    net.reconstructor.set_farmer_key(Some(farmer));
    // Two impostors: the writer unsigned, and a node with a key that is not eligible.
    let unsigned = net.writer.id();
    let impostor = &net.nodes[1];
    impostor.set_farmer_key(Some(Keypair::generate_ed25519()));
    let era = net.feed.era().era;
    for _ in 0..3 {
        net.writer.announce_now(era, 0).await;
        impostor.announce_now(era, 0).await;
    }
    let drivers: Vec<_> = everyone.iter().map(|n| n.start_driver()).collect();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !net
        .nodes
        .iter()
        .all(|n| n.reconstructors_for(d).contains(&recon))
    {
        assert!(
            Instant::now() < deadline,
            "nodes did not find the reconstructor"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    for _ in 0..2 {
        net.writer.announce_now(era, 0).await;
        impostor.announce_now(era, 0).await;
    }
    // Let every node ask the registry again after the impostors' announcements.
    tokio::time::sleep(Duration::from_secs(25)).await;
    for n in &net.nodes {
        let found = n.reconstructors_for(d);
        assert!(found.contains(&recon));
        assert!(!found.contains(&unsigned), "unsigned announcement admitted");
        assert!(!found.contains(&impostor.id()), "ineligible key admitted");
    }
    let refused: u64 = everyone
        .iter()
        .map(|n| n.metrics.snapshot().registry_refused)
        .sum();
    assert!(refused >= 4, "refused {refused}");
    for n in &everyone {
        let held = n.registry_entries(era, 0);
        assert!(held.iter().all(|p| *p == recon), "{held:?}");
    }
    for dr in drivers {
        dr.abort();
    }
}
