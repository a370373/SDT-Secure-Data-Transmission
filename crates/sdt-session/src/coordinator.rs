use sdt_core::{Chunk, RetryConfig, RetryError, RetryQueue};
use sdt_protocol::{ControlMessage, NackReason};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordinatorState {
    Active,
    Completed,
    Aborted { reason: u16 },
}

#[derive(Debug)]
pub enum CoordinatorEvent {
    Acknowledged {
        sequence: u64,
        newly_acked: bool,
    },
    Retransmit {
        sequence: u64,
        chunk: Arc<Chunk>,
        attempts: u32,
        reason: NackReason,
    },
    Completed,
    Aborted {
        reason: u16,
    },
}

#[derive(Debug)]
pub enum CoordinatorError {
    Retry(RetryError),
    TransferIdMismatch,
    UnexpectedControlMessage,
    InvalidState,
    HashMismatch,
    PendingChunks,
}

impl From<RetryError> for CoordinatorError {
    fn from(error: RetryError) -> Self {
        Self::Retry(error)
    }
}

/// Transport-independent transfer state coordinator.
///
/// Authentication and decryption must be completed by the Session
/// layer before a ControlMessage reaches this coordinator.
pub struct SessionTransferCoordinator {
    transfer_id: [u8; 16],
    expected_sha256: [u8; 32],
    retry_queue: RetryQueue,
    state: CoordinatorState,
}

impl SessionTransferCoordinator {
    pub fn new(
        transfer_id: [u8; 16],
        expected_sha256: [u8; 32],
        retry_config: RetryConfig,
    ) -> Result<Self, CoordinatorError> {
        Ok(Self {
            transfer_id,
            expected_sha256,
            retry_queue: RetryQueue::new(retry_config)?,
            state: CoordinatorState::Active,
        })
    }

    /// Register a chunk before handing it to the transport.
    /// This avoids an ACK arriving before the chunk is tracked.
    pub fn register_transmitted_chunk(
        &mut self,
        chunk: Chunk,
    ) -> Result<Arc<Chunk>, CoordinatorError> {
        self.ensure_active()?;

        let sequence = chunk.sequence;
        self.retry_queue.track(chunk)?;

        self.retry_queue
            .get_pending(sequence)
            .ok_or(CoordinatorError::InvalidState)
    }

    /// Request retransmission after the transport reports an ACK timeout.
    ///
    /// The transport must only call this when it timed out before
    /// receiving any byte of a new frame.
    pub fn handle_timeout(&mut self, sequence: u64) -> Result<CoordinatorEvent, CoordinatorError> {
        self.ensure_active()?;

        let chunk = self.retry_queue.request_retry(sequence)?;
        let attempts = self
            .retry_queue
            .attempts(sequence)
            .ok_or(CoordinatorError::InvalidState)?;

        Ok(CoordinatorEvent::Retransmit {
            sequence,
            chunk,
            attempts,
            reason: NackReason::MissingChunk,
        })
    }

