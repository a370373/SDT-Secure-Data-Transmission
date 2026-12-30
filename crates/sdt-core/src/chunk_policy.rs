use std::io;

/// Generic chunk sizing policy supplied by a transport adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkPolicy {
    /// Chunk size may be any positive value up to the specified maximum.
    Maximum(usize),

    /// Metadata must declare this exact chunk size.
    /// The final data chunk may naturally contain fewer bytes.
    Fixed(usize),
}

impl ChunkPolicy {
    /// Chunk size to use when constructing a Sender.
    pub fn chunk_size(self) -> io::Result<usize> {
        let size = match self {
            Self::Maximum(size) | Self::Fixed(size) => size,
        };

        if size == 0 || size > u32::MAX as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid chunk policy size",
            ));
        }

        Ok(size)
    }

    /// Validate a chunk size declared in transfer metadata.
    pub fn validate(self, chunk_size: usize) -> bool {
        if chunk_size == 0 {
            return false;
        }

        match self {
            Self::Maximum(maximum) => maximum > 0 && chunk_size <= maximum,
            Self::Fixed(expected) => expected > 0 && chunk_size == expected,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maximum_policy_accepts_smaller_chunks() {
        let policy = ChunkPolicy::Maximum(4096);
        assert!(policy.validate(4096));
        assert!(policy.validate(256));
        assert!(!policy.validate(4097));
        assert!(!policy.validate(0));
    }

    #[test]
    fn fixed_policy_requires_exact_metadata_size() {
        let policy = ChunkPolicy::Fixed(256);
        assert!(policy.validate(256));
        assert!(!policy.validate(255));
        assert!(!policy.validate(257));
        assert!(!policy.validate(0));
    }

    #[test]
    fn rejects_zero_policy_size() {
        assert!(ChunkPolicy::Maximum(0).chunk_size().is_err());
        assert!(ChunkPolicy::Fixed(0).chunk_size().is_err());
    }
}
