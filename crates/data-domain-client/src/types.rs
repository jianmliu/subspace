//! Plain types for talking to the Data Domain pallet without naming a runtime.
//!
//! The pallet's own types that do not depend on its `Config` (kinds, states, profiles,
//! challenge kinds and outcomes, the publish answer) are re-exported as they are. Types that do
//! (objects, operators, challenges, calls, events) are mirrored here with concrete account,
//! balance and block-number types; [`crate::frame`] converts between the two for any runtime.

pub use pallet_data_domain::challenges::{ChallengeKind, Outcome, PublishAnswer};
pub use pallet_data_domain::{
    IndependenceProfile, ObjectId, OperatorId, ReleaseCondition, ReplicaState,
};
pub use sp_core::H256;
pub use sp_core::crypto::AccountId32 as AccountId;

/// Balances (AI3 base units).
pub type Balance = u128;
/// Block numbers (widened from the runtime's type).
pub type BlockNumber = u64;
/// A retrieval challenge's identifier (`challenge_id` of the scheme).
pub type ChallengeId = [u8; 32];
/// A publish challenge's identifier.
pub type PublishId = u64;
/// A record commitment (48-byte compressed `G1`).
pub type Commitment = [u8; 48];

/// Object kinds with widened block numbers.
pub type ObjectKind = pallet_data_domain::ObjectKind<BlockNumber>;
/// Object states with widened block numbers.
pub type ObjectState = pallet_data_domain::ObjectState<BlockNumber>;

/// A storage operator as the registry holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorInfo {
    pub id: OperatorId,
    pub owner: AccountId,
    pub bond: Balance,
    pub reserved: Balance,
    pub profile: IndependenceProfile,
    pub endpoint: Vec<u8>,
    pub price_per_mib_era: Balance,
    /// `Some(since)` once the operator has requested exit.
    pub exiting_since: Option<BlockNumber>,
    pub replicas_held: u32,
    pub held_bytes: u64,
}

/// One replica of an object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicaInfo {
    pub operator: OperatorId,
    pub reserved: Balance,
    pub price: Balance,
    pub state: ReplicaState,
    pub strikes: u8,
    pub replaces: Option<OperatorId>,
}

/// An object as the registry holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectInfo {
    pub id: ObjectId,
    pub owner: AccountId,
    pub key: H256,
    pub version: u32,
    pub kind: ObjectKind,
    pub n_records: u32,
    pub commitments_root: [u8; 32],
    pub size: u64,
    pub value_at_risk: Balance,
    pub state: ObjectState,
    pub replicas: Vec<ReplicaInfo>,
    pub lease_left: Balance,
    pub replaces: Option<ObjectId>,
}

impl ObjectInfo {
    /// The replica held by `operator`, if any.
    pub fn replica(&self, operator: OperatorId) -> Option<&ReplicaInfo> {
        self.replicas.iter().find(|r| r.operator == operator)
    }

    /// Whether the object is `Live`.
    pub fn is_live(&self) -> bool {
        matches!(self.state, ObjectState::Live { .. })
    }

    /// Operators of the replicas that serve (`Live`).
    pub fn serving(&self) -> Vec<OperatorId> {
        self.replicas
            .iter()
            .filter(|r| r.state == ReplicaState::Live)
            .map(|r| r.operator)
            .collect()
    }
}

/// What a challenger published, as stored on chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedInfo {
    pub publish_height: BlockNumber,
    pub beacon: [u8; 32],
    pub salt: [u8; 32],
    pub record_index: u32,
    pub com: Commitment,
    pub betas: Vec<[u8; 32]>,
    pub cts: Vec<[u8; 96]>,
    pub key_hash: [u8; 32],
}

/// An open retrieval challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChallengeInfo {
    pub id: ChallengeId,
    pub object: ObjectId,
    pub operator: OperatorId,
    pub challenger: AccountId,
    pub kind: ChallengeKind,
    pub nonce: u64,
    pub width: u32,
    pub commit_height: BlockNumber,
    pub published: Option<PublishedInfo>,
}

/// An open publish challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishChallengeInfo {
    pub id: PublishId,
    pub reader: AccountId,
    pub object: ObjectId,
    pub operator: OperatorId,
    pub record_index: u32,
    pub deposit: Balance,
    pub deadline: BlockNumber,
}

