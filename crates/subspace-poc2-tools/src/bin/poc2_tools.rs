//! PoC-2 blob writer and data segment lifecycle driver for a `subspace-node --dev` chain.
//!
//! See the crate README for the end-to-end sequence.

use anyhow::{Context, anyhow, bail, ensure};
use clap::{Parser, Subcommand};
use pallet_subspace::data_segments::{BlobId, BlobStatus, RetentionPredicate};
use sp_core::{H256, Pair, sr25519};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use subspace_core_primitives::data_slots::DataSegmentStatus;
use subspace_core_primitives::hashes::blake3_hash;
use subspace_core_primitives::segments::DataSegmentIndex;
use subspace_poc2_tools::blob::{
    DATA_SEGMENT_SOURCE_BYTES, build_segment, erasure_coding, random_bytes, segment_source,
    segments_for_len,
};
use subspace_poc2_tools::chain::{Node, SolutionKind, subspace, sudo};
use subspace_poc2_tools::{metrics, piece_dir};
use subspace_runtime::RuntimeEvent;
use subspace_runtime_primitives::BlockNumber;

#[derive(Debug, Parser)]
#[command(about = "PoC-2 data segments: blob writer, lifecycle driver, import-time collector")]
struct Cli {
    /// Node JSON-RPC endpoint
    #[arg(long, global = true, default_value = "ws://127.0.0.1:9944")]
    rpc: String,
    /// Signer of blob extrinsics (dev keyring URI); `--sudo` signs root calls
    #[arg(long, global = true, default_value = "//Alice")]
    signer: String,
    /// Sudo key of the dev chain (Alice)
    #[arg(long, global = true, default_value = "//Alice")]
    sudo: String,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Clone, clap::Args)]