    /// Process a ControlMessage that has already been authenticated
    /// and decrypted by the Session layer.
    pub fn handle_control(
        &mut self,
        message: &ControlMessage,
    ) -> Result<CoordinatorEvent, CoordinatorError> {
        self.ensure_active()?;

        match message {
            ControlMessage::Ack {
                transfer_id,
                sequence,
            } => {
                self.check_transfer_id(transfer_id)?;

                let newly_acked = self.retry_queue.ack(*sequence);

                Ok(CoordinatorEvent::Acknowledged {
                    sequence: *sequence,
                    newly_acked,
                })
            }

            ControlMessage::Nack {
                transfer_id,
                sequence,
                reason,
            } => {
                self.check_transfer_id(transfer_id)?;

                let chunk = self.retry_queue.request_retry(*sequence)?;
                let attempts = self
                    .retry_queue
                    .attempts(*sequence)
                    .ok_or(CoordinatorError::InvalidState)?;

                Ok(CoordinatorEvent::Retransmit {
                    sequence: *sequence,
                    chunk,
                    attempts,
                    reason: *reason,
                })
            }

            ControlMessage::TransferComplete {
                transfer_id,
                sha256,
            } => {
                self.check_transfer_id(transfer_id)?;

                if sha256 != &self.expected_sha256 {
                    return Err(CoordinatorError::HashMismatch);
                }

                if !self.retry_queue.is_empty() {
                    return Err(CoordinatorError::PendingChunks);
                }

                self.state = CoordinatorState::Completed;
                Ok(CoordinatorEvent::Completed)
            }

            ControlMessage::TransferAbort {
                transfer_id,
                reason,
            } => {
                self.check_transfer_id(transfer_id)?;

                self.state = CoordinatorState::Aborted { reason: *reason };

                Ok(CoordinatorEvent::Aborted { reason: *reason })
            }

            ControlMessage::SessionReady { .. }
            | ControlMessage::TransferStart { .. }
            | ControlMessage::TransferAccepted { .. } => {
                Err(CoordinatorError::UnexpectedControlMessage)
            }
        }
    }

    fn check_transfer_id(&self, received: &[u8; 16]) -> Result<(), CoordinatorError> {
        if received != &self.transfer_id {
            return Err(CoordinatorError::TransferIdMismatch);
        }

        Ok(())
    }

    fn ensure_active(&self) -> Result<(), CoordinatorError> {
        if self.state != CoordinatorState::Active {
            return Err(CoordinatorError::InvalidState);
        }

        Ok(())
    }

    pub fn state(&self) -> CoordinatorState {
        self.state
    }

    pub fn pending_count(&self) -> usize {
        self.retry_queue.pending_count()
    }

    pub fn attempts(&self, sequence: u64) -> Option<u32> {
        self.retry_queue.attempts(sequence)
    }

