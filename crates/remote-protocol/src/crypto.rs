use speedwave_secure_channel::{
    hkdf_sha256, hmac_sha256, proofs_match, push_lp, sha256, AeadKey, Digest, EcdhKeyPair,
    PairSecret, PairingId, PairingKey, PairingKeyError, PublicKey, SharedSecret,
};
use zeroize::Zeroizing;

use crate::codes::DeviceKind;
use crate::consts::PAIRING_ECDH_PURPOSE;
use crate::wire::{DeviceName, InstallId};

const PAIR_LABEL: &[u8] = b"speedwave-remote-pair-v1";
const PAIRING_KEY_INFO: &[u8] = b"speedwave-remote-pairing-key-v1";
const PAIR_SECRET_LABEL: &[u8] = b"speedwave-remote-pair-secret-v1";
const PAIR_DONE_LABEL: &[u8] = b"speedwave-remote-pair-done-v1";
const AUTH_LABEL: &[u8] = b"speedwave-remote-auth-v1";
const AUTH_DEVICE_LABEL: &[u8] = b"speedwave-remote-auth-device-v1";
const AUTH_SERVER_LABEL: &[u8] = b"speedwave-remote-auth-server-v1";
const SESSION_S2C_INFO: &[u8] = b"speedwave-remote-session-s2c-v1";
const SESSION_C2S_INFO: &[u8] = b"speedwave-remote-session-c2s-v1";

/// Derives the Desktop key pair of one pairing.
pub fn desktop_pairing_key_pair<E>(
    pairing_id: &PairingId,
    install_secret: impl FnMut(&str, &[u8]) -> Result<Zeroizing<[u8; 32]>, E>,
) -> Result<EcdhKeyPair, PairingKeyError<E>> {
    EcdhKeyPair::from_install_secret(
        PAIRING_ECDH_PURPOSE,
        pairing_id.to_text().as_bytes(),
        install_secret,
    )
}

/// Keys of the two directions of one connection.
#[derive(Debug)]
pub struct SessionKeys {
    /// Key of frames to the client.
    pub server_to_client: AeadKey,
    /// Key of frames to the server.
    pub client_to_server: AeadKey,
}

/// Inputs of `T_pair`.
#[derive(Debug, Clone, Copy)]
pub struct PairTranscript<'a> {
    /// Pairing id.
    pub pairing_id: &'a PairingId,
    /// Install id of the device.
    pub install_id: &'a InstallId,
    /// Name of the device.
    pub device_name: &'a DeviceName,
    /// Kind of the device.
    pub device_kind: DeviceKind,
    /// Desktop public key.
    pub desktop_pub: &'a PublicKey,
    /// Device public key.
    pub device_pub: &'a PublicKey,
    /// Exact bytes of `client.hello`.
    pub client_hello_raw: &'a [u8],
    /// Exact bytes of `server.hello`.
    pub server_hello_raw: &'a [u8],
}

