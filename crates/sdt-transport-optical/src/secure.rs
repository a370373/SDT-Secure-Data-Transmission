use std::fmt;

use sdt_crypto::{CryptoError, NONCE_SIZE, TAG_SIZE, decrypt, encrypt, generate_nonce};

use crate::MAX_OPTICAL_PAYLOAD_SIZE;

pub const SECURE_ENVELOPE_OVERHEAD: usize = NONCE_SIZE + TAG_SIZE;
pub const MAX_SECURE_PLAINTEXT_SIZE: usize = MAX_OPTICAL_PAYLOAD_SIZE - SECURE_ENVELOPE_OVERHEAD;

#[derive(Debug)]
pub enum SecureOpticalError {
    Crypto(CryptoError),
    InvalidPayloadLength(usize),
    MalformedEnvelope,
}

impl fmt::Display for SecureOpticalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Crypto(error) => write!(f, "Optical AEAD error: {error}"),
            Self::InvalidPayloadLength(length) => {
                write!(f, "Optical secure payload too large: {length}")
            }
            Self::MalformedEnvelope => {
                write!(f, "Malformed Optical secure envelope")
            }
        }
    }
}

impl std::error::Error for SecureOpticalError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Crypto(error) => Some(error),
            _ => None,
        }
    }
}

impl From<CryptoError> for SecureOpticalError {
    fn from(error: CryptoError) -> Self {
        Self::Crypto(error)
    }
}

/// AEAD codec for the Optical Data Plane.
///
/// The caller supplies a transfer-specific directional key
/// derived by sdt-crypto.
pub struct SecureOpticalCodec {
    key: [u8; 32],
}

impl SecureOpticalCodec {
    pub fn new(key: [u8; 32]) -> Self {
        Self { key }
    }

    /// Encrypt plaintext and return:
    /// [24-byte nonce][ciphertext][16-byte authentication tag].
    pub fn encrypt(
        &self,
        plaintext: &[u8],
        associated_data: &[u8],
    ) -> Result<Vec<u8>, SecureOpticalError> {
        if plaintext.len() > MAX_SECURE_PLAINTEXT_SIZE {
            return Err(SecureOpticalError::InvalidPayloadLength(plaintext.len()));
        }

        let nonce = generate_nonce()?;

        let ciphertext = encrypt(&self.key, &nonce, plaintext, associated_data)?;

        let mut envelope = Vec::with_capacity(NONCE_SIZE + ciphertext.len());

        envelope.extend_from_slice(&nonce);
        envelope.extend_from_slice(&ciphertext);

        Ok(envelope)
    }

    /// Authenticate and decrypt a secure Optical envelope.
    pub fn decrypt(
        &self,
        envelope: &[u8],
        associated_data: &[u8],
    ) -> Result<Vec<u8>, SecureOpticalError> {
        if envelope.len() < SECURE_ENVELOPE_OVERHEAD {
            return Err(SecureOpticalError::MalformedEnvelope);
        }

        let (nonce, ciphertext) = envelope.split_at(NONCE_SIZE);

        decrypt(&self.key, nonce, ciphertext, associated_data).map_err(SecureOpticalError::Crypto)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secure_envelope_roundtrip() {
        let codec = SecureOpticalCodec::new([7u8; 32]);
        let plaintext = b"SDT Optical Secure Data";
        let aad = b"transfer-001:sequence-0001";

        let envelope = codec.encrypt(plaintext, aad).unwrap();
        let decrypted = codec.decrypt(&envelope, aad).unwrap();

        assert_eq!(decrypted, plaintext);
        assert_eq!(envelope.len(), NONCE_SIZE + plaintext.len() + TAG_SIZE);
    }

    #[test]
    fn each_encryption_uses_a_new_nonce() {
        let codec = SecureOpticalCodec::new([7u8; 32]);

        let first = codec.encrypt(b"same data", b"metadata").unwrap();
        let second = codec.encrypt(b"same data", b"metadata").unwrap();

        assert_ne!(&first[..NONCE_SIZE], &second[..NONCE_SIZE]);
        assert_ne!(first, second);
    }

    #[test]
    fn rejects_modified_ciphertext() {
        let codec = SecureOpticalCodec::new([7u8; 32]);

        let mut envelope = codec.encrypt(b"original", b"metadata").unwrap();
        envelope[NONCE_SIZE] ^= 1;

        assert!(matches!(
            codec.decrypt(&envelope, b"metadata"),
            Err(SecureOpticalError::Crypto(
                CryptoError::AuthenticationFailed
            ))
        ));
    }

    #[test]
    fn rejects_modified_associated_data() {
        let codec = SecureOpticalCodec::new([7u8; 32]);

        let envelope = codec.encrypt(b"payload", b"sequence-1").unwrap();

        assert!(matches!(
            codec.decrypt(&envelope, b"sequence-2"),
            Err(SecureOpticalError::Crypto(
                CryptoError::AuthenticationFailed
            ))
        ));
    }

    #[test]
    fn rejects_wrong_key() {
        let sender = SecureOpticalCodec::new([1u8; 32]);
        let receiver = SecureOpticalCodec::new([2u8; 32]);

        let envelope = sender.encrypt(b"payload", b"metadata").unwrap();

        assert!(receiver.decrypt(&envelope, b"metadata").is_err());
    }

    #[test]
    fn rejects_truncated_envelope() {
        let codec = SecureOpticalCodec::new([7u8; 32]);

        assert!(matches!(
            codec.decrypt(&[0u8; 20], b"metadata"),
            Err(SecureOpticalError::MalformedEnvelope)
        ));
    }
}
