use snow::{Builder, HandshakeState, params::NoiseParams};

use crate::{EstablishedSession, HandshakeRole, SessionError};

const NOISE_PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s";

const PROLOGUE: &[u8] = b"SDT-SESSION-V1";

const MAX_HANDSHAKE_MESSAGE: usize = 1024;
const MAX_HANDSHAKE_PAYLOAD: usize = 256;

pub struct SessionHandshake {
    role: HandshakeRole,
    state: HandshakeState,
}

impl SessionHandshake {
    pub fn initiator(psk: &[u8]) -> Result<Self, SessionError> {
        Self::build(HandshakeRole::Initiator, psk)
    }

    pub fn responder(psk: &[u8]) -> Result<Self, SessionError> {
        Self::build(HandshakeRole::Responder, psk)
    }

    fn build(role: HandshakeRole, psk: &[u8]) -> Result<Self, SessionError> {
        if psk.len() != 32 {
            return Err(SessionError::InvalidPskLength);
        }

        let params: NoiseParams = NOISE_PATTERN
            .parse()
            .map_err(|_| SessionError::InvalidConfiguration)?;

        let psk: &[u8; 32] = psk.try_into().map_err(|_| SessionError::InvalidPskLength)?;

        let builder = Builder::new(params).psk(0, psk)?.prologue(PROLOGUE)?;

        let state = match role {
            HandshakeRole::Initiator => builder.build_initiator()?,

            HandshakeRole::Responder => builder.build_responder()?,
        };

        Ok(Self { role, state })
    }

    pub fn write_message(&mut self, payload: &[u8]) -> Result<Vec<u8>, SessionError> {
        if self.state.is_handshake_finished() {
            return Err(SessionError::InvalidState);
        }

        if payload.len() > MAX_HANDSHAKE_PAYLOAD {
            return Err(SessionError::MessageTooLarge);
        }

        let mut output = vec![0u8; MAX_HANDSHAKE_MESSAGE];

        let length = self.state.write_message(payload, &mut output)?;

        output.truncate(length);

        Ok(output)
    }

    pub fn read_message(&mut self, message: &[u8]) -> Result<Vec<u8>, SessionError> {
        if self.state.is_handshake_finished() {
            return Err(SessionError::InvalidState);
        }

        if message.len() > MAX_HANDSHAKE_MESSAGE {
            return Err(SessionError::MessageTooLarge);
        }

        let mut output = vec![0u8; MAX_HANDSHAKE_MESSAGE];

        let length = self.state.read_message(message, &mut output)?;

        output.truncate(length);

        Ok(output)
    }

    pub fn is_finished(&self) -> bool {
        self.state.is_handshake_finished()
    }

    pub fn role(&self) -> HandshakeRole {
        self.role
    }

    pub fn into_established(self) -> Result<EstablishedSession, SessionError> {
        if !self.state.is_handshake_finished() {
            return Err(SessionError::HandshakeNotFinished);
        }

        let hash = self.state.get_handshake_hash();

        let mut session_id = [0u8; 16];
        session_id.copy_from_slice(&hash[..16]);

        let transport = self.state.into_transport_mode()?;

        Ok(EstablishedSession::new(self.role, session_id, transport))
    }
}
