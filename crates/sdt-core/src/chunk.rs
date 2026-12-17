use std::io::{self, Read};

/// Default raw data chunk size.
pub const DEFAULT_CHUNK_SIZE: usize = 4096;

/// A single piece of file data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    /// Chunk sequence number.
    pub sequence: u64,

    /// Original file byte offset.
    pub offset: u64,

    /// Raw file bytes.
    pub data: Vec<u8>,

    /// Whether this is the final chunk.
    pub is_last: bool,
}

/// Streaming file chunk reader.
///
/// Reads data incrementally without loading the entire file
/// into memory.
pub struct ChunkReader<R: Read> {
    reader: R,
    chunk_size: usize,
    sequence: u64,
    offset: u64,
    pending: Option<u8>,
    finished: bool,
}

impl<R: Read> ChunkReader<R> {
    /// Create a new chunk reader.
    pub fn new(reader: R, chunk_size: usize) -> io::Result<Self> {
        if chunk_size == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "chunk size must be greater than zero",
            ));
        }

        Ok(Self {
            reader,
            chunk_size,
            sequence: 0,
            offset: 0,
            pending: None,
            finished: false,
        })
    }

    /// Read the next chunk.
    ///
    /// Returns None when the input reaches EOF.
    pub fn next_chunk(&mut self) -> io::Result<Option<Chunk>> {
        if self.finished {
            return Ok(None);
        }

        let mut data = Vec::with_capacity(self.chunk_size);

        if let Some(byte) = self.pending.take() {
            data.push(byte);
        }

        while data.len() < self.chunk_size {
            let mut buffer = [0u8; 1];

            match self.reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(_) => data.push(buffer[0]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    continue;
                }
                Err(error) => return Err(error),
            }
        }

        if data.is_empty() {
            self.finished = true;
            return Ok(None);
        }

        // Look ahead by one byte to determine whether this
        // chunk is the final chunk.
        let is_last = if data.len() < self.chunk_size {
            true
        } else {
            let mut buffer = [0u8; 1];

            loop {
                match self.reader.read(&mut buffer) {
                    Ok(0) => break true,
                    Ok(_) => {
                        self.pending = Some(buffer[0]);
                        break false;
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
        };

        let chunk = Chunk {
            sequence: self.sequence,
            offset: self.offset,
            data,
            is_last,
        };

        self.sequence += 1;
        self.offset += chunk.data.len() as u64;

        if is_last {
            self.finished = true;
        }

        Ok(Some(chunk))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn splits_data_into_chunks() {
        let input = vec![0xAB; 9000];
        let mut reader = ChunkReader::new(Cursor::new(input), 4096).unwrap();

        let first = reader.next_chunk().unwrap().unwrap();
        let second = reader.next_chunk().unwrap().unwrap();
        let third = reader.next_chunk().unwrap().unwrap();

        assert_eq!(first.data.len(), 4096);
        assert_eq!(second.data.len(), 4096);
        assert_eq!(third.data.len(), 808);

        assert_eq!(first.sequence, 0);
        assert_eq!(second.sequence, 1);
        assert_eq!(third.sequence, 2);

        assert_eq!(first.offset, 0);
        assert_eq!(second.offset, 4096);
        assert_eq!(third.offset, 8192);

        assert!(!first.is_last);
        assert!(!second.is_last);
        assert!(third.is_last);

        assert!(reader.next_chunk().unwrap().is_none());
    }

    #[test]
    fn handles_empty_input() {
        let mut reader = ChunkReader::new(Cursor::new(Vec::<u8>::new()), 4096).unwrap();

        assert!(reader.next_chunk().unwrap().is_none());
    }

    #[test]
    fn handles_exact_chunk_size() {
        let input = vec![0x55; 4096];
        let mut reader = ChunkReader::new(Cursor::new(input), 4096).unwrap();

        let chunk = reader.next_chunk().unwrap().unwrap();

        assert_eq!(chunk.data.len(), 4096);
        assert!(chunk.is_last);
        assert!(reader.next_chunk().unwrap().is_none());
    }

    #[test]
    fn handles_small_input() {
        let input = vec![1, 2, 3, 4, 5];
        let mut reader = ChunkReader::new(Cursor::new(input.clone()), 4096).unwrap();

        let chunk = reader.next_chunk().unwrap().unwrap();

        assert_eq!(chunk.data, input);
        assert!(chunk.is_last);
    }

    #[test]
    fn rejects_zero_chunk_size() {
        let result = ChunkReader::new(Cursor::new(vec![1, 2, 3]), 0);

        assert!(result.is_err());
    }

    #[test]
    fn reconstructs_original_bytes() {
        let input: Vec<u8> = (0..=255).cycle().take(12000).collect();

        let mut reader = ChunkReader::new(Cursor::new(input.clone()), 1024).unwrap();

        let mut reconstructed = Vec::new();

        while let Some(chunk) = reader.next_chunk().unwrap() {
            reconstructed.extend_from_slice(&chunk.data);
        }

        assert_eq!(input, reconstructed);
    }
}
