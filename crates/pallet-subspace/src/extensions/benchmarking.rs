//! Benchmarks for Subspace extension
//!
//! The vote and ticket benchmarks verify real data-slot solutions recorded in
//! `fixtures/vote.data` and `fixtures/ticket.data` (PoC-2: a data slot is the most work for a
//! vote, and the only kind of ticket). Regenerate them after any change to the encoding of
//! `Solution`, `Vote` or `Ticket`, or to their verification:
//!
//! ```bash
//! SKIP_WASM_BUILD=1 cargo test -p pallet-subspace --features runtime-benchmarks \
//!     generate_poc2_fixtures -- --ignored
//! ```
//!
//! The generator (below) proves the solutions with the mock's shim proof of space, which is also
//! what the node's `runtime-benchmarks` host functions verify with, and writes each signed vote
//! and ticket twice: for the mock's types and for `subspace-runtime`'s (`AccountId32`, `u32`
//! block numbers). The benchmarks rebuild the chain state the solutions name.

use crate::extensions::SubspaceExtension;
use crate::pallet::{
    BlobTickets, BlockSlots, CurrentBlockAuthorInfo, CurrentBlockVoters, CurrentLiveSetVersion,
    DataSegments, HistorySlots, LiveSetVersions, ParentVoteVerificationData, SolutionRanges,
    TicketEras, TicketSlots,
};
use crate::{Config, Pallet as Subspace, VoteVerificationData};
use frame_benchmarking::v2::*;
use frame_support::dispatch::{DispatchInfo, PostDispatchInfo};
use frame_support::traits::Get;
use frame_system::pallet_prelude::{BlockNumberFor, RuntimeCallFor};
use parity_scale_codec::{Decode, Encode, MaxEncodedLen};
use scale_info::prelude::fmt;
use sp_consensus_slots::Slot;
use sp_consensus_subspace::{SignedTicket, SignedVote};
use sp_runtime::Weight;
use sp_runtime::traits::{AsSystemOriginSigner, Dispatchable, One, Zero};
use sp_runtime::transaction_validity::{
    InvalidTransaction, TransactionSource, TransactionValidityError, UnknownTransaction,
    ValidTransaction,
};
use sp_std::collections::btree_map::BTreeMap;
#[cfg(not(feature = "std"))]
use sp_std::vec::Vec;
use subspace_core_primitives::data_slots::DataSegmentStatus;
use subspace_core_primitives::hashes::Blake3Hash;
use subspace_core_primitives::pieces::{PieceOffset, RecordCommitment};
use subspace_core_primitives::pot::PotOutput;
use subspace_core_primitives::sectors::SectorIndex;
use subspace_core_primitives::segments::{DataSegmentIndex, SegmentCommitment};
use subspace_core_primitives::solutions::{RewardSignature, SolutionRange};
use subspace_core_primitives::{PublicKey, ScalarBytes};

/// Block the fixtures' vote is at, and the block after the ticket's slot
pub(crate) const FIXTURE_BLOCK: u32 = 100_000;
/// Slot of the fixtures' vote, the current slot at [`FIXTURE_BLOCK`]
pub(crate) const FIXTURE_VOTE_SLOT: u64 = 100;
/// Slot of the fixtures' ticket, a ticket slot recorded at block `FIXTURE_BLOCK - 1`
pub(crate) const FIXTURE_TICKET_SLOT: u64 = 90;
/// Parent hash of the fixtures' vote
pub(crate) const FIXTURE_PARENT_HASH: [u8; 32] = [7; 32];
/// Blob of the fixtures' data segment
pub(crate) const FIXTURE_BLOB: [u8; 32] = [9; 32];