/// Transcript hash `T_pair`.
pub fn pair_transcript_hash(t: &PairTranscript<'_>) -> Digest {
    let mut input = PAIR_LABEL.to_vec();
    for part in [
        t.pairing_id.to_text().as_bytes(),
        t.install_id.as_str().as_bytes(),
        t.device_name.as_str().as_bytes(),
        t.device_kind.as_str().as_bytes(),
        t.desktop_pub.to_text().as_bytes(),
        t.device_pub.to_text().as_bytes(),
        t.client_hello_raw,
        t.server_hello_raw,
    ] {
        push_lp(&mut input, part);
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

/// Proof that the device knows the QR secret.
pub fn pair_secret_proof(pair_secret: &PairSecret, t_pair: &Digest) -> Digest {
    hmac_sha256(
        pair_secret.as_bytes(),
        &[PAIR_SECRET_LABEL, t_pair.as_bytes()],
    )
}

/// Proof of `pair.done`.
pub fn pair_done_proof(k: &PairingKey, t_pair: &Digest) -> Digest {
    hmac_sha256(k.as_bytes(), &[PAIR_DONE_LABEL, t_pair.as_bytes()])
}

/// Transcript hash `T_auth`.
pub fn auth_transcript_hash(client_hello_raw: &[u8], server_hello_raw: &[u8]) -> Digest {
    let mut input = AUTH_LABEL.to_vec();
    for part in [client_hello_raw, server_hello_raw] {
        push_lp(&mut input, part);
    }
    sha256(&[&input])
}

/// Proof of `auth.confirm`.
pub fn server_auth_proof(k: &PairingKey, t_auth: &Digest) -> Digest {
    hmac_sha256(k.as_bytes(), &[AUTH_SERVER_LABEL, t_auth.as_bytes()])
}

/// Proof of `auth.proof`.
pub fn device_auth_proof(k: &PairingKey, t_auth: &Digest) -> Digest {
    hmac_sha256(k.as_bytes(), &[AUTH_DEVICE_LABEL, t_auth.as_bytes()])
}

/// Index of the candidate whose `auth.proof` equals `proof`.
pub fn match_device_proof(
    candidates: &[PairingKey],
    t_auth: &Digest,
    proof: &Digest,
) -> Option<usize> {
    candidates
        .iter()
        .enumerate()
        .fold(None, |found, (index, candidate)| {
            let hit = proofs_match(&device_auth_proof(candidate, t_auth), proof);
            found.or(hit.then_some(index))
        })
}

/// Keys of one connection from `K`, the ephemeral secret and `T_auth`.
///
/// The ephemeral secret is moved in, so a second derivation needs a second handshake.
///
/// ```compile_fail,E0382
/// use speedwave_remote_protocol::{session_keys, Digest, PairingKey, SharedSecret};
///
/// let k = PairingKey::from_bytes([1u8; 32]);
/// let z_e = SharedSecret::from_bytes([2u8; 32]);
/// let t_auth = Digest::new([3u8; 32]);
/// let _first = session_keys(&k, z_e, &t_auth);
/// let _second = session_keys(&k, z_e, &t_auth);
/// ```
pub fn session_keys(k: &PairingKey, z_e: SharedSecret, t_auth: &Digest) -> SessionKeys {
    let mut ikm = Zeroizing::new([0u8; 64]);
    ikm[..32].copy_from_slice(k.as_bytes());
    ikm[32..].copy_from_slice(z_e.as_bytes());
    SessionKeys {
        server_to_client: AeadKey::from_zeroizing(hkdf_sha256(
            ikm.as_slice(),
            t_auth.as_bytes(),
            SESSION_S2C_INFO,
        )),
        client_to_server: AeadKey::from_zeroizing(hkdf_sha256(
            ikm.as_slice(),
            t_auth.as_bytes(),
            SESSION_C2S_INFO,
        )),
    }
}

#[cfg(test)]
mod tests {
    use speedwave_secure_channel::EphemeralKeyPair;

    use super::*;

    fn scalar(fill: u8) -> [u8; 32] {
        [fill; 32]
    }

    fn pair(fill: u8) -> EcdhKeyPair {
        EcdhKeyPair::from_scalar(&scalar(fill)).unwrap_or_else(|_| panic!("valid scalar"))
    }

    fn z_e(client: u8, server: u8) -> SharedSecret {
        let server_pair =
            EphemeralKeyPair::from_scalar(&scalar(server)).unwrap_or_else(|_| panic!("scalar"));
        EphemeralKeyPair::from_scalar(&scalar(client))
            .unwrap_or_else(|_| panic!("scalar"))
            .agree(&server_pair.public_key())
            .unwrap_or_else(|_| panic!("ecdh"))
    }

    #[test]
    fn the_desktop_pair_is_the_install_secret_pair_of_the_pairing_id_text() {
        let pairing_id = PairingId::new([9u8; 16]);
        let secret = |purpose: &str, context: &[u8]| {
            assert_eq!(purpose, "remote-pairing-ecdh");
            Ok::<_, std::convert::Infallible>(Zeroizing::new([context[context.len() - 1] + 3; 32]))
        };
        let derived =
            desktop_pairing_key_pair(&pairing_id, secret).unwrap_or_else(|_| panic!("derives"));
        assert_eq!(derived.public_key(), pair(3).public_key());
    }

    #[test]
    fn the_desktop_pair_reports_a_failing_install_secret() {
        let result = desktop_pairing_key_pair(&PairingId::new([1u8; 16]), |_, _| Err("store"));
        assert!(matches!(
            result,
            Err(PairingKeyError::InstallSecret("store"))
        ));
    }

    #[test]
    fn direction_keys_and_proofs_differ_by_role() {
        let k = PairingKey::from_bytes([7u8; 32]);
        let t = Digest::new([8u8; 32]);
        let keys = session_keys(&k, z_e(1, 2), &t);
        assert_ne!(
            keys.server_to_client.as_bytes(),
            keys.client_to_server.as_bytes()
        );
        assert!(!proofs_match(
            &server_auth_proof(&k, &t),
            &device_auth_proof(&k, &t)
        ));
        assert!(proofs_match(
            &device_auth_proof(&k, &t),
            &device_auth_proof(&k, &t)
        ));
    }

    #[test]
    fn session_keys_depend_on_the_ephemeral_secret_and_the_transcript() {
        let k = PairingKey::from_bytes([7u8; 32]);
        let t = Digest::new([8u8; 32]);
        let base = session_keys(&k, z_e(1, 2), &t);
        let other_ephemeral = session_keys(&k, z_e(3, 2), &t);
        let other_transcript = session_keys(&k, z_e(1, 2), &Digest::new([9u8; 32]));
        assert_ne!(
            base.server_to_client.as_bytes(),
            other_ephemeral.server_to_client.as_bytes()
        );
        assert_ne!(
            base.client_to_server.as_bytes(),
            other_transcript.client_to_server.as_bytes()
        );
    }

    #[test]
    fn the_matching_candidate_is_found_among_many() {
        let t = Digest::new([5u8; 32]);
        let candidates: Vec<PairingKey> = (1..=10u8)
            .map(|fill| PairingKey::from_bytes([fill; 32]))
            .collect();
        for (index, candidate) in candidates.iter().enumerate() {
            let proof = device_auth_proof(candidate, &t);
            assert_eq!(match_device_proof(&candidates, &t, &proof), Some(index));
        }
        let stranger = device_auth_proof(&PairingKey::from_bytes([99u8; 32]), &t);
        assert_eq!(match_device_proof(&candidates, &t, &stranger), None);
        assert_eq!(match_device_proof(&[], &t, &stranger), None);
    }

    #[test]
    fn a_proof_of_the_server_role_does_not_match_a_device_proof() {
        let t = Digest::new([5u8; 32]);
        let candidates = [PairingKey::from_bytes([1u8; 32])];
        let proof = server_auth_proof(&candidates[0], &t);
        assert_eq!(match_device_proof(&candidates, &t, &proof), None);
    }

    #[test]
    fn t_auth_depends_on_the_bytes_and_the_order_of_both_hellos() {
        let base = auth_transcript_hash(b"client", b"server");
        assert_ne!(base, auth_transcript_hash(b"clienT", b"server"));
        assert_ne!(base, auth_transcript_hash(b"client", b"servec"));
        assert_ne!(base, auth_transcript_hash(b"server", b"client"));
        assert_ne!(base, auth_transcript_hash(b"clients", b"erver"));
    }
}
