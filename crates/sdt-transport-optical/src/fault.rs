use std::io::{self, Read, Write};
use std::thread;
use std::time::Duration;

/// Deterministic faults for software transport testing.
#[derive(Debug, Clone)]
pub struct FaultConfig {
    /// Drop this 1-based write operation.
    pub drop_on_write: Option<usize>,

    /// Flip one bit in this 1-based write operation.
    pub corrupt_on_write: Option<usize>,

    /// Delay before every write operation.
    pub delay_before_write: Duration,
}

impl Default for FaultConfig {
    fn default() -> Self {
        Self {
            drop_on_write: None,
            corrupt_on_write: None,
            delay_before_write: Duration::ZERO,
        }
    }
}

/// Wraps any Read + Write backend and injects deterministic faults.
pub struct FaultInjectingIo<I> {
    inner: I,
    config: FaultConfig,
    write_count: usize,
}

impl<I> FaultInjectingIo<I> {
    pub fn new(inner: I, config: FaultConfig) -> Self {
        Self {
            inner,
            config,
            write_count: 0,
        }
    }

    pub fn into_inner(self) -> I {
        self.inner
    }

    pub fn inner_mut(&mut self) -> &mut I {
        &mut self.inner
    }

    pub fn write_count(&self) -> usize {
        self.write_count
    }
}

impl<I: Read> Read for FaultInjectingIo<I> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.inner.read(output)
    }
}

impl<I: Write> Write for FaultInjectingIo<I> {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        if input.is_empty() {
            return Ok(0);
        }

        self.write_count = self.write_count.saturating_add(1);

        if !self.config.delay_before_write.is_zero() {
            thread::sleep(self.config.delay_before_write);
        }

        if self.config.drop_on_write == Some(self.write_count) {
            // Simulate silent loss: the sender believes the write succeeded.
            return Ok(input.len());
        }

        if self.config.corrupt_on_write == Some(self.write_count) {
            let mut corrupted = input.to_vec();
            let index = corrupted.len() / 2;
            corrupted[index] ^= 0x01;

            self.inner.write_all(&corrupted)?;
            return Ok(input.len());
        }

        self.inner.write_all(input)?;
        Ok(input.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{OpticalTransport, SimulatedOpticalIo};
    use sdt_transport::Transport;

    #[test]
    fn drops_selected_write() {
        let (sender_io, receiver_io) = SimulatedOpticalIo::pair();

        let config = FaultConfig {
            drop_on_write: Some(1),
            ..FaultConfig::default()
        };

        let fault_io = FaultInjectingIo::new(sender_io, config);
        let mut sender = OpticalTransport::new(fault_io);
        let mut receiver = OpticalTransport::new(receiver_io);

        sender.send_frame(b"lost frame").unwrap();
        sender.send_frame(b"valid frame").unwrap();

        assert_eq!(receiver.receive_frame().unwrap(), b"valid frame");
    }

    #[test]
    fn recovers_after_corrupted_write() {
        let (sender_io, receiver_io) = SimulatedOpticalIo::pair();

        let config = FaultConfig {
            corrupt_on_write: Some(1),
            ..FaultConfig::default()
        };

        let fault_io = FaultInjectingIo::new(sender_io, config);
        let mut sender = OpticalTransport::new(fault_io);
        let mut receiver = OpticalTransport::new(receiver_io);

        sender.send_frame(b"corrupted frame").unwrap();
        sender.send_frame(b"valid frame").unwrap();

        assert!(receiver.receive_frame().is_err());
        assert_eq!(receiver.receive_frame().unwrap(), b"valid frame");
    }

    #[test]
    fn delays_selected_backend_writes() {
        let (sender_io, receiver_io) = SimulatedOpticalIo::pair();

        let delay = Duration::from_millis(20);
        let config = FaultConfig {
            delay_before_write: delay,
            ..FaultConfig::default()
        };

        let fault_io = FaultInjectingIo::new(sender_io, config);
        let mut sender = OpticalTransport::new(fault_io);
        let mut receiver = OpticalTransport::new(receiver_io);

        let start = std::time::Instant::now();

        sender.send_frame(b"delayed frame").unwrap();

        assert!(start.elapsed() >= delay);
        assert_eq!(receiver.receive_frame().unwrap(), b"delayed frame");
    }
}
