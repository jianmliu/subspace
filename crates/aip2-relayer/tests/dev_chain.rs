//! The relayer against the farmerless development chain (`subspace-test-runtime` with
//! `pallet-bitcoin-timestamps`, eras of 20 blocks) over JSON-RPC, and an in-memory regtest
//! Bitcoin node (see `common`).
//!
//! Each round: one relayer step, one Autonomys block, one Bitcoin block.

mod common;

use aip2_relayer::bitcoin::{Bitcoin, from_display_hex};
use aip2_relayer::encode;
use aip2_relayer::relayer::Report;
use common::{DevNode, Regtest, TestRuntime, bare};
use pallet_bitcoin_timestamps::{RawHeader, TimestampProof};
use sp_keyring::Sr25519Keyring;
use std::sync::Arc;
use subspace_runtime_primitives::AI3;
use subspace_test_runtime::RuntimeCall;

/// The pallet's reward per era in the test runtime.
const REWARD: u128 = 10 * AI3;

fn run<F: Future<Output = ()>>(test: impl FnOnce() -> F) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");
    rt.block_on(test());
    rt.shutdown_timeout(std::time::Duration::from_secs(2));
}

struct Rounds {
    reports: Vec<Report>,
}

impl Rounds {
    fn posted(&self) -> usize {
        self.reports.iter().map(|r| r.posted.len()).sum()
    }
    fn bumped(&self) -> usize {
        self.reports.iter().map(|r| r.bumped.len()).sum()
    }
}

/// Runs rounds until `done` or `limit` rounds.
async fn rounds<B: aip2_relayer::bitcoin::Bitcoin>(
    dev: &mut DevNode,
    relayer: &mut aip2_relayer::Relayer<B>,
    regtest: &Regtest,
    limit: u32,
    mut done: impl AsyncFnMut(&aip2_relayer::Relayer<B>) -> bool,
) -> Rounds {
    let mut reports = Vec::new();
    for _ in 0..limit {
        reports.push(relayer.step().await.expect("step"));
        dev.produce(1).await;
        regtest.mine(1);
        if done(relayer).await {
            return Rounds { reports };
        }
    }
    panic!("not done in {limit} rounds: {reports:?}");
}

#[test]
fn encoding_matches_the_runtime() {
    let headers = vec![RawHeader([7; 80]), RawHeader([8; 80])];
    assert_eq!(
        encode::submit_headers(15, &headers),
        bare(RuntimeCall::BitcoinTimestamps(
            pallet_bitcoin_timestamps::Call::submit_headers {
                headers: headers.clone()
            }
        ))
    );
    let proof = TimestampProof {
        block_hash: sp_bitcoin_anchor::BlockHash([1; 32]),
        transaction: vec![2; 150],
        index: 3,
        merkle_branch: vec![[4; 32], [5; 32]],
    };
    assert_eq!(
        encode::submit_timestamp(15, &proof),
        bare(RuntimeCall::BitcoinTimestamps(
            pallet_bitcoin_timestamps::Call::submit_timestamp { proof }
        ))
    );
    use pallet_bitcoin_timestamps as p;
    assert_eq!(
        encode::best_header_key(),
        p::BestHeader::<TestRuntime>::hashed_key().to_vec()
    );
    assert_eq!(
        encode::bitcoin_network_key(),
        p::BitcoinNetwork::<TestRuntime>::hashed_key().to_vec()
    );
    let hash = sp_bitcoin_anchor::BlockHash([9; 32]);
    assert_eq!(
        encode::header_key(&hash),
        p::Headers::<TestRuntime>::hashed_key_for(hash)
    );
    assert_eq!(
        encode::canonical_key(12),
        p::CanonicalChain::<TestRuntime>::hashed_key_for(12)
    );
    assert_eq!(
        encode::era_end_key(3),
        p::EraEnds::<TestRuntime>::hashed_key_for(3)
    );
    assert_eq!(
        encode::timestamp_key(4),
        p::Timestamps::<TestRuntime>::hashed_key_for(4)
    );
    assert_eq!(
        encode::timestamps_at_height_key(5),
        p::TimestampsAtHeight::<TestRuntime>::hashed_key_for(5)
    );
}

