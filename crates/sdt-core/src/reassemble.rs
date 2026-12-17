use crate::chunk::Chunk;

use std::collections::HashSet;
use std::io::{self, Read, Seek, SeekFrom, Write};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkStatus {
    Received,
    Duplicate,
}

#[derive(Debug)]
pub enum ReassemblyError {
    Io(io::Error),
    InvalidChunkSize,
    InvalidSequence,
    InvalidOffset,
    InvalidLength,
    InvalidLastFlag,
    ConflictingDuplicate,
    MissingChunks,
}

impl From<io::Error> for ReassemblyError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl std::fmt::Display for ReassemblyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::InvalidChunkSize => write!(f, "Invalid chunk size"),
            Self::InvalidSequence => write!(f, "Invalid chunk sequence"),
            Self::InvalidOffset => write!(f, "Invalid chunk offset"),
            Self::InvalidLength => write!(f, "Invalid chunk length"),
            Self::InvalidLastFlag => write!(f, "Invalid final chunk flag"),
            Self::ConflictingDuplicate => {
                write!(f, "Duplicate chunk contains different data")
            }
            Self::MissingChunks => write!(f, "Some chunks are missing"),
        }
    }
}

impl std::error::Error for ReassemblyError {}

/// Reassembles chunks into their original byte positions.
pub struct Reassembler<W: Read + Write + Seek> {
    writer: W,
    expected_size: u64,
    chunk_size: usize,
    total_chunks: u64,
    received: HashSet<u64>,
}

impl<W: Read + Write + Seek> Reassembler<W> {
    pub fn new(writer: W, expected_size: u64, chunk_size: usize) -> Result<Self, ReassemblyError> {
        if chunk_size == 0 {
            return Err(ReassemblyError::InvalidChunkSize);
        }

        let size = chunk_size as u64;

        let total_chunks = expected_size / size + u64::from(!expected_size.is_multiple_of(size));

        Ok(Self {
            writer,
            expected_size,
            chunk_size,
            total_chunks,
            received: HashSet::new(),
        })
    }

    pub fn push_chunk(&mut self, chunk: &Chunk) -> Result<ChunkStatus, ReassemblyError> {
        if chunk.sequence >= self.total_chunks {
            return Err(ReassemblyError::InvalidSequence);
        }

        let expected_offset = chunk
            .sequence
            .checked_mul(self.chunk_size as u64)
            .ok_or(ReassemblyError::InvalidOffset)?;

        if chunk.offset != expected_offset {
            return Err(ReassemblyError::InvalidOffset);
        }

        let remaining = self.expected_size - expected_offset;

        let expected_length = remaining.min(self.chunk_size as u64) as usize;

        if chunk.data.len() != expected_length {
            return Err(ReassemblyError::InvalidLength);
        }

        let expected_last = chunk.sequence + 1 == self.total_chunks;

        if chunk.is_last != expected_last {
            return Err(ReassemblyError::InvalidLastFlag);
        }

        if self.received.contains(&chunk.sequence) {
            self.writer.seek(SeekFrom::Start(chunk.offset))?;

            let mut existing = vec![0u8; expected_length];

            self.writer.read_exact(&mut existing)?;

            if existing == chunk.data {
                return Ok(ChunkStatus::Duplicate);
            }

            return Err(ReassemblyError::ConflictingDuplicate);
        }

        self.writer.seek(SeekFrom::Start(chunk.offset))?;
        self.writer.write_all(&chunk.data)?;

        self.received.insert(chunk.sequence);

        Ok(ChunkStatus::Received)
    }

    pub fn received_count(&self) -> u64 {
        self.received.len() as u64
    }

    pub fn total_chunks(&self) -> u64 {
        self.total_chunks
    }

    pub fn is_complete(&self) -> bool {
        self.received.len() as u64 == self.total_chunks
    }

    pub fn missing_sequences(&self) -> Vec<u64> {
        (0..self.total_chunks)
            .filter(|sequence| !self.received.contains(sequence))
            .collect()
    }

