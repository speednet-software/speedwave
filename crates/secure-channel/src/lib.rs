//! Cryptographic primitives and envelope elements shared by the Speedwave channel protocols.

mod crypto;
mod seal;
mod version;
mod wire;

pub use crypto::{
    commitment, hkdf_sha256, hmac_sha256, hmac_sha256_secret, proofs_match, sha256,
    verify_commitment, AeadKey, DirectionKey, EcdhKeyPair, EphemeralKeyPair, InvalidKey,
    PairingKey, PairingKeyError, SharedSecret,
};
pub use seal::{open, seal, OpenError, SealError};
pub use version::{negotiate, OlderSide, VersionRange};
pub use wire::{
    nullable, present, push_lp, Bytes, Digest, InvalidValue, Nonce, PairSecret, PairingId,
    PublicKey,
};
