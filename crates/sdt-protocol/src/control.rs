const VERSION: u8 = 1;

const TYPE_SESSION_READY: u8 = 1;
const TYPE_TRANSFER_START: u8 = 2;
const TYPE_TRANSFER_ACCEPTED: u8 = 3;
const TYPE_ACK: u8 = 4;
const TYPE_NACK: u8 = 5;
const TYPE_TRANSFER_COMPLETE: u8 = 6;
const TYPE_TRANSFER_ABORT: u8 = 7;

const SESSION_ID_SIZE: usize = 16;
const TRANSFER_ID_SIZE: usize = 16;
const SHA256_SIZE: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum NackReason {
    MissingChunk = 1,
    InvalidChunk = 2,
    HashMismatch = 3,
}

impl TryFrom<u8> for NackReason {
    type Error = ControlError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::MissingChunk),
            2 => Ok(Self::InvalidChunk),
            3 => Ok(Self::HashMismatch),
            _ => Err(ControlError::InvalidValue),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlMessage {
    SessionReady {
        session_id: [u8; SESSION_ID_SIZE],
    },

    TransferStart {
        transfer_id: [u8; TRANSFER_ID_SIZE],
        file_size: u64,
        chunk_size: u32,
        total_chunks: u64,
        sha256: [u8; SHA256_SIZE],
    },

    TransferAccepted {
        transfer_id: [u8; TRANSFER_ID_SIZE],
    },

    Ack {
        transfer_id: [u8; TRANSFER_ID_SIZE],
        sequence: u64,
    },

    Nack {
        transfer_id: [u8; TRANSFER_ID_SIZE],
        sequence: u64,
        reason: NackReason,
    },

    TransferComplete {
        transfer_id: [u8; TRANSFER_ID_SIZE],
        sha256: [u8; SHA256_SIZE],
    },

    TransferAbort {
        transfer_id: [u8; TRANSFER_ID_SIZE],
        reason: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlError {
    TooShort,
    UnsupportedVersion,
    UnknownMessageType,
    InvalidLength,
    InvalidValue,
}

impl ControlMessage {
    pub fn encode(&self) -> Vec<u8> {
        let mut output = Vec::new();

        output.push(VERSION);

        match self {
            Self::SessionReady { session_id } => {
                output.push(TYPE_SESSION_READY);
                output.extend_from_slice(session_id);
            }

            Self::TransferStart {
                transfer_id,
                file_size,
                chunk_size,
                total_chunks,
                sha256,
            } => {
                output.push(TYPE_TRANSFER_START);
                output.extend_from_slice(transfer_id);
                output.extend_from_slice(&file_size.to_be_bytes());
                output.extend_from_slice(&chunk_size.to_be_bytes());
                output.extend_from_slice(&total_chunks.to_be_bytes());
                output.extend_from_slice(sha256);
            }

            Self::TransferAccepted { transfer_id } => {
                output.push(TYPE_TRANSFER_ACCEPTED);
                output.extend_from_slice(transfer_id);
            }

            Self::Ack {
                transfer_id,
                sequence,
            } => {
                output.push(TYPE_ACK);
                output.extend_from_slice(transfer_id);
                output.extend_from_slice(&sequence.to_be_bytes());
            }

            Self::Nack {
                transfer_id,
                sequence,
                reason,
            } => {
                output.push(TYPE_NACK);
                output.extend_from_slice(transfer_id);
                output.extend_from_slice(&sequence.to_be_bytes());
                output.push(*reason as u8);
            }

            Self::TransferComplete {
                transfer_id,
                sha256,
            } => {
                output.push(TYPE_TRANSFER_COMPLETE);
                output.extend_from_slice(transfer_id);
                output.extend_from_slice(sha256);
            }

            Self::TransferAbort {
                transfer_id,
                reason,
            } => {
                output.push(TYPE_TRANSFER_ABORT);
                output.extend_from_slice(transfer_id);
                output.extend_from_slice(&reason.to_be_bytes());
            }
        }

        output
    }

    pub fn decode(input: &[u8]) -> Result<Self, ControlError> {
        if input.len() < 2 {
            return Err(ControlError::TooShort);
        }

        if input[0] != VERSION {
            return Err(ControlError::UnsupportedVersion);
        }

        let message_type = input[1];
        let payload = &input[2..];

        match message_type {
            TYPE_SESSION_READY => {
                require_length(payload, 16)?;

                Ok(Self::SessionReady {
                    session_id: read_array(payload, 0)?,
                })
            }

            TYPE_TRANSFER_START => {
                require_length(payload, 68)?;

                let file_size = read_u64(payload, 16)?;
                let chunk_size = read_u32(payload, 24)?;
                let total_chunks = read_u64(payload, 28)?;

                if chunk_size == 0 {
                    return Err(ControlError::InvalidValue);
                }

                let expected_chunks =
                    file_size / chunk_size as u64 + u64::from(file_size % chunk_size as u64 != 0);

                if total_chunks != expected_chunks {
                    return Err(ControlError::InvalidValue);
                }

                Ok(Self::TransferStart {
                    transfer_id: read_array(payload, 0)?,
                    file_size,
                    chunk_size,
                    total_chunks,
                    sha256: read_array(payload, 36)?,
                })
            }

            TYPE_TRANSFER_ACCEPTED => {
                require_length(payload, 16)?;

                Ok(Self::TransferAccepted {
                    transfer_id: read_array(payload, 0)?,
                })
            }

            TYPE_ACK => {
                require_length(payload, 24)?;

                Ok(Self::Ack {
                    transfer_id: read_array(payload, 0)?,
                    sequence: read_u64(payload, 16)?,
                })
            }

            TYPE_NACK => {
                require_length(payload, 25)?;

                Ok(Self::Nack {
                    transfer_id: read_array(payload, 0)?,
                    sequence: read_u64(payload, 16)?,
                    reason: NackReason::try_from(payload[24])?,
                })
            }

            TYPE_TRANSFER_COMPLETE => {
                require_length(payload, 48)?;

                Ok(Self::TransferComplete {
                    transfer_id: read_array(payload, 0)?,
                    sha256: read_array(payload, 16)?,
                })
            }

            TYPE_TRANSFER_ABORT => {
                require_length(payload, 18)?;

                Ok(Self::TransferAbort {
                    transfer_id: read_array(payload, 0)?,
                    reason: u16::from_be_bytes(read_array(payload, 16)?),
                })
            }

            _ => Err(ControlError::UnknownMessageType),
        }
    }
}

fn require_length(payload: &[u8], expected: usize) -> Result<(), ControlError> {
    if payload.len() != expected {
        return Err(ControlError::InvalidLength);
    }

    Ok(())
}

fn read_array<const N: usize>(input: &[u8], offset: usize) -> Result<[u8; N], ControlError> {
    let end = offset.checked_add(N).ok_or(ControlError::InvalidLength)?;

    let slice = input.get(offset..end).ok_or(ControlError::InvalidLength)?;

    slice.try_into().map_err(|_| ControlError::InvalidLength)
}

fn read_u32(input: &[u8], offset: usize) -> Result<u32, ControlError> {
    Ok(u32::from_be_bytes(read_array(input, offset)?))
}

fn read_u64(input: &[u8], offset: usize) -> Result<u64, ControlError> {
    Ok(u64::from_be_bytes(read_array(input, offset)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_transfer_id() -> [u8; 16] {
        [0x11; 16]
    }

    #[test]
    fn session_ready_roundtrip() {
        let message = ControlMessage::SessionReady {
            session_id: [0xAA; 16],
        };

        assert_eq!(ControlMessage::decode(&message.encode()), Ok(message));
    }

    #[test]
    fn transfer_start_roundtrip() {
        let message = ControlMessage::TransferStart {
            transfer_id: sample_transfer_id(),
            file_size: 8192,
            chunk_size: 4096,
            total_chunks: 2,
            sha256: [0x22; 32],
        };

        assert_eq!(ControlMessage::decode(&message.encode()), Ok(message));
    }

    #[test]
    fn transfer_accepted_roundtrip() {
        let message = ControlMessage::TransferAccepted {
            transfer_id: sample_transfer_id(),
        };

        assert_eq!(ControlMessage::decode(&message.encode()), Ok(message));
    }

    #[test]
    fn ack_roundtrip() {
        let message = ControlMessage::Ack {
            transfer_id: sample_transfer_id(),
            sequence: u64::MAX,
        };

        assert_eq!(ControlMessage::decode(&message.encode()), Ok(message));
    }

    #[test]
    fn nack_roundtrip() {
        let message = ControlMessage::Nack {
            transfer_id: sample_transfer_id(),
            sequence: 123,
            reason: NackReason::HashMismatch,
        };

        assert_eq!(ControlMessage::decode(&message.encode()), Ok(message));
    }

    #[test]
    fn transfer_complete_roundtrip() {
        let message = ControlMessage::TransferComplete {
            transfer_id: sample_transfer_id(),
            sha256: [0x33; 32],
        };

        assert_eq!(ControlMessage::decode(&message.encode()), Ok(message));
    }

    #[test]
    fn transfer_abort_roundtrip() {
        let message = ControlMessage::TransferAbort {
            transfer_id: sample_transfer_id(),
            reason: 100,
        };

        assert_eq!(ControlMessage::decode(&message.encode()), Ok(message));
    }

    #[test]
    fn rejects_truncated_message() {
        assert_eq!(
            ControlMessage::decode(&[VERSION]),
            Err(ControlError::TooShort)
        );
    }

    #[test]
    fn rejects_unknown_message_type() {
        assert_eq!(
            ControlMessage::decode(&[VERSION, 0xFF]),
            Err(ControlError::UnknownMessageType)
        );
    }

    #[test]
    fn rejects_unsupported_version() {
        assert_eq!(
            ControlMessage::decode(&[99, TYPE_ACK]),
            Err(ControlError::UnsupportedVersion)
        );
    }

    #[test]
    fn rejects_trailing_bytes() {
        let message = ControlMessage::Ack {
            transfer_id: sample_transfer_id(),
            sequence: 1,
        };

        let mut encoded = message.encode();
        encoded.push(0);

        assert_eq!(
            ControlMessage::decode(&encoded),
            Err(ControlError::InvalidLength)
        );
    }

    #[test]
    fn rejects_invalid_transfer_metadata() {
        let message = ControlMessage::TransferStart {
            transfer_id: sample_transfer_id(),
            file_size: 8192,
            chunk_size: 4096,
            total_chunks: 99,
            sha256: [0x44; 32],
        };

        assert_eq!(
            ControlMessage::decode(&message.encode()),
            Err(ControlError::InvalidValue)
        );
    }

    #[test]
    fn rejects_invalid_nack_reason() {
        let mut encoded = ControlMessage::Nack {
            transfer_id: sample_transfer_id(),
            sequence: 1,
            reason: NackReason::MissingChunk,
        }
        .encode();

        *encoded.last_mut().unwrap() = 0xFF;

        assert_eq!(
            ControlMessage::decode(&encoded),
            Err(ControlError::InvalidValue)
        );
    }
}
