use std::io::{Read, Seek};
use std::sync::Arc;

use sdt_core::{RetryConfig, Sender};
use sdt_protocol::{ControlMessage, Packet};
use sdt_session::{CoordinatorError, CoordinatorEvent, SessionTransferCoordinator};

use crate::{ChannelError, TransferChannel};

#[derive(Debug)]
pub enum TransferEngineError {
    Channel(ChannelError),
    Coordinator(CoordinatorError),
    Source(std::io::Error),
    Receiver(sdt_core::receiver::ReceiverError),
    UnexpectedControlMessage,
    TransferAborted(u16),
    SourceNotVerified,
    InvalidChunkSize(u32),
}

impl std::fmt::Display for TransferEngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Channel(error) => write!(f, "transfer channel error: {error}"),
            Self::Coordinator(error) => {
                write!(f, "transfer coordinator error: {error:?}")
            }
            Self::Source(error) => write!(f, "source read error: {error}"),
            Self::Receiver(error) => write!(f, "receiver error: {error}"),
            Self::UnexpectedControlMessage => {
                write!(f, "unexpected control message")
            }
            Self::TransferAborted(reason) => {
                write!(f, "remote aborted transfer: {reason}")
            }
            Self::SourceNotVerified => {
                write!(f, "source file has not been verified")
            }
            Self::InvalidChunkSize(size) => {
                write!(f, "chunk size {size} violates the channel chunk policy")
            }
        }
    }
}

impl std::error::Error for TransferEngineError {}

impl From<ChannelError> for TransferEngineError {
    fn from(error: ChannelError) -> Self {
        Self::Channel(error)
    }
}

impl From<CoordinatorError> for TransferEngineError {
    fn from(error: CoordinatorError) -> Self {
        Self::Coordinator(error)
    }
}

impl From<sdt_core::receiver::ReceiverError> for TransferEngineError {
    fn from(error: sdt_core::receiver::ReceiverError) -> Self {
        Self::Receiver(error)
    }
}

impl From<std::io::Error> for TransferEngineError {
    fn from(error: std::io::Error) -> Self {
        Self::Source(error)
    }
}

/// Transport-independent file transfer sender.
///
/// The engine owns the transfer lifecycle. The channel adapter owns
/// transport framing, encryption, and physical transmission.
pub struct TransferEngine;

impl TransferEngine {
    /// Send a file without receiving progress events.
    pub fn send<R, C>(
        sender: &mut Sender<R>,
        channel: &mut C,
        transfer_id: [u8; 16],
        retry_config: RetryConfig,
    ) -> Result<(), TransferEngineError>
    where
        R: Read + Seek,
        C: TransferChannel,
    {
        Self::send_with_progress(sender, channel, transfer_id, retry_config, |_| {})
    }

