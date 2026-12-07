//! `history-roots`: AIP-8 recomputation of the hash roots of archived history.
//!
//! - `recompute`: fetch every piece of segments `0 … S_c − 1` from the DSN (piece caches first,
//!   then archival storage), check each against the segment commitment the node reports, compute
//!   the record and segment roots, and write them with the digest.
//! - `check`: re-check an output directory offline (lists hash to roots, digest).
//! - `fill`: development chains only; write `system.remark`s from Alice until history has grown by
//!   the given amount, so that segments are archived.

use anyhow::{Context, anyhow, bail};
use async_lock::Semaphore;
use clap::{Parser, Subcommand};
use futures::StreamExt;
use jsonrpsee::core::client::ClientT;
use jsonrpsee::rpc_params;
use jsonrpsee::ws_client::{WsClient, WsClientBuilder};
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::pieces::{Piece, PieceIndex, Record};
use subspace_core_primitives::segments::{SegmentCommitment, SegmentHeader, SegmentIndex};
use subspace_erasure_coding::ErasureCoding;
use subspace_history_roots::{Output, check_output, recompute_segment};
use subspace_kzg::Kzg;
use subspace_networking::libp2p::kad::Mode;
use subspace_networking::libp2p::{Multiaddr, identity};
use subspace_networking::protocols::request_response::handlers::cached_piece_by_index::CachedPieceByIndexRequestHandler;
use subspace_networking::protocols::request_response::handlers::piece_by_index::PieceByIndexRequestHandler;
use subspace_networking::utils::piece_provider::{NoPieceValidator, PieceProvider};
use subspace_networking::{Config, KademliaMode, construct};
use subspace_rpc_primitives::{FarmerAppInfo, MAX_SEGMENT_HEADERS_PER_REQUEST};
use tracing::{info, warn};

#[derive(Parser)]
#[command(about = "AIP-8: recompute hash roots of archived history from KZG-checked pieces")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Source {
    Cache,
    Archival,
    Both,
}

#[derive(Subcommand)]
enum Command {
    /// Recompute the roots of segments 0 … S_c − 1
    Recompute {
        /// Node WebSocket RPC (segment commitments, DSN bootstrap nodes)
        #[arg(long, default_value = "ws://127.0.0.1:9944")]
        node_rpc_url: String,
        /// S_c: recompute segments below this index (default: every archived segment)
        #[arg(long)]
        up_to: Option<u64>,
        /// Output directory
        #[arg(long)]
        out: PathBuf,
        /// Extra DSN bootstrap nodes, added to the node's
        #[arg(long = "bootstrap-node")]
        bootstrap_nodes: Vec<Multiaddr>,
        /// Allow private addresses in the DHT (development networks)
        #[arg(long)]
        allow_private_ips: bool,
        /// Concurrent piece requests
        #[arg(long, default_value_t = 64)]
        concurrency: usize,
        /// Attempts per piece before giving up
        #[arg(long, default_value_t = 5)]
        attempts: u32,
        /// Where pieces come from: piece caches, archival storage (farmers' plots), or caches
        /// first and plots for the rest
        #[arg(long, value_enum, default_value_t = Source::Both)]
        source: Source,
    },
    /// Re-check an output directory offline
    Check {
        /// Output directory of `recompute`
        dir: PathBuf,
    },
    /// Development chains only: write remarks from Alice until history grew by `--mib` MiB
    Fill {
        #[arg(long, default_value = "ws://127.0.0.1:9944")]
        node_rpc_url: String,
        /// MiB of remarks to write
        #[arg(long)]
        mib: usize,
        /// Size of one remark in KiB
        #[arg(long, default_value_t = 1024)]
        remark_kib: usize,
        /// Remarks submitted together (they share blocks)
        #[arg(long, default_value_t = 6)]
        batch: usize,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,subspace_networking=warn,libp2p=warn".into()),
        )
        .init();
    match Cli::parse().command {
        Command::Recompute {
            node_rpc_url,
            up_to,
            out,
            bootstrap_nodes,
            allow_private_ips,
            concurrency,
            attempts,
            source,
        } => {
            recompute(
                &node_rpc_url,
                up_to,
                out,
                bootstrap_nodes,
                allow_private_ips,
                concurrency,
                attempts,
                source,
            )
            .await
        }
        Command::Check { dir } => {
            let (count, digest) = check_output(&dir)?;
            println!("S_c {count}\ndigest {}", hex::encode(digest));
            Ok(())
        }
        Command::Fill {
            node_rpc_url,
            mib,
            remark_kib,
            batch,
        } => fill(&node_rpc_url, mib, remark_kib, batch).await,
    }
}

async fn rpc(url: &str) -> anyhow::Result<WsClient> {
    WsClientBuilder::default()
        .request_timeout(Duration::from_secs(120))
        .max_response_size(64 * 1024 * 1024)
        .build(url)
        .await
        .with_context(|| format!("connecting to {url}"))
}

