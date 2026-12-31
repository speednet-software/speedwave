use std::fmt;

use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use p256::elliptic_curve::sec1::ToSec1Point;
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::wire::{Digest, Nonce, PublicKey};

macro_rules! secret_bytes {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        pub struct $name(Zeroizing<[u8; 32]>);

        impl $name {
            /// Wraps raw key bytes.
            pub fn from_bytes(bytes: [u8; 32]) -> Self {
                Self(Zeroizing::new(bytes))
            }

            /// Takes over key bytes that are already zeroized on drop.
            pub fn from_zeroizing(bytes: Zeroizing<[u8; 32]>) -> Self {
                Self(bytes)
            }

            /// The raw key bytes.
            pub fn as_bytes(&self) -> &[u8; 32] {
                &self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "(..)"))
            }
        }
    };
}

secret_bytes!(
    /// ECDH shared x-coordinate `Z`.
    SharedSecret
);
secret_bytes!(
    /// Pairing key `K`.
    PairingKey
);
secret_bytes!(
    /// Direction MAC key.
    DirectionKey
);
secret_bytes!(
    /// AES-256-GCM key, neither `Clone` nor `Copy`, so the compiler refuses a second use of one value.
    /// Copied key bytes and the public `seal` function can still start a second sender.
    ///
    /// ```compile_fail,E0599
    /// use speedwave_secure_channel::AeadKey;
    ///
    /// let key = AeadKey::from_bytes([1u8; 32]);
    /// let _second = key.clone();
    /// ```
    ///
    /// ```compile_fail,E0382
    /// use speedwave_secure_channel::AeadKey;
    ///
    /// fn take(_: AeadKey) {}
    /// let key = AeadKey::from_bytes([1u8; 32]);
    /// take(key);
    /// take(key);
    /// ```
    AeadKey
);

/// An invalid P-256 key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidKey;

impl fmt::Display for InvalidKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid P-256 key")
    }
}

impl std::error::Error for InvalidKey {}

/// Pairing key derivation failure.
#[derive(Debug)]
pub enum PairingKeyError<E> {
    /// No install secret.
    InstallSecret(E),
    /// No valid scalar.
    NoValidScalar,
}

impl<E: fmt::Display> fmt::Display for PairingKeyError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InstallSecret(e) => write!(f, "install secret unavailable: {e}"),
            Self::NoValidScalar => f.write_str("no valid pairing scalar"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for PairingKeyError<E> {}

/// ECDH P-256 key pair.
pub struct EcdhKeyPair {
    secret: p256::SecretKey,
}

impl fmt::Debug for EcdhKeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EcdhKeyPair").finish_non_exhaustive()
    }
}

impl EcdhKeyPair {
    /// Builds the pair from a private scalar.
    pub fn from_scalar(scalar: &[u8; 32]) -> Result<Self, InvalidKey> {
        p256::SecretKey::from_slice(scalar)
            .map(|secret| Self { secret })
            .map_err(|_| InvalidKey)
    }

    /// Derives the pair from an install secret.
    pub fn from_install_secret<E>(
        purpose: &str,
        context: &[u8],
        mut install_secret: impl FnMut(&str, &[u8]) -> Result<Zeroizing<[u8; 32]>, E>,
    ) -> Result<Self, PairingKeyError<E>> {
        let mut counted = context.to_vec();
        counted.push(0);
        let last = counted.len() - 1;
        (0..=u8::MAX)
            .find_map(|counter| {
                counted[last] = counter;
                match install_secret(purpose, &counted) {
                    Err(error) => Some(Err(PairingKeyError::InstallSecret(error))),
                    Ok(candidate) => Self::from_scalar(&candidate).ok().map(Ok),
                }
            })
            .unwrap_or(Err(PairingKeyError::NoValidScalar))
    }

    /// The public key.
    pub fn public_key(&self) -> PublicKey {
        public_key_of(&self.secret)
    }