/// A recorded fixture: the chain state its solutions name, and the signed vote or ticket encoded
/// for the mock (`mock`) and for `subspace-runtime` (`runtime`).
#[derive(Encode, Decode)]
pub(crate) struct Fixture {
    /// The data segment the solutions' data slot holds a piece of
    pub data_segment: DataSegmentIndex,
    /// Its commitment
    pub segment_commitment: SegmentCommitment,
    /// Root of live-set version 1, which lists only `data_segment`
    pub live_set_root: Blake3Hash,
    /// The segment's 128 source record commitments (for `add_records`)
    pub record_commitments: Vec<RecordCommitment>,
    /// Encoded for the mock's types
    pub mock: Vec<u8>,
    /// Encoded for `subspace-runtime`'s types
    pub runtime: Vec<u8>,
}

impl Fixture {
    /// The variant for `T`'s types: the runtime's accounts are 32 bytes, the mock's 8
    fn signed<T: frame_system::Config, V: Decode>(&self) -> V {
        let encoded = if T::AccountId::max_encoded_len() == 32 {
            &self.runtime
        } else {
            &self.mock
        };
        V::decode(&mut encoded.as_slice()).expect("fixture for this runtime's types; qed")
    }
}

/// The ticket fixture (also used for the record commitments of `add_records`).
pub(crate) fn fixture() -> Fixture {
    Fixture::decode(&mut include_bytes!("./fixtures/ticket.data").as_slice())
        .expect("valid fixture; qed")
}

fn vote_fixture() -> Fixture {
    Fixture::decode(&mut include_bytes!("./fixtures/vote.data").as_slice())
        .expect("valid fixture; qed")
}

/// Chain state the fixtures' solutions name: `H = 0`, the data segment `Live` in a blob that
/// takes tickets, live-set version 1 active, at block [`FIXTURE_BLOCK`].
fn setup_data_slot_state<T: Config>(fixture: &Fixture) {
    frame_system::Pallet::<T>::set_block_number(FIXTURE_BLOCK.into());
    HistorySlots::<T>::put(0);
    DataSegments::<T>::insert(
        fixture.data_segment,
        crate::data_segments::DataSegmentInfo {
            commitment: fixture.segment_commitment,
            status: DataSegmentStatus::Live,
            status_changed_at: Zero::zero(),
            first_live_version: Some(1),
            blob: Some(FIXTURE_BLOB),
        },
    );
    let cap = T::TicketParams::get().histogram_cap() as usize;
    let mut histogram = sp_std::vec![0u32; cap + 1];
    histogram[0] = 1;
    BlobTickets::<T>::insert(
        FIXTURE_BLOB,
        crate::tickets::BlobTicketState {
            live_at: Zero::zero(),
            live_slot: Slot::from(0),
            rate_at_live: 0,
            live_version: Some(1),
            tickets: 0,
            slot_tickets: 0,
            histogram,
            min_segment_tickets: 0,
            queued_era: None,
            recoverable: false,
            promotion: None,
            rate_at_active: None,
            covered_segments: 0,
        },
    );
    LiveSetVersions::<T>::insert(
        1,
        crate::data_segments::LiveSetVersionInfo {
            root: fixture.live_set_root,
            len: 1,
            tree: Default::default(),
            created_at: Zero::zero(),
        },
    );
    CurrentLiveSetVersion::<T>::put(1);
}

/// Vote verification state at [`FIXTURE_BLOCK`] (initialized): the parent hash, the current slot
/// [`FIXTURE_VOTE_SLOT`], ranges at which any solution is a vote.
fn setup_vote_state<T: Config>(fixture: &Fixture) {
    setup_data_slot_state::<T>(fixture);
    let block_number: BlockNumberFor<T> = FIXTURE_BLOCK.into();
    let parent_hash =
        T::Hash::decode(&mut FIXTURE_PARENT_HASH.as_slice()).expect("32-byte hashes; qed");
    frame_system::pallet::BlockHash::<T>::insert(block_number - One::one(), parent_hash);
    // Reset so that any solution works for votes
    SolutionRanges::<T>::mutate(|solution_ranges| {
        solution_ranges.current = SolutionRange::MIN;
        solution_ranges.voting_current = SolutionRange::MAX;
    });
    ParentVoteVerificationData::<T>::put(VoteVerificationData {
        solution_range: SolutionRange::MIN,
        vote_solution_range: SolutionRange::MAX,
        current_slot: Slot::from(FIXTURE_VOTE_SLOT - 1),
        parent_slot: Slot::from(FIXTURE_VOTE_SLOT - 2),
    });
    BlockSlots::<T>::mutate(|block_slots| {
        block_slots.clear();
        block_slots
            .try_insert(block_number, Slot::from(FIXTURE_VOTE_SLOT))
            .expect("emptied above; qed");
    });
    CurrentBlockVoters::<T>::put(BTreeMap::<
        (PublicKey, SectorIndex, PieceOffset, ScalarBytes, Slot),
        (Option<T::AccountId>, RewardSignature),
    >::default());
}

