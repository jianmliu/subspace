//! Talking to a `subspace-node` over JSON-RPC (WebSocket): signed extrinsics, storage reads,
//! runtime API calls and block inspection.
//!
//! Extrinsics are built with the runtime's own types (`subspace_runtime::{RuntimeCall,
//! SignedExtra, UncheckedExtrinsic}`) and signed like `subspace-malicious-operator` does: an
//! immortal era, the implicit data (spec and transaction version, genesis hash as both genesis and
//! birth block) taken from the node (`state_getRuntimeVersion`, `chain_getBlockHash(0)`), the
//! nonce from `system_accountNextIndex`, sr25519 with a dev keyring account. They are submitted
//! with `author_submitAndWatchExtrinsic`; the result is read from `System::Events` of the block
//! that includes them.
//!
//! The tool links the runtime crate for its types only (`SKIP_WASM_BUILD=1` is fine): call and
//! storage encodings are the same with and without the `poc2-dev-params` feature, but the tool
//! must be built from the same sources as the node's runtime.

use anyhow::{Context, anyhow, bail};
use frame_system::{EventRecord, Phase};
use jsonrpsee::core::client::{ClientT, Subscription, SubscriptionClientT};
use jsonrpsee::rpc_params;
use jsonrpsee::ws_client::{WsClient, WsClientBuilder};
use pallet_subspace::data_segments::{BlobId, BlobInfo, DataSegmentInfo, LiveSetVersionInfo};
use parity_scale_codec::{Decode, Encode};
use sp_consensus_subspace::digests::CompatibleDigestItem;
use sp_core::{H256, Pair, sr25519};
use sp_crypto_hashing::{blake2_128, twox_64, twox_128};
use sp_runtime::generic::{Era, SignedPayload};
use sp_runtime::traits::{Header as _, TransactionExtension};
use sp_runtime::{DispatchError, MultiAddress, MultiSignature};
use std::time::Duration;
use subspace_core_primitives::segments::DataSegmentIndex;
use subspace_core_primitives::solutions::Solution;
use subspace_runtime::{
    Header, Runtime, RuntimeCall, RuntimeEvent, SignedExtra, UncheckedExtrinsic,
};
use subspace_runtime_primitives::{AccountId, BlockNumber, Nonce};

/// Name of `pallet-subspace` in `construct_runtime!`
pub const SUBSPACE_PALLET: &str = "Subspace";
/// Index of `pallet-subspace` in `construct_runtime!`, for module errors
pub const SUBSPACE_PALLET_INDEX: u8 = 2;

/// Chain parameters that go into every signature
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChainInfo {
    /// Hash of block 0
    pub genesis_hash: H256,
    /// Runtime spec version
    pub spec_version: u32,
    /// Runtime transaction version
    pub transaction_version: u32,
}

/// Transaction extensions of a signed extrinsic (same values as the node's own signed
/// extrinsics, see `subspace-malicious-operator`), immortal, no tip.
pub fn signed_extra(nonce: Nonce) -> SignedExtra {
    (
        (
            frame_system::CheckNonZeroSender::<Runtime>::new(),
            subspace_runtime_primitives::extension::SmallOrderEd25519CheckExtension::<Runtime>::new(
            ),
        ),
        frame_system::CheckSpecVersion::<Runtime>::new(),
        frame_system::CheckTxVersion::<Runtime>::new(),
        frame_system::CheckGenesis::<Runtime>::new(),
        frame_system::CheckMortality::<Runtime>::from(Era::Immortal),
        frame_system::CheckNonce::<Runtime>::from(nonce.into()),
        frame_system::CheckWeight::<Runtime>::new(),
        pallet_transaction_payment::ChargeTransactionPayment::<Runtime>::from(0u128),
        subspace_runtime::BalanceTransferCheckExtension::<Runtime>::default(),
        pallet_subspace::extensions::SubspaceExtension::<Runtime>::new(),
        pallet_domains::extensions::DomainsExtension::<Runtime>::new(),
        pallet_messenger::extensions::MessengerExtension::<Runtime>::new(),
    )
}