struct BlobSource {
    /// Blob bytes from a file
    #[arg(long, conflicts_with = "random_segments")]
    file: Option<PathBuf>,
    /// Generate a random blob filling this many data segments (128 MiB each)
    #[arg(long)]
    random_segments: Option<u32>,
    /// Seed of the generated blob
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// Retention predicate: `owner-release` (OnRelease by the owner, source 0), `never`, or
    /// `at-height=<N>`
    #[arg(long, default_value = "owner-release")]
    retention: String,
    /// Blob id (64 hex chars); default: derived from the content and the current time
    #[arg(long)]
    blob_id: Option<String>,
    /// Availability stage (1 or 2)
    #[arg(long, default_value_t = 1)]
    availability_stage: u8,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show H, live-set versions and, with --blob-id, a blob's data segments
    Status {
        #[arg(long)]
        blob_id: Option<String>,
    },
    /// Root: set the number of history slots H (once; before the farmer plots)
    SetHistorySlots { history_slots: u16 },
    /// Write a blob: build its data segments, open_blob, add_records, close_blob, then write the
    /// pieces as <pieces-dir>/data-segment-<index>/piece-<position>.bin
    Write {
        /// The farmer's --poc2-data-pieces-dir
        #[arg(long)]
        pieces_dir: PathBuf,
        #[command(flatten)]
        source: BlobSource,
    },
    /// Root: confirm a closed blob's availability (its data segments become Live)
    SetLive { blob_id: String },
    /// Root: create the next live-set version
    AdvanceVersion,
    /// Owner: release a blob (soft expiry now, hard expiry after G through the rate limiter)
    Release { blob_id: String },
    /// Anyone: remove a blob not closed within T_open
    DropExpired { blob_id: String },
    /// Root: move a data segment's status forward by hand
    ForceStatus {
        index: u64,
        /// pending, live, plotted, soft-expired, hard-expired, demoted, dropped
        status: String,
    },
    /// Print the lifecycle timeline block by block (events, active version, data-slot solutions,
    /// hits) until interrupted or the condition holds
    Watch {
        #[arg(long)]
        blob_id: Option<String>,
        /// First block to show (default: the next one)
        #[arg(long)]
        from: Option<BlockNumber>,
        /// Show every block, not only those with PoC-2 activity
        #[arg(long)]
        verbose: bool,
    },
    /// Run the whole lifecycle: write -> Pending -> Live -> listed -> active -> tickets ->
    /// Plotted -> Recoverable -> release -> SoftExpired -> HardExpired -> next version without it
    Lifecycle {
        /// The farmer's --poc2-data-pieces-dir
        #[arg(long)]
        pieces_dir: PathBuf,
        #[command(flatten)]
        source: BlobSource,
        /// Set H first if it is unset (only valid before the farmer plots)
        #[arg(long)]
        set_history_slots: Option<u16>,
        /// Blocks to wait for Recoverable (AIP-6 Section 5.4.3) before releasing anyway
        #[arg(long, default_value_t = 300)]
        plotted_timeout_blocks: u32,
        /// Blocks to wait for any other step
        #[arg(long, default_value_t = 600)]
        step_timeout_blocks: u32,
        /// Show every block, not only those with PoC-2 activity
        #[arg(long)]
        verbose: bool,
    },
    /// Per-block import times from a syncing (non-authoring) node's Prometheus endpoint, with
    /// each block's solution kinds; pass --rpc of that same node
    ImportTimes {
        /// e.g. http://127.0.0.1:9616/metrics
        #[arg(long)]
        metrics: String,
        /// Number of blocks to record
        #[arg(long, default_value_t = 100)]
        blocks: usize,
        /// Also write a CSV here
        #[arg(long)]
        csv: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let node = Node::connect(&cli.rpc).await?;
    let signer = pair(&cli.signer)?;
    let sudo_key = pair(&cli.sudo)?;
    match cli.command {
        Command::Status { blob_id } => {
            let blob_id = blob_id.as_deref().map(parse_blob_id).transpose()?;
            print_status(&node, blob_id.as_ref()).await
        }
        Command::SetHistorySlots { history_slots } => {
            set_history_slots(&node, &sudo_key, history_slots).await
        }
        Command::Write { pieces_dir, source } => {
            let (blob_id, indices) = write_blob(&node, &signer, &pieces_dir, &source).await?;
            println!("blob_id 0x{}", hex::encode(blob_id));
            println!(
                "data segments {:?}",
                indices.iter().map(|i| i.0).collect::<Vec<_>>()
            );
            Ok(())
        }
        Command::SetLive { blob_id } => {
            let blob_id = parse_blob_id(&blob_id)?;
            let included = node
                .submit(
                    &sudo_key,
                    sudo(subspace(pallet_subspace::Call::set_blob_live { blob_id })),
                )
                .await?;
            println!("set_blob_live in #{}", included.block_number);
            Ok(())
        }
        Command::AdvanceVersion => {
            let (version, number) = advance_version(&node, &sudo_key).await?;
            println!("live-set version {version} created at #{number}");
            Ok(())
        }
        Command::Release { blob_id } => {
            let blob_id = parse_blob_id(&blob_id)?;
            let included = node
                .submit(
                    &signer,
                    subspace(pallet_subspace::Call::release_blob { blob_id }),
                )
                .await?;
            println!("release_blob in #{}", included.block_number);
            Ok(())
        }
        Command::DropExpired { blob_id } => {
            let blob_id = parse_blob_id(&blob_id)?;
            let included = node
                .submit(
                    &signer,
                    subspace(pallet_subspace::Call::drop_expired_blob { blob_id }),
                )
                .await?;
            println!("drop_expired_blob in #{}", included.block_number);
            Ok(())
        }
        Command::ForceStatus { index, status } => {
            let status = parse_status(&status)?;
            let included = node
                .submit(
                    &sudo_key,
                    sudo(subspace(pallet_subspace::Call::force_data_segment_status {
                        index: DataSegmentIndex(index),
                        status,
                    })),
                )
                .await?;
            println!("force_data_segment_status in #{}", included.block_number);
            Ok(())
        }
        Command::Watch {
            blob_id,
            from,
            verbose,
        } => {
            let blob_id = blob_id.as_deref().map(parse_blob_id).transpose()?;
            let mut monitor = Monitor::new(&node, verbose).await?;
            if let Some(from) = from {
                monitor.last_processed = from.saturating_sub(1);
            }
            if let Some(blob_id) = blob_id {
                monitor.track_blob(&node, blob_id).await?;
            }
            monitor.run_until(&node, |_| false, None).await?;
            Ok(())
        }
        Command::Lifecycle {
            pieces_dir,
            source,
            set_history_slots: h,
            plotted_timeout_blocks,
            step_timeout_blocks,
            verbose,
        } => {
            lifecycle(
                &node,
                &signer,
                &sudo_key,
                LifecycleOptions {
                    pieces_dir,
                    source,
                    history_slots: h,
                    plotted_timeout_blocks,
                    step_timeout_blocks,
                    verbose,
                },
            )
            .await
        }
        Command::ImportTimes {
            metrics,
            blocks,
            csv,
        } => import_times(&node, &metrics, blocks, csv.as_deref()).await,
    }
}

fn pair(uri: &str) -> anyhow::Result<sr25519::Pair> {
    sr25519::Pair::from_string(uri, None).map_err(|e| anyhow!("bad key URI {uri}: {e:?}"))
}

fn parse_blob_id(s: &str) -> anyhow::Result<BlobId> {
    let bytes = hex::decode(s.trim_start_matches("0x")).context("blob id hex")?;
    bytes
        .try_into()
        .map_err(|_| anyhow!("blob id must be 32 bytes"))
}

fn parse_status(s: &str) -> anyhow::Result<DataSegmentStatus> {
    Ok(match s {
        "pending" => DataSegmentStatus::Pending,
        "live" => DataSegmentStatus::Live,
        "plotted" => DataSegmentStatus::Plotted,
        "soft-expired" => DataSegmentStatus::SoftExpired,
        "hard-expired" => DataSegmentStatus::HardExpired,
        "demoted" => DataSegmentStatus::Demoted,
        "dropped" => DataSegmentStatus::Dropped,
        _ => bail!("unknown status {s}"),
    })
}

fn parse_retention(s: &str, object: [u8; 32]) -> anyhow::Result<RetentionPredicate> {
    Ok(match s {
        "owner-release" => RetentionPredicate::OnRelease { source: 0, object },
        "never" => RetentionPredicate::Never,
        _ => match s.strip_prefix("at-height=") {
            Some(height) => RetentionPredicate::AtHeight {
                height: height.parse().context("at-height")?,
            },
            None => bail!("unknown retention {s}"),
        },
    })
}

async fn set_history_slots(node: &Node, sudo_key: &sr25519::Pair, h: u16) -> anyhow::Result<()> {
    let max_pieces_in_sector: u16 = node
        .runtime_call("SubspaceApi_max_pieces_in_sector", &[], None)
        .await?;
    if let Some(current) = node.history_slots(None).await? {
        bail!("H is already set to {current} (it can be set once)");
    }
    ensure!(
        h <= max_pieces_in_sector,
        "H = {h} exceeds M = {max_pieces_in_sector}"
    );
    let included = node
        .submit(
            sudo_key,
            sudo(subspace(pallet_subspace::Call::set_history_slots {
                history_slots: h,
            })),
        )
        .await?;
    println!(
        "H = {h} of M = {max_pieces_in_sector} ({} data slots per sector) set at #{}",
        max_pieces_in_sector - h,
        included.block_number
    );
    Ok(())
}

async fn advance_version(
    node: &Node,
    sudo_key: &sr25519::Pair,
) -> anyhow::Result<(u32, BlockNumber)> {
    let included = node
        .submit(
            sudo_key,
            sudo(subspace(pallet_subspace::Call::advance_live_set_version {})),
        )
        .await?;
    let version = included
        .events
        .iter()
        .find_map(|event| match event {
            RuntimeEvent::Subspace(pallet_subspace::Event::LiveSetVersionCreated {
                version,
                ..
            }) => Some(*version),
            _ => None,
        })
        .ok_or_else(|| anyhow!("no LiveSetVersionCreated event"))?;
    Ok((version, included.block_number))
}

/// Build the blob's segments into a staging directory, submit open_blob, add_records and
/// close_blob, check the chain's commitments against ours, and move each segment's pieces to
/// `data-segment-<index>`.
async fn write_blob(
    node: &Node,
    signer: &sr25519::Pair,
    pieces_dir: &Path,
    source: &BlobSource,
) -> anyhow::Result<(BlobId, Vec<DataSegmentIndex>)> {
    let bytes = match (&source.file, source.random_segments) {
        (Some(path), _) => fs::read(path).with_context(|| format!("reading {}", path.display()))?,
        (None, Some(n)) => {
            ensure!(n >= 1, "--random-segments must be at least 1");
            random_bytes(n as usize * DATA_SEGMENT_SOURCE_BYTES, source.seed)
        }
        (None, None) => bail!("give --file or --random-segments"),
    };
    ensure!(!bytes.is_empty(), "empty blob");
    let segments = segments_for_len(bytes.len());
    let length = bytes.len() as u64;
    let object: [u8; 32] = blake3_hash(&bytes).into();
    let blob_id = match &source.blob_id {
        Some(id) => parse_blob_id(id)?,
        None => {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos();
            blake3_hash(&[&object[..], &nanos.to_le_bytes()].concat()).into()
        }
    };
    let retention = parse_retention(&source.retention, object)?;
    println!(
        "blob 0x{}: {} bytes, {segments} data segment(s), retention {retention:?}",
        hex::encode(blob_id),
        bytes.len()
    );

    // Build every segment first (pieces to staging), so nothing is on chain if this fails
    fs::create_dir_all(pieces_dir)?;
    let kzg = subspace_kzg::Kzg::new();
    let erasure_coding = erasure_coding();
    let mut built = Vec::with_capacity(segments);
    for segment in 0..segments {
        let started = Instant::now();
        let data = build_segment(&kzg, &erasure_coding, &segment_source(&bytes, segment))
            .map_err(|e| anyhow!("building segment {segment}: {e}"))?;
        let staged = piece_dir::staging_segment_dir(pieces_dir, &blob_id, segment as u32);
        piece_dir::write_segment_pieces(&staged, &data.pieces)?;
        println!(
            "  segment {segment}: built and staged in {:.1}s (commitment 0x{})",
            started.elapsed().as_secs_f64(),
            hex::encode(data.segment_commitment.as_ref())
        );
        built.push((data.source_commitments, data.segment_commitment, staged));
    }
    drop(bytes);

    let open = node
        .submit(
            signer,
            subspace(pallet_subspace::Call::open_blob {
                blob_id,
                retention,
                object,
                owner_refund: subspace_runtime_primitives::AccountId::from(signer.public()),
                segments: segments as u32,
                length,
                availability_stage: source.availability_stage,
            }),
        )
        .await?;
    println!("  open_blob in #{}", open.block_number);

    let calls = built
        .iter()
        .enumerate()
        .map(|(segment, (commitments, _, _))| {
            subspace(pallet_subspace::Call::add_records {
                blob_id,
                segment: segment as u32,
                record_commitments: commitments.clone(),
            })
        })
        .collect::<Vec<_>>();
    let added = node.submit_many(signer, calls).await?;
    println!(
        "  add_records x{} in #{}..#{}",
        added.len(),
        added.first().map(|i| i.block_number).unwrap_or_default(),
        added.last().map(|i| i.block_number).unwrap_or_default()
    );

    let closed = node
        .submit(
            signer,
            subspace(pallet_subspace::Call::close_blob { blob_id }),
        )
        .await?;
    let indices = closed
        .events
        .iter()
        .find_map(|event| match event {
            RuntimeEvent::Subspace(pallet_subspace::Event::BlobClosed {
                data_segments, ..
            }) => Some(data_segments.clone()),
            _ => None,
        })
        .ok_or_else(|| anyhow!("no BlobClosed event"))?;
    println!(
        "  close_blob in #{}: data segments {:?} (Pending)",
        closed.block_number,
        indices.iter().map(|i| i.0).collect::<Vec<_>>()
    );

    // The chain derived each segment's commitment from our source commitments; it must equal ours
    let blob = node
        .blob(&blob_id, Some(closed.block_hash))
        .await?
        .ok_or_else(|| anyhow!("blob not on chain after close_blob"))?;
    ensure!(blob.status == BlobStatus::Closed, "blob not closed");
    ensure!(
        blob.data_segments == indices,
        "BlobClosed and storage disagree"
    );
    for (segment, ((_, commitment, _), index)) in built.iter().zip(&indices).enumerate() {
        let info = node
            .data_segment(*index, Some(closed.block_hash))
            .await?
            .ok_or_else(|| anyhow!("data segment {} not registered", index.0))?;
        ensure!(
            info.commitment == *commitment,
            "segment {segment}: chain commitment differs from the writer's"
        );
    }

    for ((_, _, staged), index) in built.iter().zip(&indices) {
        let target = piece_dir::commit_staged_segment(pieces_dir, staged, *index)?;
        println!(
            "  pieces of data segment {} -> {}",
            index.0,
            target.display()
        );
    }
    let _ = fs::remove_dir(piece_dir::staging_blob_dir(pieces_dir, &blob_id));
    Ok((blob_id, indices))
}

async fn print_status(node: &Node, blob_id: Option<&BlobId>) -> anyhow::Result<()> {
    let best = node.best_hash().await?;
    let number = node.best_number().await?;
    let max_pieces_in_sector: u16 = node
        .runtime_call("SubspaceApi_max_pieces_in_sector", &[], Some(best))
        .await?;
    let h = node.history_slots(Some(best)).await?;
    println!("best block #{number}");
    match h {
        Some(h) => println!(
            "H = {h}, M = {max_pieces_in_sector}: {} data slots per sector",
            max_pieces_in_sector - h
        ),
        None => println!("H unset (= M = {max_pieces_in_sector}): no data slots"),
    }
    let current = node.current_live_set_version(Some(best)).await?;
    let active = node.active_live_set_version(Some(best)).await?;
    println!("live-set version: latest {current:?}, active for the next block {active:?}");
    if let Some(current) = current {
        for version in 1..=current {
            if let Some(info) = node.live_set_version(version, Some(best)).await? {
                let list = node
                    .live_set_list(version, Some(best))
                    .await?
                    .unwrap_or_default();
                println!(
                    "  v{version}: created #{}, len {}, solutions {}, list {:?}",
                    info.created_at,
                    info.len,
                    node.data_slot_solutions(version, Some(best)).await?,
                    list.iter().map(|i| i.0).collect::<Vec<_>>()
                );
            }
        }
    }
    println!(
        "counting data segments {}, hard-expiry queue {:?}",
        node.counting_data_segments(Some(best)).await?,
        node.hard_expiry_queue(Some(best))
            .await?
            .iter()
            .map(|(i, at)| (i.0, *at))
            .collect::<Vec<_>>()
    );
    if let Some(blob_id) = blob_id {
        let blob = node
            .blob(blob_id, Some(best))
            .await?
            .ok_or_else(|| anyhow!("unknown blob"))?;
        println!(
            "blob 0x{}: {:?}, {} segment(s), released {}, opened #{}, tickets {}",
            hex::encode(blob_id),
            blob.status,
            blob.segments,
            blob.released,
            blob.opened_at,
            node.blob_tickets(blob_id, Some(best)).await?
        );
        for index in &blob.data_segments {
            let info = node
                .data_segment(*index, Some(best))
                .await?
                .ok_or_else(|| anyhow!("data segment {} missing", index.0))?;
            println!(
                "  data segment {}: {:?} since #{}, first listed in {:?}, tickets {}",
                index.0,
                info.status,
                info.status_changed_at,
                info.first_live_version,
                node.segment_tickets(*index, Some(best)).await?
            );
        }
    }
    Ok(())
}

/// Follows the chain block by block and prints the PoC-2 timeline
struct Monitor {
    started: Instant,
    verbose: bool,
    last_processed: BlockNumber,
    blob: Option<BlobId>,
    segments: BTreeSet<DataSegmentIndex>,
    statuses: BTreeMap<DataSegmentIndex, DataSegmentStatus>,
    hits: BTreeMap<DataSegmentIndex, u32>,
    active_version: Option<u32>,
    latest_version: Option<u32>,
    blob_plotted: bool,
    blob_recoverable: bool,
    /// Tickets counted for the tracked blob (`TicketCounted` events), consensus solutions
    /// on its segments included
    tickets: u32,
    /// (block, what) of the first time each milestone was seen
    milestones: Vec<(BlockNumber, f64, String)>,
    /// Totals over processed blocks: (block history, block data, vote history, vote data)
    solution_counts: [u64; 4],
}

impl Monitor {
    async fn new(node: &Node, verbose: bool) -> anyhow::Result<Self> {
        let best = node.best_hash().await?;
        Ok(Self {
            started: Instant::now(),
            verbose,
            last_processed: node.best_number().await?,
            blob: None,
            segments: BTreeSet::new(),
            statuses: BTreeMap::new(),
            hits: BTreeMap::new(),
            active_version: node.active_live_set_version(Some(best)).await?,
            latest_version: node.current_live_set_version(Some(best)).await?,
            blob_plotted: false,
            blob_recoverable: false,
            tickets: 0,
            milestones: Vec::new(),
            solution_counts: [0; 4],
        })
    }

