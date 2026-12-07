//! The chain as operators and clients see it: submit signed calls, read pallet state, follow
//! events, and read the two things that live only in block bodies (the commitment list posted by
//! `create`/`update`, and a record published by `publish_answer`).
//!
//! `mock_chain::MockChain` (feature `mock-chain`) implements it in process around the pallet; step 5 implements
//! it against the farmerless development node.

use crate::types::*;
use sp_core::sr25519;

/// Why a submission failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChainError {
    /// The call was dispatched and failed; the pallet error's name when known
    /// (e.g. `"ChallengeOpen"`).
    Dispatch(String),
    /// The call could not be submitted or included.
    Transport(String),
}

impl ChainError {
    /// Whether this is the pallet error `name`.
    pub fn is(&self, name: &str) -> bool {
        matches!(self, ChainError::Dispatch(n) if n == name)
    }
}

impl core::fmt::Display for ChainError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ChainError::Dispatch(e) => write!(f, "dispatch error: {e}"),
            ChainError::Transport(e) => write!(f, "transport error: {e}"),
        }
    }
}

impl std::error::Error for ChainError {}

/// The Data Domain chain.
///
/// `submit` returns once the call is in a block, with the pallet events it emitted. Event
/// streams are read with a cursor that each follower keeps; the cursor is opaque (an index into
/// the event log in process, a block number over RPC).
pub trait Chain: Send + Sync {
    /// Signs and submits `call`; waits for inclusion.
    fn submit(&self, signer: &sr25519::Pair, call: Call) -> Result<Vec<Event>, ChainError>;

    /// Number of the block calls are being included in (the best block).
    fn best_number(&self) -> BlockNumber;

    /// Events from `cursor` on, and the cursor to continue from.
    fn events_since(&self, cursor: u64) -> (Vec<BlockEvent>, u64);

    /// The pallet's constants.
    fn params(&self) -> Params;

    fn object(&self, id: ObjectId) -> Option<ObjectInfo>;
    fn operator(&self, id: OperatorId) -> Option<OperatorInfo>;
    fn operator_of(&self, account: &AccountId) -> Option<OperatorId>;
    fn challenge(&self, id: &ChallengeId) -> Option<ChallengeInfo>;
    fn open_challenge(&self, object: ObjectId, operator: OperatorId) -> Option<ChallengeId>;
    fn publish_challenge(&self, id: PublishId) -> Option<PublishChallengeInfo>;
    /// The current handle of `(owner, key)`.
    fn handle(&self, owner: &AccountId, key: &H256) -> Option<ObjectId>;
    /// The beacon value of a block (unknown until that block is sealed).
    fn beacon_at(&self, height: BlockNumber) -> Option<[u8; 32]>;
    fn free_balance(&self, account: &AccountId) -> Balance;

    /// The record commitments of an object, from the body of the `create` or `update` that
    /// made it. Callers check them against the registry's root.
    fn commitments(&self, object: ObjectId) -> Option<Vec<Commitment>>;
    /// The publish answer (scalars, commitment, path, `y`, `π`) a replica submitted, from the
    /// block body.
    fn published_answer(&self, id: PublishId) -> Option<PublishAnswer>;

    /// The scalars a replica published in answer to a publish challenge, from the block body.
    fn published_record(&self, id: PublishId) -> Option<Vec<[u8; 32]>> {
        self.published_answer(id).map(|a| a.data)
    }
}

/// The account of a signing key.
pub fn account_of(pair: &sr25519::Pair) -> AccountId {
    use sp_core::Pair;
    AccountId::from(pair.public())
}

/// Commitments of `object` from the chain, checked against the registry's Merkle root.
pub fn verified_commitments<C: Chain + ?Sized>(
    chain: &C,
    object: &ObjectInfo,
) -> Option<Vec<Commitment>> {
    let list = chain.commitments(object.id)?;
    (list.len() == object.n_records as usize
        && !list.is_empty()
        && sp_data_domain::merkle::root(&list) == object.commitments_root)
        .then_some(list)
}