/// Era 0 ends at block 20; the relayer relays headers, posts its commitment at block 22,
/// proves it after six Bitcoin confirmations, and the reward goes to the account named in the
/// transaction (Bob), not to the submitter.
#[test]
fn timestamps_an_era() {
    run(|| async {
        let regtest = Arc::new(Regtest::new());
        let mut dev = DevNode::start(&regtest).await;
        let bob = Sr25519Keyring::Bob.to_account_id();
        let before = dev.free_balance(&bob);
        let mut relayer = dev
            .relayer(regtest.clone(), Sr25519Keyring::Bob, None)
            .await;

        let done = rounds(&mut dev, &mut relayer, &regtest, 60, async |r| {
            r.timestamp(0).await.unwrap().is_some()
        })
        .await;

        let record = relayer.timestamp(0).await.unwrap().expect("recorded");
        let post = &relayer.state().posts[&0];
        assert_eq!(record.txid, from_display_hex(&post.txid).unwrap());
        assert_eq!(regtest.height_of(&record.txid), Some(record.bitcoin_height));
        assert!(record.timely, "{record:?}");
        assert_eq!(record.reward_key, Some(Sr25519Keyring::Bob.public().0));
        assert_eq!(done.posted(), 1);
        assert_eq!(regtest.wallet_activity(), (1, 0));
        // The relay holds the block six deep
        let (_, pallet_height) = relayer.pallet_best().await.unwrap();
        assert!(pallet_height >= record.bitcoin_height + 5);
        assert_eq!(
            relayer
                .pallet_canonical(record.bitcoin_height)
                .await
                .unwrap(),
            Some(record.bitcoin_block_hash)
        );
        // Reward paid once to Bob (whose balance only grows here)
        dev.produce(1).await;
        assert_eq!(dev.free_balance(&bob), before + REWARD);

        // The next era too, from the same relayer
        rounds(&mut dev, &mut relayer, &regtest, 60, async |r| {
            r.timestamp(1).await.unwrap().is_some()
        })
        .await;
        dev.produce(1).await;
        assert_eq!(dev.free_balance(&bob), before + 2 * REWARD);
    });
}

/// Miners leave the commitment out for four blocks: the relayer raises its fee after each block;
/// restarted from its state file it neither posts again nor loses track of the replacements, and
/// the last replacement is proved.
#[test]
fn bumps_fees_and_survives_a_restart() {
    run(|| async {
        let regtest = Arc::new(Regtest::new());
        let mut dev = DevNode::start(&regtest).await;
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state.json");
        let mut relayer = dev
            .relayer(
                regtest.clone(),
                Sr25519Keyring::Charlie,
                Some(state.clone()),
            )
            .await;

        regtest.hold(4);
        let first = rounds(&mut dev, &mut relayer, &regtest, 40, async |r| {
            !r.state().posts.is_empty()
        })
        .await;
        assert_eq!(first.posted(), 1);
        let bumped = rounds(&mut dev, &mut relayer, &regtest, 10, async |r| {
            r.state().posts[&0].replaced.len() >= 2
        })
        .await;
        assert_eq!(bumped.posted(), 0);
        let rate = relayer.state().posts[&0].fee_rate;
        assert!(rate > 1.0, "{rate}");

        // Restart
        let saved = relayer.state().clone();
        drop(relayer);
        let mut relayer = dev
            .relayer(regtest.clone(), Sr25519Keyring::Charlie, Some(state))
            .await;
        assert_eq!(relayer.state(), &saved);
        let rest = rounds(&mut dev, &mut relayer, &regtest, 40, async |r| {
            r.timestamp(0).await.unwrap().is_some()
        })
        .await;
        assert_eq!(rest.posted(), 0);
        let record = relayer.timestamp(0).await.unwrap().unwrap();
        let post = &relayer.state().posts[&0];
        assert_eq!(record.txid, from_display_hex(&post.txid).unwrap());
        let (posts, bumps) = regtest.wallet_activity();
        assert_eq!(posts, 1);
        assert_eq!(bumps as usize, post.replaced.len());
        assert!(bumped.bumped() + rest.bumped() >= 2);
    });
}

