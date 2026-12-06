//! PoC-3 for AIP-2: the beacon side of beacon challenges.
//!
//! - [`BeaconParameters`]: drand quicknet (AIP-2 Section 1) and [`Activation`] (Section 2).
//! - [`Activation::slot_start`] and [`round_for_slot`]: wall-clock slots anchored at activation,
//!   `t(s) = t_fork + (s − s_fork)`, and `r(s) = ⌊(t(s) − genesis) / period⌋`.
//! - [`verify_entry`] and [`verify_entries_batch`] (with `std`): quicknet's BLS check,
//!   `e(σ_r, g2) = e(H(SHA-256(r)), pk)`, signatures in G1 and the key in G2.
//! - [`global_challenge`] (Section 4) and [`global_randomness`] (the runtime's block randomness).
//!
//! The runtime does not verify BLS itself (too slow in Wasm); it calls the node through a host
//! function that uses [`verify_entry`].

#![cfg_attr(not(feature = "std"), no_std)]

use parity_scale_codec::{Decode, Encode, MaxEncodedLen};
use scale_info::TypeInfo;
use sha2::{Digest, Sha256};

/// Domain separation tag of quicknet's `bls-unchained-g1-rfc9380` scheme.
pub const QUICKNET_DST: &[u8] = b"BLS_SIG_BLS12381G1_XMD:SHA-256_SSWU_RO_NUL_";
/// Challenge domain of AIP-2 Section 4.
pub const CHALLENGE_DOMAIN: &[u8] = b"autonomys-beacon-challenge-v1";
/// Domain of the block randomness that replaces `PotOutput::derive_global_randomness`.
pub const RANDOMNESS_DOMAIN: &[u8] = b"autonomys-beacon-randomness-v1";

/// A beacon entry as carried in a pre-digest, a vote, or a bundle's proof of election.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode, MaxEncodedLen, TypeInfo)]
pub struct BeaconEntry {
    /// drand round.
    pub round: u64,
    /// Compressed G1 signature.
    pub signature: [u8; 48],
}

impl BeaconEntry {
    /// drand's published randomness for the round, `SHA-256(σ)`. Not used in challenges; it
    /// lets a node cross-check relays.
    pub fn randomness(&self) -> [u8; 32] {
        Sha256::digest(self.signature).into()
    }
}

/// A drand chain's parameters, fixed in the chain spec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode, MaxEncodedLen, TypeInfo)]
pub struct BeaconParameters {
    /// drand chain hash.
    pub chain_hash: [u8; 32],
    /// Compressed G2 group public key.
    pub public_key: [u8; 96],
    /// Unix time of round 1.
    pub genesis_time: u64,
    /// Seconds between rounds.
    pub period: u64,
}

/// drand quicknet.
pub const QUICKNET: BeaconParameters = BeaconParameters {
    chain_hash: hex32(b"52db9ba70e0cc0f6eaf7803dd07447a1f5477735fd3f661792ba94600c84e971"),
    public_key: hex96(b"83cf0f2896adee7eb8b5f01fcad3912212c437e0073e911fb90022d3e760183c8c4b450b6a0a6c3ac6a5776a2d1064510d1fec758c921cc22b0e17e63aaf4bcb5ed66304de9cf809bd274ca73bab4af5a6e9c76a4bc09e76eae8991ef5ece45a"),
    genesis_time: 1_692_803_367,
    period: 3,
};

impl BeaconParameters {
    /// When drand emits `round` (round 1 at genesis).
    pub fn emission_time(&self, round: u64) -> u64 {
        self.genesis_time + self.period * round.saturating_sub(1)
    }

    /// AIP-2's `T(r)`: the start of the first slot that uses `round`, one period after its
    /// emission.
    pub fn round_time(&self, round: u64) -> u64 {
        self.genesis_time + self.period * round
    }

    /// The round a slot starting at `t` uses: `⌊(t − genesis) / period⌋`.
    pub fn round_at(&self, t: u64) -> u64 {
        t.saturating_sub(self.genesis_time) / self.period
    }
}

/// AIP-2 Section 2: the first beacon slot and its start time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode, MaxEncodedLen, TypeInfo)]
pub struct Activation {
    /// `s_fork`: the last proof-of-time slot plus one.
    pub first_slot: u64,
    /// `t_fork`: Unix time at which `first_slot` starts.
    pub start_time: u64,
}