    /// Send a file and report transport-independent progress events.
    pub fn send_with_progress<R, C, F>(
        sender: &mut Sender<R>,
        channel: &mut C,
        transfer_id: [u8; 16],
        retry_config: RetryConfig,
        mut on_progress: F,
    ) -> Result<(), TransferEngineError>
    where
        R: Read + Seek,
        C: TransferChannel,
        F: FnMut(crate::TransferProgressEvent),
    {
        use crate::{TransferProgress, TransferProgressEvent};

        let metadata = sender.metadata();

        if !channel
            .chunk_policy()
            .validate(metadata.chunk_size as usize)
        {
            return Err(TransferEngineError::InvalidChunkSize(metadata.chunk_size));
        }

        let expected_sha256 = metadata.sha256;

        let transfer_start = ControlMessage::TransferStart {
            transfer_id,
            file_size: metadata.file_size,
            chunk_size: metadata.chunk_size,
            total_chunks: metadata.total_chunks,
            sha256: metadata.sha256,
        };

        let mut coordinator =
            SessionTransferCoordinator::new(transfer_id, expected_sha256, retry_config)?;

        channel.send_control(&transfer_start)?;
        Self::wait_for_acceptance(channel, transfer_id)?;

        let mut progress = TransferProgress {
            total_bytes: metadata.file_size,
            transferred_bytes: 0,
            total_chunks: metadata.total_chunks,
            completed_chunks: 0,
        };

        on_progress(TransferProgressEvent::Started(progress.clone()));

        while let Some(chunk) = sender.next_chunk()? {
            let sequence = chunk.sequence;
            let chunk_len = chunk.data.len() as u64;

            let tracked = coordinator.register_transmitted_chunk(chunk)?;

            let packet = Packet::new(sequence, tracked.data.clone()).map_err(|error| {
                TransferEngineError::Channel(ChannelError::Fatal(format!(
                    "failed to construct packet: {error}"
                )))
            })?;

            channel.send_data(&packet)?;

            loop {
                match channel.receive_control() {
                    Ok(Some(message)) => {
                        let event = coordinator.handle_control(&message)?;

                        match event {
                            CoordinatorEvent::Acknowledged {
                                sequence: ack_sequence,
                                newly_acked: true,
                            } if ack_sequence == sequence => {
                                progress.transferred_bytes =
                                    progress.transferred_bytes.saturating_add(chunk_len);
                                progress.completed_chunks =
                                    progress.completed_chunks.saturating_add(1);

                                on_progress(TransferProgressEvent::Updated(progress.clone()));
                                break;
                            }

                            CoordinatorEvent::Acknowledged {
                                sequence: ack_sequence,
                                newly_acked: false,
                            } if ack_sequence < sequence => continue,

                            CoordinatorEvent::Retransmit {
                                sequence: retry_sequence,
                                chunk,
                                attempts,
                                reason,
                            } if retry_sequence == sequence => {
                                on_progress(TransferProgressEvent::Retransmitting {
                                    progress: progress.clone(),
                                    sequence: retry_sequence,
                                    attempts,
                                    reason: format!("{reason:?}"),
                                });
                                Self::retransmit(channel, retry_sequence, &chunk)?;
                            }

                            CoordinatorEvent::Aborted { reason } => {
                                return Err(TransferEngineError::TransferAborted(reason));
                            }

                            CoordinatorEvent::Acknowledged { .. } => {
                                return Err(TransferEngineError::UnexpectedControlMessage);
                            }

                            _ => {
                                return Err(TransferEngineError::UnexpectedControlMessage);
                            }
                        }
                    }

                    Ok(None) => {
                        return Err(TransferEngineError::Channel(ChannelError::Closed));
                    }

                    Err(ChannelError::Timeout) => {
                        let event = coordinator.handle_timeout(sequence)?;

                        match event {
                            CoordinatorEvent::Retransmit {
                                sequence: retry_sequence,
                                chunk,
                                attempts,
                                reason,
                            } if retry_sequence == sequence => {
                                on_progress(TransferProgressEvent::Retransmitting {
                                    progress: progress.clone(),
                                    sequence: retry_sequence,
                                    attempts,
                                    reason: format!("{reason:?}"),
                                });
                                Self::retransmit(channel, retry_sequence, &chunk)?;
                            }

                            _ => {
                                return Err(TransferEngineError::UnexpectedControlMessage);
                            }
                        }
                    }

                    Err(error) => return Err(error.into()),
                }
            }
        }

        if !sender.is_verified() {
            return Err(TransferEngineError::SourceNotVerified);
        }

        on_progress(TransferProgressEvent::Verifying(progress.clone()));

        Self::wait_for_completion(channel, &mut coordinator)?;

        on_progress(TransferProgressEvent::Completed(progress));

        Ok(())
    }

    fn wait_for_acceptance<C: TransferChannel>(
        channel: &mut C,
        transfer_id: [u8; 16],
    ) -> Result<(), TransferEngineError> {
        match channel.receive_control()? {
            Some(ControlMessage::TransferAccepted {
                transfer_id: received_id,
            }) if received_id == transfer_id => Ok(()),

            Some(ControlMessage::TransferAbort {
                transfer_id: received_id,
                reason,
            }) if received_id == transfer_id => Err(TransferEngineError::TransferAborted(reason)),

            _ => Err(TransferEngineError::UnexpectedControlMessage),
        }
    }

    fn retransmit<C: TransferChannel>(
        channel: &mut C,
        sequence: u64,
        chunk: &Arc<sdt_core::Chunk>,
    ) -> Result<(), TransferEngineError> {
        let packet = Packet::new(sequence, chunk.data.clone()).map_err(|error| {
            TransferEngineError::Channel(ChannelError::Fatal(format!(
                "failed to construct retransmission packet: {error}"
            )))
        })?;

        channel.send_data(&packet)?;
        Ok(())
    }

