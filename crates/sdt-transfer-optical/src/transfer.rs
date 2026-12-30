use std::fmt;
use std::io::{Read, Seek, Write};
use std::time::Duration;

use sdt_core::{ChunkPolicy, RetryConfig, Sender};
use sdt_crypto::generate_nonce;
use sdt_transport::Transport;
use sdt_transport_tcp::{SecureTcpError, SecureTcpTransport};

use crate::channel::OpticalTransferChannel;
use sdt_transfer::TransferEngine;

pub const OPTICAL_CHUNK_POLICY: ChunkPolicy = ChunkPolicy::Fixed(256);

#[derive(Debug)]
pub enum OpticalTransferError {
    Engine(sdt_transfer::TransferEngineError),
    Tcp(SecureTcpError),
    Crypto(sdt_crypto::CryptoError),
    Protocol(sdt_protocol::ProtocolError),
    Packet(crate::OpticalPacketError),
    Coordinator(sdt_session::CoordinatorError),
    Source(std::io::Error),
    Metadata(std::io::Error),
    Receiver(sdt_core::receiver::ReceiverError),
    Optical(std::io::Error),
    UnexpectedControl,
    TransferAborted(u16),
    InvalidChunkSize,
    InvalidTransferId,
    SourceNotVerified,
    ReceiveRetriesExhausted,
}

impl fmt::Display for OpticalTransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Engine(e) => write!(f, "common transfer engine error: {e}"),
            Self::Tcp(e) => write!(f, "TCP control error: {e}"),
            Self::Crypto(e) => write!(f, "Optical key error: {e}"),
            Self::Protocol(e) => write!(f, "Protocol error: {e}"),
            Self::Packet(e) => write!(f, "Optical packet error: {e:?}"),
            Self::Coordinator(e) => write!(f, "Transfer coordinator error: {e:?}"),
            Self::Source(e) => write!(f, "Source file error: {e}"),
            Self::Metadata(e) => write!(f, "Transfer metadata error: {e}"),
            Self::Receiver(e) => write!(f, "File reconstruction error: {e}"),
            Self::Optical(e) => write!(f, "Optical transport error: {e}"),
            Self::UnexpectedControl => write!(f, "unexpected TCP control message"),
            Self::TransferAborted(reason) => {
                write!(f, "remote peer aborted transfer: {reason}")
            }
            Self::InvalidChunkSize => write!(f, "chunk size exceeds protocol limit"),
            Self::InvalidTransferId => write!(f, "could not generate transfer ID"),
            Self::SourceNotVerified => write!(f, "source file was not fully verified"),
            Self::ReceiveRetriesExhausted => write!(f, "too many invalid Optical frames"),
        }
    }
}

impl std::error::Error for OpticalTransferError {}

impl From<SecureTcpError> for OpticalTransferError {
    fn from(e: SecureTcpError) -> Self {
        Self::Tcp(e)
    }
}

impl From<sdt_crypto::CryptoError> for OpticalTransferError {
    fn from(e: sdt_crypto::CryptoError) -> Self {
        Self::Crypto(e)
    }
}

impl From<crate::OpticalPacketError> for OpticalTransferError {
    fn from(e: crate::OpticalPacketError) -> Self {
        Self::Packet(e)
    }
}

impl From<sdt_protocol::ProtocolError> for OpticalTransferError {
    fn from(e: sdt_protocol::ProtocolError) -> Self {
        Self::Protocol(e)
    }
}

impl From<sdt_core::receiver::ReceiverError> for OpticalTransferError {
    fn from(e: sdt_core::receiver::ReceiverError) -> Self {
        Self::Receiver(e)
    }
}

impl From<sdt_session::CoordinatorError> for OpticalTransferError {
    fn from(e: sdt_session::CoordinatorError) -> Self {
        Self::Coordinator(e)
    }
}

/// Send a file over Optical while using secure TCP exclusively for control.
pub fn send_file_optical<R, T>(
    sender: &mut Sender<R>,
    optical: &mut T,
    tcp: &mut SecureTcpTransport,
    psk: &[u8; 32],
    ack_timeout: Duration,
) -> Result<(), OpticalTransferError>
where
    R: Read + Seek,
    T: Transport,
{
    send_file_optical_with_progress(sender, optical, tcp, psk, ack_timeout, |_| {})
}

/// Send a file over Optical and report common-engine progress events.
pub fn send_file_optical_with_progress<R, T, F>(
    sender: &mut Sender<R>,
    optical: &mut T,
    tcp: &mut SecureTcpTransport,
    psk: &[u8; 32],
    ack_timeout: Duration,
    on_progress: F,
) -> Result<(), OpticalTransferError>
where
    R: Read + Seek,
    T: Transport,
    F: FnMut(sdt_transfer::TransferProgressEvent),
{
    let random = generate_nonce()?;
    let transfer_id: [u8; 16] = random[..16]
        .try_into()
        .map_err(|_| OpticalTransferError::InvalidTransferId)?;

    let mut channel = OpticalTransferChannel::new_sender(optical, tcp, psk, ack_timeout);

    let retry_config = RetryConfig {
        max_attempts: 5,
        max_in_flight: 1,
    };

    TransferEngine::send_with_progress(sender, &mut channel, transfer_id, retry_config, on_progress)
        .map_err(OpticalTransferError::Engine)
}

/// Receive a file through Optical. Control messages use Secure TCP.
pub fn receive_file_optical<W, T>(
    writer: W,
    optical: &mut T,
    tcp: &mut SecureTcpTransport,
    psk: &[u8; 32],
    control_timeout: Duration,
) -> Result<W, OpticalTransferError>
where
    W: Read + Write + Seek,
    T: Transport,
{
    receive_file_optical_with_progress(writer, optical, tcp, psk, control_timeout, |_| {})
}

/// Receive a file through Optical and report common-engine progress events.
pub fn receive_file_optical_with_progress<W, T, F>(
    writer: W,
    optical: &mut T,
    tcp: &mut SecureTcpTransport,
    psk: &[u8; 32],
    control_timeout: Duration,
    on_progress: F,
) -> Result<W, OpticalTransferError>
where
    W: Read + Write + Seek,
    T: Transport,
    F: FnMut(sdt_transfer::TransferProgressEvent),
{
    let mut channel = OpticalTransferChannel::new_receiver(optical, tcp, psk, control_timeout)
        .map_err(|error| {
            OpticalTransferError::Engine(sdt_transfer::TransferEngineError::Channel(error))
        })?;

    TransferEngine::receive_with_progress(writer, &mut channel, on_progress)
        .map_err(OpticalTransferError::Engine)
}
