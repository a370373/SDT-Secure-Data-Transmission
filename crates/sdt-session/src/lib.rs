//! SDT Secure Session
//!
//! Noise-based authenticated session establishment.
//!
//! The session is transport-independent.
//! The transport adapter is responsible for delivering handshake messages.

mod handshake;

use snow::TransportState;

use std::fmt;

pub use handshake::SessionHandshake;

pub const SESSION_ID_SIZE: usize = 16;

pub const MAX_MESSAGE_SIZE: usize = 8192;

const CONTROL_MAGIC: [u8; 4] = *b"SDTC";
const CONTROL_VERSION: u8 = 1;
const CONTROL_ENVELOPE_HEADER_SIZE: usize = 4 + 1 + SESSION_ID_SIZE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandshakeRole {
    Initiator,
    Responder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionId(pub [u8; SESSION_ID_SIZE]);

#[derive(Debug)]
pub enum SessionError {
    InvalidPskLength,
    InvalidConfiguration,
    InvalidState,
    HandshakeNotFinished,
    MessageTooLarge,
    InvalidControlEnvelope,
    SessionIdMismatch,
    Control(sdt_protocol::ControlError),
    Noise(snow::Error),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPskLength => write!(f, "PSK must be exactly 32 bytes"),

            Self::InvalidConfiguration => write!(f, "Invalid Noise configuration"),

            Self::InvalidState => write!(f, "Invalid handshake state"),

            Self::HandshakeNotFinished => write!(f, "Handshake has not finished"),

            Self::MessageTooLarge => write!(f, "Message exceeds maximum size"),

            Self::InvalidControlEnvelope => write!(f, "Invalid control message envelope"),

            Self::SessionIdMismatch => write!(f, "Control message belongs to another session"),

            Self::Control(error) => write!(f, "Control protocol error: {error:?}"),

            Self::Noise(error) => write!(f, "Noise error: {error}"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<snow::Error> for SessionError {
    fn from(error: snow::Error) -> Self {
        Self::Noise(error)
    }
}

impl From<sdt_protocol::ControlError> for SessionError {
    fn from(error: sdt_protocol::ControlError) -> Self {
        Self::Control(error)
    }
}

pub struct EstablishedSession {
    role: HandshakeRole,
    session_id: SessionId,
    transport: TransportState,
}

impl EstablishedSession {
    pub(crate) fn new(
        role: HandshakeRole,
        session_id: [u8; 16],
        transport: TransportState,
    ) -> Self {
        Self {
            role,
            session_id: SessionId(session_id),
            transport,
        }
    }

    pub fn role(&self) -> HandshakeRole {
        self.role
    }

    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Encrypt a message using the established Noise transport.
    ///
    /// This transport uses ordered message counters.
    /// It is intended for the reliable control channel.
    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, SessionError> {
        if plaintext.len() > MAX_MESSAGE_SIZE {
            return Err(SessionError::MessageTooLarge);
        }

        let mut output = vec![0u8; plaintext.len() + 64];

        let length = self.transport.write_message(plaintext, &mut output)?;

        output.truncate(length);

        Ok(output)
    }

    /// Encode and encrypt an authenticated control message.
    ///
    /// The session identifier and envelope version are inside the
    /// Noise-encrypted plaintext. They are not external AEAD AAD.
    pub fn seal_control(
        &mut self,
        message: &sdt_protocol::ControlMessage,
    ) -> Result<Vec<u8>, SessionError> {
        let encoded = message.encode();

        let total_size = CONTROL_ENVELOPE_HEADER_SIZE
            .checked_add(encoded.len())
            .ok_or(SessionError::MessageTooLarge)?;

        if total_size > MAX_MESSAGE_SIZE {
            return Err(SessionError::MessageTooLarge);
        }

        let mut envelope = Vec::with_capacity(total_size);
        envelope.extend_from_slice(&CONTROL_MAGIC);
        envelope.push(CONTROL_VERSION);
        envelope.extend_from_slice(&self.session_id.0);
        envelope.extend_from_slice(&encoded);

        self.seal(&envelope)
    }

    /// Authenticate, decrypt, validate the session envelope,
    /// and decode a control message.
    pub fn open_control(
        &mut self,
        ciphertext: &[u8],
    ) -> Result<sdt_protocol::ControlMessage, SessionError> {
        let plaintext = self.open(ciphertext)?;

        if plaintext.len() < CONTROL_ENVELOPE_HEADER_SIZE + 2 {
            return Err(SessionError::InvalidControlEnvelope);
        }

        if plaintext[..4] != CONTROL_MAGIC || plaintext[4] != CONTROL_VERSION {
            return Err(SessionError::InvalidControlEnvelope);
        }

        let received_session_id: [u8; SESSION_ID_SIZE] = plaintext[5..CONTROL_ENVELOPE_HEADER_SIZE]
            .try_into()
            .map_err(|_| SessionError::InvalidControlEnvelope)?;

        if received_session_id != self.session_id.0 {
            return Err(SessionError::SessionIdMismatch);
        }

        let encoded = &plaintext[CONTROL_ENVELOPE_HEADER_SIZE..];

        sdt_protocol::ControlMessage::decode(encoded).map_err(SessionError::Control)
    }

    /// Authenticate and decrypt a message.
    pub fn open(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, SessionError> {
        if ciphertext.len() > MAX_MESSAGE_SIZE + 64 {
            return Err(SessionError::MessageTooLarge);
        }

        let mut output = vec![0u8; MAX_MESSAGE_SIZE + 64];

        let length = self.transport.read_message(ciphertext, &mut output)?;

        output.truncate(length);

        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn perform_handshake(
        initiator_psk: &[u8; 32],
        responder_psk: &[u8; 32],
    ) -> (EstablishedSession, EstablishedSession) {
        let mut initiator = SessionHandshake::initiator(initiator_psk).unwrap();

        let mut responder = SessionHandshake::responder(responder_psk).unwrap();

        // Message 1: Initiator -> Responder
        let first = initiator.write_message(b"").unwrap();
        responder.read_message(&first).unwrap();

        // Message 2: Responder -> Initiator
        let second = responder.write_message(b"").unwrap();
        initiator.read_message(&second).unwrap();

        assert!(initiator.is_finished());
        assert!(responder.is_finished());

        (
            initiator.into_established().unwrap(),
            responder.into_established().unwrap(),
        )
    }

    #[test]
    fn establishes_session() {
        let psk = [7u8; 32];

        let (initiator, responder) = perform_handshake(&psk, &psk);

        assert_eq!(initiator.session_id(), responder.session_id());
    }

    #[test]
    fn rejects_wrong_psk() {
        let initiator_psk = [1u8; 32];
        let responder_psk = [2u8; 32];

        let mut initiator = SessionHandshake::initiator(&initiator_psk).unwrap();

        let mut responder = SessionHandshake::responder(&responder_psk).unwrap();

        let message = initiator.write_message(&[]).unwrap();
        let result = responder.read_message(&message);

        assert!(
            matches!(result, Err(SessionError::Noise(snow::Error::Decrypt))),
            "不同 PSK 應該導致 Noise 解密驗證失敗"
        );
    }

    #[test]
    fn rejects_invalid_psk_length() {
        assert!(SessionHandshake::initiator(&[1u8; 16]).is_err());
    }

    #[test]
    fn cannot_establish_before_handshake_finishes() {
        let psk = [7u8; 32];

        let initiator = SessionHandshake::initiator(&psk).unwrap();

        assert!(matches!(
            initiator.into_established(),
            Err(SessionError::HandshakeNotFinished)
        ));
    }

    #[test]
    fn supports_bidirectional_encryption() {
        let psk = [7u8; 32];

        let (mut initiator, mut responder) = perform_handshake(&psk, &psk);

        let encrypted = initiator.seal(b"Hello from sender").unwrap();

        let decrypted = responder.open(&encrypted).unwrap();

        assert_eq!(decrypted, b"Hello from sender");

        let encrypted = responder.seal(b"Hello from receiver").unwrap();

        let decrypted = initiator.open(&encrypted).unwrap();

        assert_eq!(decrypted, b"Hello from receiver");
    }

    #[test]
    fn rejects_oversized_messages() {
        let psk = [7u8; 32];

        let (mut initiator, _) = perform_handshake(&psk, &psk);

        let oversized = vec![0u8; MAX_MESSAGE_SIZE + 1];

        assert!(matches!(
            initiator.seal(&oversized),
            Err(SessionError::MessageTooLarge)
        ));
    }

    #[test]
    fn control_ack_roundtrip() {
        let psk = [7u8; 32];
        let (mut initiator, mut responder) = perform_handshake(&psk, &psk);

        let message = sdt_protocol::ControlMessage::Ack {
            transfer_id: [0x31; 16],
            sequence: 42,
        };

        let encrypted = initiator.seal_control(&message).unwrap();
        let received = responder.open_control(&encrypted).unwrap();

        assert_eq!(received, message);
    }

    #[test]
    fn control_nack_roundtrip() {
        let psk = [7u8; 32];
        let (mut initiator, mut responder) = perform_handshake(&psk, &psk);

        let message = sdt_protocol::ControlMessage::Nack {
            transfer_id: [0x52; 16],
            sequence: 99,
            reason: sdt_protocol::NackReason::MissingChunk,
        };

        let encrypted = responder.seal_control(&message).unwrap();
        let received = initiator.open_control(&encrypted).unwrap();

        assert_eq!(received, message);
    }

    #[test]
    fn rejects_tampered_control_ciphertext() {
        let psk = [7u8; 32];
        let (mut initiator, mut responder) = perform_handshake(&psk, &psk);

        let message = sdt_protocol::ControlMessage::Ack {
            transfer_id: [0x31; 16],
            sequence: 1,
        };

        let mut encrypted = initiator.seal_control(&message).unwrap();
        encrypted[0] ^= 0x80;

        assert!(matches!(
            responder.open_control(&encrypted),
            Err(SessionError::Noise(snow::Error::Decrypt))
        ));
    }

    #[test]
    fn rejects_control_from_another_session_id() {
        let psk = [7u8; 32];
        let (mut initiator, mut responder) = perform_handshake(&psk, &psk);

        let message = sdt_protocol::ControlMessage::Ack {
            transfer_id: [0x31; 16],
            sequence: 1,
        };

        let encrypted = initiator.seal_control(&message).unwrap();

        responder.session_id = SessionId([0xAA; SESSION_ID_SIZE]);

        assert!(matches!(
            responder.open_control(&encrypted),
            Err(SessionError::SessionIdMismatch)
        ));
    }

    #[test]
    fn rejects_invalid_control_envelope() {
        let psk = [7u8; 32];
        let (mut initiator, mut responder) = perform_handshake(&psk, &psk);

        // 這是一段已經經過 Noise 認證的訊息，
        // 但它不是 SDT Control Envelope。
        let encrypted = initiator.seal(b"NOT-SDTC").unwrap();

        assert!(matches!(
            responder.open_control(&encrypted),
            Err(SessionError::InvalidControlEnvelope)
        ));
    }

    #[test]
    fn session_roles_are_correct() {
        let psk = [7u8; 32];

        let (initiator, responder) = perform_handshake(&psk, &psk);

        assert_eq!(initiator.role(), HandshakeRole::Initiator);

        assert_eq!(responder.role(), HandshakeRole::Responder);
    }
}

mod replay;
pub use replay::{NonceCounter, ReplayError, ReplayStatus, ReplayWindow};

mod coordinator;
pub use coordinator::{
    CoordinatorError, CoordinatorEvent, CoordinatorState, SessionTransferCoordinator,
};
