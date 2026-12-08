use crate::protocols::request_response::handlers::generic_request_handler::{
    GenericRequest, GenericRequestHandler,
};
use crate::{Config, construct};
use futures::StreamExt;
use futures::channel::oneshot;
use libp2p::multiaddr::Protocol;
use parity_scale_codec::{Decode, Encode};
use parking_lot::Mutex;
use std::sync::Arc;
use subspace_process::init_logger;

#[derive(Encode, Decode)]
struct ExampleRequest;

impl GenericRequest for ExampleRequest {
    const PROTOCOL_NAME: &'static str = "/example";
    const LOG_TARGET: &'static str = "example_request";
    type Response = ExampleResponse;
}

#[derive(Encode, Decode, Debug)]
struct ExampleResponse;

#[tokio::test]
async fn request_with_addresses() {
    init_logger();

    let config_1 = Config {
        listen_on: vec!["/ip4/0.0.0.0/tcp/0".parse().unwrap()],
        allow_non_global_addresses_in_dht: true,
        request_response_protocols: vec![GenericRequestHandler::<ExampleRequest>::create(
            |_, _example_request| async { Some(ExampleResponse) },
        )],
        ..Config::default()
    };
    let (node_1, mut node_runner_1) = construct(config_1).unwrap();

    let (node_1_address_sender, node_1_address_receiver) = oneshot::channel();
    let on_new_listener_handler = node_1.on_new_listener(Arc::new({
        let node_1_address_sender = Mutex::new(Some(node_1_address_sender));

        move |address| {
            if matches!(address.iter().next(), Some(Protocol::Ip4(_)))
                && let Some(node_1_address_sender) = node_1_address_sender.lock().take()
            {
                node_1_address_sender.send(address.clone()).unwrap();
            }
        }
    }));

    tokio::spawn(async move {
        node_runner_1.run().await;
    });

    // Wait for first node to know its address
    let node_1_addr = node_1_address_receiver.await.unwrap();
    drop(on_new_listener_handler);

    let config_2 = Config {
        listen_on: vec!["/ip4/0.0.0.0/tcp/0".parse().unwrap()],
        allow_non_global_addresses_in_dht: true,
        request_response_protocols: vec![GenericRequestHandler::<ExampleRequest>::create(
            |_, _| async { None },
        )],
        ..Config::default()
    };

    let (node_2, mut node_runner_2) = construct(config_2).unwrap();

    tokio::spawn(async move {
        node_runner_2.run().await;
    });

    // Make request to previously unknown peer
    node_2
        .send_generic_request(node_1.id(), vec![node_1_addr], ExampleRequest)
        .await
        .unwrap();

    // Subsequent requests should succeed without explicit addresses through already established
    // connection
    node_2
        .send_generic_request(node_1.id(), Vec::new(), ExampleRequest)
        .await
        .unwrap();
}

/// A Kademlia lookup returns the addresses it learned with each peer, so that a peer found by a
/// lookup can be dialled even if it is not in the local routing table.
#[tokio::test]
async fn closest_peers_with_addresses() {
    init_logger();

    async fn start(bootstrap: Vec<libp2p::Multiaddr>) -> (crate::Node, libp2p::Multiaddr) {
        let config = Config {
            listen_on: vec!["/ip4/127.0.0.1/tcp/0".parse().unwrap()],
            allow_non_global_addresses_in_dht: true,
            kademlia_mode: crate::KademliaMode::Static(libp2p::kad::Mode::Server),
            bootstrap_addresses: bootstrap,
            ..Config::default()
        };
        let (node, mut node_runner) = construct(config).unwrap();
        let (address_sender, address_receiver) = oneshot::channel();
        let handler = node.on_new_listener(Arc::new({
            let address_sender = Mutex::new(Some(address_sender));
            move |address| {
                if let Some(address_sender) = address_sender.lock().take() {
                    address_sender.send(address.clone()).unwrap();
                }
            }
        }));
        tokio::spawn(async move {
            node_runner.run().await;
        });
        let address = address_receiver.await.unwrap().with_p2p(node.id()).unwrap();
        drop(handler);
        (node, address)
    }

    let (node_1, address_1) = start(Vec::new()).await;
    let (node_2, _) = start(vec![address_1.clone()]).await;
    node_2.bootstrap().await.unwrap();
    let (node_3, _) = start(vec![address_1]).await;
    node_3.bootstrap().await.unwrap();

    let key = crate::Multihash::from(node_2.id());
    let mut found = None;
    for _ in 0..50 {
        let peers: Vec<_> = node_3
            .get_closest_peers_with_addresses(key)
            .await
            .unwrap()
            .collect()
            .await;
        found = peers.into_iter().find(|(peer, _)| *peer == node_2.id());
        if found.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let (_, addresses) = found.expect("the lookup finds node 2");
    assert!(
        !addresses.is_empty(),
        "the lookup returns node 2's addresses"
    );
    drop(node_1);
}

/// A peer whose connection closed (idle) is dialled again at once, in both directions. A dial
/// reuses the listening port, so the new connection has the same address 4-tuple as the previous
/// one, which is still in `TIME_WAIT` on the side that closed first: macOS and Windows fail such
/// a connect with `AddrInUse`, and the transport must dial again from a new port (Linux fails it
/// with `AddrNotAvailable`, which `libp2p-tcp` already retries).
#[tokio::test]
async fn redial_after_idle_close() {
    init_logger();

    async fn start() -> (crate::Node, libp2p::Multiaddr) {
        let config = Config {
            listen_on: vec!["/ip4/127.0.0.1/tcp/0".parse().unwrap()],
            allow_non_global_addresses_in_dht: true,
            request_response_protocols: vec![GenericRequestHandler::<ExampleRequest>::create(
                |_, _| async { Some(ExampleResponse) },
            )],
            ..Config::default()
        };
        let (node, mut node_runner) = construct(config).unwrap();
        let (address_sender, address_receiver) = oneshot::channel();
        let listener = node.on_new_listener(Arc::new({
            let address_sender = Mutex::new(Some(address_sender));
            move |address| {
                if let Some(address_sender) = address_sender.lock().take() {
                    address_sender.send(address.clone()).unwrap();
                }
            }
        }));
        tokio::spawn(async move {
            node_runner.run().await;
        });
        let address = address_receiver.await.unwrap();
        drop(listener);
        (node, address)
    }

    let (node_1, address_1) = start().await;
    let (node_2, address_2) = start().await;
    for round in 0..4 {
        let (from, to, address) = if round % 2 == 0 {
            (&node_2, &node_1, &address_1)
        } else {
            (&node_1, &node_2, &address_2)
        };
        from.send_generic_request(to.id(), vec![address.clone()], ExampleRequest)
            .await
            .unwrap_or_else(|error| panic!("request {round}: {error}"));
        // Wait for the idle connection to close (3 s idle timeout) at both ends.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !node_1.connected_peers().await.unwrap().is_empty()
            || !node_2.connected_peers().await.unwrap().is_empty()
        {
            assert!(
                std::time::Instant::now() < deadline,
                "the idle connection did not close"
            );
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
}
