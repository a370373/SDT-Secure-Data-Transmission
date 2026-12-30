//! SDT Core
//!
//! Transport-independent file transfer engine.

pub mod chunk;
pub mod chunk_policy;
pub use chunk_policy::ChunkPolicy;
pub mod reassemble;

pub use chunk::{Chunk, ChunkReader, DEFAULT_CHUNK_SIZE};

pub use reassemble::{ChunkStatus, Reassembler, ReassemblyError};

pub mod hash;
pub use hash::{hash_to_hex, sha256_bytes, sha256_file, sha256_reader};
pub mod metadata;
pub use metadata::TransferMetadata;
pub mod sender;
pub use sender::Sender;
pub mod receiver;
pub use receiver::Receiver;

pub mod retry;
pub use retry::{RetryConfig, RetryError, RetryQueue};