/// Ticket verification state: the ticket slot [`FIXTURE_TICKET_SLOT`] recorded at the block
/// before [`FIXTURE_BLOCK`], in an era whose ticket range admits any solution.
fn setup_ticket_state<T: Config>(fixture: &Fixture) {
    setup_data_slot_state::<T>(fixture);
    let block: BlockNumberFor<T> = (FIXTURE_BLOCK - 1).into();
    TicketSlots::<T>::insert(
        Slot::from(FIXTURE_TICKET_SLOT),
        crate::tickets::TicketSlotInfo {
            proof_of_time: PotOutput::default(),
            block,
            history_size: Subspace::<T>::history_size(),
            active_version: Some(1),
        },
    );
    TicketEras::<T>::insert(
        Subspace::<T>::ticket_era_of(block),
        crate::tickets::TicketEraInfo {
            range: SolutionRange::MAX,
            rate: crate::poisson::ONE,
            ticket_slot_share: crate::poisson::ONE,
            start_block: block,
            start_slot: Slot::from(FIXTURE_TICKET_SLOT),
        },
    );
}

pub struct Pallet<T: Config>(Subspace<T>);

#[allow(clippy::multiple_bound_locations)]
#[benchmarks(where
	T: Send + Sync + scale_info::TypeInfo + fmt::Debug,
    RuntimeCallFor<T>: Dispatchable<Info = DispatchInfo, PostInfo = PostDispatchInfo>,
	<RuntimeCallFor<T> as Dispatchable>::RuntimeOrigin: AsSystemOriginSigner<<T as frame_system::Config>::AccountId> + Clone)
]
mod benchmarks {
    use super::*;

    /// A data-slot vote verified for inclusion in a block.
    #[benchmark]
    fn vote() {
        let fixture = vote_fixture();
        let signed_vote: SignedVote<BlockNumberFor<T>, T::Hash, T::AccountId> =
            fixture.signed::<T, _>();
        setup_vote_state::<T>(&fixture);

        let result;
        #[block]
        {
            result =
                SubspaceExtension::<T>::do_check_vote(&signed_vote, TransactionSource::InBlock);
        };

        handle_error(result);
    }

    /// [`vote`] by the block's author with the same solution: rewards revoked for equivocation.
    #[benchmark]
    fn vote_with_equivocation() {
        let fixture = vote_fixture();
        let signed_vote: SignedVote<BlockNumberFor<T>, T::Hash, T::AccountId> =
            fixture.signed::<T, _>();
        setup_vote_state::<T>(&fixture);
        let solution = signed_vote.vote.solution();
        CurrentBlockAuthorInfo::<T>::put((
            solution.public_key,
            solution.sector_index,
            solution.piece_offset,
            solution.chunk,
            *signed_vote.vote.slot(),
            Some(solution.reward_address.clone()),
        ));

        let result;
        #[block]
        {
            result =
                SubspaceExtension::<T>::do_check_vote(&signed_vote, TransactionSource::InBlock);
        };

        handle_error(result);
    }

