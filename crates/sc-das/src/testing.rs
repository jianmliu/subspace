//! Helpers for in-process test networks (tests and the `das_testnet` example).

use crate::node::{DasNode, RECORD_BYTES};
use crate::segments::SegmentAnnouncement;
use crate::store::StoredRow;
use parking_lot::Mutex;
use std::sync::Arc;
use subspace_core_primitives::pieces::RecordCommitment;
use subspace_das::proof_set::PROOF_SET_BYTES;
use subspace_das::{DasSetup, DataIndex, ROWS, manifest};
use subspace_networking::libp2p::Multiaddr;
use subspace_networking::libp2p::kad::Mode;
use subspace_networking::libp2p::multiaddr::Protocol;
use subspace_networking::{Config, KademliaMode, construct};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// Start a DSN node on localhost with `das`'s request handlers, in Kademlia server mode (a
/// node others find in their routing tables) or client mode (the writer). Returns its `/p2p`
/// address.
pub async fn start_node(das: &Arc<DasNode>, bootstrap: Vec<Multiaddr>, server: bool) -> Multiaddr {
    start_node_with(das, bootstrap, server, None).await.0
}

/// As [`start_node`], with the connection limits raised to `max_connections` incoming and
/// outgoing (the networking crate's default is 100 each, too few for every node of a network of
/// more than about 100 nodes to reach every other), and returning the handle of the node's
/// runner: aborting it stops the node (its connections close), as a node leaving the network.
pub async fn start_node_with(
    das: &Arc<DasNode>,
    bootstrap: Vec<Multiaddr>,
    server: bool,
    max_connections: Option<u32>,
) -> (Multiaddr, JoinHandle<()>) {
    let mut config = Config {
        listen_on: vec!["/ip4/127.0.0.1/tcp/0".parse().expect("valid address")],
        allow_non_global_addresses_in_dht: true,
        kademlia_mode: KademliaMode::Static(if server { Mode::Server } else { Mode::Client }),
        request_response_protocols: das.request_handlers(),
        bootstrap_addresses: bootstrap,
        ..Config::default()
    };
    if let Some(max) = max_connections {
        config.max_established_incoming_connections = max;
        config.max_established_outgoing_connections = max;
        config.max_pending_incoming_connections = max;
        config.max_pending_outgoing_connections = max;
    }
    let (node, mut runner) = construct(config).expect("valid configuration");
    let (tx, rx) = oneshot::channel();
    let tx = Mutex::new(Some(tx));
    let handler = node.on_new_listener(Arc::new(move |address: &Multiaddr| {
        if matches!(address.iter().next(), Some(Protocol::Ip4(_)))
            && let Some(tx) = tx.lock().take()
        {
            let _ = tx.send(address.clone());
        }
    }));
    let handle = tokio::spawn(async move { runner.run().await });
    let address = rx
        .await
        .expect("node listens")
        .with_p2p(node.id())
        .expect("address has no other peer ID");
    drop(handler);
    das.set_node(node);
    (address, handle)
}

/// The compressed identity of G1: the commitment of the zero record and the proof of a zero
/// polynomial.
pub const G1_IDENTITY: [u8; 48] = {
    let mut b = [0u8; 48];
    b[0] = 0xc0;
    b
};

/// A segment whose 256 records are all zero: a valid erasure code whose commitments and
/// proofs are all the identity, so tests need no FK20 run. Returns the announcement and rows.
pub fn zero_segment(
    setup: &DasSetup,
    data_index: DataIndex,
) -> (SegmentAnnouncement, Vec<StoredRow>) {
    let all = vec![RecordCommitment::from(G1_IDENTITY); ROWS];
    let commitment = manifest::segment_commitment(setup, &all).expect("256 commitments");
    let row = StoredRow {
        record: Arc::new(vec![0; RECORD_BYTES]),
        proof_set: Arc::new(G1_IDENTITY.repeat(PROOF_SET_BYTES / 48)),
    };
    (
        SegmentAnnouncement {
            data_index,
            segment_commitment: commitment,
            manifest: Arc::new(all[..ROWS / 2].to_vec()),
        },
        vec![row; ROWS],
    )
}
