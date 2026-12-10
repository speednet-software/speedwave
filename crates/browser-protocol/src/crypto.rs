use std::fmt;

use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use p256::elliptic_curve::sec1::ToSec1Point;
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::body::{Digest, Nonce, PairingId, PublicKey};
use crate::frame::push_lp;
use crate::wire::{InstallId, InstanceId};

/// Install-secret purpose of the Desktop pairing scalar.
pub const PAIRING_ECDH_PURPOSE: &str = "browser-pairing-ecdh";
/// Install-secret purpose of the Desktop instance id.
pub const INSTANCE_PURPOSE: &str = "browser-instance";

const PAIR_LABEL: &[u8] = b"speedwave-browser-pair-v1";
const PAIRING_KEY_INFO: &[u8] = b"speedwave-browser-pairing-key-v1";
const PAIR_CODE_LABEL: &[u8] = b"speedwave-browser-pair-code-v1";
const PAIR_DONE_LABEL: &[u8] = b"speedwave-browser-pair-done-v1";
const AUTH_LABEL: &[u8] = b"speedwave-browser-auth-v1";
const AUTH_DESKTOP_LABEL: &[u8] = b"speedwave-browser-auth-desktop-v1";
const AUTH_EXTENSION_LABEL: &[u8] = b"speedwave-browser-auth-extension-v1";
const SESSION_D2E_LABEL: &[u8] = b"speedwave-browser-session-d2e-v1";
const SESSION_E2D_LABEL: &[u8] = b"speedwave-browser-session-e2d-v1";

/// A private scalar or a public key that is not valid on P-256.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidKey;

impl fmt::Display for InvalidKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid P-256 key")
    }
}

impl std::error::Error for InvalidKey {}

/// Failure to derive the Desktop pairing key.
#[derive(Debug)]
pub enum PairingKeyError<E> {
    /// The install secret could not be derived.
    InstallSecret(E),
    /// No counter value gave a valid scalar.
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
    /// Builds the pair from a big-endian private scalar in `[1, n)`.
    pub fn from_scalar(scalar: &[u8; 32]) -> Result<Self, InvalidKey> {
        p256::SecretKey::from_slice(scalar)
            .map(|secret| Self { secret })
            .map_err(|_| InvalidKey)
    }

    /// Derives the Desktop pairing key of `pairing_id` from install secrets, retrying the counter on an out-of-range scalar.
    pub fn desktop_pairing<E>(
        pairing_id: &PairingId,
        mut install_secret: impl FnMut(&str, &[u8]) -> Result<Zeroizing<[u8; 32]>, E>,
    ) -> Result<Self, PairingKeyError<E>> {
        let mut context = pairing_id.to_text().into_bytes();
        context.push(0);
        let last = context.len() - 1;
        for counter in 0..=u8::MAX {
            context[last] = counter;
            let candidate = install_secret(PAIRING_ECDH_PURPOSE, &context)
                .map_err(PairingKeyError::InstallSecret)?;
            if let Ok(pair) = Self::from_scalar(&candidate) {
                return Ok(pair);
            }
        }
        Err(PairingKeyError::NoValidScalar)
    }

    /// The uncompressed SEC1 public key.
    pub fn public_key(&self) -> PublicKey {
        let point = self.secret.public_key().to_sec1_point(false);
        let mut out = [0u8; 65];
        out.copy_from_slice(point.as_bytes());
        PublicKey::new(out)
    }

    /// The ECDH shared x-coordinate with `peer`.
    pub fn shared_secret(&self, peer: &PublicKey) -> Result<SharedSecret, InvalidKey> {
        if peer.as_bytes()[0] != 0x04 {
            return Err(InvalidKey);
        }
        let peer = p256::PublicKey::from_sec1_bytes(peer.as_bytes()).map_err(|_| InvalidKey)?;
        let shared = p256::ecdh::diffie_hellman(self.secret.to_nonzero_scalar(), peer.as_affine());
        let mut out = Zeroizing::new([0u8; 32]);
        out.copy_from_slice(shared.raw_secret_bytes());
        Ok(SharedSecret(out))
    }
}