    /// PoC-2: a storage ticket verified for inclusion in a block (AIP-6 Section 5.4.1): its slot,
    /// window, identifier, blob, signature, and the data-slot solution at the ticket range.
    #[benchmark]
    fn ticket() {
        let fixture = fixture();
        let signed_ticket: SignedTicket<T::AccountId> = fixture.signed::<T, _>();
        setup_ticket_state::<T>(&fixture);

        let result;
        #[block]
        {
            result =
                SubspaceExtension::<T>::do_check_ticket(&signed_ticket, TransactionSource::InBlock);
        };

        handle_error(result);
    }

    impl_benchmark_test_suite!(
        Pallet,
        crate::mock::new_test_ext(crate::mock::allow_all_pot_extension()),
        crate::mock::Test
    );
}

fn handle_error(result: Result<(ValidTransaction, Weight), TransactionValidityError>) {
    // This exhaustive match is required because the production runtime does not generate debug impls.
    if let Err(e) = result {
        match e {
            TransactionValidityError::Invalid(e) => match e {
                InvalidTransaction::Call => {
                    log::error!("Invalid transaction: Call");
                }
                InvalidTransaction::Payment => {
                    log::error!("Invalid transaction: Payment");
                    panic!("Invalid transaction: Payment");
                }
                InvalidTransaction::Future => {
                    log::error!("Invalid transaction: Future");
                }
                InvalidTransaction::Stale => {
                    log::error!("Invalid transaction: Stale");
                }
                InvalidTransaction::BadProof => {
                    log::error!("Invalid transaction: BadProof");
                }
                InvalidTransaction::AncientBirthBlock => {
                    log::error!("Invalid transaction: AncientBirthBlock");
                }
                InvalidTransaction::ExhaustsResources => {
                    log::error!("Invalid transaction: ExhaustsResources");
                }
                InvalidTransaction::Custom(e) => {
                    log::error!("Invalid transaction: Custom({})", e);
                }
                InvalidTransaction::BadMandatory => {
                    log::error!("Invalid transaction: BadMandatory");
                }
                InvalidTransaction::MandatoryValidation => {
                    log::error!("Invalid transaction: MandatoryValidation");
                }
                InvalidTransaction::BadSigner => {
                    log::error!("Invalid transaction: BadSigner");
                }
                InvalidTransaction::IndeterminateImplicit => {
                    log::error!("Invalid transaction: IndeterminateImplicit");
                }
                InvalidTransaction::UnknownOrigin => {
                    log::error!("Invalid transaction: UnknownOrigin");
                }
            },
            TransactionValidityError::Unknown(e) => match e {
                UnknownTransaction::CannotLookup => {
                    log::error!("Unknown transaction: CannotLookup");
                }
                UnknownTransaction::NoUnsignedValidator => {
                    log::error!("Unknown transaction: NoUnsignedValidator");
                }
                UnknownTransaction::Custom(e) => {
                    log::error!("Unknown transaction: Custom({})", e);
                }
            },
        }
        panic!("Error: {e:?}");
    }
}

/// Generator of `fixtures/vote.data` and `fixtures/ticket.data` (see the module documentation).
#[cfg(test)]
mod fixture_generation {
    use super::*;
    use crate::mock::{
        Subspace, Test, allow_all_pot_extension, create_archived_segment,
        create_data_slot_signed_vote, new_test_ext,
    };
    use schnorrkel::Keypair;
    use sp_consensus_subspace::{Ticket, Vote};
    use sp_runtime::AccountId32;
    use sp_runtime::testing::H256;
    use subspace_core_primitives::solutions::{DataSlotWitness, Solution};
    use subspace_core_primitives::{REWARD_SIGNING_CONTEXT, TICKET_SIGNING_CONTEXT};

    fn sign(keypair: &Keypair, context: &[u8], hash: &[u8]) -> RewardSignature {
        RewardSignature::from(
            keypair
                .sign(schnorrkel::signing_context(context).bytes(hash))
                .to_bytes(),
        )
    }