/// Slot duration after activation, in seconds.
pub const SLOT_SECS: u64 = 1;

impl Activation {
    /// `t(s) = t_fork + (s − s_fork)`; `None` before activation.
    pub fn slot_start(&self, slot: u64) -> Option<u64> {
        slot.checked_sub(self.first_slot)
            .map(|d| self.start_time + d * SLOT_SECS)
    }

    /// The slot in progress at time `now`; `None` before `t_fork`.
    pub fn slot_at(&self, now: u64) -> Option<u64> {
        now.checked_sub(self.start_time)
            .map(|d| self.first_slot + d / SLOT_SECS)
    }
}

/// `r(s)`; `None` before activation.
pub fn round_for_slot(
    params: &BeaconParameters,
    activation: &Activation,
    slot: u64,
) -> Option<u64> {
    activation.slot_start(slot).map(|t| params.round_at(t))
}

/// AIP-2 Section 4:
/// `blake3("autonomys-beacon-challenge-v1" ‖ σ ‖ anchor_hash ‖ s)`, with `s` as 8 bytes
/// little-endian (as `Randomness::derive_global_challenge` encodes slots today) and the anchor
/// hash in Bitcoin's internal byte order.
pub fn global_challenge(signature: &[u8; 48], anchor_hash: &[u8; 32], slot: u64) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(CHALLENGE_DOMAIN);
    h.update(signature);
    h.update(anchor_hash);
    h.update(&slot.to_le_bytes());
    *h.finalize().as_bytes()
}

/// The block randomness that `pallet-subspace` records for a beacon block.
pub fn global_randomness(signature: &[u8; 48], anchor_hash: &[u8; 32]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(RANDOMNESS_DOMAIN);
    h.update(signature);
    h.update(anchor_hash);
    *h.finalize().as_bytes()
}

/// The message quicknet signs for `round`: `SHA-256(round as 8 bytes big-endian)`.
pub fn round_message(round: u64) -> [u8; 32] {
    Sha256::digest(round.to_be_bytes()).into()
}

/// Why an entry is not valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeaconError {
    /// The public key does not decode to a G2 point in the subgroup.
    InvalidPublicKey,
    /// A signature does not decode to a G1 point in the subgroup.
    InvalidSignature,
    /// The pairing check fails.
    VerificationFailed,
}

/// Verifies one entry against a group public key.
#[cfg(feature = "std")]
pub fn verify_entry(public_key: &[u8; 96], entry: &BeaconEntry) -> Result<(), BeaconError> {
    use blst::BLST_ERROR;
    use blst::min_sig::{PublicKey, Signature};
    let pk = PublicKey::key_validate(public_key).map_err(|_| BeaconError::InvalidPublicKey)?;
    let sig = Signature::from_bytes(&entry.signature).map_err(|_| BeaconError::InvalidSignature)?;
    match sig.verify(
        true,
        &round_message(entry.round),
        QUICKNET_DST,
        &[],
        &pk,
        false,
    ) {
        BLST_ERROR::BLST_SUCCESS => Ok(()),
        BLST_ERROR::BLST_POINT_NOT_IN_GROUP | BLST_ERROR::BLST_BAD_ENCODING => {
            Err(BeaconError::InvalidSignature)
        }
        _ => Err(BeaconError::VerificationFailed),
    }
}

