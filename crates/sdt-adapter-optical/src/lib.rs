//! Hardware Core adapter for the SDT optical transport.
//!
//! This crate connects a generic Hardware Core session to a CP2102
//! USB-to-UART device and exposes it through the existing Transport API.

pub mod adapter;
pub mod error;
pub mod io;

pub use adapter::OpticalAdapter;
pub use error::OpticalAdapterError;
pub use io::Cp2102Io;

#[cfg(test)]
mod tests;
