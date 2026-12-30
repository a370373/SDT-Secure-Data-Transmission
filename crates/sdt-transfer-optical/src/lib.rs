mod channel;

use sdt_protocol::{Packet, ProtocolError};
use sdt_transport_optical::{SecureOpticalCodec, SecureOpticalError};

const SEQUENCE_SIZE: usize = 8;
const AAD_DOMAIN: &[u8] = b"SDT-OPTICAL-PACKET-v1";

#[derive(Debug)]
pub enum OpticalPacketError {
    InvalidFrame,
    Authentication(SecureOpticalError),
    Protocol(ProtocolError),
    SequenceMismatch { outer: u64, inner: u64 },
}

impl std::fmt::Display for OpticalPacketError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidFrame => write!(f, "invalid Optical secure packet"),
            Self::Authentication(error) => write!(f, "{error}"),
            Self::Protocol(error) => write!(f, "{error}"),
            Self::SequenceMismatch { outer, inner } => {
                write!(f, "sequence mismatch: outer={outer}, inner={inner}")
            }
        }
    }
}

impl std::error::Error for OpticalPacketError {}

/// Connects SDT protocol packets to the Optical AEAD codec.
pub struct OpticalPacketCodec {
    codec: SecureOpticalCodec,
    transfer_id: [u8; 16],
}

impl OpticalPacketCodec {
    pub fn new(key: [u8; 32], transfer_id: [u8; 16]) -> Self {
        Self {
            codec: SecureOpticalCodec::new(key),
            transfer_id,
        }
    }

    fn associated_data(&self, sequence: u64) -> Vec<u8> {
        let mut aad = Vec::with_capacity(AAD_DOMAIN.len() + 16 + SEQUENCE_SIZE);

        aad.extend_from_slice(AAD_DOMAIN);
        aad.extend_from_slice(&self.transfer_id);
        aad.extend_from_slice(&sequence.to_be_bytes());

        aad
    }

    /// Encode and encrypt a protocol packet.
    ///
    /// Output:
    /// [8-byte sequence][AEAD envelope]
    pub fn seal(&self, packet: &Packet) -> Result<Vec<u8>, OpticalPacketError> {
        let plaintext = packet.encode().map_err(OpticalPacketError::Protocol)?;

        let aad = self.associated_data(packet.sequence);

        let encrypted = self
            .codec
            .encrypt(&plaintext, &aad)
            .map_err(OpticalPacketError::Authentication)?;

        let mut frame = Vec::with_capacity(SEQUENCE_SIZE + encrypted.len());

        frame.extend_from_slice(&packet.sequence.to_be_bytes());
        frame.extend_from_slice(&encrypted);

        Ok(frame)
    }

    /// Authenticate and decode an Optical protocol packet.
    pub fn open(&self, frame: &[u8]) -> Result<Packet, OpticalPacketError> {
        if frame.len() <= SEQUENCE_SIZE {
            return Err(OpticalPacketError::InvalidFrame);
        }

        let sequence = u64::from_be_bytes(
            frame[..SEQUENCE_SIZE]
                .try_into()
                .map_err(|_| OpticalPacketError::InvalidFrame)?,
        );

        let aad = self.associated_data(sequence);

        let plaintext = self
            .codec
            .decrypt(&frame[SEQUENCE_SIZE..], &aad)
            .map_err(OpticalPacketError::Authentication)?;

        let packet = Packet::decode(&plaintext).map_err(OpticalPacketError::Protocol)?;

        if packet.sequence != sequence {
            return Err(OpticalPacketError::SequenceMismatch {
                outer: sequence,
                inner: packet.sequence,
            });
        }

        Ok(packet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_packet(sequence: u64) -> Packet {
        Packet::new(sequence, b"SDT Optical Packet Test".to_vec()).unwrap()
    }

    #[test]
    fn secure_packet_roundtrip() {
        let transfer_id = [9u8; 16];
        let key = [7u8; 32];

        let sender = OpticalPacketCodec::new(key, transfer_id);
        let receiver = OpticalPacketCodec::new(key, transfer_id);

        let original = make_packet(42);

        let frame = sender.seal(&original).unwrap();
        let decoded = receiver.open(&frame).unwrap();

        assert_eq!(decoded.sequence, original.sequence);
        assert_eq!(decoded.payload, original.payload);
    }

    #[test]
    fn rejects_modified_sequence() {
        let codec = OpticalPacketCodec::new([7u8; 32], [9u8; 16]);

        let mut frame = codec.seal(&make_packet(42)).unwrap();

        frame[7] ^= 1;

        assert!(codec.open(&frame).is_err());
    }

    #[test]
    fn rejects_different_transfer_id() {
        let sender = OpticalPacketCodec::new([7u8; 32], [1u8; 16]);

        let receiver = OpticalPacketCodec::new([7u8; 32], [2u8; 16]);

        let frame = sender.seal(&make_packet(1)).unwrap();

        assert!(receiver.open(&frame).is_err());
    }

    #[test]
    fn rejects_modified_ciphertext() {
        let codec = OpticalPacketCodec::new([7u8; 32], [9u8; 16]);

        let mut frame = codec.seal(&make_packet(1)).unwrap();

        frame[SEQUENCE_SIZE + 24] ^= 1;

        assert!(codec.open(&frame).is_err());
    }

    #[test]
    fn rejects_truncated_frame() {
        let codec = OpticalPacketCodec::new([7u8; 32], [9u8; 16]);

        assert!(codec.open(&[0u8; 8]).is_err());
    }
}

mod transfer;
pub use transfer::{
    OPTICAL_CHUNK_POLICY, OpticalTransferError, receive_file_optical,
    receive_file_optical_with_progress, send_file_optical, send_file_optical_with_progress,
};
