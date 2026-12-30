use std::io;

use sdt_core::ChunkPolicy;
use std::time::Duration;

use sdt_crypto::{OpticalDirection, derive_optical_direction_key};
use sdt_protocol::{ControlMessage, NackReason, Packet};
use sdt_session::HandshakeRole;
use sdt_transfer::{ChannelError, TransferChannel};
use sdt_transport::Transport;
use sdt_transport_tcp::{FrameError, SecureTcpError, SecureTcpTransport};

use crate::OpticalPacketCodec;

const MAX_INVALID_FRAMES: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChannelRole {
    Sender,
    Receiver,
}

pub(crate) struct OpticalTransferChannel<'a, T: Transport> {
    optical: &'a mut T,
    tcp: &'a mut SecureTcpTransport,
    psk: &'a [u8; 32],
    codec: Option<OpticalPacketCodec>,
    transfer_id: Option<[u8; 16]>,
    role: ChannelRole,
    read_timeout: Duration,
    expected_sequence: u64,
    total_chunks: Option<u64>,
    invalid_frames: u32,
}

impl<'a, T: Transport> OpticalTransferChannel<'a, T> {
    pub(crate) fn new_sender(
        optical: &'a mut T,
        tcp: &'a mut SecureTcpTransport,
        psk: &'a [u8; 32],
        ack_timeout: Duration,
    ) -> Self {
        Self {
            optical,
            tcp,
            psk,
            codec: None,
            transfer_id: None,
            role: ChannelRole::Sender,
            read_timeout: ack_timeout,
            expected_sequence: 0,
            total_chunks: None,
            invalid_frames: 0,
        }
    }

    pub(crate) fn new_receiver(
        optical: &'a mut T,
        tcp: &'a mut SecureTcpTransport,
        psk: &'a [u8; 32],
        control_timeout: Duration,
    ) -> Result<Self, ChannelError> {
        tcp.set_read_timeout(Some(control_timeout))
            .map_err(map_tcp_error)?;

        Ok(Self {
            optical,
            tcp,
            psk,
            codec: None,
            transfer_id: None,
            role: ChannelRole::Receiver,
            read_timeout: control_timeout,
            expected_sequence: 0,
            total_chunks: None,
            invalid_frames: 0,
        })
    }

    fn initialize_codec(&mut self, transfer_id: [u8; 16]) -> Result<(), ChannelError> {
        let direction = match (self.tcp.role(), self.role) {
            (HandshakeRole::Initiator, ChannelRole::Sender)
            | (HandshakeRole::Responder, ChannelRole::Receiver) => {
                OpticalDirection::InitiatorToResponder
            }
            (HandshakeRole::Responder, ChannelRole::Sender)
            | (HandshakeRole::Initiator, ChannelRole::Receiver) => {
                OpticalDirection::ResponderToInitiator
            }
        };

        let session_id = self.tcp.session_id().0;

        let key = derive_optical_direction_key(self.psk, &session_id, &transfer_id, direction)
            .map_err(|error| ChannelError::Fatal(error.to_string()))?;

        self.codec = Some(OpticalPacketCodec::new(key, transfer_id));
        self.transfer_id = Some(transfer_id);

        Ok(())
    }

    fn send_recovery_nack(
        &mut self,
        sequence: u64,
        reason: NackReason,
    ) -> Result<(), ChannelError> {
        let transfer_id = self.transfer_id.ok_or_else(|| {
            ChannelError::Fatal("Optical transfer ID is not initialized".to_string())
        })?;

        self.tcp
            .send_control(&ControlMessage::Nack {
                transfer_id,
                sequence,
                reason,
            })
            .map_err(map_tcp_error)
    }

    fn handle_invalid_frame(&mut self) -> Result<(), ChannelError> {
        self.invalid_frames += 1;

        self.send_recovery_nack(self.expected_sequence, NackReason::InvalidChunk)?;

        if self.invalid_frames >= MAX_INVALID_FRAMES {
            let transfer_id = self.transfer_id.ok_or_else(|| {
                ChannelError::Fatal("Optical transfer ID is not initialized".to_string())
            })?;

            self.tcp
                .send_control(&ControlMessage::TransferAbort {
                    transfer_id,
                    reason: 2,
                })
                .map_err(map_tcp_error)?;

            return Err(ChannelError::Fatal(
                "too many invalid Optical frames".to_string(),
            ));
        }

        Ok(())
    }
}