macro_rules! secret_bytes {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        pub struct $name(Zeroizing<[u8; 32]>);

        impl $name {
            /// Wraps raw key bytes.
            pub fn from_bytes(bytes: [u8; 32]) -> Self {
                Self(Zeroizing::new(bytes))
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
    /// MAC key of one direction of an authenticated connection.
    DirectionKey
);

impl DirectionKey {
    pub(crate) fn mac(&self, data: &[u8]) -> [u8; 32] {
        hmac(self.as_bytes(), &[data])
    }

    pub(crate) fn verifies(&self, data: &[u8], tag: &[u8; 32]) -> bool {
        constant_time_eq(&self.mac(data), tag)
    }
}

/// Both direction keys of an authenticated connection.
#[derive(Debug)]
pub struct SessionKeys {
    /// Key of frames from Desktop to the extension.
    pub desktop_to_extension: DirectionKey,
    /// Key of frames from the extension to Desktop.
    pub extension_to_desktop: DirectionKey,
}

/// Values of one pairing that the transcript hash `T_pair` binds.
#[derive(Debug, Clone, Copy)]
pub struct PairTranscript<'a> {
    /// Pairing id.
    pub pairing_id: &'a PairingId,
    /// Extension installation id.
    pub ext_install_id: &'a InstallId,
    /// Extension origin `chrome-extension://<id>/`.
    pub origin: &'a str,
    /// Nonce of `desktop.hello`.
    pub desktop_nonce: &'a Nonce,
    /// Extension public key.
    pub ext_pub: &'a PublicKey,
    /// Extension pairing nonce.
    pub ext_nonce: &'a Nonce,
    /// Desktop public key.
    pub desktop_pub: &'a PublicKey,
    /// Nonce of `pair.offer`.
    pub pair_nonce: &'a Nonce,
}

/// Instance id: the first 8 bytes of the install secret as hex.
pub fn instance_id(install_secret: &[u8; 32]) -> InstanceId {
    let text: String = install_secret[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    InstanceId::new(text).unwrap_or_else(|_| unreachable!("16 lowercase hex characters"))
}

/// `SHA-256(ext_pub || ext_nonce)`.
pub fn commitment(ext_pub: &PublicKey, ext_nonce: &Nonce) -> Digest {
    sha256(&[ext_pub.as_bytes(), ext_nonce.as_bytes()])
}

/// Whether `commitment` matches the revealed key and nonce, in constant time.
pub fn verify_commitment(
    commitment_value: &Digest,
    ext_pub: &PublicKey,
    ext_nonce: &Nonce,
) -> bool {
    constant_time_eq(
        commitment(ext_pub, ext_nonce).as_bytes(),
        commitment_value.as_bytes(),
    )
}

/// Transcript hash `T_pair`.
pub fn pair_transcript_hash(t: &PairTranscript<'_>) -> Digest {
    let mut input = PAIR_LABEL.to_vec();
    for part in [
        t.pairing_id.to_text().as_str(),
        t.ext_install_id.as_str(),
        t.origin,
        t.desktop_nonce.to_text().as_str(),
        t.ext_pub.to_text().as_str(),
        t.ext_nonce.to_text().as_str(),
        t.desktop_pub.to_text().as_str(),
        t.pair_nonce.to_text().as_str(),
    ] {
        push_lp(&mut input, part.as_bytes());
    }
    sha256(&[&input])
}

/// Pairing key `K = HKDF-SHA-256(Z, T_pair)`.
pub fn pairing_key(z: &SharedSecret, t_pair: &Digest) -> PairingKey {
    let hkdf = Hkdf::<Sha256>::new(Some(t_pair.as_bytes()), z.as_bytes());
    let mut okm = Zeroizing::new([0u8; 32]);
    hkdf.expand(PAIRING_KEY_INFO, okm.as_mut_slice())
        .unwrap_or_else(|_| unreachable!("32 bytes is a valid HKDF-SHA-256 length"));
    PairingKey(okm)
}

/// Six-digit pairing code both sides show.
pub fn pairing_code(t_pair: &Digest) -> String {
    let digest = sha256(&[PAIR_CODE_LABEL, t_pair.as_bytes()]);
    let head = digest.as_bytes();
    let value = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) % 1_000_000;
    format!("{value:06}")
}

/// Proof of `pair.done`.
pub fn pair_done_proof(k: &PairingKey, t_pair: &Digest) -> Digest {
    Digest::new(hmac(k.as_bytes(), &[PAIR_DONE_LABEL, t_pair.as_bytes()]))
}

/// Transcript hash `T_auth` over the MAC inputs of the three hello frames.
pub fn auth_transcript_hash(desktop_hello: &[u8], ext_hello: &[u8], auth_hello: &[u8]) -> Digest {
    let mut input = AUTH_LABEL.to_vec();
    for part in [desktop_hello, ext_hello, auth_hello] {
        push_lp(&mut input, part);
    }
    sha256(&[&input])
}

/// Proof of `auth.challenge`.
pub fn desktop_auth_proof(k: &PairingKey, t_auth: &Digest) -> Digest {
    Digest::new(hmac(k.as_bytes(), &[AUTH_DESKTOP_LABEL, t_auth.as_bytes()]))
}

/// Proof of `auth.response`.
pub fn extension_auth_proof(k: &PairingKey, t_auth: &Digest) -> Digest {
    Digest::new(hmac(
        k.as_bytes(),
        &[AUTH_EXTENSION_LABEL, t_auth.as_bytes()],
    ))
}

/// Both direction keys of the connection `T_auth` describes.
pub fn session_keys(k: &PairingKey, t_auth: &Digest) -> SessionKeys {
    SessionKeys {
        desktop_to_extension: DirectionKey::from_bytes(hmac(
            k.as_bytes(),
            &[SESSION_D2E_LABEL, t_auth.as_bytes()],
        )),
        extension_to_desktop: DirectionKey::from_bytes(hmac(
            k.as_bytes(),
            &[SESSION_E2D_LABEL, t_auth.as_bytes()],
        )),
    }
}

/// Compares two proofs in constant time.
pub fn proofs_match(expected: &Digest, received: &Digest) -> bool {
    constant_time_eq(expected.as_bytes(), received.as_bytes())
}

fn constant_time_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.ct_eq(b).into()
}