    /// The shared secret with `peer`.
    pub fn shared_secret(&self, peer: &PublicKey) -> Result<SharedSecret, InvalidKey> {
        agree_with(&self.secret, peer)
    }
}

/// ECDH P-256 key pair for one connection, used once.
pub struct EphemeralKeyPair {
    secret: p256::SecretKey,
}

impl fmt::Debug for EphemeralKeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EphemeralKeyPair").finish_non_exhaustive()
    }
}

impl EphemeralKeyPair {
    /// Builds the pair from a private scalar.
    pub fn from_scalar(scalar: &[u8; 32]) -> Result<Self, InvalidKey> {
        p256::SecretKey::from_slice(scalar)
            .map(|secret| Self { secret })
            .map_err(|_| InvalidKey)
    }

    /// The public key.
    pub fn public_key(&self) -> PublicKey {
        public_key_of(&self.secret)
    }

    /// The shared secret with `peer`.
    pub fn agree(self, peer: &PublicKey) -> Result<SharedSecret, InvalidKey> {
        agree_with(&self.secret, peer)
    }
}

impl DirectionKey {
    /// HMAC-SHA-256 of `data`.
    pub fn mac(&self, data: &[u8]) -> [u8; 32] {
        *hmac_sha256(self.as_bytes(), &[data]).as_bytes()
    }

    /// Whether `tag` is the MAC of `data`.
    pub fn verifies(&self, data: &[u8], tag: &[u8; 32]) -> bool {
        constant_time_eq(&self.mac(data), tag)
    }
}

/// Commitment to `public` and `nonce`.
pub fn commitment(public: &PublicKey, nonce: &Nonce) -> Digest {
    sha256(&[public.as_bytes(), nonce.as_bytes()])
}

/// Checks `commitment_value`.
pub fn verify_commitment(commitment_value: &Digest, public: &PublicKey, nonce: &Nonce) -> bool {
    constant_time_eq(
        commitment(public, nonce).as_bytes(),
        commitment_value.as_bytes(),
    )
}

/// Compares two proofs in constant time.
pub fn proofs_match(expected: &Digest, received: &Digest) -> bool {
    constant_time_eq(expected.as_bytes(), received.as_bytes())
}

/// SHA-256 over the concatenated parts.
pub fn sha256(parts: &[&[u8]]) -> Digest {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&hasher.finalize());
    Digest::new(out)
}

/// HMAC-SHA-256 over the concatenated parts.
pub fn hmac_sha256(key: &[u8; 32], parts: &[&[u8]]) -> Digest {
    Digest::new(*hmac_sha256_secret(key, parts))
}

/// HMAC-SHA-256 over the concatenated parts, for an output that is key material.
pub fn hmac_sha256_secret(key: &[u8; 32], parts: &[&[u8]]) -> Zeroizing<[u8; 32]> {
    hmac_of(key, parts)
}

fn hmac_of(key: &[u8], parts: &[&[u8]]) -> Zeroizing<[u8; 32]> {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key)
        .unwrap_or_else(|_| unreachable!("HMAC takes a key of any length"));
    for part in parts {
        mac.update(part);
    }
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&mac.finalize().into_bytes());
    out
}

/// HKDF-SHA-256 with a 32-byte output.
pub fn hkdf_sha256(ikm: &[u8], salt: &[u8], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let prk = hmac_of(salt, &[ikm]);
    let hkdf = Hkdf::<Sha256>::from_prk(prk.as_slice())
        .unwrap_or_else(|_| unreachable!("a 32-byte PRK is the length of the hash output"));
    let mut okm = Zeroizing::new([0u8; 32]);
    hkdf.expand(info, okm.as_mut_slice())
        .unwrap_or_else(|_| unreachable!("32 bytes is a valid HKDF-SHA-256 length"));
    okm
}