    async fn track_blob(&mut self, node: &Node, blob_id: BlobId) -> anyhow::Result<()> {
        self.blob = Some(blob_id);
        if let Some(blob) = node.blob(&blob_id, None).await? {
            for index in blob.data_segments {
                self.track_segment(node, index).await?;
            }
        }
        Ok(())
    }

    async fn track_segment(&mut self, node: &Node, index: DataSegmentIndex) -> anyhow::Result<()> {
        self.segments.insert(index);
        if let Some(info) = node.data_segment(index, None).await? {
            self.statuses.insert(index, info.status);
        }
        Ok(())
    }

    fn elapsed(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    fn milestone(&mut self, number: BlockNumber, what: String) {
        let elapsed = self.elapsed();
        println!("[{elapsed:7.1}s #{number}] ** {what}");
        self.milestones.push((number, elapsed, what));
    }

    fn all_tracked(&self, status: DataSegmentStatus) -> bool {
        !self.segments.is_empty()
            && self
                .segments
                .iter()
                .all(|index| self.statuses.get(index) == Some(&status))
    }

    /// Process blocks until `done` holds (checked after every block), or `timeout_blocks` blocks
    /// pass. Returns whether `done` held.
    async fn run_until(
        &mut self,
        node: &Node,
        done: impl Fn(&Self) -> bool,
        timeout_blocks: Option<u32>,
    ) -> anyhow::Result<bool> {
        let deadline = timeout_blocks.map(|t| self.last_processed + t);
        loop {
            if done(self) {
                return Ok(true);
            }
            let best = node.best_number().await?;
            if best <= self.last_processed {
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
            for number in self.last_processed + 1..=best {
                self.process_block(node, number).await?;
                self.last_processed = number;
                if done(self) {
                    return Ok(true);
                }
                if deadline.is_some_and(|d| number >= d) {
                    return Ok(false);
                }
            }
        }
    }

    async fn process_block(&mut self, node: &Node, number: BlockNumber) -> anyhow::Result<()> {
        let hash = node
            .block_hash(number)
            .await?
            .ok_or_else(|| anyhow!("no block #{number}"))?;
        let elapsed = self.elapsed();
        let mut lines = Vec::new();
        let mut block_tickets = 0u32;

        for record in node.events(hash).await? {
            let RuntimeEvent::Subspace(event) = record.event else {
                continue;
            };
            use pallet_subspace::Event as E;
            match event {
                E::HistorySlotsSet { history_slots } => {
                    self.milestone(number, format!("H set to {history_slots}"));
                }
                E::DataSegmentRegistered { index, .. } if self.segments.contains(&index) => {
                    self.statuses.insert(index, DataSegmentStatus::Pending);
                    if self.all_tracked(DataSegmentStatus::Pending) {
                        self.milestone(
                            number,
                            format!(
                                "all data segments {:?} registered Pending",
                                self.segments.iter().map(|i| i.0).collect::<Vec<_>>()
                            ),
                        );
                    }
                }
                E::DataSegmentStatusChanged { index, status } => {
                    if self.segments.contains(&index) {
                        self.statuses.insert(index, status);
                        lines.push(format!("data segment {} -> {status:?}", index.0));
                        // One milestone per status, when every tracked segment has reached it
                        if self.all_tracked(status) {
                            self.milestone(
                                number,
                                format!(
                                    "all data segments {:?} {status:?}",
                                    self.segments.iter().map(|i| i.0).collect::<Vec<_>>()
                                ),
                            );
                        }
                    }
                }
                E::LiveSetVersionCreated { version, len, .. } => {
                    self.latest_version = Some(version);
                    let list = node
                        .live_set_list(version, Some(hash))
                        .await?
                        .unwrap_or_default();
                    let listed = self
                        .segments
                        .iter()
                        .filter(|index| list.contains(index))
                        .map(|index| index.0)
                        .collect::<Vec<_>>();
                    self.milestone(
                        number,
                        format!(
                            "live-set version {version} created: len {len}, lists tracked {listed:?}{}",
                            if self.segments.is_empty() || listed.len() == self.segments.len() {
                                String::new()
                            } else if listed.is_empty() {
                                " (none of the tracked segments)".to_string()
                            } else {
                                " (some tracked segments missing)".to_string()
                            }
                        ),
                    );
                }
                E::BlobOpened { blob_id, .. }
                | E::BlobClosed { blob_id, .. }
                | E::BlobDropped { blob_id }
                | E::BlobReleased { blob_id }
                    if Some(blob_id) == self.blob =>
                {
                    let what = match event {
                        E::BlobOpened { .. } => "opened".to_string(),
                        E::BlobClosed { data_segments, .. } => {
                            format!("closed: data segments {data_segments:?}")
                        }
                        E::BlobDropped { .. } => "dropped".to_string(),
                        _ => "released (predicate fired)".to_string(),
                    };
                    self.milestone(number, format!("blob {what}"));
                }
                E::BlobPlotted { blob_id, hits } if Some(blob_id) == self.blob => {
                    self.blob_plotted = true;
                    self.milestone(number, format!("blob Plotted with {hits} tickets"));
                }
                E::BlobRecoverable { blob_id } if Some(blob_id) == self.blob => {
                    self.blob_recoverable = true;
                    self.milestone(
                        number,
                        format!("blob Recoverable with {} tickets", self.tickets),
                    );
                }
                E::TicketCounted { blob_id, .. } if Some(blob_id) == self.blob => {
                    if self.tickets == 0 {
                        self.milestone(number, "first ticket counted".to_string());
                    }
                    self.tickets += 1;
                    block_tickets += 1;
                }
                _ => {}
            }
        }

        if block_tickets > 0 {
            lines.push(format!(
                "tickets counted: {block_tickets} (blob total {})",
                self.tickets
            ));
        }

        // Active version for the next block, as block import and the farmer see it
        let active = node.active_live_set_version(Some(hash)).await?;
        if active != self.active_version {
            self.active_version = active;
            self.milestone(
                number,
                format!("live-set version {active:?} active from the next block"),
            );
        }

        // Solutions of the block and its votes
        let solutions = node.block_solutions(hash).await?;
        let mut data_hits = Vec::new();
        if let Some(kind) = solutions.block {
            self.solution_counts[usize::from(kind.is_data())] += 1;
        }
        for kind in &solutions.votes {
            self.solution_counts[2 + usize::from(kind.is_data())] += 1;
        }
        let describe = |kind: &SolutionKind| match kind {
            SolutionKind::History { piece_offset } => format!("history@{piece_offset}"),
            SolutionKind::Data {
                piece_offset,
                version,
                data_segment,
            } => format!("data@{piece_offset}(v{version},seg {})", data_segment.0),
        };
        let any_data = solutions.block.is_some_and(|k| k.is_data())
            || solutions.votes.iter().any(|k| k.is_data());
        for kind in solutions.block.iter().chain(&solutions.votes) {
            if let SolutionKind::Data { data_segment, .. } = kind
                && self.segments.contains(data_segment)
            {
                data_hits.push(*data_segment);
            }
        }
        if any_data || self.verbose {
            lines.push(format!(
                "block solution {}, votes [{}]",
                solutions
                    .block
                    .as_ref()
                    .map(describe)
                    .unwrap_or_else(|| "-".to_string()),
                solutions
                    .votes
                    .iter()
                    .map(describe)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }

        // Consensus solutions count as tickets at finalization of the block that carries them
        if !data_hits.is_empty() {
            let mut changed = Vec::new();
            for index in &self.segments {
                let hits = node.segment_tickets(*index, Some(hash)).await?;
                if self.hits.insert(*index, hits) != Some(hits) {
                    changed.push(format!("{}={hits}", index.0));
                }
            }
            let blob_hits = match &self.blob {
                Some(blob_id) => node.blob_tickets(blob_id, Some(hash)).await?,
                None => 0,
            };
            lines.push(format!(
                "hits: segments [{}], blob {blob_hits}",
                changed.join(", ")
            ));
            if self.hits.values().all(|h| *h > 0) && self.hits.len() == self.segments.len() {
                let first = !self
                    .milestones
                    .iter()
                    .any(|(_, _, what)| what.starts_with("every data segment hit"));
                if first {
                    self.milestone(number, "every data segment hit at least once".to_string());
                }
            }
        }

        for line in lines {
            println!("[{elapsed:7.1}s #{number}] {line}");
        }
        Ok(())
    }
}

struct LifecycleOptions {
    pieces_dir: PathBuf,
    source: BlobSource,
    history_slots: Option<u16>,
    plotted_timeout_blocks: u32,
    step_timeout_blocks: u32,
    verbose: bool,
}

async fn lifecycle(
    node: &Node,
    signer: &sr25519::Pair,
    sudo_key: &sr25519::Pair,
    options: LifecycleOptions,
) -> anyhow::Result<()> {
    let step = Some(options.step_timeout_blocks);
    match (node.history_slots(None).await?, options.history_slots) {
        (Some(h), _) => println!("H = {h} (already set)"),
        (None, Some(h)) => {
            println!(
                "WARNING: setting H now; a farmer that already plotted with H = M has no data slots \
                 in those sectors"
            );
            set_history_slots(node, sudo_key, h).await?;
        }
        (None, None) => bail!(
            "H is unset, so sectors have no data slots: run `set-history-slots` before the farmer \
             plots, or pass --set-history-slots"
        ),
    }

    let mut monitor = Monitor::new(node, options.verbose).await?;
    let start_block = monitor.last_processed;
    monitor.milestone(start_block, "lifecycle start".to_string());

    // write -> Pending
    let (blob_id, indices) = write_blob(node, signer, &options.pieces_dir, &options.source).await?;
    monitor.blob = Some(blob_id);
    for index in &indices {
        monitor.segments.insert(*index);
    }
    ensure!(
        monitor
            .run_until(node, |m| m.all_tracked(DataSegmentStatus::Pending), step)
            .await?,
        "data segments did not show up as Pending"
    );

    // Pending -> Live (root stands in for the availability attestation)
    let included = node
        .submit(
            sudo_key,
            sudo(subspace(pallet_subspace::Call::set_blob_live { blob_id })),
        )
        .await?;
    println!("set_blob_live in #{}", included.block_number);
    ensure!(
        monitor
            .run_until(node, |m| m.all_tracked(DataSegmentStatus::Live), step)
            .await?,
        "data segments did not become Live"
    );

    // Live -> listed in a new version
    let (version, created_at) = advance_version(node, sudo_key).await?;
    println!("advance_live_set_version: version {version} at #{created_at}");
    let list = node
        .live_set_list(version, None)
        .await?
        .with_context(|| format!("version {version} is not served by the node"))?;
    ensure!(
        indices.iter().all(|i| list.contains(i)),
        "version {version} does not list the blob's data segments"
    );

    // listed -> active after D_v
    ensure!(
        monitor
            .run_until(node, |m| m.active_version >= Some(version), step)
            .await?,
        "version {version} did not become active"
    );

    // active -> tickets -> Plotted -> Recoverable (needs the farmer with the pieces directory)
    println!(
        "waiting up to {} blocks for tickets, Plotted and Recoverable (the farmer must have \
         --poc2-data-pieces-dir {})",
        options.plotted_timeout_blocks,
        options.pieces_dir.display()
    );
    let plotted = monitor
        .run_until(
            node,
            |m| m.blob_recoverable,
            Some(options.plotted_timeout_blocks),
        )
        .await?;
    if !plotted {
        println!(
            "blob not Recoverable within the timeout (Plotted: {}); releasing it anyway",
            monitor.blob_plotted
        );
    }

    // release -> SoftExpired
    let included = node
        .submit(
            signer,
            subspace(pallet_subspace::Call::release_blob { blob_id }),
        )
        .await?;
    println!("release_blob in #{}", included.block_number);
    ensure!(
        monitor
            .run_until(
                node,
                |m| m.all_tracked(DataSegmentStatus::SoftExpired),
                step
            )
            .await?,
        "data segments did not soft-expire"
    );
    let queue = node.hard_expiry_queue(None).await?;
    println!(
        "hard-expiry queue (segment, eligible at): {:?}; processed at era boundaries, at most \
         max(1, 10% of counting segments) per era",
        queue.iter().map(|(i, at)| (i.0, *at)).collect::<Vec<_>>()
    );

    // SoftExpired -> HardExpired after G, through the rate limiter
    let hard_timeout = options.step_timeout_blocks * (indices.len() as u32).max(1);
    ensure!(
        monitor
            .run_until(
                node,
                |m| m.all_tracked(DataSegmentStatus::HardExpired),
                Some(hard_timeout)
            )
            .await?,
        "data segments did not hard-expire"
    );

    // Next version without it
    let (next, created_at) = advance_version(node, sudo_key).await?;
    println!("advance_live_set_version: version {next} at #{created_at}");
    // A version the node does not serve proves nothing: fail rather than check an empty list
    let list = node
        .live_set_list(next, None)
        .await?
        .with_context(|| format!("version {next} is not served by the node"))?;
    ensure!(
        indices.iter().all(|i| !list.contains(i)),
        "version {next} still lists the blob's data segments"
    );
    ensure!(
        monitor
            .run_until(node, |m| m.active_version >= Some(next), step)
            .await?,
        "version {next} did not become active"
    );

    let [bh, bd, vh, vd] = monitor.solution_counts;
    println!();
    println!(
        "Timeline (blob 0x{}, data segments {:?}):",
        hex::encode(blob_id),
        indices.iter().map(|i| i.0).collect::<Vec<_>>()
    );
    for (number, elapsed, what) in &monitor.milestones {
        println!("  #{number:<6} {elapsed:8.1}s  {what}");
    }
    println!(
        "Solutions seen: blocks {bh} history / {bd} data; votes {vh} history / {vd} data; final \
         segment hits {:?}",
        monitor
            .hits
            .iter()
            .map(|(i, h)| (i.0, *h))
            .collect::<Vec<_>>()
    );
    Ok(())
}

async fn import_times(
    node: &Node,
    metrics_url: &str,
    blocks: usize,
    csv: Option<&Path>,
) -> anyhow::Result<()> {
    let read = || -> anyhow::Result<(f64, u64, f64, u64, Option<u64>)> {
        let page = metrics::fetch(metrics_url)?;
        let (import_sum, import_count) =
            metrics::histogram(&page, metrics::IMPORT_TIME, &[]).unwrap_or((0.0, 0));
        let (verify_sum, verify_count) =
            metrics::histogram(&page, metrics::VERIFICATION_TIME, &[("result", "success")])
                .unwrap_or((0.0, 0));
        Ok((
            import_sum,
            import_count,
            verify_sum,
            verify_count,
            metrics::best_height(&page),
        ))
    };
    let (mut import_sum, mut import_count, mut verify_sum, mut verify_count, _) = read()?;
    println!(
        "recording {blocks} imports from {metrics_url} (blocks imported from the network only; \
         scrape a node that does not author)"
    );
    // (block, import ms, verification ms)
    let mut samples = Vec::<(u64, f64, f64)>::new();
    let mut skipped = 0;
    while samples.len() < blocks {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (s, c, vs, vc, best) = read()?;
        if c == import_count {
            continue;
        }
        if c == import_count + 1 && vc == verify_count + 1 {
            let best = match best {
                Some(best) => best,
                None => u64::from(node.best_number().await?),
            };
            let import_ms = (s - import_sum) * 1000.0;
            let verify_ms = (vs - verify_sum) * 1000.0;
            println!("#{best}: import {import_ms:.2} ms (verifier {verify_ms:.2} ms)");
            samples.push((best, import_ms, verify_ms));
        } else {
            // Several imports between polls (sync catch-up): not attributable per block
            skipped += c.saturating_sub(import_count);
        }
        (import_sum, import_count, verify_sum, verify_count) = (s, c, vs, vc);
    }

    // Classify each block by its solutions
    struct Row {
        number: u64,
        hash: H256,
        import_ms: f64,
        verify_ms: f64,
        block_data: bool,
        history_votes: usize,
        data_votes: usize,
    }
    let mut rows = Vec::with_capacity(samples.len());
    for (number, import_ms, verify_ms) in samples {
        let Some(hash) = node.block_hash(number as BlockNumber).await? else {
            continue;
        };
        let solutions = node.block_solutions(hash).await?;
        let data_votes = solutions.votes.iter().filter(|k| k.is_data()).count();
        rows.push(Row {
            number,
            hash,
            import_ms,
            verify_ms,
            block_data: solutions.block.is_some_and(|k| k.is_data()),
            history_votes: solutions.votes.len() - data_votes,
            data_votes,
        });
    }
    if let Some(path) = csv {
        let mut out = String::from(
            "block,hash,import_ms,verification_ms,block_solution,history_votes,data_votes\n",
        );
        for r in &rows {
            out.push_str(&format!(
                "{},{:?},{:.3},{:.3},{},{},{}\n",
                r.number,
                r.hash,
                r.import_ms,
                r.verify_ms,
                if r.block_data { "data" } else { "history" },
                r.history_votes,
                r.data_votes
            ));
        }
        fs::write(path, out)?;
        println!("wrote {}", path.display());
    }
    let report = |label: &str, filter: &dyn Fn(&Row) -> bool| {
        let import = rows
            .iter()
            .filter(|r| filter(r))
            .map(|r| r.import_ms)
            .collect::<Vec<_>>();
        let verify = rows
            .iter()
            .filter(|r| filter(r))
            .map(|r| r.verify_ms)
            .collect::<Vec<_>>();
        match (metrics::summary(&import), metrics::summary(&verify)) {
            (Some((im, ip, ia)), Some((vm, vp, va))) => println!(
                "{label:<40} n={:<4} import median {im:.2} p90 {ip:.2} mean {ia:.2} ms | verifier \
                 median {vm:.2} p90 {vp:.2} mean {va:.2} ms",
                import.len()
            ),
            _ => println!("{label:<40} n=0"),
        }
    };
    println!("skipped {skipped} imports that could not be attributed to one block");
    report("all blocks", &|_| true);
    report("history-slot block solution", &|r| !r.block_data);
    report("data-slot block solution", &|r| r.block_data);
    report("no data-slot solution (block or vote)", &|r| {
        !r.block_data && r.data_votes == 0
    });
    report("any data-slot solution (block or vote)", &|r| {
        r.block_data || r.data_votes > 0
    });
    Ok(())
}