/// The pallet's constants that off-chain actors need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Params {
    /// `r`.
    pub replicas: u32,
    pub era_length: BlockNumber,
    pub ingestion_window: BlockNumber,
    /// Whether replicas must pass a challenge before they serve.
    pub ingestion_challenges: bool,
    /// `Δ_beacon`.
    pub beacon_delay: BlockNumber,
    /// `W_publish`.
    pub publish_window: BlockNumber,
    /// `T_answer`.
    pub answer_window: BlockNumber,
    /// `T_pub`.
    pub publish_challenge_window: BlockNumber,
    /// `G_c`.
    pub audit_volume: u64,
    /// `ℓ_max`.
    pub max_width: u32,
    pub exit_delay: BlockNumber,
    /// `B_ch`.
    pub challenge_bond: Balance,
    /// `d_pub`.
    pub publish_deposit: Balance,
    pub max_strikes: u8,
}

/// The pallet's calls, with plain types. Signed by the submitting account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    Register {
        bond: Balance,
        profile: IndependenceProfile,
        endpoint: Vec<u8>,
        price_per_mib_era: Balance,
    },
    BondMore {
        amount: Balance,
    },
    BondLess {
        amount: Balance,
    },
    RequestExit,
    Withdraw,
    Create {
        key: H256,
        kind: ObjectKind,
        commitments: Vec<Commitment>,
        size: u64,
        value_at_risk: Balance,
        lease_eras: u32,
        refund_to: AccountId,
    },
    Receipt {
        object: ObjectId,
    },
    Update {
        key: H256,
        commitments: Vec<Commitment>,
        size: u64,
        lease_eras: u32,
    },
    Release {
        object: ObjectId,
    },
    Claim {
        object: ObjectId,
    },
    CancelExpired {
        object: ObjectId,
    },
    ChallengeCommit {
        object: ObjectId,
        operator: OperatorId,
        nonce: u64,
        salt_commit: [u8; 32],
        width: u32,
    },
    ChallengePublish {
        id: ChallengeId,
        salt: [u8; 32],
        com: Commitment,
        path: Vec<[u8; 32]>,
        betas: Vec<[u8; 32]>,
        cts: Vec<[u8; 96]>,
        key_hash: [u8; 32],
    },
    ChallengeAnswer {
        id: ChallengeId,
        key: [u8; 32],
    },
    ChallengeDisputeValue {
        id: ChallengeId,
        j: u32,
        beta: [u8; 32],
        proof: [u8; 48],
    },
    ChallengeDisputeKey {
        id: ChallengeId,
        proofs: Vec<[u8; 48]>,
    },
    ChallengeResolve {
        id: ChallengeId,
    },
    Migrate {
        operator: OperatorId,
        object: ObjectId,
    },
    PublishOpen {
        object: ObjectId,
        operator: OperatorId,
        record_index: u32,
    },
    PublishAnswer {
        id: PublishId,
        answer: PublishAnswer,
    },
    PublishResolve {
        id: PublishId,
    },
}

/// The pallet's events, with plain types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    OperatorRegistered {
        operator: OperatorId,
        owner: AccountId,
        bond: Balance,
    },
    BondChanged {
        operator: OperatorId,
        bond: Balance,
    },
    OperatorExiting {
        operator: OperatorId,
    },
    OperatorWithdrawn {
        operator: OperatorId,
        bond: Balance,
    },
    ObjectCreated {
        object: ObjectId,
        owner: AccountId,
        key: H256,
        version: u32,
        replicas: Vec<OperatorId>,
        lease: Balance,
    },
    ReceiptAccepted {
        object: ObjectId,
        operator: OperatorId,
    },
    ObjectLive {
        object: ObjectId,
    },
    LeasePaid {
        object: ObjectId,
        amount: Balance,
    },
    ObjectReleased {
        object: ObjectId,
        refund: Balance,
    },
    ChallengeCommitted {
        id: ChallengeId,
        object: ObjectId,
        operator: OperatorId,
        kind: ChallengeKind,
    },
    ChallengePublished {
        id: ChallengeId,
        record_index: u32,
    },
    ChallengeResolved {
        id: ChallengeId,
        outcome: Outcome,
    },
    ReplicaSlashed {
        object: ObjectId,
        operator: OperatorId,
        amount: Balance,
        strikes: u8,
    },
    ReplicaDropped {
        object: ObjectId,
        operator: OperatorId,
    },
    ReplicaLive {
        object: ObjectId,
        operator: OperatorId,
    },
    RepairAssigned {
        object: ObjectId,
        operator: OperatorId,
        replaces: Option<OperatorId>,
    },
    RepairPending {
        object: ObjectId,
    },
    PublishChallengeOpened {
        id: PublishId,
        object: ObjectId,
        operator: OperatorId,
        record_index: u32,
    },
    PublishChallengeAnswered {
        id: PublishId,
    },
    PublishChallengeFailed {
        id: PublishId,
    },
    ObjectCancelled {
        object: ObjectId,
        refund: Balance,
    },
}

/// An event with the block it was emitted in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockEvent {
    pub block: BlockNumber,
    pub event: Event,
}
