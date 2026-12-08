//! `aip2-relayer`: see the crate documentation.

use aip2_relayer::core_rpc::{Auth, BitcoinCore};
use aip2_relayer::node::Node;
use aip2_relayer::relayer::checkpoint;
use aip2_relayer::{Config, FeePolicy, Relayer};
use anyhow::{Context, anyhow};
use clap::{Parser, Subcommand, ValueEnum};
use sp_bitcoin_anchor::Network;
use sp_core::crypto::{AccountId32, Ss58Codec};
use std::path::PathBuf;
use std::time::Duration;
use tracing::warn;

#[derive(Debug, Parser)]
#[command(about = "AIP-2 Bitcoin timestamps: header relay, commitments and proofs")]
struct Cli {
    /// Bitcoin Core wallet endpoint, `http://host:port/wallet/<name>`
    #[arg(
        long,
        env = "AIP2_BITCOIN_RPC",
        default_value = "http://127.0.0.1:8332/wallet/relayer"
    )]
    bitcoin_rpc: String,
    /// Bitcoin Core's `.cookie` file (instead of a user and password)
    #[arg(long, env = "AIP2_BITCOIN_COOKIE")]
    bitcoin_cookie: Option<PathBuf>,
    /// Bitcoin Core `rpcuser`
    #[arg(long, env = "AIP2_BITCOIN_USER")]
    bitcoin_user: Option<String>,
    /// Bitcoin Core `rpcpassword`
    #[arg(long, env = "AIP2_BITCOIN_PASSWORD")]
    bitcoin_password: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum NetworkArg {
    Mainnet,
    Regtest,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Relay headers, post commitments and submit proofs until stopped
    Run {
        /// Node WebSocket RPC
        #[arg(long, default_value = "ws://127.0.0.1:9944")]
        node: String,
        /// Account paid the reward (SS58)
        #[arg(long)]
        reward_account: String,
        /// State file
        #[arg(long, default_value = "aip2-relayer-state.json")]
        state: PathBuf,
        /// Seconds between steps
        #[arg(long, default_value_t = 30)]
        interval: u64,
        /// Index of pallet-bitcoin-timestamps in the runtime
        #[arg(long, default_value_t = 15)]
        pallet_index: u8,
        /// The pallet's ConfirmationDepth
        #[arg(long, default_value_t = 6)]
        confirmation_depth: u32,
        /// The pallet's MaxReorgDepth
        #[arg(long, default_value_t = 144)]
        max_reorg_depth: u32,
        /// The pallet's MaxTimestampsPerBitcoinBlock: the most commitments unconfirmed at once
        #[arg(long, default_value_t = 16)]
        max_timestamps_per_block: u32,
        /// Headers per submission
        #[arg(long, default_value_t = 500)]
        headers_per_call: u32,
        /// Autonomys blocks after an era's last block before committing it
        #[arg(long, default_value_t = 100)]
        era_depth: u32,
        /// First era to timestamp (when there is no state file yet)
        #[arg(long, default_value_t = 0)]
        first_era: u32,
        /// Lowest fee rate, sat/vB
        #[arg(long, default_value_t = 1.0)]
        min_fee_rate: f64,
        /// Highest fee rate, sat/vB
        #[arg(long, default_value_t = 1_500.0)]
        max_fee_rate: f64,
        /// Bitcoin blocks without inclusion before raising the fee
        #[arg(long, default_value_t = 1)]
        bump_after_blocks: u32,
    },
    /// Print a checkpoint (JSON) for the pallet's genesis config or `initialize`
    Checkpoint {
        /// Height of the last header (the relay's base)
        #[arg(long)]
        height: u32,
        /// Headers, at least 11
        #[arg(long, default_value_t = 11)]
        count: u32,
        #[arg(long, value_enum, default_value_t = NetworkArg::Mainnet)]
        network: NetworkArg,
    },
}

fn bitcoin(cli: &Cli) -> anyhow::Result<BitcoinCore> {
    let auth = match (
        &cli.bitcoin_cookie,
        &cli.bitcoin_user,
        &cli.bitcoin_password,
    ) {
        (Some(cookie), _, _) => Auth::Cookie(cookie.clone()),
        (None, Some(user), Some(pass)) => Auth::UserPass(user.clone(), pass.clone()),
        _ => {
            return Err(anyhow!(
                "give --bitcoin-cookie, or --bitcoin-user and --bitcoin-password"
            ));
        }
    };
    BitcoinCore::new(&cli.bitcoin_rpc, &auth)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let cli = Cli::parse();
    let btc = bitcoin(&cli)?;
    match cli.command {
        Command::Checkpoint {
            height,
            count,
            network,
        } => {
            let network = match network {
                NetworkArg::Mainnet => Network::Mainnet,
                NetworkArg::Regtest => Network::Regtest,
            };
            let checkpoint = checkpoint(&btc, network, height, count).await?;
            println!("{}", serde_json::to_string_pretty(&checkpoint)?);
        }
        Command::Run {
            node,
            reward_account,
            state,
            interval,
            pallet_index,
            confirmation_depth,
            max_reorg_depth,
            max_timestamps_per_block,
            headers_per_call,
            era_depth,
            first_era,
            min_fee_rate,
            max_fee_rate,
            bump_after_blocks,
        } => {
            let reward_account = AccountId32::from_ss58check(&reward_account)
                .map_err(|e| anyhow!("reward account: {e:?}"))?;
            let config = Config {
                pallet_index,
                confirmation_depth,
                max_reorg_depth,
                max_timestamps_per_block,
                headers_per_call,
                era_depth,
                first_era,
                reward_account: reward_account.into(),
                fee: FeePolicy {
                    min_rate: min_fee_rate,
                    max_rate: max_fee_rate,
                    bump_after_blocks,
                    ..FeePolicy::default()
                },
                state_path: Some(state),
            };
            let node = Node::connect(&node).await?;
            let mut relayer = Relayer::new(config, node, btc).context("starting")?;
            loop {
                if let Err(e) = relayer.step().await {
                    warn!("step failed: {e:#}");
                }
                tokio::time::sleep(Duration::from_secs(interval)).await;
            }
        }
    }
    Ok(())
}
