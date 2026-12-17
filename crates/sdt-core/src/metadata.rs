use crate::chunk::DEFAULT_CHUNK_SIZE;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferMetadata {
    pub file_size: u64,
    pub chunk_size: u32,
    pub total_chunks: u64,
    pub sha256: [u8; 32],
}

impl TransferMetadata {
    pub fn from_path<P: AsRef<Path>>(path: P, chunk_size: u32) -> io::Result<Self> {
        let file = File::open(path)?;
        let file_size = file.metadata()?.len();

        Self::from_reader(file, file_size, chunk_size)
    }

    pub fn from_path_default<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        Self::from_path(path, DEFAULT_CHUNK_SIZE as u32)
    }

    pub fn from_reader<R: Read>(
        mut reader: R,
        expected_size: u64,
        chunk_size: u32,
    ) -> io::Result<Self> {
        if chunk_size == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "chunk_size cannot be zero",
            ));
        }

        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        let mut actual_size = 0u64;

        loop {
            let count = reader.read(&mut buffer)?;

            if count == 0 {
                break;
            }

            actual_size = actual_size
                .checked_add(count as u64)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "file size overflow"))?;

            hasher.update(&buffer[..count]);
        }

        if actual_size != expected_size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "actual file size does not match expected size",
            ));
        }

        let sha256: [u8; 32] = hasher.finalize().into();

        let total_chunks = Self::calculate_chunk_count(actual_size, chunk_size);

        Ok(Self {
            file_size: actual_size,
            chunk_size,
            total_chunks,
            sha256,
        })
    }

    pub fn calculate_chunk_count(file_size: u64, chunk_size: u32) -> u64 {
        if chunk_size == 0 {
            return 0;
        }

        let size = chunk_size as u64;

        file_size / size + u64::from(!file_size.is_multiple_of(size))
    }

    pub fn validate(&self) -> io::Result<()> {
        if self.chunk_size == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid chunk size",
            ));
        }

        let expected_chunks = Self::calculate_chunk_count(self.file_size, self.chunk_size);

        if self.total_chunks != expected_chunks {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid total chunk count",
            ));
        }

        Ok(())
    }

    pub fn matches_path<P: AsRef<Path>>(&self, path: P) -> io::Result<bool> {
        let file = File::open(path)?;

        if file.metadata()?.len() != self.file_size {
            return Ok(false);
        }

        let actual = Self::from_reader(file, self.file_size, self.chunk_size)?;

        Ok(actual.sha256 == self.sha256)
    }

    pub fn hash_hex(&self) -> String {
        self.sha256
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn calculates_chunk_count() {
        assert_eq!(TransferMetadata::calculate_chunk_count(9000, 4096), 3);
    }

    #[test]
    fn calculates_exact_chunk_count() {
        assert_eq!(TransferMetadata::calculate_chunk_count(8192, 4096), 2);
    }

    #[test]
    fn handles_empty_file() {
        assert_eq!(TransferMetadata::calculate_chunk_count(0, 4096), 0);
    }

    #[test]
    fn rejects_zero_chunk_size() {
        let result = TransferMetadata::from_reader(Cursor::new(b"test"), 4, 0);

        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn creates_metadata_from_reader() {
        let data = b"SDT Secure Data Transmission";

        let metadata =
            TransferMetadata::from_reader(Cursor::new(data), data.len() as u64, 8).unwrap();

        assert_eq!(metadata.file_size, data.len() as u64);
        assert_eq!(metadata.chunk_size, 8);
        assert_eq!(metadata.total_chunks, 4);
        assert_eq!(metadata.sha256, crate::sha256_bytes(data));
    }

    #[test]
    fn validates_metadata() {
        let data = b"SDT";

        let metadata =
            TransferMetadata::from_reader(Cursor::new(data), data.len() as u64, 2).unwrap();

        assert!(metadata.validate().is_ok());
    }

    #[test]
    fn rejects_incorrect_chunk_count() {
        let metadata = TransferMetadata {
            file_size: 9000,
            chunk_size: 4096,
            total_chunks: 1,
            sha256: [0u8; 32],
        };

        assert!(metadata.validate().is_err());
    }

    #[test]
    fn rejects_incorrect_expected_size() {
        let result = TransferMetadata::from_reader(Cursor::new(b"actual data"), 100, 4096);

        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn produces_sha256_hex() {
        let metadata = TransferMetadata::from_reader(Cursor::new(b"SDT"), 3, 4096).unwrap();

        assert_eq!(metadata.hash_hex().len(), 64);
    }
}
