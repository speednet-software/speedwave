use std::fmt;

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{AeadCore, Aes256Gcm, KeyInit, Nonce};

use crate::crypto::AeadKey;

const NONCE_PREFIX_BYTES: usize = 4;

/// Encryption failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SealError;

impl fmt::Display for SealError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("encryption failed")
    }
}

impl std::error::Error for SealError {}

/// Decryption failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenError;

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("decryption failed")
    }
}

impl std::error::Error for OpenError {}

/// Encrypts with AES-256-GCM; the output is the ciphertext and the 128-bit tag.
pub fn seal(key: &AeadKey, seq: u64, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
    let cipher = Aes256Gcm::new_from_slice(key.as_bytes()).map_err(|_| SealError)?;
    cipher
        .encrypt(
            &nonce_for(seq),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| SealError)
}

/// Decrypts and verifies the tag.
pub fn open(key: &AeadKey, seq: u64, aad: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, OpenError> {
    let cipher = Aes256Gcm::new_from_slice(key.as_bytes()).map_err(|_| OpenError)?;
    cipher
        .decrypt(
            &nonce_for(seq),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| OpenError)
}

fn nonce_for(seq: u64) -> Nonce<<Aes256Gcm as AeadCore>::NonceSize> {
    let mut nonce = [0u8; 12];
    nonce[NONCE_PREFIX_BYTES..].copy_from_slice(&seq.to_be_bytes());
    Nonce::from(nonce)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AAD: &[u8] = b"frame-aad";
    const TEXT: &[u8] = br#"{"type":"projects.list","id":"c3","re":null,"body":{}}"#;

    fn key(fill: u8) -> AeadKey {
        AeadKey::from_bytes([fill; 32])
    }

    #[test]
    fn a_sealed_text_opens_to_the_same_text() {
        let sealed = seal(&key(1), 0, AAD, TEXT).unwrap_or_else(|_| panic!("seal"));
        assert_eq!(sealed.len(), TEXT.len() + 16);
        assert_eq!(
            open(&key(1), 0, AAD, &sealed).unwrap_or_else(|_| panic!("open")),
            TEXT
        );
    }

    #[test]
    fn empty_and_large_texts_round_trip() {
        for text in [Vec::new(), vec![0xa5u8; 1 << 20]] {
            let sealed = seal(&key(1), 7, AAD, &text).unwrap_or_else(|_| panic!("seal"));
            assert_eq!(
                open(&key(1), 7, AAD, &sealed).unwrap_or_else(|_| panic!("open")),
                text
            );
        }
        let max = u64::MAX;
        let sealed = seal(&key(1), max, AAD, TEXT).unwrap_or_else(|_| panic!("seal"));
        assert!(open(&key(1), max, AAD, &sealed).is_ok());
    }

    #[test]
    fn a_different_seq_gives_a_different_ciphertext() {
        let first = seal(&key(1), 0, AAD, TEXT).unwrap_or_else(|_| panic!("seal"));
        let second = seal(&key(1), 1, AAD, TEXT).unwrap_or_else(|_| panic!("seal"));
        assert_ne!(first, second);
        assert_eq!(
            first,
            seal(&key(1), 0, AAD, TEXT).unwrap_or_else(|_| panic!("seal"))
        );
    }

    #[test]
    fn open_fails_for_another_seq_key_or_aad() {
        let sealed = seal(&key(1), 0, AAD, TEXT).unwrap_or_else(|_| panic!("seal"));
        assert_eq!(open(&key(1), 1, AAD, &sealed), Err(OpenError));
        assert_eq!(open(&key(2), 0, AAD, &sealed), Err(OpenError));
        assert_eq!(open(&key(1), 0, b"other", &sealed), Err(OpenError));
    }

    #[test]
    fn open_fails_for_a_changed_byte_in_the_text_or_the_tag() {
        let sealed = seal(&key(1), 0, AAD, TEXT).unwrap_or_else(|_| panic!("seal"));
        for index in [0, TEXT.len() - 1, TEXT.len(), sealed.len() - 1] {
            let mut tampered = sealed.clone();
            tampered[index] ^= 1;
            assert_eq!(open(&key(1), 0, AAD, &tampered), Err(OpenError), "{index}");
        }
    }

    #[test]
    fn open_fails_for_a_truncated_or_empty_ciphertext() {
        let sealed = seal(&key(1), 0, AAD, TEXT).unwrap_or_else(|_| panic!("seal"));
        assert_eq!(open(&key(1), 0, AAD, &sealed[..15]), Err(OpenError));
        assert_eq!(open(&key(1), 0, AAD, &sealed[1..]), Err(OpenError));
        assert_eq!(open(&key(1), 0, AAD, &[]), Err(OpenError));
    }

    #[test]
    fn the_nonce_is_four_zero_bytes_and_the_big_endian_seq() {
        let nonce = nonce_for(0x0102_0304_0506_0708);
        assert_eq!(
            nonce.as_slice(),
            [0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8].as_slice()
        );
        assert_eq!(nonce_for(0).as_slice(), [0u8; 12].as_slice());
    }

    #[test]
    fn the_ciphertext_matches_a_known_answer() {
        let sealed = seal(&key(0), 0, b"", b"").unwrap_or_else(|_| panic!("seal"));
        let expected = [
            0x53, 0x0f, 0x8a, 0xfb, 0xc7, 0x45, 0x36, 0xb9, 0xa9, 0x63, 0xb4, 0xf1, 0xc4, 0xcb,
            0x73, 0x8b,
        ];
        assert_eq!(sealed, expected);
    }

    #[test]
    fn errors_describe_the_failed_step() {
        assert_eq!(SealError.to_string(), "encryption failed");
        assert_eq!(OpenError.to_string(), "decryption failed");
    }
}
