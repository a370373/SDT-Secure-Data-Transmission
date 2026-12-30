use std::io::{Read, Seek, Write};

use sdt_core::{Chunk, ChunkStatus, ReassemblyError, Receiver, TransferMetadata};
use sdt_protocol::{ControlMessage, NackReason};

use crate::{ChannelError, TransferChannel, TransferEngine, TransferEngineError};

impl TransferEngine {
    /// Receive one file through a transport-independent channel.
    ///
    /// The caller supplies an empty destination writer. The writer is
    /// returned only after the reconstructed file passes SHA-256 verification.
    /// Receive one file without reporting progress events.
    pub fn receive<W, C>(writer: W, channel: &mut C) -> Result<W, TransferEngineError>
    where
        W: Read + Write + Seek,
        C: TransferChannel,
    {
        Self::receive_with_progress(writer, channel, |_| {})
    }

    /// Receive one file and report transport-independent progress events.
    pub fn receive_with_progress<W, C, F>(
        writer: W,
        channel: &mut C,
        mut on_progress: F,
    ) -> Result<W, TransferEngineError>
    where
        W: Read + Write + Seek,
        C: TransferChannel,
        F: FnMut(crate::TransferProgressEvent),
    {
        use crate::{TransferProgress, TransferProgressEvent};

        let (transfer_id, metadata) = Self::wait_for_transfer_start(channel)?;

        if !channel
            .chunk_policy()
            .validate(metadata.chunk_size as usize)
        {
            channel.send_control(&ControlMessage::TransferAbort {
                transfer_id,
                reason: 1,
            })?;

            return Err(TransferEngineError::InvalidChunkSize(metadata.chunk_size));
        }

        let mut receiver = Receiver::new(writer, metadata.clone())?;

        channel.send_control(&ControlMessage::TransferAccepted { transfer_id })?;

        let mut progress = TransferProgress {
            total_bytes: metadata.file_size,
            transferred_bytes: 0,
            total_chunks: metadata.total_chunks,
            completed_chunks: 0,
        };

        on_progress(TransferProgressEvent::Started(progress.clone()));

        while !receiver.is_complete() {
            let packet = match channel.receive_data() {
                Ok(packet) => packet,
                Err(ChannelError::Timeout) => {
                    return Err(ChannelError::Timeout.into());
                }
                Err(error) => return Err(error.into()),
            };

            let sequence = packet.sequence;

            let offset = match sequence.checked_mul(metadata.chunk_size as u64) {
                Some(offset) => offset,
                None => {
                    Self::send_invalid_chunk_nack(channel, transfer_id, sequence)?;
                    continue;
                }
            };

            let is_last = match sequence.checked_add(1) {
                Some(next) => next == metadata.total_chunks,
                None => {
                    Self::send_invalid_chunk_nack(channel, transfer_id, sequence)?;
                    continue;
                }
            };

            let chunk = Chunk {
                sequence,
                offset,
                data: packet.payload,
                is_last,
            };

            let chunk_len = chunk.data.len() as u64;

            match receiver.push_chunk(&chunk) {
                Ok(ChunkStatus::Received) => {
                    progress.transferred_bytes =
                        progress.transferred_bytes.saturating_add(chunk_len);
                    progress.completed_chunks = progress.completed_chunks.saturating_add(1);

                    on_progress(TransferProgressEvent::Updated(progress.clone()));

                    channel.send_control(&ControlMessage::Ack {
                        transfer_id,
                        sequence,
                    })?;
                }

                Ok(ChunkStatus::Duplicate) => {
                    // A duplicate packet is acknowledged but never counted twice.
                    channel.send_control(&ControlMessage::Ack {
                        transfer_id,
                        sequence,
                    })?;
                }

                Err(error @ sdt_core::receiver::ReceiverError::Io(_)) => {
                    return Err(error.into());
                }

                Err(
                    error @ sdt_core::receiver::ReceiverError::Reassembly(ReassemblyError::Io(_)),
                ) => {
                    return Err(error.into());
                }

                Err(sdt_core::receiver::ReceiverError::Reassembly(_)) => {
                    Self::send_invalid_chunk_nack(channel, transfer_id, sequence)?;
                }

                Err(error) => return Err(error.into()),
            }
        }

        on_progress(TransferProgressEvent::Verifying(progress.clone()));

        match receiver.finish() {
            Ok(writer) => {
                channel.send_control(&ControlMessage::TransferComplete {
                    transfer_id,
                    sha256: metadata.sha256,
                })?;

                on_progress(TransferProgressEvent::Completed(progress));

                Ok(writer)
            }

            Err(error @ sdt_core::receiver::ReceiverError::HashMismatch) => {
                channel.send_control(&ControlMessage::TransferAbort {
                    transfer_id,
                    reason: NackReason::HashMismatch as u16,
                })?;

                Err(error.into())
            }

            Err(error) => Err(error.into()),
        }
    }

