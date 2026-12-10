//! Leaf cryptography crate: AES-SIV sealing and HKDF token and install-secret derivation, no I/O.

mod error;
mod hex;
mod key;
mod siv;
mod token;

pub use error::CryptoError;
pub use hex::{decode as hex_decode, encode as hex_encode};
pub use key::Key;
pub use siv::{open_deterministic, open_with_nonce, seal_deterministic, seal_with_nonce};
pub use token::{derive_install_secret, derive_token};