    pub fn finish(mut self) -> Result<W, ReassemblyError> {
        if !self.is_complete() {
            return Err(ReassemblyError::MissingChunks);
        }

        self.writer.flush()?;
        self.writer.seek(SeekFrom::Start(0))?;

        Ok(self.writer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn make_chunk(sequence: u64, offset: u64, data: Vec<u8>, is_last: bool) -> Chunk {
        Chunk {
            sequence,
            offset,
            data,
            is_last,
        }
    }

    #[test]
    fn reassembles_chunks_in_order() {
        let mut receiver = Reassembler::new(Cursor::new(Vec::new()), 10, 4).unwrap();

        receiver
            .push_chunk(&make_chunk(0, 0, vec![1, 2, 3, 4], false))
            .unwrap();

        receiver
            .push_chunk(&make_chunk(1, 4, vec![5, 6, 7, 8], false))
            .unwrap();

        receiver
            .push_chunk(&make_chunk(2, 8, vec![9, 10], true))
            .unwrap();

        let result = receiver.finish().unwrap().into_inner();

        assert_eq!(result, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    }

    #[test]
    fn supports_out_of_order_chunks() {
        let mut receiver = Reassembler::new(Cursor::new(Vec::new()), 10, 4).unwrap();

        receiver
            .push_chunk(&make_chunk(2, 8, vec![9, 10], true))
            .unwrap();

        receiver
            .push_chunk(&make_chunk(0, 0, vec![1, 2, 3, 4], false))
            .unwrap();

        receiver
            .push_chunk(&make_chunk(1, 4, vec![5, 6, 7, 8], false))
            .unwrap();

        let result = receiver.finish().unwrap().into_inner();

        assert_eq!(result, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    }

    #[test]
    fn accepts_identical_duplicate() {
        let mut receiver = Reassembler::new(Cursor::new(Vec::new()), 4, 4).unwrap();

        let chunk = make_chunk(0, 0, vec![1, 2, 3, 4], true);

        assert_eq!(receiver.push_chunk(&chunk).unwrap(), ChunkStatus::Received);

        assert_eq!(receiver.push_chunk(&chunk).unwrap(), ChunkStatus::Duplicate);
    }

    #[test]
    fn rejects_conflicting_duplicate() {
        let mut receiver = Reassembler::new(Cursor::new(Vec::new()), 4, 4).unwrap();

        receiver
            .push_chunk(&make_chunk(0, 0, vec![1, 2, 3, 4], true))
            .unwrap();

        let conflicting = make_chunk(0, 0, vec![4, 3, 2, 1], true);

        assert!(matches!(
            receiver.push_chunk(&conflicting),
            Err(ReassemblyError::ConflictingDuplicate)
        ));
    }

    #[test]
    fn detects_missing_chunks() {
        let mut receiver = Reassembler::new(Cursor::new(Vec::new()), 8, 4).unwrap();

        receiver
            .push_chunk(&make_chunk(0, 0, vec![1, 2, 3, 4], false))
            .unwrap();

        assert!(!receiver.is_complete());
        assert_eq!(receiver.missing_sequences(), vec![1]);

        assert!(matches!(
            receiver.finish(),
            Err(ReassemblyError::MissingChunks)
        ));
    }

    #[test]
    fn handles_empty_file() {
        let receiver = Reassembler::new(Cursor::new(Vec::new()), 0, 4096).unwrap();

        assert!(receiver.is_complete());

        let result = receiver.finish().unwrap().into_inner();

        assert!(result.is_empty());
    }

    #[test]
    fn rejects_invalid_offset() {
        let mut receiver = Reassembler::new(Cursor::new(Vec::new()), 4, 4).unwrap();

        let chunk = make_chunk(0, 1, vec![1, 2, 3, 4], true);

        assert!(matches!(
            receiver.push_chunk(&chunk),
            Err(ReassemblyError::InvalidOffset)
        ));
    }

    #[test]
    fn rejects_invalid_length() {
        let mut receiver = Reassembler::new(Cursor::new(Vec::new()), 4, 4).unwrap();

        let chunk = make_chunk(0, 0, vec![1, 2], true);

        assert!(matches!(
            receiver.push_chunk(&chunk),
            Err(ReassemblyError::InvalidLength)
        ));
    }
}
