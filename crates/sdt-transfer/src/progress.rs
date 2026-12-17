/// A snapshot of transport-independent file transfer progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferProgress {
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub total_chunks: u64,
    pub completed_chunks: u64,
}

/// Events emitted by the common transfer engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferProgressEvent {
    Started(TransferProgress),

    Updated(TransferProgress),

    Retransmitting {
        progress: TransferProgress,
        sequence: u64,
        attempts: u32,
        reason: String,
    },

    Verifying(TransferProgress),

    Completed(TransferProgress),
}