async fn last_segment_index(client: &WsClient) -> anyhow::Result<Option<SegmentIndex>> {
    let last: Vec<Option<SegmentHeader>> = client
        .request("subspace_lastSegmentHeaders", rpc_params![1u32])
        .await
        .context("subspace_lastSegmentHeaders")?;
    Ok(last.into_iter().flatten().next().map(|h| h.segment_index()))
}

async fn segment_commitments(
    client: &WsClient,
    count: u64,
) -> anyhow::Result<Vec<SegmentCommitment>> {
    let mut out = Vec::with_capacity(count as usize);
    let indexes: Vec<SegmentIndex> = (0..count).map(SegmentIndex::from).collect();
    for chunk in indexes.chunks(MAX_SEGMENT_HEADERS_PER_REQUEST) {
        let headers: Vec<Option<SegmentHeader>> = client
            .request("subspace_segmentHeaders", rpc_params![chunk.to_vec()])
            .await
            .context("subspace_segmentHeaders")?;
        for (index, header) in chunk.iter().zip(headers) {
            let header = header.ok_or_else(|| anyhow!("node has no header for segment {index}"))?;
            if header.segment_index() != *index {
                bail!(
                    "node returned segment {} for {index}",
                    header.segment_index()
                );
            }
            out.push(header.segment_commitment());
        }
    }
    Ok(out)
}

#[derive(Default)]
struct Sources {
    cache: u64,
    archival: u64,
    retries: u64,
}