    fn wait_for_completion<C: TransferChannel>(
        channel: &mut C,
        coordinator: &mut SessionTransferCoordinator,
    ) -> Result<(), TransferEngineError> {
        match channel.receive_control()? {
            Some(message) => match coordinator.handle_control(&message)? {
                CoordinatorEvent::Completed => Ok(()),
                CoordinatorEvent::Aborted { reason } => {
                    Err(TransferEngineError::TransferAborted(reason))
                }
                _ => Err(TransferEngineError::UnexpectedControlMessage),
            },

            None => Err(TransferEngineError::Channel(ChannelError::Closed)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::io::Cursor;

    use sdt_protocol::NackReason;

    const TRANSFER_ID: [u8; 16] = [0x11; 16];

    struct FakeChannel {
        controls: VecDeque<ControlMessage>,
        sent_packets: usize,
    }

    impl FakeChannel {
        fn new(replies: Vec<ControlMessage>) -> Self {
            Self {
                controls: replies.into(),
                sent_packets: 0,
            }
        }
    }

    impl TransferChannel for FakeChannel {
        fn chunk_policy(&self) -> sdt_core::ChunkPolicy {
            sdt_core::ChunkPolicy::Maximum(4096)
        }

        fn send_data(&mut self, _packet: &Packet) -> Result<(), ChannelError> {
            self.sent_packets += 1;
            Ok(())
        }

        fn receive_data(&mut self) -> Result<Packet, ChannelError> {
            Err(ChannelError::Closed)
        }

        fn send_control(&mut self, message: &ControlMessage) -> Result<(), ChannelError> {
            if let ControlMessage::TransferStart { transfer_id, .. } = message {
                self.controls.push_front(ControlMessage::TransferAccepted {
                    transfer_id: *transfer_id,
                });
            }

            Ok(())
        }

        fn receive_control(&mut self) -> Result<Option<ControlMessage>, ChannelError> {
            Ok(self.controls.pop_front())
        }
    }

    fn make_sender(data: Vec<u8>, chunk_size: usize) -> Sender<Cursor<Vec<u8>>> {
        Sender::new(Cursor::new(data), chunk_size).unwrap()
    }

    fn completion(sha256: [u8; 32]) -> ControlMessage {
        ControlMessage::TransferComplete {
            transfer_id: TRANSFER_ID,
            sha256,
        }
    }

    fn retry_config() -> RetryConfig {
        RetryConfig {
            max_attempts: 3,
            max_in_flight: 1,
        }
    }

    #[test]
    fn sends_file_and_completes() {
        let mut sender = make_sender(vec![1, 2, 3, 4], 4);
        let hash = sender.metadata().sha256;

        let mut channel = FakeChannel::new(vec![
            ControlMessage::Ack {
                transfer_id: TRANSFER_ID,
                sequence: 0,
            },
            completion(hash),
        ]);

        let result = TransferEngine::send(&mut sender, &mut channel, TRANSFER_ID, retry_config());

        assert!(result.is_ok());
        assert_eq!(channel.sent_packets, 1);
        assert!(sender.is_verified());
    }

    #[test]
    fn ignores_duplicate_ack_before_current_ack() {
        let mut sender = make_sender(vec![1, 2, 3, 4, 5, 6, 7, 8], 4);
        let hash = sender.metadata().sha256;

        let mut channel = FakeChannel::new(vec![
            ControlMessage::Ack {
                transfer_id: TRANSFER_ID,
                sequence: 0,
            },
            // Delayed duplicate ACK for the previous chunk.
            ControlMessage::Ack {
                transfer_id: TRANSFER_ID,
                sequence: 0,
            },
            ControlMessage::Ack {
                transfer_id: TRANSFER_ID,
                sequence: 1,
            },
            completion(hash),
        ]);

        let result = TransferEngine::send(&mut sender, &mut channel, TRANSFER_ID, retry_config());

        assert!(result.is_ok());
        assert_eq!(channel.sent_packets, 2);
    }

    #[test]
    fn rejects_future_unknown_ack() {
        let mut sender = make_sender(vec![1, 2, 3, 4], 4);

        let mut channel = FakeChannel::new(vec![ControlMessage::Ack {
            transfer_id: TRANSFER_ID,
            sequence: 99,
        }]);

        let result = TransferEngine::send(&mut sender, &mut channel, TRANSFER_ID, retry_config());

        assert!(matches!(
            result,
            Err(TransferEngineError::UnexpectedControlMessage)
        ));
    }

    #[test]
    fn retransmits_after_nack() {
        let mut sender = make_sender(vec![1, 2, 3, 4], 4);
        let hash = sender.metadata().sha256;

        let mut channel = FakeChannel::new(vec![
            ControlMessage::Nack {
                transfer_id: TRANSFER_ID,
                sequence: 0,
                reason: NackReason::InvalidChunk,
            },
            ControlMessage::Ack {
                transfer_id: TRANSFER_ID,
                sequence: 0,
            },
            completion(hash),
        ]);

        let result = TransferEngine::send(&mut sender, &mut channel, TRANSFER_ID, retry_config());

        assert!(result.is_ok());
        assert_eq!(channel.sent_packets, 2);
    }

    #[test]
    fn handles_remote_abort() {
        let mut sender = make_sender(vec![1, 2, 3, 4], 4);

        let mut channel = FakeChannel::new(vec![ControlMessage::TransferAbort {
            transfer_id: TRANSFER_ID,
            reason: 42,
        }]);

        let result = TransferEngine::send(&mut sender, &mut channel, TRANSFER_ID, retry_config());

        assert!(matches!(
            result,
            Err(TransferEngineError::TransferAborted(42))
        ));

        assert_eq!(channel.sent_packets, 1);
    }

    #[test]
    fn handles_empty_file() {
        let mut sender = make_sender(Vec::new(), 4);
        let hash = sender.metadata().sha256;

        let mut channel = FakeChannel::new(vec![completion(hash)]);

        let result = TransferEngine::send(&mut sender, &mut channel, TRANSFER_ID, retry_config());

        assert!(result.is_ok());
        assert_eq!(channel.sent_packets, 0);
        assert!(sender.is_verified());
    }
}
