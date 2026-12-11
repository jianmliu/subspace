//! Helpers for in-process test networks (tests and the `das_testnet` example).

use crate::node::{DasNode, RECORD_BYTES};
use crate::segments::SegmentAnnouncement;
use crate::store::StoredRow;
use parking_lot::Mutex;
use std::sync::{Arc, OnceLock};
use subspace_core_primitives::pieces::Record;
use subspace_das::grid::SOURCE_ROWS;
use subspace_das::{DasSetup, DataIndex, ROWS, WrittenSegment, write_segment};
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

/// The commitments of the all-zero segment, computed once per process.
fn zero_commitments(setup: &DasSetup) -> &'static WrittenSegment {
    static ZERO: OnceLock<WrittenSegment> = OnceLock::new();
    ZERO.get_or_init(|| write_segment(&setup.erasure_coding, &Record::new_zero_vec(SOURCE_ROWS)))
}

/// A segment whose 256 records are all zero: a valid erasure code (`y_1 = y_2 = 0`) with real
/// record and segment roots. Returns the announcement and rows.
pub fn zero_segment(
    setup: &DasSetup,
    data_index: DataIndex,
) -> (SegmentAnnouncement, Vec<StoredRow>) {
    let written = zero_commitments(setup);
    let row = StoredRow {
        record: Arc::new(vec![0; RECORD_BYTES]),
    };
    (
        SegmentAnnouncement {
            data_index,
            segment_root: written.segment_root,
            y_digest: written.y_digest,
            manifest: Arc::new(written.manifest.clone()),
        },
        vec![row; ROWS],
    )
}