#[allow(clippy::too_many_arguments)]
async fn recompute(
    node_rpc_url: &str,
    up_to: Option<u64>,
    out: PathBuf,
    mut bootstrap_nodes: Vec<Multiaddr>,
    allow_private_ips: bool,
    concurrency: usize,
    attempts: u32,
    source: Source,
) -> anyhow::Result<()> {
    let started = Instant::now();
    let client = rpc(node_rpc_url).await?;
    let app_info: FarmerAppInfo = client
        .request("subspace_getFarmerAppInfo", rpc_params![])
        .await
        .context("subspace_getFarmerAppInfo")?;
    let last = last_segment_index(&client)
        .await?
        .ok_or_else(|| anyhow!("no segment archived yet"))?;
    let archived = u64::from(last) + 1;
    let s_c = up_to.unwrap_or(archived);
    if s_c > archived {
        bail!("--up-to {s_c} but only {archived} segments are archived");
    }
    let commitments = segment_commitments(&client, s_c).await?;
    info!(s_c, archived, "segment commitments read from the node");

    // DSN client, as the gateway configures it.
    bootstrap_nodes.extend(app_info.dsn_bootstrap_nodes.iter().cloned());
    let config = Config {
        bootstrap_addresses: bootstrap_nodes,
        allow_non_global_addresses_in_dht: allow_private_ips,
        request_response_protocols: vec![
            CachedPieceByIndexRequestHandler::create(|_, _| async { None }),
            PieceByIndexRequestHandler::create(|_, _| async { None }),
        ],
        kademlia_mode: KademliaMode::Static(Mode::Client),
        ..Config::new(
            hex::encode(app_info.genesis_hash),
            identity::Keypair::from(identity::ed25519::Keypair::generate()),
            None,
        )
    };
    let (node, mut node_runner) = construct(config)?;
    tokio::spawn(async move { node_runner.run().await });
    let wait = Instant::now();
    while node
        .connected_peers()
        .await
        .map(|p| p.is_empty())
        .unwrap_or(true)
    {
        if wait.elapsed() > Duration::from_secs(60) {
            bail!("no DSN peer within 60 s");
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    info!(
        peers = node.connected_peers().await.map(|p| p.len()).unwrap_or(0),
        "DSN connected"
    );
    // Fill the routing table before lookups (piece caches are found by closeness to keys).
    if let Err(error) = node.bootstrap().await {
        warn!(%error, "DSN bootstrap");
    }
    let provider = PieceProvider::new(
        node.clone(),
        NoPieceValidator,
        Arc::new(Semaphore::new(concurrency)),
    );

    let kzg = Kzg::new();
    let erasure_coding = ErasureCoding::new(
        NonZeroUsize::new(Record::NUM_S_BUCKETS.next_power_of_two().ilog2() as usize)
            .expect("not zero"),
    )
    .map_err(|e| anyhow!("erasure coding: {e}"))?;
    let output = Output::create(&out)?;
    let mut sources = Sources::default();
    let mut roots: Vec<Blake3Hash> = Vec::with_capacity(s_c as usize);
    let (mut fetch_time, mut check_time) = (Duration::ZERO, Duration::ZERO);

    for (index, commitment) in (0..s_c).map(SegmentIndex::from).zip(commitments) {
        let t = Instant::now();
        let pieces = fetch_segment(&provider, index, attempts, source, &mut sources).await?;
        fetch_time += t.elapsed();
        let t = Instant::now();
        let (kzg_c, ec_c) = (kzg.clone(), erasure_coding.clone());
        let segment = tokio::task::spawn_blocking(move || {
            recompute_segment(&kzg_c, &ec_c, index, commitment, &pieces)
        })
        .await??;
        check_time += t.elapsed();
        output.write_segment(&segment)?;
        info!(
            segment = %index,
            root = %hex::encode(segment.segment_root),
            "segment checked and recomputed"
        );
        roots.push(segment.segment_root);
    }
    let digest = output.write_digest(&roots)?;
    let summary = serde_json::json!({
        "s_c": s_c,
        "digest": hex::encode(digest),
        "genesis_hash": hex::encode(app_info.genesis_hash),
        "segments_archived_at_start": archived,
        "pieces_from_cache": sources.cache,
        "pieces_from_archival_storage": sources.archival,
        "piece_retries": sources.retries,
        "fetch_s": fetch_time.as_secs_f64(),
        "check_and_hash_s": check_time.as_secs_f64(),
        "total_s": started.elapsed().as_secs_f64(),
        "threads": rayon::current_num_threads(),
        "source": match source { Source::Cache => "cache", Source::Archival => "archival", Source::Both => "both" },
    });
    std::fs::write(
        out.join("summary.json"),
        serde_json::to_string_pretty(&summary)?,
    )?;
    println!("S_c {s_c}\ndigest {}", hex::encode(digest));
    println!("{summary}");
    Ok(())
}

/// The 256 pieces of a segment in position order: piece caches first, then archival storage,
/// up to `attempts` rounds for the missing ones.
async fn fetch_segment(
    provider: &PieceProvider<NoPieceValidator>,
    index: SegmentIndex,
    attempts: u32,
    source: Source,
    sources: &mut Sources,
) -> anyhow::Result<Vec<Piece>> {
    let indexes = index.segment_piece_indexes();
    let mut got: HashMap<PieceIndex, Piece> = HashMap::with_capacity(indexes.len());
    for attempt in 0..attempts {
        let missing: Vec<PieceIndex> = indexes
            .iter()
            .copied()
            .filter(|i| !got.contains_key(i))
            .collect();
        if missing.is_empty() {
            break;
        }
        if attempt > 0 {
            sources.retries += missing.len() as u64;
            warn!(segment = %index, missing = missing.len(), attempt, "retrying missing pieces");
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        if source != Source::Archival {
            let mut stream = provider.get_from_cache(missing.clone()).await;
            while let Some((piece_index, piece)) = stream.next().await {
                if let Some(piece) = piece {
                    sources.cache += 1;
                    got.insert(piece_index, piece);
                }
            }
        }
        if source == Source::Cache {
            continue;
        }
        let still: Vec<PieceIndex> = missing
            .into_iter()
            .filter(|i| !got.contains_key(i))
            .collect();
        for piece_index in still {
            if let Some(piece) = provider
                .get_piece_from_archival_storage(piece_index, 10)
                .await
            {
                sources.archival += 1;
                got.insert(piece_index, piece);
            }
        }
    }
    indexes
        .iter()
        .map(|i| {
            got.remove(i)
                .ok_or_else(|| anyhow!("piece {i} of segment {index} not found"))
        })
        .collect()
}

async fn fill(url: &str, mib: usize, remark_kib: usize, batch: usize) -> anyhow::Result<()> {
    use sp_core::Pair;
    let node = subspace_poc2_tools::chain::Node::connect(url).await?;
    let client = rpc(url).await?;
    let alice = sp_keyring::Sr25519Keyring::Alice.pair();
    let remarks = mib * 1024 / remark_kib;
    let before = last_segment_index(&client).await?;
    info!(?before, remarks, remark_kib, "filling");
    let started = Instant::now();
    let mut sent = 0;
    let mut seed = u64::from(alice.public().0[0]) ^ started.elapsed().as_nanos() as u64 ^ 0x9e37;
    while sent < remarks {
        let n = batch.min(remarks - sent);
        let calls = (0..n)
            .map(|_| {
                let mut remark = vec![0u8; remark_kib * 1024];
                for chunk in remark.chunks_mut(8) {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    let bytes = seed.to_le_bytes();
                    chunk.copy_from_slice(&bytes[..chunk.len()]);
                }
                subspace_runtime::RuntimeCall::System(frame_system_remark(remark))
            })
            .collect();
        node.submit_many(&alice, calls).await?;
        sent += n;
        let last = last_segment_index(&client).await?;
        info!(
            sent,
            remarks,
            last_segment = ?last,
            elapsed_s = started.elapsed().as_secs(),
            "remarks included"
        );
    }
    Ok(())
}

fn frame_system_remark(remark: Vec<u8>) -> frame_system::Call<subspace_runtime::Runtime> {
    frame_system::Call::remark { remark }
}