    fn with_reward_address<A, B>(solution: Solution<A>, reward_address: B) -> Solution<B> {
        Solution {
            public_key: solution.public_key,
            reward_address,
            sector_index: solution.sector_index,
            history_size: solution.history_size,
            piece_offset: solution.piece_offset,
            record_commitment: solution.record_commitment,
            record_witness: solution.record_witness,
            chunk: solution.chunk,
            chunk_witness: solution.chunk_witness,
            proof_of_space: solution.proof_of_space,
            data_slot: solution.data_slot,
        }
    }

    fn signed_ticket<A: Encode>(keypair: &Keypair, solution: Solution<A>) -> SignedTicket<A> {
        let ticket = Ticket::V0 {
            slot: Slot::from(FIXTURE_TICKET_SLOT),
            solution,
            proof_of_time: PotOutput::default(),
        };
        let signature = sign(keypair, TICKET_SIGNING_CONTEXT, ticket.hash().as_ref());
        SignedTicket { ticket, signature }
    }

    fn signed_vote<N: Encode, A: Encode>(
        keypair: &Keypair,
        height: N,
        solution: Solution<A>,
    ) -> SignedVote<N, H256, A> {
        let vote = Vote::V0 {
            height,
            parent_hash: H256::from(FIXTURE_PARENT_HASH),
            slot: Slot::from(FIXTURE_VOTE_SLOT),
            solution,
            proof_of_time: PotOutput::default(),
            future_proof_of_time: PotOutput::default(),
        };
        let signature = sign(keypair, REWARD_SIGNING_CONTEXT, vote.hash().as_ref());
        SignedVote { vote, signature }
    }

    #[test]
    #[ignore = "writes the benchmark fixtures"]
    fn generate_poc2_fixtures() {
        new_test_ext(allow_all_pot_extension()).execute_with(|| {
            let keypair = Keypair::generate();
            let archived = create_archived_segment();
            // Live-set version 1 lists data segment 0 only
            let data_segment = DataSegmentIndex(0);
            crate::live_sum_tree::apply_segment_changes::<Test>(&[(data_segment, true)]);
            Subspace::do_advance_live_set_version().unwrap();
            let (listed, live_set_proof) = Subspace::live_set_membership(1, 0).unwrap();
            assert_eq!(listed, data_segment);
            let witness = DataSlotWitness {
                version: 1,
                live_set_len: 1,
                live_set_proof,
                data_segment,
            };
            let shared = |mock: Vec<u8>, runtime: Vec<u8>| Fixture {
                data_segment,
                segment_commitment: archived.segment_header.segment_commitment(),
                live_set_root: LiveSetVersions::<Test>::get(1).unwrap().root,
                record_commitments: archived
                    .pieces
                    .source_pieces()
                    .map(|piece| *piece.commitment())
                    .collect(),
                mock,
                runtime,
            };
            let solution_at = |slot: u64| {
                create_data_slot_signed_vote(
                    &keypair,
                    u64::from(FIXTURE_BLOCK),
                    Default::default(),
                    Slot::from(slot),
                    archived,
                    witness.clone(),
                    1,
                )
                .vote
                .solution()
                .clone()
            };
            let runtime_account = AccountId32::new([1; 32]);

            let vote_solution = solution_at(FIXTURE_VOTE_SLOT);
            let vote = shared(
                signed_vote(&keypair, u64::from(FIXTURE_BLOCK), vote_solution.clone()).encode(),
                signed_vote(
                    &keypair,
                    FIXTURE_BLOCK,
                    with_reward_address(vote_solution, runtime_account.clone()),
                )
                .encode(),
            );
            let ticket_solution = solution_at(FIXTURE_TICKET_SLOT);
            let ticket = shared(
                signed_ticket(&keypair, ticket_solution.clone()).encode(),
                signed_ticket(
                    &keypair,
                    with_reward_address(ticket_solution, runtime_account),
                )
                .encode(),
            );

            let directory =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/extensions/fixtures");
            std::fs::write(directory.join("vote.data"), vote.encode()).unwrap();
            std::fs::write(directory.join("ticket.data"), ticket.encode()).unwrap();
        });
    }
}
