//! SDT Cryptographic Layer
//!
//! Provides authenticated encryption using XChaCha20-Poly1305.

use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};

use std::fmt;

pub const KEY_SIZE: usize = 32;
pub const NONCE_SIZE: usize = 24;
pub const TAG_SIZE: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CryptoError {
    RandomGenerationFailed,
    InvalidKeyLength,
    InvalidNonceLength,
    AuthenticationFailed,
}

impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RandomGenerationFailed => write!(f, "Secure random generation failed"),
            Self::InvalidKeyLength => write!(f, "Invalid encryption key length"),
            Self::InvalidNonceLength => write!(f, "Invalid nonce length"),
            Self::AuthenticationFailed => write!(f, "AEAD authentication failed"),
        }
    }
}

impl std::error::Error for CryptoError {}

/// Generate a cryptographically secure 256-bit key.
pub fn generate_key() -> Result<[u8; KEY_SIZE], CryptoError> {
    let mut key = [0u8; KEY_SIZE];

    getrandom::fill(&mut key).map_err(|_| CryptoError::RandomGenerationFailed)?;

    Ok(key)
}

/// Generate a cryptographically secure 192-bit nonce.
pub fn generate_nonce() -> Result<[u8; NONCE_SIZE], CryptoError> {
    let mut nonce = [0u8; NONCE_SIZE];

    getrandom::fill(&mut nonce).map_err(|_| CryptoError::RandomGenerationFailed)?;

    Ok(nonce)
}

/// Encrypt plaintext and authenticate associated data.
///
/// A fresh nonce must be used for every encryption under the same key.
pub fn encrypt(
    key: &[u8],
    nonce: &[u8],
    plaintext: &[u8],
    associated_data: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    if key.len() != KEY_SIZE {
        return Err(CryptoError::InvalidKeyLength);
    }

    if nonce.len() != NONCE_SIZE {
        return Err(CryptoError::InvalidNonceLength);
    }

    let cipher =
        XChaCha20Poly1305::new_from_slice(key).map_err(|_| CryptoError::InvalidKeyLength)?;

    let nonce = XNonce::try_from(nonce).map_err(|_| CryptoError::InvalidNonceLength)?;

    cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext,
                aad: associated_data,
            },
        )
        .map_err(|_| CryptoError::AuthenticationFailed)
}