    pub fn pending_sequences(&self) -> Vec<u64> {
        self.retry_queue.pending_sequences()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(retry_config: RetryConfig) -> SessionTransferCoordinator {
        SessionTransferCoordinator::new([0x11; 16], [0xAA; 32], retry_config).unwrap()
    }

    fn make_chunk(sequence: u64) -> Chunk {
        Chunk {
            sequence,
            offset: sequence * 4,
            data: vec![1, 2, 3, 4],
            is_last: false,
        }
    }

    #[test]
    fn authenticated_ack_removes_pending_chunk() {
        let mut coordinator = setup(RetryConfig::default());

        coordinator
            .register_transmitted_chunk(make_chunk(3))
            .unwrap();

        let message = ControlMessage::Ack {
            transfer_id: [0x11; 16],
            sequence: 3,
        };

        let event = coordinator.handle_control(&message).unwrap();

        assert!(matches!(
            event,
            CoordinatorEvent::Acknowledged {
                sequence: 3,
                newly_acked: true,
            }
        ));

        assert_eq!(coordinator.pending_count(), 0);
    }

    #[test]
    fn duplicate_ack_is_idempotent() {
        let mut coordinator = setup(RetryConfig::default());

        let message = ControlMessage::Ack {
            transfer_id: [0x11; 16],
            sequence: 99,
        };

        let event = coordinator.handle_control(&message).unwrap();

        assert!(matches!(
            event,
            CoordinatorEvent::Acknowledged {
                sequence: 99,
                newly_acked: false,
            }
        ));
    }

    #[test]
    fn nack_returns_original_chunk_for_retransmission() {
        let mut coordinator = setup(RetryConfig::default());

        let original = coordinator
            .register_transmitted_chunk(make_chunk(5))
            .unwrap();

        let message = ControlMessage::Nack {
            transfer_id: [0x11; 16],
            sequence: 5,
            reason: NackReason::InvalidChunk,
        };

        let event = coordinator.handle_control(&message).unwrap();

        match event {
            CoordinatorEvent::Retransmit {
                sequence,
                chunk,
                attempts,
                reason,
            } => {
                assert_eq!(sequence, 5);
                assert!(Arc::ptr_eq(&original, &chunk));
                assert_eq!(attempts, 2);
                assert_eq!(reason, NackReason::InvalidChunk);
            }
            _ => panic!("Expected retransmission event"),
        }
    }

    #[test]
    fn nack_stops_after_retry_limit() {
        let config = RetryConfig {
            max_attempts: 2,
            max_in_flight: 4,
        };

        let mut coordinator = setup(config);

        coordinator
            .register_transmitted_chunk(make_chunk(7))
            .unwrap();

        let first_nack = ControlMessage::Nack {
            transfer_id: [0x11; 16],
            sequence: 7,
            reason: NackReason::MissingChunk,
        };

        coordinator.handle_control(&first_nack).unwrap();
        assert_eq!(coordinator.attempts(7), Some(2));

        let second_nack = ControlMessage::Nack {
            transfer_id: [0x11; 16],
            sequence: 7,
            reason: NackReason::MissingChunk,
        };

        assert!(matches!(
            coordinator.handle_control(&second_nack),
            Err(CoordinatorError::Retry(RetryError::AttemptsExhausted))
        ));
    }

    #[test]
    fn rejects_wrong_transfer_id() {
        let mut coordinator = setup(RetryConfig::default());

        let message = ControlMessage::Ack {
            transfer_id: [0x22; 16],
            sequence: 1,
        };

        assert!(matches!(
            coordinator.handle_control(&message),
            Err(CoordinatorError::TransferIdMismatch)
        ));
    }

    #[test]
    fn completion_requires_matching_hash_and_no_pending_chunks() {
        let mut coordinator = setup(RetryConfig::default());

        let message = ControlMessage::TransferComplete {
            transfer_id: [0x11; 16],
            sha256: [0xAA; 32],
        };

        let event = coordinator.handle_control(&message).unwrap();

        assert!(matches!(event, CoordinatorEvent::Completed));
        assert_eq!(coordinator.state(), CoordinatorState::Completed);
    }

    #[test]
    fn rejects_completion_with_wrong_hash() {
        let mut coordinator = setup(RetryConfig::default());

        let message = ControlMessage::TransferComplete {
            transfer_id: [0x11; 16],
            sha256: [0xBB; 32],
        };

        assert!(matches!(
            coordinator.handle_control(&message),
            Err(CoordinatorError::HashMismatch)
        ));

        assert_eq!(coordinator.state(), CoordinatorState::Active);
    }

    #[test]
    fn rejects_completion_while_chunks_are_pending() {
        let mut coordinator = setup(RetryConfig::default());

        coordinator
            .register_transmitted_chunk(make_chunk(1))
            .unwrap();

        let message = ControlMessage::TransferComplete {
            transfer_id: [0x11; 16],
            sha256: [0xAA; 32],
        };

        assert!(matches!(
            coordinator.handle_control(&message),
            Err(CoordinatorError::PendingChunks)
        ));

        assert_eq!(coordinator.state(), CoordinatorState::Active);
    }

    #[test]
    fn transfer_abort_changes_state() {
        let mut coordinator = setup(RetryConfig::default());

        let message = ControlMessage::TransferAbort {
            transfer_id: [0x11; 16],
            reason: 42,
        };

        let event = coordinator.handle_control(&message).unwrap();

        assert!(matches!(event, CoordinatorEvent::Aborted { reason: 42 }));

        assert_eq!(
            coordinator.state(),
            CoordinatorState::Aborted { reason: 42 }
        );
    }

    #[test]
    fn completed_coordinator_rejects_further_messages() {
        let mut coordinator = setup(RetryConfig::default());

        let complete = ControlMessage::TransferComplete {
            transfer_id: [0x11; 16],
            sha256: [0xAA; 32],
        };

        coordinator.handle_control(&complete).unwrap();

        let later_ack = ControlMessage::Ack {
            transfer_id: [0x11; 16],
            sequence: 1,
        };

        assert!(matches!(
            coordinator.handle_control(&later_ack),
            Err(CoordinatorError::InvalidState)
        ));
    }
}
