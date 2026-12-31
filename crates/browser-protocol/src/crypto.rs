use speedwave_secure_channel::{
    hkdf_sha256, hmac_sha256, hmac_sha256_secret, push_lp, sha256, Digest, DirectionKey,
    EcdhKeyPair, Nonce, PairingId, PairingKey, PairingKeyError, PublicKey, SharedSecret,
};
use zeroize::Zeroizing;

use crate::wire::{InstallId, InstanceId};

/// Install-secret purpose of the pairing scalar.
pub const PAIRING_ECDH_PURPOSE: &str = "browser-pairing-ecdh";
/// Install-secret purpose of the instance id.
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

/// Derives the Desktop pairing key pair.
pub fn desktop_pairing<E>(
    pairing_id: &PairingId,
    install_secret: impl FnMut(&str, &[u8]) -> Result<Zeroizing<[u8; 32]>, E>,
) -> Result<EcdhKeyPair, PairingKeyError<E>> {
    EcdhKeyPair::from_install_secret(
        PAIRING_ECDH_PURPOSE,
        pairing_id.to_text().as_bytes(),
        install_secret,
    )
}

/// Direction keys.
#[derive(Debug)]
pub struct SessionKeys {
    /// To the extension.
    pub desktop_to_extension: DirectionKey,
    /// To Desktop.
    pub extension_to_desktop: DirectionKey,
}

/// Inputs of `T_pair`.
#[derive(Debug, Clone, Copy)]
pub struct PairTranscript<'a> {
    /// Pairing id.
    pub pairing_id: &'a PairingId,
    /// Extension installation id.
    pub ext_install_id: &'a InstallId,
    /// Extension origin.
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

/// Instance id of an install secret.
pub fn instance_id(install_secret: &[u8; 32]) -> InstanceId {
    let text: String = install_secret[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    InstanceId::new(text).unwrap_or_else(|_| unreachable!("16 lowercase hex characters"))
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

/// Pairing key `K`.
pub fn pairing_key(z: &SharedSecret, t_pair: &Digest) -> PairingKey {
    PairingKey::from_zeroizing(hkdf_sha256(
        z.as_bytes(),
        t_pair.as_bytes(),
        PAIRING_KEY_INFO,
    ))
}

/// Pairing code.
pub fn pairing_code(t_pair: &Digest) -> String {
    let digest = sha256(&[PAIR_CODE_LABEL, t_pair.as_bytes()]);
    let head = digest.as_bytes();
    let value = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) % 1_000_000;
    format!("{value:06}")
}

/// Proof of `pair.done`.
pub fn pair_done_proof(k: &PairingKey, t_pair: &Digest) -> Digest {
    hmac_sha256(k.as_bytes(), &[PAIR_DONE_LABEL, t_pair.as_bytes()])
}

/// Transcript hash `T_auth`.
pub fn auth_transcript_hash(desktop_hello: &[u8], ext_hello: &[u8], auth_hello: &[u8]) -> Digest {
    let mut input = AUTH_LABEL.to_vec();
    for part in [desktop_hello, ext_hello, auth_hello] {
        push_lp(&mut input, part);
    }
    sha256(&[&input])
}

/// Proof of `auth.challenge`.
pub fn desktop_auth_proof(k: &PairingKey, t_auth: &Digest) -> Digest {
    hmac_sha256(k.as_bytes(), &[AUTH_DESKTOP_LABEL, t_auth.as_bytes()])
}

/// Proof of `auth.response`.
pub fn extension_auth_proof(k: &PairingKey, t_auth: &Digest) -> Digest {
    hmac_sha256(k.as_bytes(), &[AUTH_EXTENSION_LABEL, t_auth.as_bytes()])
}

/// Direction keys of `T_auth`.
pub fn session_keys(k: &PairingKey, t_auth: &Digest) -> SessionKeys {
    SessionKeys {
        desktop_to_extension: DirectionKey::from_zeroizing(hmac_sha256_secret(
            k.as_bytes(),
            &[SESSION_D2E_LABEL, t_auth.as_bytes()],
        )),
        extension_to_desktop: DirectionKey::from_zeroizing(hmac_sha256_secret(
            k.as_bytes(),
            &[SESSION_E2D_LABEL, t_auth.as_bytes()],
        )),
    }
}

#[cfg(test)]
mod tests {
    use speedwave_secure_channel::proofs_match;

    use super::*;

    fn scalar(fill: u8) -> [u8; 32] {
        [fill; 32]
    }

    fn pair(fill: u8) -> EcdhKeyPair {
        EcdhKeyPair::from_scalar(&scalar(fill)).unwrap_or_else(|_| panic!("valid scalar"))
    }

    #[test]
    fn the_desktop_scalar_retries_the_counter_past_an_out_of_range_value() {
        let pairing_id = PairingId::new([9u8; 16]);
        let mut seen = Vec::new();
        let derived = desktop_pairing(&pairing_id, |purpose, context| {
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
    fn the_desktop_pair_is_the_install_secret_pair_of_the_pairing_id_text() {
        let pairing_id = PairingId::new([9u8; 16]);
        let secret = |_: &str, context: &[u8]| {
            Ok::<_, std::convert::Infallible>(Zeroizing::new([context[0]; 32]))
        };
        let from_browser =
            desktop_pairing(&pairing_id, secret).unwrap_or_else(|_| panic!("derives"));
        let from_shared = EcdhKeyPair::from_install_secret(
            "browser-pairing-ecdh",
            pairing_id.to_text().as_bytes(),
            secret,
        )
        .unwrap_or_else(|_| panic!("derives"));
        assert_eq!(from_browser.public_key(), from_shared.public_key());
    }

    #[test]
    fn the_desktop_scalar_reports_a_failing_install_secret() {
        let result = desktop_pairing(&PairingId::new([1u8; 16]), |_, _| Err("store"));
        assert!(matches!(
            result,
            Err(PairingKeyError::InstallSecret("store"))
        ));
        let result = desktop_pairing(&PairingId::new([1u8; 16]), |_, _| {
            Ok::<_, std::convert::Infallible>(Zeroizing::new([0u8; 32]))
        });
        assert!(matches!(result, Err(PairingKeyError::NoValidScalar)));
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