fn sha256(parts: &[&[u8]]) -> Digest {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&hasher.finalize());
    Digest::new(out)
}

fn hmac(key: &[u8; 32], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key)
        .unwrap_or_else(|_| unreachable!("HMAC takes a key of any length"));
    for part in parts {
        mac.update(part);
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&mac.finalize().into_bytes());
    out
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
    fn the_desktop_scalar_retries_the_counter_past_an_out_of_range_value() {
        let pairing_id = PairingId::new([9u8; 16]);
        let mut seen = Vec::new();
        let derived = EcdhKeyPair::desktop_pairing(&pairing_id, |purpose, context| {
            assert_eq!(purpose, PAIRING_ECDH_PURPOSE);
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
        let mut expected = pairing_id.to_text().into_bytes();
        expected.push(0);
        assert_eq!(seen[0], expected);
        expected.pop();
        expected.push(1);
        assert_eq!(seen[1], expected);
    }

    #[test]
    fn the_desktop_scalar_reports_a_failing_install_secret() {
        let result = EcdhKeyPair::desktop_pairing(&PairingId::new([1u8; 16]), |_, _| Err("store"));
        assert!(matches!(
            result,
            Err(PairingKeyError::InstallSecret("store"))
        ));
        let result = EcdhKeyPair::desktop_pairing(&PairingId::new([1u8; 16]), |_, _| {
            Ok::<_, std::convert::Infallible>(Zeroizing::new([0u8; 32]))
        });
        assert!(matches!(result, Err(PairingKeyError::NoValidScalar)));
    }

    #[test]
    fn commitment_matches_only_the_committed_values() {
        let ext_pub = pair(4).public_key();
        let nonce = Nonce::new([5u8; 32]);
        let c = commitment(&ext_pub, &nonce);
        assert!(verify_commitment(&c, &ext_pub, &nonce));
        assert!(!verify_commitment(&c, &pair(6).public_key(), &nonce));
        assert!(!verify_commitment(&c, &ext_pub, &Nonce::new([6u8; 32])));
    }

    #[test]
    fn the_code_is_six_digits() {
        for fill in 0..=20u8 {
            let code = pairing_code(&Digest::new([fill; 32]));
            assert_eq!(code.len(), 6);
            assert!(code.bytes().all(|b| b.is_ascii_digit()));
        }
    }

    #[test]
    fn direction_keys_differ_and_proofs_differ_by_role() {
        let k = PairingKey::from_bytes([7u8; 32]);
        let t = Digest::new([8u8; 32]);
        let keys = session_keys(&k, &t);
        assert_ne!(
            keys.desktop_to_extension.as_bytes(),
            keys.extension_to_desktop.as_bytes()
        );
        assert!(!proofs_match(
            &desktop_auth_proof(&k, &t),
            &extension_auth_proof(&k, &t)
        ));
        assert!(proofs_match(
            &desktop_auth_proof(&k, &t),
            &desktop_auth_proof(&k, &t)
        ));
    }

    #[test]
    fn instance_id_is_the_hex_of_eight_bytes() {
        let mut secret = [0u8; 32];
        secret[..8].copy_from_slice(&[0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]);
        assert_eq!(instance_id(&secret).as_str(), "0123456789abcdef");
    }

    #[test]
    fn secrets_do_not_print_their_bytes() {
        let k = PairingKey::from_bytes([0xabu8; 32]);
        assert_eq!(format!("{k:?}"), "PairingKey(..)");
        assert_eq!(format!("{:?}", pair(1)), "EcdhKeyPair { .. }");
    }
}
