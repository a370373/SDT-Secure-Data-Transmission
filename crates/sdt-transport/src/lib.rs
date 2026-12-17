//! SDT Transport Abstraction
//!
//! This crate defines the transport-independent interface
//! used by the SDT reliable file transfer core.
//!
//! Implementations may use TCP, optical communication,
//! serial ports, or other transmission technologies.

use std::io;

/// Transport abstraction.
///
/// A frame is an opaque byte sequence from the perspective
/// of the transport-independent core.
///
/// Each implementation is responsible for preserving frame
/// boundaries when sending and receiving.
pub trait Transport {
    /// Send one complete frame.
    fn send_frame(&mut self, frame: &[u8]) -> io::Result<()>;

    /// Receive one complete frame.
    fn receive_frame(&mut self) -> io::Result<Vec<u8>>;
}