    fn wait_for_transfer_start<C: TransferChannel>(
        channel: &mut C,
    ) -> Result<([u8; 16], TransferMetadata), TransferEngineError> {
        match channel.receive_control()? {
            Some(ControlMessage::TransferStart {
                transfer_id,
                file_size,
                chunk_size,
                total_chunks,
                sha256,
            }) => {
                let metadata = TransferMetadata {
                    file_size,
                    chunk_size,
                    total_chunks,
                    sha256,
                };

                // Validate before accepting the transfer.
                if let Err(error) = metadata.validate() {
                    channel.send_control(&ControlMessage::TransferAbort {
                        transfer_id,
                        reason: 1,
                    })?;

                    return Err(TransferEngineError::Channel(ChannelError::Fatal(format!(
                        "invalid transfer metadata: {error}"
                    ))));
                }

                Ok((transfer_id, metadata))
            }
            Some(ControlMessage::TransferAbort { reason, .. }) => {
                Err(TransferEngineError::TransferAborted(reason))
            }
            _ => Err(TransferEngineError::UnexpectedControlMessage),
        }
    }

    fn send_invalid_chunk_nack<C: TransferChannel>(
        channel: &mut C,
        transfer_id: [u8; 16],
        sequence: u64,
    ) -> Result<(), TransferEngineError> {
        channel.send_control(&ControlMessage::Nack {
            transfer_id,
            sequence,
            reason: NackReason::InvalidChunk,
        })?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::VecDeque;
    use std::io::Cursor;

    use sdt_protocol::Packet;

    const TRANSFER_ID: [u8; 16] = [0x11; 16];

    struct FakeChannel {
        controls: VecDeque<ControlMessage>,
        packets: VecDeque<Packet>,
        sent_controls: Vec<ControlMessage>,
    }

    impl FakeChannel {
        fn new(metadata: &TransferMetadata, packets: Vec<Packet>) -> Self {
            let start = ControlMessage::TransferStart {
                transfer_id: TRANSFER_ID,
                file_size: metadata.file_size,
                chunk_size: metadata.chunk_size,
                total_chunks: metadata.total_chunks,
                sha256: metadata.sha256,
            };

            Self {
                controls: VecDeque::from([start]),
                packets: packets.into(),
                sent_controls: Vec::new(),
            }
        }
    }

    impl TransferChannel for FakeChannel {
        fn chunk_policy(&self) -> sdt_core::ChunkPolicy {
            sdt_core::ChunkPolicy::Maximum(4096)
        }

        fn send_data(&mut self, _packet: &Packet) -> Result<(), ChannelError> {
            Ok(())
        }

        fn receive_data(&mut self) -> Result<Packet, ChannelError> {
            self.packets.pop_front().ok_or(ChannelError::Closed)
        }

        fn send_control(&mut self, message: &ControlMessage) -> Result<(), ChannelError> {
            self.sent_controls.push(message.clone());
            Ok(())
        }

        fn receive_control(&mut self) -> Result<Option<ControlMessage>, ChannelError> {
            Ok(self.controls.pop_front())
        }
    }

    fn make_metadata(data: &[u8], chunk_size: u32) -> TransferMetadata {
        TransferMetadata::from_reader(Cursor::new(data), data.len() as u64, chunk_size).unwrap()
    }

    fn packet(sequence: u64, payload: &[u8]) -> Packet {
        Packet {
            sequence,
            payload: payload.to_vec(),
        }
    }

    fn has_control<F>(channel: &FakeChannel, predicate: F) -> bool
    where
        F: Fn(&ControlMessage) -> bool,
    {
        channel.sent_controls.iter().any(predicate)
    }

    #[test]
    fn aborts_when_transfer_metadata_is_invalid() {
        let metadata = make_metadata(b"x", 1);
        let mut channel = FakeChannel::new(&metadata, vec![]);

        if let Some(ControlMessage::TransferStart { chunk_size, .. }) = channel.controls.front_mut()
        {
            *chunk_size = 0;
        } else {
            panic!("expected TransferStart");
        }

        let result = TransferEngine::receive(Cursor::new(Vec::new()), &mut channel);

        assert!(matches!(
            result,
            Err(TransferEngineError::Channel(ChannelError::Fatal(_)))
        ));
        assert!(has_control(&channel, |message| {
            matches!(
                message,
                ControlMessage::TransferAbort {
                    transfer_id,
                    reason: 1,
                } if *transfer_id == TRANSFER_ID
            )
        }));
    }

    #[test]
    fn aborts_when_chunk_size_exceeds_payload_limit() {
        let metadata = make_metadata(b"x", 1);
        let mut channel = FakeChannel::new(&metadata, vec![]);

        if let Some(ControlMessage::TransferStart { chunk_size, .. }) = channel.controls.front_mut()
        {
            *chunk_size = (sdt_protocol::MAX_PAYLOAD_SIZE as u32).saturating_add(1);
        } else {
            panic!("expected TransferStart");
        }

        let result = TransferEngine::receive(Cursor::new(Vec::new()), &mut channel);

        assert!(matches!(
            result,
            Err(TransferEngineError::InvalidChunkSize(_))
        ));
        assert!(has_control(&channel, |message| {
            matches!(
                message,
                ControlMessage::TransferAbort {
                    transfer_id,
                    reason: 1,
                } if *transfer_id == TRANSFER_ID
            )
        }));
    }

    #[test]
    fn receives_file_and_completes() {
        let data = b"SDT Transfer Engine";
        let metadata = make_metadata(data, 4);

        let packets = vec![
            packet(0, b"SDT "),
            packet(1, b"Tran"),
            packet(2, b"sfer"),
            packet(3, b" Eng"),
            packet(4, b"ine"),
        ];

        let mut channel = FakeChannel::new(&metadata, packets);

        let result = TransferEngine::receive(Cursor::new(Vec::new()), &mut channel);

        let writer = result.unwrap();

        assert_eq!(writer.into_inner(), data);

        assert!(has_control(&channel, |message| {
            matches!(
                message,
                ControlMessage::TransferAccepted { transfer_id }
                    if *transfer_id == TRANSFER_ID
            )
        }));

        assert!(has_control(&channel, |message| {
            matches!(
                message,
                ControlMessage::TransferComplete {
                    transfer_id,
                    sha256,
                } if *transfer_id == TRANSFER_ID
                    && *sha256 == metadata.sha256
            )
        }));
    }

    #[test]
    fn receives_empty_file() {
        let metadata = make_metadata(b"", 4);
        let mut channel = FakeChannel::new(&metadata, vec![]);

        let result = TransferEngine::receive(Cursor::new(Vec::new()), &mut channel);

        assert!(result.is_ok());
        assert!(result.unwrap().into_inner().is_empty());

        assert!(has_control(&channel, |message| {
            matches!(message, ControlMessage::TransferComplete { .. })
        }));
    }

    #[test]
    fn handles_duplicate_packet() {
        let data = b"abcd";
        let metadata = make_metadata(data, 2);

        let packets = vec![packet(0, b"ab"), packet(0, b"ab"), packet(1, b"cd")];

        let mut channel = FakeChannel::new(&metadata, packets);

        let result = TransferEngine::receive(Cursor::new(Vec::new()), &mut channel);

        assert_eq!(result.unwrap().into_inner(), data);

        let ack_count = channel
            .sent_controls
            .iter()
            .filter(|message| matches!(message, ControlMessage::Ack { sequence: 0, .. }))
            .count();

        assert_eq!(ack_count, 2);
    }

    #[test]
    fn nacks_invalid_packet_then_accepts_retry() {
        let data = b"abcd";
        let metadata = make_metadata(data, 2);

        let packets = vec![packet(0, b"x"), packet(0, b"ab"), packet(1, b"cd")];

        let mut channel = FakeChannel::new(&metadata, packets);

        let result = TransferEngine::receive(Cursor::new(Vec::new()), &mut channel);

        assert_eq!(result.unwrap().into_inner(), data);

        assert!(has_control(&channel, |message| {
            matches!(
                message,
                ControlMessage::Nack {
                    transfer_id,
                    sequence: 0,
                    reason: NackReason::InvalidChunk,
                } if *transfer_id == TRANSFER_ID
            )
        }));
    }

    #[test]
    fn aborts_when_hash_mismatches() {
        let data = b"abcd";
        let mut metadata = make_metadata(data, 2);

        metadata.sha256 = [0xFF; 32];

        let packets = vec![packet(0, b"ab"), packet(1, b"cd")];

        let mut channel = FakeChannel::new(&metadata, packets);

        let result = TransferEngine::receive(Cursor::new(Vec::new()), &mut channel);

        assert!(matches!(
            result,
            Err(TransferEngineError::Receiver(
                sdt_core::receiver::ReceiverError::HashMismatch
            ))
        ));

        assert!(has_control(&channel, |message| {
            matches!(
                message,
                ControlMessage::TransferAbort {
                    transfer_id,
                    reason,
                } if *transfer_id == TRANSFER_ID
                    && *reason == NackReason::HashMismatch as u16
            )
        }));

        assert!(!has_control(&channel, |message| {
            matches!(message, ControlMessage::TransferComplete { .. })
        }));
    }
}