impl<T: Transport> TransferChannel for OpticalTransferChannel<'_, T> {
    fn chunk_policy(&self) -> ChunkPolicy {
        ChunkPolicy::Fixed(256)
    }

    fn send_data(&mut self, packet: &Packet) -> Result<(), ChannelError> {
        let codec = self
            .codec
            .as_ref()
            .ok_or_else(|| ChannelError::Fatal("Optical codec is not initialized".to_string()))?;

        let frame = codec
            .seal(packet)
            .map_err(|error| ChannelError::Fatal(error.to_string()))?;

        self.optical
            .send_frame(&frame)
            .map_err(|error| ChannelError::Fatal(error.to_string()))
    }

    fn receive_data(&mut self) -> Result<Packet, ChannelError> {
        loop {
            eprintln!("[SDT-DIAG] Waiting for optical frame...");

            let frame = match self.optical.receive_frame() {
                Ok(frame) => {
                    eprintln!("[SDT-DIAG] Frame received: {} bytes", frame.len());
                    frame
                }
                Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                    eprintln!("[SDT-DIAG] Invalid optical frame: {}", error);
                    self.handle_invalid_frame()?;
                    continue;
                }
                Err(error) => {
                    eprintln!(
                        "[SDT-DIAG] Optical receive error: {:?}: {}",
                        error.kind(),
                        error
                    );
                    return Err(ChannelError::Fatal(error.to_string()));
                }
            };

            let packet = {
                let codec = self.codec.as_ref().ok_or_else(|| {
                    ChannelError::Fatal("Optical codec is not initialized".to_string())
                })?;

                match codec.open(&frame) {
                    Ok(packet) => {
                        eprintln!("[SDT-DIAG] AEAD OK: sequence={}", packet.sequence);
                        packet
                    }
                    Err(error) => {
                        eprintln!("[SDT-DIAG] Packet authentication/decode failed: {}", error);
                        self.handle_invalid_frame()?;
                        continue;
                    }
                }
            };

            self.invalid_frames = 0;

            if let Some(total_chunks) = self.total_chunks
                && packet.sequence >= total_chunks
            {
                self.send_recovery_nack(self.expected_sequence, NackReason::InvalidChunk)?;
                continue;
            }

            if packet.sequence > self.expected_sequence {
                self.send_recovery_nack(self.expected_sequence, NackReason::MissingChunk)?;
                continue;
            }

            return Ok(packet);
        }
    }

    fn send_control(&mut self, message: &ControlMessage) -> Result<(), ChannelError> {
        if let ControlMessage::TransferStart {
            transfer_id,
            total_chunks,
            ..
        } = message
        {
            self.initialize_codec(*transfer_id)?;
            self.total_chunks = Some(*total_chunks);
        }

        self.tcp.send_control(message).map_err(map_tcp_error)?;

        if let ControlMessage::Ack { sequence, .. } = message
            && let Some(next) = sequence.checked_add(1)
        {
            self.expected_sequence = self.expected_sequence.max(next);
        }

        Ok(())
    }

    fn receive_control(&mut self) -> Result<Option<ControlMessage>, ChannelError> {
        let message = self.tcp.receive_control().map_err(map_tcp_error)?;

        if let Some(ControlMessage::TransferStart {
            transfer_id,
            total_chunks,
            ..
        }) = &message
        {
            self.initialize_codec(*transfer_id)?;
            self.total_chunks = Some(*total_chunks);
        }

        if matches!(
            (&message, self.role),
            (
                Some(ControlMessage::TransferAccepted { .. }),
                ChannelRole::Sender
            )
        ) {
            self.tcp
                .set_read_timeout(Some(self.read_timeout))
                .map_err(map_tcp_error)?;
        }

        Ok(message)
    }
}

fn map_tcp_error(error: SecureTcpError) -> ChannelError {
    match error {
        SecureTcpError::Frame(FrameError::Timeout) => ChannelError::Timeout,
        other => ChannelError::Fatal(other.to_string()),
    }
}