/// Implicit data of [`SignedExtra`] (signed, not sent): what the runtime computes from its state
/// when it checks the signature. Immortal, so the birth block is the genesis block.
pub fn implicit(info: &ChainInfo) -> <SignedExtra as TransactionExtension<RuntimeCall>>::Implicit {
    (
        ((), ()),
        info.spec_version,
        info.transaction_version,
        info.genesis_hash,
        info.genesis_hash,
        (),
        (),
        (),
        (),
        (),
        (),
        (),
    )
}

/// Build and sign an extrinsic
pub fn sign(
    call: RuntimeCall,
    signer: &sr25519::Pair,
    nonce: Nonce,
    info: &ChainInfo,
) -> UncheckedExtrinsic {
    let extra = signed_extra(nonce);
    let payload = SignedPayload::<RuntimeCall, SignedExtra>::from_raw(
        call.clone(),
        extra.clone(),
        implicit(info),
    );
    let signature = payload.using_encoded(|encoded| signer.sign(encoded));
    UncheckedExtrinsic::new_signed(
        call,
        MultiAddress::Id(AccountId::from(signer.public())),
        MultiSignature::Sr25519(signature),
        extra,
    )
}

/// Wrap a call in `Sudo::sudo`
pub fn sudo(call: RuntimeCall) -> RuntimeCall {
    RuntimeCall::Sudo(pallet_sudo::Call::sudo {
        call: Box::new(call),
    })
}

/// A `pallet-subspace` call
pub fn subspace(call: pallet_subspace::Call<Runtime>) -> RuntimeCall {
    RuntimeCall::Subspace(call)
}

/// Key of a storage value
pub fn value_key(pallet: &str, item: &str) -> Vec<u8> {
    [twox_128(pallet.as_bytes()), twox_128(item.as_bytes())].concat()
}

/// Key of a `Twox64Concat` map entry
pub fn twox64_map_key(pallet: &str, item: &str, key: &impl Encode) -> Vec<u8> {
    let encoded = key.encode();
    [value_key(pallet, item), twox_64(&encoded).to_vec(), encoded].concat()
}

/// Key of a `Blake2_128Concat` map entry
pub fn blake2_map_key(pallet: &str, item: &str, key: &impl Encode) -> Vec<u8> {
    let encoded = key.encode();
    [
        value_key(pallet, item),
        blake2_128(&encoded).to_vec(),
        encoded,
    ]
    .concat()
}

/// Readable form of a dispatch error; `pallet-subspace` errors by name
pub fn describe_dispatch_error(error: &DispatchError) -> String {
    if let DispatchError::Module(module) = error
        && module.index == SUBSPACE_PALLET_INDEX
        && let Ok(error) = pallet_subspace::Error::<Runtime>::decode(&mut &module.error[..])
    {
        return format!("Subspace::{error:?}");
    }
    format!("{error:?}")
}

/// Which kind of slot a solution comes from
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolutionKind {
    /// History slot
    History {
        /// Piece offset in the sector
        piece_offset: u16,
    },
    /// Data slot
    Data {
        /// Piece offset in the sector
        piece_offset: u16,
        /// Live-set version of the witness
        version: u32,
        /// Data segment of the witness
        data_segment: DataSegmentIndex,
    },
}

impl SolutionKind {
    /// Kind of a solution
    pub fn of<R>(solution: &Solution<R>) -> Self {
        let piece_offset = u16::from(solution.piece_offset);
        match &solution.data_slot {
            None => Self::History { piece_offset },
            Some(witness) => Self::Data {
                piece_offset,
                version: witness.version,
                data_segment: witness.data_segment,
            },
        }
    }

    /// Whether it is a data-slot solution
    pub fn is_data(&self) -> bool {
        matches!(self, Self::Data { .. })
    }
}

/// Solutions of a block: its own (pre-digest) and its votes
#[derive(Debug, Clone)]
pub struct BlockSolutions {
    /// Block number
    pub number: BlockNumber,
    /// Block hash
    pub hash: H256,
    /// The block's own solution (`None` for genesis)
    pub block: Option<SolutionKind>,
    /// Solutions of the votes it includes
    pub votes: Vec<SolutionKind>,
}

