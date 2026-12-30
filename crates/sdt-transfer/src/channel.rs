use sdt_core::ChunkPolicy;
use std::fmt;

use sdt_protocol::{ControlMessage, Packet};

#[derive(Debug)]
pub enum ChannelError {
    Timeout,
    Closed,
    Recoverable(String),
    Fatal(String),
}

impl fmt::Display for ChannelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout => write!(f, "transfer channel timeout"),
            Self::Closed => write!(f, "transfer channel closed"),
            Self::Recoverable(message) => {
                write!(f, "recoverable channel error: {message}")
            }
            Self::Fatal(message) => {
                write!(f, "fatal channel error: {message}")
            }
        }
    }
}

impl std::error::Error for ChannelError {}

pub trait TransferChannel {
    fn chunk_policy(&self) -> ChunkPolicy;

    fn send_data(&mut self, packet: &Packet) -> Result<(), ChannelError>;

    fn receive_data(&mut self) -> Result<Packet, ChannelError>;

    fn send_control(&mut self, message: &ControlMessage) -> Result<(), ChannelError>;

    fn receive_control(&mut self) -> Result<Option<ControlMessage>, ChannelError>;
}