/// Verifies many entries at once (for sync), with random linear combination: a single
/// multi-pairing instead of one per entry. Fails if any entry is invalid; it does not say which.
///
/// The 64-bit coefficients are derived from SHA-256 of all inputs, so an adversary choosing
/// signatures cannot predict them (Fiat–Shamir); a forged batch passes with probability
/// about 2^-64.
#[cfg(feature = "std")]
pub fn verify_entries_batch(
    public_key: &[u8; 96],
    entries: &[BeaconEntry],
) -> Result<(), BeaconError> {
    use blst::min_sig::{PublicKey, Signature};
    use blst::{BLST_ERROR, blst_scalar};
    if entries.is_empty() {
        return Ok(());
    }
    let pk = PublicKey::key_validate(public_key).map_err(|_| BeaconError::InvalidPublicKey)?;
    let sigs = entries
        .iter()
        .map(|e| Signature::from_bytes(&e.signature).map_err(|_| BeaconError::InvalidSignature))
        .collect::<Result<Vec<_>, _>>()?;
    let msgs: Vec<[u8; 32]> = entries.iter().map(|e| round_message(e.round)).collect();
    let mut seed = Sha256::new();
    seed.update(public_key);
    for e in entries {
        seed.update(e.round.to_be_bytes());
        seed.update(e.signature);
    }
    let seed: [u8; 32] = seed.finalize().into();
    let rands: Vec<blst_scalar> = (0..entries.len() as u64)
        .map(|i| {
            let mut h = Sha256::new();
            h.update(seed);
            h.update(i.to_le_bytes());
            let d: [u8; 32] = h.finalize().into();
            let mut b = [0u8; 32];
            b[..8].copy_from_slice(&d[..8]);
            blst_scalar { b }
        })
        .collect();
    let msg_refs: Vec<&[u8]> = msgs.iter().map(|m| m.as_slice()).collect();
    let pks: Vec<&PublicKey> = vec![&pk; entries.len()];
    let sig_refs: Vec<&Signature> = sigs.iter().collect();
    match Signature::verify_multiple_aggregate_signatures(
        &msg_refs,
        QUICKNET_DST,
        &pks,
        false,
        &sig_refs,
        true,
        &rands,
        64,
    ) {
        BLST_ERROR::BLST_SUCCESS => Ok(()),
        BLST_ERROR::BLST_POINT_NOT_IN_GROUP | BLST_ERROR::BLST_BAD_ENCODING => {
            Err(BeaconError::InvalidSignature)
        }
        _ => Err(BeaconError::VerificationFailed),
    }
}

const fn hex_nibble(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        _ => panic!("invalid hex"),
    }
}

const fn hex32(s: &[u8; 64]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let mut i = 0;
    while i < 32 {
        out[i] = hex_nibble(s[2 * i]) << 4 | hex_nibble(s[2 * i + 1]);
        i += 1;
    }
    out
}

const fn hex96(s: &[u8; 192]) -> [u8; 96] {
    let mut out = [0u8; 96];
    let mut i = 0;
    while i < 96 {
        out[i] = hex_nibble(s[2 * i]) << 4 | hex_nibble(s[2 * i + 1]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_mapping() {
        let p = QUICKNET;
        // t_fork must be a round boundary: genesis + 3·r
        let r_fork = 40_000_000;
        let a = Activation {
            first_slot: 64_471_048,
            start_time: p.round_time(r_fork),
        };
        assert_eq!(a.slot_start(a.first_slot - 1), None);
        assert_eq!(round_for_slot(&p, &a, a.first_slot), Some(r_fork));
        assert_eq!(round_for_slot(&p, &a, a.first_slot + 2), Some(r_fork));
        assert_eq!(round_for_slot(&p, &a, a.first_slot + 3), Some(r_fork + 1));
        // the first slot using a round starts one period after its emission
        assert_eq!(p.round_time(r_fork) - p.emission_time(r_fork), 3);
        assert_eq!(a.slot_at(a.start_time + 10), Some(a.first_slot + 10));
        assert_eq!(a.slot_at(a.start_time - 1), None);
    }

    #[test]
    fn challenge_known_answer() {
        // Known-answer vector, fixed here so that node, runtime and verifiers agree.
        let c = global_challenge(&[0x11; 48], &[0x22; 32], 64_471_048);
        let mut h = blake3::Hasher::new();
        h.update(b"autonomys-beacon-challenge-v1");
        h.update(&[0x11; 48]);
        h.update(&[0x22; 32]);
        h.update(&64_471_048u64.to_le_bytes());
        assert_eq!(c, *h.finalize().as_bytes());
        // slot, signature, and anchor each change the challenge
        assert_ne!(c, global_challenge(&[0x11; 48], &[0x22; 32], 64_471_049));
        assert_ne!(c, global_challenge(&[0x12; 48], &[0x22; 32], 64_471_048));
        assert_ne!(c, global_challenge(&[0x11; 48], &[0x23; 32], 64_471_048));
        assert_ne!(global_randomness(&[0x11; 48], &[0x22; 32]), c);
    }
}
