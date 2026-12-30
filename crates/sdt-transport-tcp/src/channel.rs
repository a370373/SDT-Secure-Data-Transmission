use std::time::Duration;

use sdt_core::ChunkPolicy;

use sdt_protocol::{ControlMessage, Packet};
use sdt_transfer::{ChannelError, TransferChannel};

use crate::{FrameError, SecureTcpError, SecureTcpTransport};

pub(crate) struct TcpTransferChannel<'a> {
    transport: &'a mut SecureTcpTransport,
    ack_timeout: Option<Duration>,
}

impl<'a> TcpTransferChannel<'a> {
    pub(crate) fn new(transport: &'a mut SecureTcpTransport) -> Self {
        Self {
            transport,
            ack_timeout: None,
        }
    }

    pub(crate) fn with_ack_timeout(
        transport: &'a mut SecureTcpTransport,
        ack_timeout: Duration,
    ) -> Self {
        Self {
            transport,
            ack_timeout: Some(ack_timeout),
        }
    }
}

fn map_frame_error(error: FrameError) -> ChannelError {
    match error {
        FrameError::Timeout => ChannelError::Timeout,
        FrameError::Io(error) => ChannelError::Recoverable(error.to_string()),
        other => ChannelError::Fatal(other.to_string()),
    }
}

fn map_secure_error(error: SecureTcpError) -> ChannelError {
    match error {
        SecureTcpError::Frame(error) => map_frame_error(error),
        other => ChannelError::Fatal(other.to_string()),
    }
}

impl TransferChannel for TcpTransferChannel<'_> {
    fn chunk_policy(&self) -> ChunkPolicy {
        ChunkPolicy::Maximum(4096)
    }

    fn send_data(&mut self, packet: &Packet) -> Result<(), ChannelError> {
        let encoded = packet
            .encode()
            .map_err(|error| ChannelError::Fatal(error.to_string()))?;

        self.transport
            .send_encrypted(&encoded)
            .map_err(map_secure_error)
    }

    fn receive_data(&mut self) -> Result<Packet, ChannelError> {
        let data = self
            .transport
            .receive_decrypted()
            .map_err(map_secure_error)?
            .ok_or(ChannelError::Closed)?;

        Packet::decode(&data).map_err(|error| ChannelError::Fatal(error.to_string()))
    }

    fn send_control(&mut self, message: &ControlMessage) -> Result<(), ChannelError> {
        self.transport
            .send_control(message)
            .map_err(map_secure_error)
    }

    fn receive_control(&mut self) -> Result<Option<ControlMessage>, ChannelError> {
        let message = self.transport.receive_control().map_err(map_secure_error)?;

        if matches!(message, Some(ControlMessage::TransferAccepted { .. }))
            && let Some(timeout) = self.ack_timeout
        {
            self.transport
                .set_read_timeout(Some(timeout))
                .map_err(map_secure_error)?;
        }

        Ok(message)
    }
}
