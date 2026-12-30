use crate::chunk::{Chunk, ChunkReader, DEFAULT_CHUNK_SIZE};
use crate::chunk_policy::ChunkPolicy;
use crate::hash::sha256_reader;
use crate::metadata::TransferMetadata;

use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// Read-only file sender.
///
/// The sender never modifies or deletes the original file.
pub struct Sender<R: Read + Seek> {
    chunks: ChunkReader<R>,
    metadata: TransferMetadata,
    hasher: Sha256,
    bytes_read: u64,
    verified: bool,
}

impl<R: Read + Seek> Sender<R> {
    /// Create a sender from an existing readable and seekable source.
    pub fn new(mut reader: R, chunk_size: usize) -> io::Result<Self> {
        if chunk_size == 0 || chunk_size > u32::MAX as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid chunk size",
            ));
        }

        let file_size = reader.seek(SeekFrom::End(0))?;

        reader.seek(SeekFrom::Start(0))?;

        let original_hash = sha256_reader(&mut reader)?;

        reader.seek(SeekFrom::Start(0))?;

        let metadata = TransferMetadata {
            file_size,
            chunk_size: chunk_size as u32,
            total_chunks: TransferMetadata::calculate_chunk_count(file_size, chunk_size as u32),
            sha256: original_hash,
        };

        metadata.validate()?;

        let chunks = ChunkReader::new(reader, chunk_size)?;

        Ok(Self {
            chunks,
            metadata,
            hasher: Sha256::new(),
            bytes_read: 0,
            verified: false,
        })
    }

    /// Create a sender using a transport-provided chunk policy.
    pub fn new_with_policy(reader: R, policy: ChunkPolicy) -> io::Result<Self> {
        Self::new(reader, policy.chunk_size()?)
    }

    /// Open a file in read-only mode using a transport-provided policy.
    pub fn from_path_with_policy<P: AsRef<Path>>(
        path: P,
        policy: ChunkPolicy,
    ) -> io::Result<Sender<File>> {
        Self::from_path(path, policy.chunk_size()?)
    }

    /// Open a file in read-only mode.
    pub fn from_path<P: AsRef<Path>>(path: P, chunk_size: usize) -> io::Result<Sender<File>> {
        let file = OpenOptions::new().read(true).open(path)?;

        Sender::new(file, chunk_size)
    }

    /// Open a file using the default chunk size.
    pub fn from_path_default<P: AsRef<Path>>(path: P) -> io::Result<Sender<File>> {
        Self::from_path(path, DEFAULT_CHUNK_SIZE)
    }

    /// Return the transfer metadata.
    pub fn metadata(&self) -> &TransferMetadata {
        &self.metadata
    }

    /// Read the next chunk.
    ///
    /// Returns an error if the source data changed during reading.
    /// The caller must read until None to complete verification.
    pub fn next_chunk(&mut self) -> io::Result<Option<Chunk>> {
        if self.verified {
            return Ok(None);
        }

        match self.chunks.next_chunk()? {
            Some(chunk) => {
                self.bytes_read = self
                    .bytes_read
                    .checked_add(chunk.data.len() as u64)
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "transferred size overflow")
                    })?;

                self.hasher.update(&chunk.data);

                Ok(Some(chunk))
            }

            None => {
                self.verified = true;

                let actual_hash: [u8; 32] = self.hasher.clone().finalize().into();

                if self.bytes_read != self.metadata.file_size {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "source file size changed during reading",
                    ));
                }

                if actual_hash != self.metadata.sha256 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "source file content changed during reading",
                    ));
                }

                Ok(None)
            }
        }
    }

    /// Whether the complete source has been read and verified.
    pub fn is_verified(&self) -> bool {
        self.verified
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn reads_data_in_chunks() {
        let data = vec![0xAB; 9000];

        let mut sender = Sender::new(Cursor::new(data), 4096).unwrap();

        let first = sender.next_chunk().unwrap().unwrap();
        let second = sender.next_chunk().unwrap().unwrap();
        let third = sender.next_chunk().unwrap().unwrap();

        assert_eq!(first.data.len(), 4096);
        assert_eq!(second.data.len(), 4096);
        assert_eq!(third.data.len(), 808);

        assert_eq!(first.sequence, 0);
        assert_eq!(second.sequence, 1);
        assert_eq!(third.sequence, 2);

        assert!(!first.is_last);
        assert!(!second.is_last);
        assert!(third.is_last);
    }

    #[test]
    fn preserves_original_bytes() {
        let original: Vec<u8> = (0..=255).cycle().take(12000).collect();

        let mut sender = Sender::new(Cursor::new(original.clone()), 1024).unwrap();

        let mut reconstructed = Vec::new();

        while let Some(chunk) = sender.next_chunk().unwrap() {
            reconstructed.extend_from_slice(&chunk.data);
        }

        assert_eq!(original, reconstructed);
        assert!(sender.is_verified());
    }

    #[test]
    fn exposes_correct_metadata() {
        let data = b"SDT Sender Test";

        let sender = Sender::new(Cursor::new(data), 4).unwrap();

        let metadata = sender.metadata();

        assert_eq!(metadata.file_size, data.len() as u64);
        assert_eq!(metadata.chunk_size, 4);
        assert_eq!(metadata.total_chunks, 4);
        assert_eq!(metadata.sha256, crate::sha256_bytes(data));
    }

    #[test]
    fn handles_empty_file() {
        let mut sender = Sender::new(Cursor::new(Vec::<u8>::new()), 4096).unwrap();

        assert!(sender.next_chunk().unwrap().is_none());
        assert!(sender.is_verified());
    }

    #[test]
    fn rejects_zero_chunk_size() {
        let result = Sender::new(Cursor::new(b"test"), 0);

        assert!(result.is_err());
    }

    #[test]
    fn rejects_chunk_size_overflow() {
        let result = Sender::new(Cursor::new(b"test"), u32::MAX as usize + 1);

        assert!(result.is_err());
    }

    #[test]
    fn verifies_after_all_chunks_are_read() {
        let data = b"Verification test";

        let mut sender = Sender::new(Cursor::new(data), 5).unwrap();

        assert!(!sender.is_verified());

        while sender.next_chunk().unwrap().is_some() {}

        assert!(sender.is_verified());
        assert!(sender.next_chunk().unwrap().is_none());
    }
}
