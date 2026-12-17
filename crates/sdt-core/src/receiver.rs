use crate::chunk::Chunk;
use crate::hash::sha256_reader;
use crate::metadata::TransferMetadata;
use crate::reassemble::{ChunkStatus, Reassembler, ReassemblyError};

use std::io::{self, Read, Seek, SeekFrom, Write};

#[derive(Debug)]
pub enum ReceiverError {
    Io(io::Error),
    Reassembly(ReassemblyError),
    HashMismatch,
}

impl From<io::Error> for ReceiverError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<ReassemblyError> for ReceiverError {
    fn from(error: ReassemblyError) -> Self {
        Self::Reassembly(error)
    }
}

impl std::fmt::Display for ReceiverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::Reassembly(error) => write!(f, "Reassembly error: {error}"),
            Self::HashMismatch => write!(f, "SHA-256 verification failed"),
        }
    }
}

impl std::error::Error for ReceiverError {}

/// Transport-independent file receiver.
///
/// The receiver reconstructs chunks and verifies the final SHA-256 hash.
/// It does not know whether the chunks arrived through TCP or an optical link.
pub struct Receiver<W: Read + Write + Seek> {
    metadata: TransferMetadata,
    reassembler: Reassembler<W>,
}

impl<W: Read + Write + Seek> Receiver<W> {
    /// Create a receiver using an empty destination writer.
    pub fn new(writer: W, metadata: TransferMetadata) -> Result<Self, ReceiverError> {
        metadata.validate()?;

        let reassembler =
            Reassembler::new(writer, metadata.file_size, metadata.chunk_size as usize)?;

        Ok(Self {
            metadata,
            reassembler,
        })
    }

    /// Return the expected transfer metadata.
    pub fn metadata(&self) -> &TransferMetadata {
        &self.metadata
    }

    /// Receive and validate one chunk.
    pub fn push_chunk(&mut self, chunk: &Chunk) -> Result<ChunkStatus, ReceiverError> {
        Ok(self.reassembler.push_chunk(chunk)?)
    }

    /// Number of successfully received chunks.
    pub fn received_count(&self) -> u64 {
        self.reassembler.received_count()
    }

    /// Expected total number of chunks.
    pub fn total_chunks(&self) -> u64 {
        self.reassembler.total_chunks()
    }

    /// Whether every expected chunk has arrived.
    pub fn is_complete(&self) -> bool {
        self.reassembler.is_complete()
    }

    /// Return the sequence numbers of missing chunks.
    pub fn missing_sequences(&self) -> Vec<u64> {
        self.reassembler.missing_sequences()
    }

    /// Finalize reconstruction and verify the complete file hash.
    ///
    /// The destination writer is returned only after successful verification.
    pub fn finish(self) -> Result<W, ReceiverError> {
        let mut writer = self.reassembler.finish()?;

        writer.seek(SeekFrom::Start(0))?;

        let actual_hash = sha256_reader(&mut writer)?;

        if actual_hash != self.metadata.sha256 {
            return Err(ReceiverError::HashMismatch);
        }

        writer.seek(SeekFrom::Start(0))?;

        Ok(writer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sender::Sender;
    use std::io::Cursor;

    fn create_transfer(
        data: &[u8],
        chunk_size: usize,
    ) -> (Sender<Cursor<Vec<u8>>>, TransferMetadata) {
        let sender = Sender::new(Cursor::new(data.to_vec()), chunk_size).unwrap();

        let metadata = sender.metadata().clone();

        (sender, metadata)
    }

    #[test]
    fn receives_and_reconstructs_file() {
        let original: Vec<u8> = (0..=255).cycle().take(12000).collect();

        let (mut sender, metadata) = create_transfer(&original, 1024);

        let mut receiver = Receiver::new(Cursor::new(Vec::new()), metadata).unwrap();

        while let Some(chunk) = sender.next_chunk().unwrap() {
            receiver.push_chunk(&chunk).unwrap();
        }

        assert!(receiver.is_complete());

        let result = receiver.finish().unwrap().into_inner();

        assert_eq!(result, original);
        assert!(sender.is_verified());
    }

    #[test]
    fn supports_out_of_order_chunks() {
        let data = b"ABCDEFGHIJKL";

        let (mut sender, metadata) = create_transfer(data, 4);

        let first = sender.next_chunk().unwrap().unwrap();
        let second = sender.next_chunk().unwrap().unwrap();
        let third = sender.next_chunk().unwrap().unwrap();

        let mut receiver = Receiver::new(Cursor::new(Vec::new()), metadata).unwrap();

        receiver.push_chunk(&third).unwrap();
        receiver.push_chunk(&first).unwrap();
        receiver.push_chunk(&second).unwrap();

        let result = receiver.finish().unwrap().into_inner();

        assert_eq!(result, data);
    }

    #[test]
    fn detects_missing_chunks() {
        let data = b"ABCDEFGHIJKL";

        let (mut sender, metadata) = create_transfer(data, 4);

        let first = sender.next_chunk().unwrap().unwrap();
        let _second = sender.next_chunk().unwrap().unwrap();

        let mut receiver = Receiver::new(Cursor::new(Vec::new()), metadata).unwrap();

        receiver.push_chunk(&first).unwrap();

        assert!(!receiver.is_complete());
        assert_eq!(receiver.received_count(), 1);
        assert_eq!(receiver.total_chunks(), 3);
        assert_eq!(receiver.missing_sequences(), vec![1, 2]);
    }

    #[test]
    fn accepts_identical_duplicate_chunk() {
        let data = b"ABCD";

        let (mut sender, metadata) = create_transfer(data, 4);

        let chunk = sender.next_chunk().unwrap().unwrap();

        let mut receiver = Receiver::new(Cursor::new(Vec::new()), metadata).unwrap();

        assert_eq!(receiver.push_chunk(&chunk).unwrap(), ChunkStatus::Received);

        assert_eq!(receiver.push_chunk(&chunk).unwrap(), ChunkStatus::Duplicate);

        assert_eq!(receiver.received_count(), 1);
    }

    #[test]
    fn rejects_incorrect_final_hash() {
        let data = b"Original file";

        let (mut sender, mut metadata) = create_transfer(data, 4);

        metadata.sha256 = [0u8; 32];

        let mut receiver = Receiver::new(Cursor::new(Vec::new()), metadata).unwrap();

        while let Some(chunk) = sender.next_chunk().unwrap() {
            receiver.push_chunk(&chunk).unwrap();
        }

        assert!(matches!(
            receiver.finish(),
            Err(ReceiverError::HashMismatch)
        ));
    }

    #[test]
    fn handles_empty_file() {
        let (mut sender, metadata) = create_transfer(b"", 4096);

        let receiver = Receiver::new(Cursor::new(Vec::new()), metadata).unwrap();

        assert!(receiver.is_complete());
        assert_eq!(receiver.total_chunks(), 0);
        assert!(sender.next_chunk().unwrap().is_none());

        let result = receiver.finish().unwrap().into_inner();

        assert!(result.is_empty());
    }

    #[test]
    fn rejects_invalid_metadata() {
        let metadata = TransferMetadata {
            file_size: 100,
            chunk_size: 0,
            total_chunks: 0,
            sha256: [0u8; 32],
        };

        let result = Receiver::new(Cursor::new(Vec::new()), metadata);

        assert!(result.is_err());
    }
}