/// Outcome of an included extrinsic
#[derive(Debug, Clone)]
pub struct Included {
    /// Block that includes it
    pub block_hash: H256,
    /// Block number
    pub block_number: BlockNumber,
    /// Events of the extrinsic
    pub events: Vec<RuntimeEvent>,
}

/// A node connection
pub struct Node {
    client: WsClient,
    /// Signature parameters of the chain
    pub info: ChainInfo,
}

impl Node {
    /// Connect and read the chain's signature parameters
    pub async fn connect(url: &str) -> anyhow::Result<Self> {
        let client = WsClientBuilder::default()
            .request_timeout(Duration::from_secs(120))
            .max_request_size(64 * 1024 * 1024)
            .max_response_size(256 * 1024 * 1024)
            .build(url)
            .await
            .with_context(|| format!("connecting to {url}"))?;
        let genesis_hash: H256 = client
            .request("chain_getBlockHash", rpc_params![0u32])
            .await
            .context("chain_getBlockHash(0)")?;
        let version: serde_json::Value = client
            .request("state_getRuntimeVersion", rpc_params![])
            .await
            .context("state_getRuntimeVersion")?;
        let field = |name: &str| {
            version
                .get(name)
                .and_then(|v| v.as_u64())
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| anyhow!("runtime version without {name}: {version}"))
        };
        let info = ChainInfo {
            genesis_hash,
            spec_version: field("specVersion")?,
            transaction_version: field("transactionVersion")?,
        };
        Ok(Self { client, info })
    }

    /// Next nonce of an account, including transactions in the pool
    pub async fn next_nonce(&self, account: &AccountId) -> anyhow::Result<Nonce> {
        use sp_core::crypto::Ss58Codec;
        self.client
            .request(
                "system_accountNextIndex",
                rpc_params![account.to_ss58check()],
            )
            .await
            .context("system_accountNextIndex")
    }

    /// Hash of the best block
    pub async fn best_hash(&self) -> anyhow::Result<H256> {
        self.client
            .request("chain_getBlockHash", rpc_params![])
            .await
            .context("chain_getBlockHash")
    }

    /// Hash of a block by number on the best chain
    pub async fn block_hash(&self, number: BlockNumber) -> anyhow::Result<Option<H256>> {
        self.client
            .request("chain_getBlockHash", rpc_params![number])
            .await
            .context("chain_getBlockHash")
    }

    /// Header of a block (best block if `None`)
    pub async fn header(&self, at: Option<H256>) -> anyhow::Result<Header> {
        let header: serde_json::Value = self
            .client
            .request("chain_getHeader", rpc_params![at])
            .await
            .context("chain_getHeader")?;
        serde_json::from_value(header).context("decoding header")
    }

    /// Number of the best block
    pub async fn best_number(&self) -> anyhow::Result<BlockNumber> {
        Ok(*self.header(None).await?.number())
    }

    /// Encoded extrinsics of a block
    pub async fn block_extrinsics(&self, at: H256) -> anyhow::Result<Vec<Vec<u8>>> {
        let block: serde_json::Value = self
            .client
            .request("chain_getBlock", rpc_params![at])
            .await
            .context("chain_getBlock")?;
        block
            .pointer("/block/extrinsics")
            .and_then(|v| v.as_array())
            .ok_or_else(|| anyhow!("block {at:?} without extrinsics"))?
            .iter()
            .map(|xt| {
                let xt = xt
                    .as_str()
                    .ok_or_else(|| anyhow!("extrinsic is not a string"))?;
                hex::decode(xt.trim_start_matches("0x")).context("extrinsic hex")
            })
            .collect()
    }

    /// Raw storage at a block (best if `None`)
    pub async fn storage_raw(
        &self,
        key: &[u8],
        at: Option<H256>,
    ) -> anyhow::Result<Option<Vec<u8>>> {
        let value: Option<String> = self
            .client
            .request(
                "state_getStorage",
                rpc_params![format!("0x{}", hex::encode(key)), at],
            )
            .await
            .context("state_getStorage")?;
        value
            .map(|v| hex::decode(v.trim_start_matches("0x")).context("storage hex"))
            .transpose()
    }

    /// Decoded storage at a block (best if `None`)
    pub async fn storage<T: Decode>(
        &self,
        key: &[u8],
        at: Option<H256>,
    ) -> anyhow::Result<Option<T>> {
        self.storage_raw(key, at)
            .await?
            .map(|bytes| T::decode(&mut bytes.as_slice()).context("decoding storage value"))
            .transpose()
    }

    /// Runtime API call (`<Api>_<method>`) at a block (best if `None`)
    pub async fn runtime_call<T: Decode>(
        &self,
        method: &str,
        args: &[u8],
        at: Option<H256>,
    ) -> anyhow::Result<T> {
        let result: String = self
            .client
            .request(
                "state_call",
                rpc_params![method, format!("0x{}", hex::encode(args)), at],
            )
            .await
            .with_context(|| format!("state_call {method}"))?;
        let bytes = hex::decode(result.trim_start_matches("0x")).context("state_call hex")?;
        T::decode(&mut bytes.as_slice()).with_context(|| format!("decoding {method} result"))
    }

    /// Events of a block
    pub async fn events(&self, at: H256) -> anyhow::Result<Vec<EventRecord<RuntimeEvent, H256>>> {
        Ok(self
            .storage(&value_key("System", "Events"), Some(at))
            .await?
            .unwrap_or_default())
    }

    /// Submit a signed extrinsic and watch it until it is in a block
    pub async fn submit_and_watch(
        &self,
        xt: &UncheckedExtrinsic,
    ) -> anyhow::Result<Subscription<serde_json::Value>> {
        self.client
            .subscribe(
                "author_submitAndWatchExtrinsic",
                rpc_params![format!("0x{}", hex::encode(xt.encode()))],
                "author_unwatchExtrinsic",
            )
            .await
            .context("author_submitAndWatchExtrinsic")
    }

    /// Wait until a watched extrinsic is in a block, then return its events; fails if it was
    /// rejected by the pool or its dispatch failed (also inside `Sudo::sudo`).
    pub async fn wait_included(
        &self,
        xt: &UncheckedExtrinsic,
        mut subscription: Subscription<serde_json::Value>,
    ) -> anyhow::Result<Included> {
        let block_hash = loop {
            let status = subscription
                .next()
                .await
                .ok_or_else(|| anyhow!("extrinsic watch ended"))?
                .context("extrinsic status")?;
            if let Some(hash) = status.get("inBlock").or_else(|| status.get("finalized")) {
                break serde_json::from_value::<H256>(hash.clone()).context("block hash")?;
            }
            if let Some(status) = status.as_str() {
                match status {
                    "ready" | "future" => continue,
                    "invalid" | "dropped" => bail!("extrinsic {status}"),
                    _ => continue,
                }
            }
            for bad in [
                "usurped",
                "finalityTimeout",
                "dropped",
                "invalid",
                "retracted",
            ] {
                if status.get(bad).is_some() {
                    bail!("extrinsic {bad}: {status}");
                }
            }
        };
        drop(subscription);
        let encoded = xt.encode();
        let index = self
            .block_extrinsics(block_hash)
            .await?
            .iter()
            .position(|e| *e == encoded)
            .ok_or_else(|| anyhow!("extrinsic not found in block {block_hash:?}"))?;
        let events = self
            .events(block_hash)
            .await?
            .into_iter()
            .filter(|record| record.phase == Phase::ApplyExtrinsic(index as u32))
            .map(|record| record.event)
            .collect::<Vec<_>>();
        for event in &events {
            match event {
                RuntimeEvent::System(frame_system::Event::ExtrinsicFailed {
                    dispatch_error,
                    ..
                }) => bail!(
                    "dispatch failed: {}",
                    describe_dispatch_error(dispatch_error)
                ),
                RuntimeEvent::Sudo(pallet_sudo::Event::Sudid {
                    sudo_result: Err(error),
                }) => bail!("sudo call failed: {}", describe_dispatch_error(error)),
                _ => {}
            }
        }
        let block_number = *self.header(Some(block_hash)).await?.number();
        Ok(Included {
            block_hash,
            block_number,
            events,
        })
    }

    /// Sign with `signer` at its next nonce, submit, and wait until included
    pub async fn submit(
        &self,
        signer: &sr25519::Pair,
        call: RuntimeCall,
    ) -> anyhow::Result<Included> {
        let mut included = self.submit_many(signer, vec![call]).await?;
        Ok(included.remove(0))
    }

    /// Sign several calls with consecutive nonces, submit them all at once, and wait until all
    /// are included; fails on the first failure (in submission order).
    pub async fn submit_many(
        &self,
        signer: &sr25519::Pair,
        calls: Vec<RuntimeCall>,
    ) -> anyhow::Result<Vec<Included>> {
        let account = AccountId::from(signer.public());
        let first_nonce = self.next_nonce(&account).await?;
        let mut watched = Vec::with_capacity(calls.len());
        for (offset, call) in calls.into_iter().enumerate() {
            let xt = sign(call, signer, first_nonce + offset as Nonce, &self.info);
            let subscription = self.submit_and_watch(&xt).await?;
            watched.push((xt, subscription));
        }
        let mut included = Vec::with_capacity(watched.len());
        for (xt, subscription) in watched {
            included.push(self.wait_included(&xt, subscription).await?);
        }
        Ok(included)
    }

    /// Solutions of a block: the pre-digest's and those of the votes it includes
    pub async fn block_solutions(&self, hash: H256) -> anyhow::Result<BlockSolutions> {
        let header = self.header(Some(hash)).await?;
        let block = header
            .digest()
            .logs()
            .iter()
            .find_map(|log| log.as_subspace_pre_digest::<AccountId>())
            .map(|pre_digest| SolutionKind::of(pre_digest.solution()));
        let votes = self
            .block_extrinsics(hash)
            .await?
            .iter()
            .filter_map(|bytes| UncheckedExtrinsic::decode(&mut bytes.as_slice()).ok())
            .filter_map(|xt| match xt.function {
                RuntimeCall::Subspace(pallet_subspace::Call::vote { signed_vote }) => {
                    Some(SolutionKind::of(signed_vote.vote.solution()))
                }
                _ => None,
            })
            .collect();
        Ok(BlockSolutions {
            number: *header.number(),
            hash,
            block,
            votes,
        })
    }

    // PoC-2 state of `pallet-subspace`

    /// `H` as stored (`None` until `set_history_slots`)
    pub async fn history_slots(&self, at: Option<H256>) -> anyhow::Result<Option<u16>> {
        self.storage(&value_key(SUBSPACE_PALLET, "HistorySlots"), at)
            .await
    }

    /// A data segment's registry entry
    pub async fn data_segment(
        &self,
        index: DataSegmentIndex,
        at: Option<H256>,
    ) -> anyhow::Result<Option<DataSegmentInfo<BlockNumber>>> {
        self.storage(&twox64_map_key(SUBSPACE_PALLET, "DataSegments", &index), at)
            .await
    }

    /// A blob
    pub async fn blob(
        &self,
        blob_id: &BlobId,
        at: Option<H256>,
    ) -> anyhow::Result<Option<BlobInfo<AccountId, BlockNumber>>> {
        self.storage(&blake2_map_key(SUBSPACE_PALLET, "Blobs", blob_id), at)
            .await
    }

    /// Latest live-set version (not necessarily active)
    pub async fn current_live_set_version(&self, at: Option<H256>) -> anyhow::Result<Option<u32>> {
        self.storage(&value_key(SUBSPACE_PALLET, "CurrentLiveSetVersion"), at)
            .await
    }

    /// A live-set version's root, length and creation block
    pub async fn live_set_version(
        &self,
        version: u32,
        at: Option<H256>,
    ) -> anyhow::Result<Option<LiveSetVersionInfo<BlockNumber>>> {
        self.storage(
            &twox64_map_key(SUBSPACE_PALLET, "LiveSetVersions", &version),
            at,
        )
        .await
    }

    /// A live-set version's list, `live_v[i]` the `i`-th live segment in increasing order.
    ///
    /// Through the runtime API: since the sum tree (AIP-3 Section 4a) the list is not a storage
    /// item, and versions outside the kept window are no longer served (`None`).
    pub async fn live_set_list(
        &self,
        version: u32,
        at: Option<H256>,
    ) -> anyhow::Result<Option<Vec<DataSegmentIndex>>> {
        self.runtime_call("SubspaceApi_live_set", &version.encode(), at)
            .await
    }

    /// Latest live-set version active for verification in the block after `at` (runtime API)
    pub async fn active_live_set_version(&self, at: Option<H256>) -> anyhow::Result<Option<u32>> {
        self.runtime_call("SubspaceApi_active_live_set_version", &[], at)
            .await
    }

    /// Storage tickets counted for a data segment (AIP-6 Section 5.4); 0 once its blob is
    /// `Recoverable`, when the per-segment counter is deleted
    pub async fn segment_tickets(
        &self,
        index: DataSegmentIndex,
        at: Option<H256>,
    ) -> anyhow::Result<u32> {
        Ok(self
            .storage(
                &twox64_map_key(SUBSPACE_PALLET, "SegmentTickets", &index),
                at,
            )
            .await?
            .unwrap_or_default())
    }

    /// Storage tickets counted for a blob, consensus solutions on its segments included
    pub async fn blob_tickets(&self, blob_id: &BlobId, at: Option<H256>) -> anyhow::Result<u32> {
        // Leading fields of `pallet_subspace::tickets::BlobTicketState`: live_at, live_slot,
        // rate_at_live, live_version, tickets
        type Prefix = (u32, u64, u128, Option<u32>, u32);
        Ok(self
            .storage::<Prefix>(&blake2_map_key(SUBSPACE_PALLET, "BlobTickets", blob_id), at)
            .await?
            .map(|prefix| prefix.4)
            .unwrap_or_default())
    }

    /// Verified data-slot solutions (blocks and votes) of a version
    pub async fn data_slot_solutions(&self, version: u32, at: Option<H256>) -> anyhow::Result<u64> {
        Ok(self
            .storage(
                &twox64_map_key(SUBSPACE_PALLET, "DataSlotSolutionsPerVersion", &version),
                at,
            )
            .await?
            .unwrap_or_default())
    }

    /// Soft-expired data segments queued for hard expiry, with the block they become eligible: the
    /// entries `head..tail` of the `HardExpiryQueue` map, read one by one
    pub async fn hard_expiry_queue(
        &self,
        at: Option<H256>,
    ) -> anyhow::Result<Vec<(DataSegmentIndex, BlockNumber)>> {
        let (head, tail): (u64, u64) = self
            .storage(&value_key(SUBSPACE_PALLET, "HardExpiryQueueBounds"), at)
            .await?
            .unwrap_or_default();
        let mut queue = Vec::new();
        for position in head..tail {
            if let Some(entry) = self
                .storage(
                    &twox64_map_key(SUBSPACE_PALLET, "HardExpiryQueue", &position),
                    at,
                )
                .await?
            {
                queue.push(entry);
            }
        }
        Ok(queue)
    }

    /// Number of data segments that count for solutions
    pub async fn counting_data_segments(&self, at: Option<H256>) -> anyhow::Result<u64> {
        Ok(self
            .storage(&value_key(SUBSPACE_PALLET, "CountingDataSegments"), at)
            .await?
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sp_keyring::Sr25519Keyring;
    use sp_runtime::BuildStorage;
    use sp_runtime::traits::{Checkable, Verify};
    use subspace_core_primitives::pieces::RecordCommitment;

    fn info() -> ChainInfo {
        ChainInfo {
            genesis_hash: H256::repeat_byte(7),
            spec_version: subspace_runtime::VERSION.spec_version,
            transaction_version: subspace_runtime::VERSION.transaction_version,
        }
    }

    fn add_records_call() -> RuntimeCall {
        subspace(pallet_subspace::Call::add_records {
            blob_id: [3; 32],
            segment: 1,
            record_commitments: vec![RecordCommitment::default(); 128],
        })
    }

    /// Our implicit data is what the runtime computes when it checks the signature
    #[test]
    fn implicit_matches_runtime() {
        let info = info();
        let storage = frame_system::GenesisConfig::<Runtime>::default()
            .build_storage()
            .unwrap();
        let mut ext = sp_io::TestExternalities::new(storage);
        ext.execute_with(|| {
            frame_system::Pallet::<Runtime>::set_block_number(5);
            frame_system::BlockHash::<Runtime>::insert(0u32, info.genesis_hash);
            let extra = signed_extra(4);
            let runtime_implicit =
                <SignedExtra as TransactionExtension<RuntimeCall>>::implicit(&extra).unwrap();
            assert_eq!(runtime_implicit.encode(), implicit(&info).encode());
        });
    }

    /// The extrinsic decodes as the runtime's, with Alice's address, our extensions and a valid
    /// signature over the call, extensions and implicit data (hashed, since add_records is large)
    #[test]
    fn signed_extrinsic_roundtrip_and_signature() {
        let info = info();
        let alice = Sr25519Keyring::Alice.pair();
        let call = add_records_call();
        let xt = sign(call.clone(), &alice, 9, &info);
        let encoded = xt.encode();
        let decoded = UncheckedExtrinsic::decode(&mut encoded.as_slice()).unwrap();
        assert_eq!(decoded.function, call);
        let sp_runtime::generic::Preamble::Signed(address, signature, extra) = &decoded.preamble
        else {
            panic!("not signed");
        };
        assert_eq!(
            *address,
            MultiAddress::Id(AccountId::from(Sr25519Keyring::Alice.public()))
        );
        assert_eq!(extra.encode(), signed_extra(9).encode());
        let payload = SignedPayload::<RuntimeCall, SignedExtra>::from_raw(
            call,
            extra.clone(),
            implicit(&info),
        );
        assert!(payload.using_encoded(|message| {
            signature.verify(message, &AccountId::from(Sr25519Keyring::Alice.public()))
        }));
        // A different genesis hash breaks the signature
        let other = ChainInfo {
            genesis_hash: H256::repeat_byte(8),
            ..info
        };
        let payload = SignedPayload::<RuntimeCall, SignedExtra>::from_raw(
            add_records_call(),
            extra.clone(),
            implicit(&other),
        );
        assert!(!payload.using_encoded(|message| {
            signature.verify(message, &AccountId::from(Sr25519Keyring::Alice.public()))
        }));
    }

    /// The runtime's own signature check accepts it, given the implicit data it would compute
    #[test]
    fn runtime_check_accepts_signature() {
        let info = info();
        let storage = frame_system::GenesisConfig::<Runtime>::default()
            .build_storage()
            .unwrap();
        let mut ext = sp_io::TestExternalities::new(storage);
        ext.execute_with(|| {
            frame_system::Pallet::<Runtime>::set_block_number(5);
            frame_system::BlockHash::<Runtime>::insert(0u32, info.genesis_hash);
            let xt = sign(
                sudo(subspace(pallet_subspace::Call::set_history_slots {
                    history_slots: 500,
                })),
                &Sr25519Keyring::Alice.pair(),
                0,
                &info,
            );
            xt.check(&frame_system::ChainContext::<Runtime>::default())
                .expect("runtime accepts the signature");
            // Signed for another chain: rejected
            let other = ChainInfo {
                genesis_hash: H256::repeat_byte(8),
                ..info
            };
            let xt = sign(
                subspace(pallet_subspace::Call::release_blob { blob_id: [1; 32] }),
                &Sr25519Keyring::Alice.pair(),
                0,
                &other,
            );
            assert!(
                xt.check(&frame_system::ChainContext::<Runtime>::default())
                    .is_err()
            );
        });
    }

    #[test]
    fn storage_keys() {
        // System::Events, a well-known key
        assert_eq!(
            hex::encode(value_key("System", "Events")),
            "26aa394eea5630e07c48ae0c9558cef780d41e5e16056765bc8461851072c9d7"
        );
        let key = twox64_map_key(SUBSPACE_PALLET, "DataSegments", &DataSegmentIndex(5));
        assert_eq!(key.len(), 32 + 8 + 8);
        assert_eq!(&key[40..], &5u64.to_le_bytes());
        let key = blake2_map_key(SUBSPACE_PALLET, "Blobs", &[9u8; 32]);
        assert_eq!(key.len(), 32 + 16 + 32);
    }

    #[test]
    fn module_errors_by_name() {
        // Module errors carry the pallet error's encoding padded to 4 bytes
        let mut bytes = [0u8; 4];
        let encoded = pallet_subspace::Error::<Runtime>::BlobAlreadyExists.encode();
        bytes[..encoded.len()].copy_from_slice(&encoded);
        let error = DispatchError::Module(sp_runtime::ModuleError {
            index: SUBSPACE_PALLET_INDEX,
            error: bytes,
            message: None,
        });
        let described = describe_dispatch_error(&error);
        assert!(described.contains("BlobAlreadyExists"), "{described}");
        // Other pallets: the raw error
        let error = DispatchError::Module(sp_runtime::ModuleError {
            index: 100,
            error: bytes,
            message: None,
        });
        assert!(describe_dispatch_error(&error).contains("Module"));
    }

    /// The writer's segment commitment is what the chain derives in `add_records` from the 128
    /// source commitments it carries, and every piece verifies against it at its position
    #[test]
    fn writer_commitments_match_chain_derivation() {
        use crate::blob::{DATA_SEGMENT_SOURCE_BYTES, build_segment, erasure_coding, random_bytes};
        let kzg = subspace_kzg::Kzg::new();
        let built = build_segment(
            &kzg,
            &erasure_coding(),
            &random_bytes(DATA_SEGMENT_SOURCE_BYTES, 3),
        )
        .unwrap();
        assert_eq!(built.source_commitments.len(), 128);
        assert_eq!(
            sp_consensus_subspace::derive_data_segment_commitment(&kzg, &built.source_commitments),
            Some(built.segment_commitment)
        );
        for position in [0usize, 1, 2, 127, 254, 255] {
            assert!(subspace_verification::is_piece_valid(
                &kzg,
                &built.pieces[position],
                &built.segment_commitment,
                position as u32,
            ));
            // Source commitments are the even positions
            if position % 2 == 0 {
                assert_eq!(
                    *built.pieces[position].commitment(),
                    built.source_commitments[position / 2]
                );
            }
        }
    }

    /// `poc2-dev-params` shortens the PoC-2 timing parameters; default builds keep them
    #[test]
    fn runtime_poc2_parameters() {
        use sp_runtime::traits::Get;
        type C = <Runtime as pallet_subspace::Config>::EraDuration;
        let values = (
            C::get(),
            <<Runtime as pallet_subspace::Config>::LiveSetActivationDelay as Get<u32>>::get(),
            <<Runtime as pallet_subspace::Config>::BlobOpenTimeout as Get<u32>>::get(),
            <<Runtime as pallet_subspace::Config>::HardExpiryGracePeriod as Get<u32>>::get(),
            <<Runtime as pallet_subspace::Config>::HardExpiryRatePermille as Get<u32>>::get(),
            <<Runtime as pallet_subspace::Config>::MaxBlobSegments as Get<u32>>::get(),
        );
        #[cfg(not(feature = "poc2-dev-params"))]
        assert_eq!(values, (2016, 100, 2016, 2016, 100, 4096));
        #[cfg(feature = "poc2-dev-params")]
        assert_eq!(values, (20, 10, 100, 10, 100, 4096));
    }
}
