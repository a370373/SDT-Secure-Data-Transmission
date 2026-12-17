//! SDT Packet Protocol
//!
//! Transport-independent packet format.
//!
//! Sequence numbers use u64 to match sdt-core.

use std::fmt;

pub const MAGIC: [u8; 2] = [0x53, 0x44];

pub const HEADER_SIZE: usize = 12;
pub const CRC_SIZE: usize = 4;
pub const MAX_PAYLOAD_SIZE: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub sequence: u64,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    InvalidMagic,
    InvalidLength,
    PayloadTooLarge,
    CrcMismatch,
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMagic => write!(f, "Invalid packet magic"),
            Self::InvalidLength => write!(f, "Invalid packet length"),
            Self::PayloadTooLarge => write!(f, "Payload exceeds maximum size"),
            Self::CrcMismatch => write!(f, "CRC32 verification failed"),
        }
    }
}

impl std::error::Error for ProtocolError {}

impl Packet {
    pub fn new(sequence: u64, payload: Vec<u8>) -> Result<Self, ProtocolError> {
        if payload.len() > MAX_PAYLOAD_SIZE {
            return Err(ProtocolError::PayloadTooLarge);
        }

        Ok(Self { sequence, payload })
    }

    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        if self.payload.len() > MAX_PAYLOAD_SIZE {
            return Err(ProtocolError::PayloadTooLarge);
        }

        let mut frame = Vec::with_capacity(HEADER_SIZE + self.payload.len() + CRC_SIZE);

        frame.extend_from_slice(&MAGIC);
        frame.extend_from_slice(&self.sequence.to_be_bytes());

        let length = self.payload.len() as u16;
        frame.extend_from_slice(&length.to_be_bytes());

        frame.extend_from_slice(&self.payload);

        let checksum = crc32(&frame);
        frame.extend_from_slice(&checksum.to_be_bytes());

        Ok(frame)
    }

    pub fn decode(frame: &[u8]) -> Result<Self, ProtocolError> {
        if frame.len() < HEADER_SIZE + CRC_SIZE {
            return Err(ProtocolError::InvalidLength);
        }

        if frame[0..2] != MAGIC {
            return Err(ProtocolError::InvalidMagic);
        }

        let sequence = u64::from_be_bytes(
            frame[2..10]
                .try_into()
                .map_err(|_| ProtocolError::InvalidLength)?,
        );

        let payload_length = u16::from_be_bytes(
            frame[10..12]
                .try_into()
                .map_err(|_| ProtocolError::InvalidLength)?,
        ) as usize;

        if payload_length > MAX_PAYLOAD_SIZE {
            return Err(ProtocolError::PayloadTooLarge);
        }

        let expected_length = HEADER_SIZE + payload_length + CRC_SIZE;

        if frame.len() != expected_length {
            return Err(ProtocolError::InvalidLength);
        }

        let checksum_position = HEADER_SIZE + payload_length;

        let received_crc = u32::from_be_bytes(
            frame[checksum_position..checksum_position + CRC_SIZE]
                .try_into()
                .map_err(|_| ProtocolError::InvalidLength)?,
        );

        let calculated_crc = crc32(&frame[..checksum_position]);

        if received_crc != calculated_crc {
            return Err(ProtocolError::CrcMismatch);
        }

        let payload = frame[HEADER_SIZE..checksum_position].to_vec();

        Ok(Self { sequence, payload })
    }
}

/// CRC-32/ISO-HDLC.
///
/// This detects accidental corruption. It does not authenticate
/// packets against malicious modification.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;

    for &byte in data {
        crc ^= byte as u32;

        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }

    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_encode_decode() {
        let original = Packet::new(123, b"Hello SDT".to_vec()).unwrap();

        let encoded = original.encode().unwrap();
        let decoded = Packet::decode(&encoded).unwrap();

        assert_eq!(original, decoded);
    }

    #[test]
    fn supports_full_u64_sequence() {
        let original = Packet::new(u64::MAX, b"Maximum sequence".to_vec()).unwrap();

        let encoded = original.encode().unwrap();
        let decoded = Packet::decode(&encoded).unwrap();

        assert_eq!(original, decoded);
    }

    #[test]
    fn detects_corrupted_data() {
        let packet = Packet::new(1, b"SDT DATA".to_vec()).unwrap();

        let mut encoded = packet.encode().unwrap();

        encoded[HEADER_SIZE] ^= 0xFF;

        assert_eq!(Packet::decode(&encoded), Err(ProtocolError::CrcMismatch));
    }

    #[test]
    fn rejects_invalid_magic() {
        let packet = Packet::new(1, vec![1, 2, 3]).unwrap();
        let mut encoded = packet.encode().unwrap();

        encoded[0] = 0;

        assert_eq!(Packet::decode(&encoded), Err(ProtocolError::InvalidMagic));
    }

    #[test]
    fn supports_empty_payload() {
        let packet = Packet::new(0, vec![]).unwrap();

        let encoded = packet.encode().unwrap();
        let decoded = Packet::decode(&encoded).unwrap();

        assert_eq!(packet, decoded);
    }

    #[test]
    fn rejects_truncated_frame() {
        let packet = Packet::new(1, vec![1, 2, 3]).unwrap();
        let mut encoded = packet.encode().unwrap();

        encoded.pop();

        assert_eq!(Packet::decode(&encoded), Err(ProtocolError::InvalidLength));
    }
}

pub mod control;

pub use control::{ControlError, ControlMessage, NackReason};