/// After era 0 is timestamped, Bitcoin reorganizes the block that has the commitment away and
/// mines it again two blocks later on a longer branch. The relayer relays the branch, the pallet
/// reverts the timestamp, and the relayer proves the transaction in its new block. The reward is
/// not paid twice.
#[test]
fn proves_again_after_a_bitcoin_reorganization() {
    run(|| async {
        let regtest = Arc::new(Regtest::new());
        let mut dev = DevNode::start(&regtest).await;
        let dave = Sr25519Keyring::Dave.to_account_id();
        let before = dev.free_balance(&dave);
        let mut relayer = dev
            .relayer(regtest.clone(), Sr25519Keyring::Dave, None)
            .await;
        rounds(&mut dev, &mut relayer, &regtest, 60, async |r| {
            r.timestamp(0).await.unwrap().is_some()
        })
        .await;
        let first = relayer.timestamp(0).await.unwrap().unwrap();

        let depth = regtest.height() - first.bitcoin_height + 1;
        regtest.reorganize(first.bitcoin_height, depth + 3, 2);
        let new_height = regtest.height_of(&first.txid).expect("mined again");
        assert_eq!(new_height, first.bitcoin_height + 2);

        rounds(&mut dev, &mut relayer, &regtest, 40, async |r| {
            r.timestamp(0)
                .await
                .unwrap()
                .is_some_and(|t| t.bitcoin_height == new_height)
        })
        .await;
        let second = relayer.timestamp(0).await.unwrap().unwrap();
        assert_eq!(second.txid, first.txid);
        assert_ne!(second.bitcoin_block_hash, first.bitcoin_block_hash);
        assert_eq!(regtest.wallet_activity(), (1, 0));
        dev.produce(1).await;
        assert_eq!(dev.free_balance(&dave), before + REWARD);
    });
}

/// With one header per submission, a Bitcoin reorganization that replaces three blocks with four
/// is relayed over several steps: the new branch's first headers are stored without becoming
/// canonical (less work than the old tip), and each step continues after them.
#[test]
fn relays_a_reorganization_in_small_batches() {
    run(|| async {
        let regtest = Arc::new(Regtest::new());
        let mut dev = DevNode::start(&regtest).await;
        regtest.mine(3);
        let relayer = dev
            .relayer_with(regtest.clone(), Sr25519Keyring::Eve, None, |c| {
                c.headers_per_call = 1
            })
            .await;
        let synced = async |relayer: &aip2_relayer::Relayer<Arc<Regtest>>| {
            relayer.pallet_best().await.unwrap().0 == relayer.bitcoin().tip().await.unwrap().0
        };
        for round in 0.. {
            assert!(round < 20, "not synced");
            if synced(&relayer).await {
                break;
            }
            relayer.sync_headers().await.unwrap();
            dev.produce(1).await;
        }
        let tip = regtest.height();
        regtest.reorganize(tip - 2, 4, 0);
        for round in 0.. {
            assert!(round < 20, "the reorganization was not relayed");
            if synced(&relayer).await {
                break;
            }
            relayer.sync_headers().await.unwrap();
            dev.produce(1).await;
        }
        assert_eq!(relayer.pallet_best().await.unwrap().1, tip + 1);
    });
}

/// 17 eras are waiting when the relayer starts, one more than the pallet records in a Bitcoin
/// block. The relayer keeps at most 16 commitments unconfirmed, so every one is recorded without
/// posting any twice.
#[test]
fn catches_up_on_more_eras_than_a_block_records() {
    run(|| async {
        const ERAS: u32 = 17;
        let regtest = Arc::new(Regtest::new());
        let mut dev = DevNode::start(&regtest).await;
        dev.produce(u64::from(ERAS) * 20 + 2).await;
        let mut relayer = dev
            .relayer(regtest.clone(), Sr25519Keyring::Ferdie, None)
            .await;
        let done = rounds(&mut dev, &mut relayer, &regtest, 60, async |r| {
            for era in 0..ERAS {
                if r.timestamp(era).await.unwrap().is_none() {
                    return false;
                }
            }
            true
        })
        .await;
        assert_eq!(done.reports[0].posted.len(), 16);
        assert!(done.reports.iter().all(|r| r.reposted.is_empty()));
        assert_eq!(regtest.wallet_activity(), (ERAS, 0));
        let mut per_block = std::collections::BTreeMap::<u32, u32>::new();
        for era in 0..ERAS {
            let record = relayer.timestamp(era).await.unwrap().unwrap();
            *per_block.entry(record.bitcoin_height).or_default() += 1;
        }
        assert_eq!(per_block.values().copied().max(), Some(16), "{per_block:?}");
    });
}
