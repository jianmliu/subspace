use crate::constructor::temporary_bans::TemporaryBans;
use futures::FutureExt;
use futures::future::BoxFuture;
use libp2p::core::Transport;
use libp2p::core::multiaddr::{Multiaddr, Protocol};
use libp2p::core::muxing::StreamMuxerBox;
use libp2p::core::transport::{
    Boxed, DialOpts, ListenerId, PortUse, TransportError, TransportEvent,
};
use libp2p::dns::tokio::Transport as TokioTransport;
use libp2p::tcp::Config as GenTcpConfig;
use libp2p::tcp::tokio::Transport as TokioTcpTransport;
use libp2p::yamux::Config as YamuxConfig;
use libp2p::{PeerId, core, identity, noise};
use parking_lot::Mutex;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tracing::debug;

// Builds the transport stack that LibP2P will communicate over along with a relay client.
pub(super) fn build_transport(
    allow_non_global_addresses_in_dht: bool,
    keypair: &identity::Keypair,
    temporary_bans: Arc<Mutex<TemporaryBans>>,
    timeout: Duration,
    yamux_config: YamuxConfig,
) -> io::Result<Boxed<(PeerId, StreamMuxerBox)>> {
    let wrapped_tcp = {
        let tcp_config = GenTcpConfig::default().nodelay(true);

        CustomTransportWrapper::new(
            TokioTcpTransport::new(tcp_config),
            allow_non_global_addresses_in_dht,
            temporary_bans,
        )
    };

    let tcp_upgraded = {
        let noise =
            noise::Config::new(keypair).expect("Signing libp2p-noise static DH keypair failed.");

        wrapped_tcp
            .upgrade(core::upgrade::Version::V1Lazy)
            .authenticate(noise)
            .multiplex(yamux_config)
            .timeout(timeout)
            .boxed()
    };

    Ok(TokioTransport::system(tcp_upgraded)?.boxed())
}

/// Wraps the TCP transport: refuses non-global and temporarily banned addresses, and retries a
/// dial that reused the listening port and failed with `AddrInUse` from a new port.
///
/// A dial that reuses the listening port binds to it, so a connection to a peer whose previous
/// connection from the same port is still in `TIME_WAIT` has the same address 4-tuple. Linux then
/// fails the connect with `AddrNotAvailable`, which `libp2p-tcp` retries from a new port; macOS
/// and Windows fail it with `AddrInUse`, which `libp2p-tcp` returns as a dial failure. Idle
/// connections close after 3 s, so a peer re-dialled within `TIME_WAIT` (30 s on macOS) could
/// not be reached at all.
#[derive(Debug, Clone)]
struct CustomTransportWrapper<T> {
    base_transport: Arc<Mutex<T>>,
    allow_non_global_addresses: bool,
    temporary_bans: Arc<Mutex<TemporaryBans>>,
}

impl<T> CustomTransportWrapper<T> {
    fn new(
        base_transport: T,
        allow_non_global_addresses: bool,
        temporary_bans: Arc<Mutex<TemporaryBans>>,
    ) -> Self {
        CustomTransportWrapper {
            base_transport: Arc::new(Mutex::new(base_transport)),
            allow_non_global_addresses,
            temporary_bans,
        }
    }
}

impl<T> Transport for CustomTransportWrapper<T>
where
    T: Transport<Error = io::Error> + Unpin + Send + 'static,
    T::Output: Send,
    T::Dial: Send + 'static,
{
    type Output = T::Output;
    type Error = T::Error;
    type ListenerUpgrade = T::ListenerUpgrade;
    type Dial = BoxFuture<'static, Result<T::Output, T::Error>>;

    fn listen_on(
        &mut self,
        id: ListenerId,
        addr: Multiaddr,
    ) -> Result<(), TransportError<Self::Error>> {
        self.base_transport.lock().listen_on(id, addr)
    }

    fn remove_listener(&mut self, id: ListenerId) -> bool {
        self.base_transport.lock().remove_listener(id)
    }

    fn dial(
        &mut self,
        addr: Multiaddr,
        opts: DialOpts,
    ) -> Result<Self::Dial, TransportError<Self::Error>> {
        let mut addr_iter = addr.iter();

        match addr_iter.next() {
            Some(Protocol::Ip4(a)) if !(self.allow_non_global_addresses || a.is_global()) => {
                debug!(?a, "Not dialing non global IP address.",);
                return Err(TransportError::MultiaddrNotSupported(addr));
            }
            Some(Protocol::Ip6(a)) if !(self.allow_non_global_addresses || a.is_global()) => {
                debug!(?a, "Not dialing non global IP address.");
                return Err(TransportError::MultiaddrNotSupported(addr));
            }
            _ => {
                // TODO: This will not catch DNS records pointing to private addresses
            }
        }

        {
            let temporary_bans = self.temporary_bans.lock();
            for protocol in addr_iter {
                if let Protocol::P2p(peer_id) = protocol
                    && temporary_bans.is_banned(&peer_id)
                {
                    let error = io::Error::other("Peer is temporarily banned");
                    return Err(TransportError::Other(error.into()));
                }
            }
        }

        let dial = self.base_transport.lock().dial(addr.clone(), opts)?;
        if opts.port_use != PortUse::Reuse {
            return Ok(dial.boxed());
        }
        let base_transport = Arc::clone(&self.base_transport);
        Ok(async move {
            match dial.await {
                Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                    debug!(%addr, "Dial from the listening port failed with AddrInUse, dialing from a new port");
                    let dial = base_transport
                        .lock()
                        .dial(
                            addr,
                            DialOpts {
                                port_use: PortUse::New,
                                ..opts
                            },
                        )
                        .map_err(|error| match error {
                            TransportError::Other(error) => error,
                            TransportError::MultiaddrNotSupported(addr) => {
                                io::Error::other(format!("multiaddr not supported: {addr}"))
                            }
                        })?;
                    dial.await
                }
                result => result,
            }
        }
        .boxed())
    }

    fn poll(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<TransportEvent<Self::ListenerUpgrade, Self::Error>> {
        Pin::new(&mut *self.base_transport.lock()).poll(cx)
    }
}