/// Authenticate and decrypt ciphertext.
pub fn decrypt(
    key: &[u8],
    nonce: &[u8],
    ciphertext: &[u8],
    associated_data: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    if key.len() != KEY_SIZE {
        return Err(CryptoError::InvalidKeyLength);
    }

    if nonce.len() != NONCE_SIZE {
        return Err(CryptoError::InvalidNonceLength);
    }

    let cipher =
        XChaCha20Poly1305::new_from_slice(key).map_err(|_| CryptoError::InvalidKeyLength)?;

    let nonce = XNonce::try_from(nonce).map_err(|_| CryptoError::InvalidNonceLength)?;

    cipher
        .decrypt(
            &nonce,
            Payload {
                msg: ciphertext,
                aad: associated_data,
            },
        )
        .map_err(|_| CryptoError::AuthenticationFailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encryption_decryption_roundtrip() {
        let key = generate_key().unwrap();
        let nonce = generate_nonce().unwrap();

        let plaintext = b"SDT Secure Data Transmission";
        let aad = b"session-001:sequence-0001";

        let encrypted = encrypt(&key, &nonce, plaintext, aad).unwrap();

        let decrypted = decrypt(&key, &nonce, &encrypted, aad).unwrap();

        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn detects_ciphertext_modification() {
        let key = generate_key().unwrap();
        let nonce = generate_nonce().unwrap();

        let mut encrypted = encrypt(&key, &nonce, b"Original data", b"metadata").unwrap();

        encrypted[0] ^= 0x01;

        assert_eq!(
            decrypt(&key, &nonce, &encrypted, b"metadata"),
            Err(CryptoError::AuthenticationFailed)
        );
    }

    #[test]
    fn detects_aad_modification() {
        let key = generate_key().unwrap();
        let nonce = generate_nonce().unwrap();

        let encrypted = encrypt(&key, &nonce, b"SDT data", b"sequence-1").unwrap();

        assert_eq!(
            decrypt(&key, &nonce, &encrypted, b"sequence-2"),
            Err(CryptoError::AuthenticationFailed)
        );
    }

    #[test]
    fn generates_unique_nonces() {
        let first = generate_nonce().unwrap();
        let second = generate_nonce().unwrap();

        assert_ne!(first, second);
    }
}

// Optical Data Plane key derivation.
//
// The PSK is the secret input. Session ID and transfer ID bind
// the derived key to one authenticated session and one transfer.
pub fn derive_optical_key(
    psk: &[u8; KEY_SIZE],
    session_id: &[u8; 16],
    transfer_id: &[u8; 16],
) -> Result<[u8; KEY_SIZE], CryptoError> {
    use hkdf::Hkdf;
    use sha2::Sha256;

    let hk = Hkdf::<Sha256>::new(Some(session_id), psk);

    let mut info = Vec::with_capacity(64);
    info.extend_from_slice(b"SDT-OPTICAL-DATA-v1");
    info.extend_from_slice(transfer_id);

    let mut key = [0u8; KEY_SIZE];

    hk.expand(&info, &mut key)
        .map_err(|_| CryptoError::InvalidKeyLength)?;

    Ok(key)
}

/// Direction of Optical Data Plane transmission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpticalDirection {
    InitiatorToResponder,
    ResponderToInitiator,
}

/// Derive a transfer-specific, direction-specific Optical AEAD key.
///
/// PSK is secret. Session ID and transfer ID provide public context.
pub fn derive_optical_direction_key(
    psk: &[u8; KEY_SIZE],
    session_id: &[u8; 16],
    transfer_id: &[u8; 16],
    direction: OpticalDirection,
) -> Result<[u8; KEY_SIZE], CryptoError> {
    use hkdf::Hkdf;
    use sha2::Sha256;

    let hk = Hkdf::<Sha256>::new(Some(session_id), psk);

    let direction_label: &[u8] = match direction {
        OpticalDirection::InitiatorToResponder => b"initiator-to-responder",
        OpticalDirection::ResponderToInitiator => b"responder-to-initiator",
    };

    let mut info = Vec::new();
    info.extend_from_slice(b"SDT-OPTICAL-DATA-v1");
    info.extend_from_slice(transfer_id);
    info.extend_from_slice(direction_label);

    let mut key = [0u8; KEY_SIZE];

    hk.expand(&info, &mut key)
        .map_err(|_| CryptoError::InvalidKeyLength)?;

    Ok(key)
}

#[cfg(test)]
mod optical_kdf_tests {
    use super::*;

    #[test]
    fn derives_same_key_for_same_context() {
        let psk = [7u8; KEY_SIZE];
        let session = [1u8; 16];
        let transfer = [2u8; 16];

        let a = derive_optical_direction_key(
            &psk,
            &session,
            &transfer,
            OpticalDirection::InitiatorToResponder,
        )
        .unwrap();

        let b = derive_optical_direction_key(
            &psk,
            &session,
            &transfer,
            OpticalDirection::InitiatorToResponder,
        )
        .unwrap();

        assert_eq!(a, b);
    }

    #[test]
    fn separates_transfer_keys() {
        let psk = [7u8; KEY_SIZE];
        let session = [1u8; 16];

        let a = derive_optical_direction_key(
            &psk,
            &session,
            &[2u8; 16],
            OpticalDirection::InitiatorToResponder,
        )
        .unwrap();

        let b = derive_optical_direction_key(
            &psk,
            &session,
            &[3u8; 16],
            OpticalDirection::InitiatorToResponder,
        )
        .unwrap();

        assert_ne!(a, b);
    }

    #[test]
    fn separates_direction_keys() {
        let psk = [7u8; KEY_SIZE];
        let session = [1u8; 16];
        let transfer = [2u8; 16];

        let a = derive_optical_direction_key(
            &psk,
            &session,
            &transfer,
            OpticalDirection::InitiatorToResponder,
        )
        .unwrap();

        let b = derive_optical_direction_key(
            &psk,
            &session,
            &transfer,
            OpticalDirection::ResponderToInitiator,
        )
        .unwrap();

        assert_ne!(a, b);
    }

    #[test]
    fn separates_session_keys() {
        let psk = [7u8; KEY_SIZE];
        let transfer = [2u8; 16];

        let a = derive_optical_direction_key(
            &psk,
            &[1u8; 16],
            &transfer,
            OpticalDirection::InitiatorToResponder,
        )
        .unwrap();

        let b = derive_optical_direction_key(
            &psk,
            &[4u8; 16],
            &transfer,
            OpticalDirection::InitiatorToResponder,
        )
        .unwrap();

        assert_ne!(a, b);
    }
}