fn public_key_of(secret: &p256::SecretKey) -> PublicKey {
    let scalar = Zeroizing::new(secret.to_nonzero_scalar());
    let point = p256::PublicKey::from_secret_scalar(&scalar).to_sec1_point(false);
    let mut out = [0u8; 65];
    out.copy_from_slice(point.as_bytes());
    PublicKey::new(out)
}

fn agree_with(secret: &p256::SecretKey, peer: &PublicKey) -> Result<SharedSecret, InvalidKey> {
    if peer.as_bytes()[0] != 0x04 {
        return Err(InvalidKey);
    }
    let peer = p256::PublicKey::from_sec1_bytes(peer.as_bytes()).map_err(|_| InvalidKey)?;
    let scalar = Zeroizing::new(secret.to_nonzero_scalar());
    let shared = p256::ecdh::diffie_hellman(&*scalar, peer.as_affine());
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(shared.raw_secret_bytes());
    Ok(SharedSecret(out))
}

fn constant_time_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.ct_eq(b).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scalar(fill: u8) -> [u8; 32] {
        [fill; 32]
    }

    fn pair(fill: u8) -> EcdhKeyPair {
        EcdhKeyPair::from_scalar(&scalar(fill)).unwrap_or_else(|_| panic!("valid scalar"))
    }

    fn ephemeral(fill: u8) -> EphemeralKeyPair {
        EphemeralKeyPair::from_scalar(&scalar(fill)).unwrap_or_else(|_| panic!("valid scalar"))
    }

    #[test]
    fn both_sides_compute_the_same_shared_secret() {
        let a = pair(1);
        let b = pair(2);
        let ab = a
            .shared_secret(&b.public_key())
            .unwrap_or_else(|_| panic!("ecdh"));
        let ba = b
            .shared_secret(&a.public_key())
            .unwrap_or_else(|_| panic!("ecdh"));
        assert_eq!(ab.as_bytes(), ba.as_bytes());
        assert_eq!(a.public_key().as_bytes()[0], 0x04);
    }

    #[test]
    fn invalid_scalars_and_points_are_rejected() {
        assert!(EcdhKeyPair::from_scalar(&[0u8; 32]).is_err());
        assert!(EcdhKeyPair::from_scalar(&[0xffu8; 32]).is_err());
        let a = pair(1);
        let mut not_on_curve = a.public_key().as_bytes().to_owned();
        not_on_curve[64] ^= 1;
        assert!(a.shared_secret(&PublicKey::new(not_on_curve)).is_err());
        let mut compressed_tag = pair(2).public_key().as_bytes().to_owned();
        compressed_tag[0] = 0x02;
        assert!(a.shared_secret(&PublicKey::new(compressed_tag)).is_err());
    }

    #[test]
    fn an_install_secret_scalar_retries_the_counter_past_an_out_of_range_value() {
        let mut seen = Vec::new();
        let derived =
            EcdhKeyPair::from_install_secret("purpose", b"context", |purpose, context| {
                assert_eq!(purpose, "purpose");
                seen.push(context.to_vec());
                let value = if seen.len() == 1 {
                    [0xffu8; 32]
                } else {
                    scalar(3)
                };
                Ok::<_, std::convert::Infallible>(Zeroizing::new(value))
            })
            .unwrap_or_else(|_| panic!("derives"));
        assert_eq!(derived.public_key(), pair(3).public_key());
        assert_eq!(seen, [b"context\0".to_vec(), b"context\x01".to_vec()]);
    }

    #[test]
    fn an_install_secret_scalar_is_deterministic_and_depends_on_the_context() {
        let derive = |context: &[u8]| {
            EcdhKeyPair::from_install_secret("purpose", context, |_, ctx| {
                Ok::<_, std::convert::Infallible>(Zeroizing::new([ctx[0]; 32]))
            })
            .unwrap_or_else(|_| panic!("derives"))
            .public_key()
        };
        assert_eq!(derive(b"a"), derive(b"a"));
        assert_ne!(derive(b"a"), derive(b"b"));
    }

    #[test]
    fn an_install_secret_scalar_reports_a_failing_secret_and_an_exhausted_counter() {
        let result = EcdhKeyPair::from_install_secret("p", b"c", |_, _| Err("store"));
        assert!(matches!(
            result,
            Err(PairingKeyError::InstallSecret("store"))
        ));
        let mut calls = 0u32;
        let result = EcdhKeyPair::from_install_secret("p", b"c", |_, _| {
            calls += 1;
            Ok::<_, std::convert::Infallible>(Zeroizing::new([0u8; 32]))
        });
        assert!(matches!(result, Err(PairingKeyError::NoValidScalar)));
        assert_eq!(calls, 256);
    }

    #[test]
    fn pairing_key_errors_describe_the_cause() {
        assert_eq!(
            PairingKeyError::InstallSecret("store").to_string(),
            "install secret unavailable: store"
        );
        assert_eq!(
            PairingKeyError::<&str>::NoValidScalar.to_string(),
            "no valid pairing scalar"
        );
        assert_eq!(InvalidKey.to_string(), "invalid P-256 key");
    }

    #[test]
    fn an_ephemeral_pair_agrees_with_a_static_pair_and_with_another_ephemeral_pair() {
        let static_pair = pair(1);
        let static_secret = static_pair
            .shared_secret(&ephemeral(2).public_key())
            .unwrap_or_else(|_| panic!("ecdh"));
        let ephemeral_secret = ephemeral(2)
            .agree(&static_pair.public_key())
            .unwrap_or_else(|_| panic!("ecdh"));
        assert_eq!(static_secret.as_bytes(), ephemeral_secret.as_bytes());
        assert_eq!(ephemeral(2).public_key(), pair(2).public_key());
    }

    #[test]
    fn distinct_ephemeral_keys_give_distinct_secrets() {
        let peer = pair(9).public_key();
        let first = ephemeral(3).agree(&peer).unwrap_or_else(|_| panic!("ecdh"));
        let second = ephemeral(4).agree(&peer).unwrap_or_else(|_| panic!("ecdh"));
        assert_ne!(first.as_bytes(), second.as_bytes());
    }

    #[test]
    fn an_ephemeral_pair_rejects_bad_scalars_and_bad_points() {
        assert!(EphemeralKeyPair::from_scalar(&[0u8; 32]).is_err());
        assert!(EphemeralKeyPair::from_scalar(&[0xffu8; 32]).is_err());
        let mut compressed_tag = pair(2).public_key().as_bytes().to_owned();
        compressed_tag[0] = 0x02;
        assert!(ephemeral(1).agree(&PublicKey::new(compressed_tag)).is_err());
        let mut not_on_curve = pair(2).public_key().as_bytes().to_owned();
        not_on_curve[64] ^= 1;
        assert!(ephemeral(1).agree(&PublicKey::new(not_on_curve)).is_err());
    }

    #[test]
    fn commitment_matches_only_the_committed_values() {
        let public = pair(4).public_key();
        let nonce = Nonce::new([5u8; 32]);
        let c = commitment(&public, &nonce);
        assert!(verify_commitment(&c, &public, &nonce));
        assert!(!verify_commitment(&c, &pair(6).public_key(), &nonce));
        assert!(!verify_commitment(&c, &public, &Nonce::new([6u8; 32])));
    }

    #[test]
    fn sha256_matches_a_known_answer_over_concatenated_parts() {
        assert_eq!(
            sha256(&[b"a", b"bc"]).to_text(),
            "ungWv48Bz-pBQUDeXa4iI7ADYaOWF3qctBD_YfIAFa0"
        );
    }

    #[test]
    fn hmac_concatenates_the_parts_and_depends_on_the_key() {
        let key = [0x0b; 32];
        assert_eq!(
            hmac_sha256(&key, &[b"Hi ", b"There"]),
            hmac_sha256(&key, &[b"Hi There"])
        );
        assert_ne!(
            hmac_sha256(&key, &[b"Hi There"]),
            hmac_sha256(&[0x0c; 32], &[b"Hi There"])
        );
        assert_ne!(
            hmac_sha256(&key, &[b"Hi There"]),
            hmac_sha256(&key, &[b"Hi there"])
        );
    }

    #[test]
    fn the_secret_hmac_output_equals_the_digest_output() {
        let key = [0x0b; 32];
        assert_eq!(
            *hmac_sha256_secret(&key, &[b"Hi ", b"There"]),
            *hmac_sha256(&key, &[b"Hi There"]).as_bytes()
        );
    }

    #[test]
    fn hkdf_depends_on_every_input() {
        let base = hkdf_sha256(b"ikm", b"salt", b"info");
        assert_eq!(*base, *hkdf_sha256(b"ikm", b"salt", b"info"));
        assert_ne!(*base, *hkdf_sha256(b"ikm2", b"salt", b"info"));
        assert_ne!(*base, *hkdf_sha256(b"ikm", b"salt2", b"info"));
        assert_ne!(*base, *hkdf_sha256(b"ikm", b"salt", b"info2"));
    }

    #[test]
    fn hkdf_matches_rfc_5869_case_1_and_the_one_step_api() {
        let ikm = [0x0b; 22];
        let salt: Vec<u8> = (0x00..=0x0c).collect();
        let info: Vec<u8> = (0xf0..=0xf9).collect();
        let derived = hkdf_sha256(&ikm, &salt, &info);
        assert_eq!(
            derived
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf"
        );
        for (ikm, salt) in [(&[1u8; 64][..], &[2u8; 32][..]), (&[3u8; 5][..], &[][..])] {
            let mut expected = [0u8; 32];
            Hkdf::<Sha256>::new(Some(salt), ikm)
                .expand(b"info", &mut expected)
                .unwrap_or_else(|_| panic!("valid length"));
            assert_eq!(*hkdf_sha256(ikm, salt, b"info"), expected);
        }
    }

    #[test]
    fn proofs_match_only_equal_values() {
        assert!(proofs_match(&Digest::new([1; 32]), &Digest::new([1; 32])));
        assert!(!proofs_match(&Digest::new([1; 32]), &Digest::new([2; 32])));
    }

    #[test]
    fn a_direction_key_verifies_only_its_own_mac() {
        let key = DirectionKey::from_bytes([7u8; 32]);
        let tag = key.mac(b"data");
        assert!(key.verifies(b"data", &tag));
        assert!(!key.verifies(b"other", &tag));
        assert!(!DirectionKey::from_bytes([8u8; 32]).verifies(b"data", &tag));
    }

    #[test]
    fn a_zeroizing_value_is_taken_over_without_a_copy_in_the_caller() {
        let derived = hkdf_sha256(b"ikm", b"salt", b"info");
        let expected = *derived;
        let key = AeadKey::from_zeroizing(derived);
        assert_eq!(*key.as_bytes(), expected);
        assert_eq!(
            *PairingKey::from_zeroizing(Zeroizing::new([9u8; 32])).as_bytes(),
            [9u8; 32]
        );
    }

    #[test]
    fn secrets_do_not_print_their_bytes() {
        let k = PairingKey::from_bytes([0xabu8; 32]);
        assert_eq!(format!("{k:?}"), "PairingKey(..)");
        assert_eq!(
            format!("{:?}", AeadKey::from_bytes([1u8; 32])),
            "AeadKey(..)"
        );
        assert_eq!(format!("{:?}", pair(1)), "EcdhKeyPair { .. }");
        assert_eq!(format!("{:?}", ephemeral(1)), "EphemeralKeyPair { .. }");
    }
}
