use crate::chunk::Chunk;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Retry queue configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryConfig {
    /// Maximum transmission attempts, including the first attempt.
    pub max_attempts: u32,

    /// Maximum number of chunks waiting for ACK.
    pub max_in_flight: usize,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_attempts: 5,
            max_in_flight: 32,
        }
    }
}

/// Errors produced by the retry queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetryError {
    InvalidConfig,
    WindowFull,
    DuplicateSequence,
    UnknownSequence,
    AttemptsExhausted,
}

impl std::fmt::Display for RetryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidConfig => write!(f, "invalid retry configuration"),
            Self::WindowFull => write!(f, "retry window is full"),
            Self::DuplicateSequence => write!(f, "duplicate chunk sequence"),
            Self::UnknownSequence => write!(f, "unknown chunk sequence"),
            Self::AttemptsExhausted => write!(f, "maximum retry attempts exhausted"),
        }
    }
}

impl std::error::Error for RetryError {}

#[derive(Debug)]
struct PendingChunk {
    chunk: Arc<Chunk>,
    attempts: u32,
}

/// Manages chunks that have been transmitted but not yet acknowledged.
///
/// This component is transport-independent.
/// It does not handle timers or authenticate ACK/NACK messages.
#[derive(Debug)]
pub struct RetryQueue {
    config: RetryConfig,
    pending: BTreeMap<u64, PendingChunk>,
}

impl RetryQueue {
    /// Create a retry queue with the supplied configuration.
    pub fn new(config: RetryConfig) -> Result<Self, RetryError> {
        if config.max_attempts == 0 || config.max_in_flight == 0 {
            return Err(RetryError::InvalidConfig);
        }

        Ok(Self {
            config,
            pending: BTreeMap::new(),
        })
    }

    /// Create a queue with default limits.
    pub fn with_defaults() -> Self {
        Self::new(RetryConfig::default()).expect("default retry configuration is valid")
    }

    /// Register a chunk after its first transmission.
    ///
    /// The first transmission counts as attempt 1.
    pub fn track(&mut self, chunk: Chunk) -> Result<(), RetryError> {
        let sequence = chunk.sequence;

        if self.pending.contains_key(&sequence) {
            return Err(RetryError::DuplicateSequence);
        }

        if self.pending.len() >= self.config.max_in_flight {
            return Err(RetryError::WindowFull);
        }

        self.pending.insert(
            sequence,
            PendingChunk {
                chunk: Arc::new(chunk),
                attempts: 1,
            },
        );

        Ok(())
    }

    /// Get a shared reference to a pending chunk without changing its retry count.
    pub fn get_pending(&self, sequence: u64) -> Option<Arc<Chunk>> {
        self.pending
            .get(&sequence)
            .map(|pending| Arc::clone(&pending.chunk))
    }

    /// Process an authenticated ACK.
    ///
    /// Returns true if a pending chunk was removed.
    /// Repeated ACKs return false.
    pub fn ack(&mut self, sequence: u64) -> bool {
        self.pending.remove(&sequence).is_some()
    }

    /// Request retransmission of a specific chunk.
    ///
    /// Increments the attempt counter and returns the original chunk.
    pub fn request_retry(&mut self, sequence: u64) -> Result<Arc<Chunk>, RetryError> {
        let pending = self
            .pending
            .get_mut(&sequence)
            .ok_or(RetryError::UnknownSequence)?;

        if pending.attempts >= self.config.max_attempts {
            return Err(RetryError::AttemptsExhausted);
        }

        pending.attempts += 1;

        Ok(Arc::clone(&pending.chunk))
    }

    /// Number of chunks currently waiting for ACK.
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// Whether there are no pending chunks.
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Return pending sequence numbers in ascending order.
    pub fn pending_sequences(&self) -> Vec<u64> {
        self.pending.keys().copied().collect()
    }

    /// Return the transmission attempt count for a sequence.
    pub fn attempts(&self, sequence: u64) -> Option<u32> {
        self.pending.get(&sequence).map(|item| item.attempts)
    }

    /// Return the active configuration.
    pub fn config(&self) -> RetryConfig {
        self.config
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_chunk(sequence: u64) -> Chunk {
        Chunk {
            sequence,
            offset: sequence * 4,
            data: vec![1, 2, 3, 4],
            is_last: false,
        }
    }

    #[test]
    fn tracks_first_transmission() {
        let mut queue = RetryQueue::with_defaults();

        queue.track(make_chunk(0)).unwrap();

        assert_eq!(queue.pending_count(), 1);
        assert_eq!(queue.attempts(0), Some(1));
    }

    #[test]
    fn ack_removes_pending_chunk() {
        let mut queue = RetryQueue::with_defaults();

        queue.track(make_chunk(0)).unwrap();

        assert!(queue.ack(0));
        assert!(!queue.ack(0));
        assert!(queue.is_empty());
    }

    #[test]
    fn rejects_full_window() {
        let config = RetryConfig {
            max_attempts: 5,
            max_in_flight: 2,
        };

        let mut queue = RetryQueue::new(config).unwrap();

        queue.track(make_chunk(0)).unwrap();
        queue.track(make_chunk(1)).unwrap();

        assert_eq!(queue.track(make_chunk(2)), Err(RetryError::WindowFull));
    }

    #[test]
    fn rejects_duplicate_sequence() {
        let mut queue = RetryQueue::with_defaults();

        queue.track(make_chunk(7)).unwrap();

        assert_eq!(
            queue.track(make_chunk(7)),
            Err(RetryError::DuplicateSequence)
        );
    }

    #[test]
    fn retries_original_chunk() {
        let mut queue = RetryQueue::with_defaults();

        queue.track(make_chunk(3)).unwrap();

        let retry = queue.request_retry(3).unwrap();

        assert_eq!(retry.sequence, 3);
        assert_eq!(retry.offset, 12);
        assert_eq!(retry.data, vec![1, 2, 3, 4]);
        assert_eq!(queue.attempts(3), Some(2));
    }

    #[test]
    fn stops_after_maximum_attempts() {
        let config = RetryConfig {
            max_attempts: 3,
            max_in_flight: 4,
        };

        let mut queue = RetryQueue::new(config).unwrap();

        queue.track(make_chunk(0)).unwrap();

        // Attempt 1 was the original transmission.
        queue.request_retry(0).unwrap(); // Attempt 2
        queue.request_retry(0).unwrap(); // Attempt 3

        assert_eq!(queue.request_retry(0), Err(RetryError::AttemptsExhausted));

        assert_eq!(queue.attempts(0), Some(3));
    }

    #[test]
    fn rejects_unknown_sequence() {
        let mut queue = RetryQueue::with_defaults();

        assert_eq!(queue.request_retry(999), Err(RetryError::UnknownSequence));
    }

    #[test]
    fn returns_sorted_sequences() {
        let mut queue = RetryQueue::with_defaults();

        queue.track(make_chunk(9)).unwrap();
        queue.track(make_chunk(2)).unwrap();
        queue.track(make_chunk(5)).unwrap();

        assert_eq!(queue.pending_sequences(), vec![2, 5, 9]);
    }

    #[test]
    fn rejects_invalid_configuration() {
        assert_eq!(
            RetryQueue::new(RetryConfig {
                max_attempts: 0,
                max_in_flight: 32,
            })
            .err(),
            Some(RetryError::InvalidConfig)
        );

        assert_eq!(
            RetryQueue::new(RetryConfig {
                max_attempts: 5,
                max_in_flight: 0,
            })
            .err(),
            Some(RetryError::InvalidConfig)
        );
    }
}
