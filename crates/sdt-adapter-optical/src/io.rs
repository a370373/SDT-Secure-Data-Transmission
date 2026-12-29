use std::io::{self, Read, Write};
use std::thread;
use std::time::{Duration, Instant};

use sdt_driver_cp2102::{Cp2102Driver, UartConfig};
use sdt_hardware::HardwareHandle;

use crate::error::OpticalAdapterError;

/// Bridges the generic Hardware Core session to a CP2102 byte stream.
///
/// The handle and driver are owned by this object. Mutable hardware
/// capabilities are borrowed only for the duration of each operation.
pub struct Cp2102Io {
    handle: HardwareHandle,
    driver: Cp2102Driver,
    closed: bool,
}

impl Cp2102Io {
    /// Attach to a CP2102 device and configure its UART.
    pub fn new(
        mut handle: HardwareHandle,
        config: UartConfig,
    ) -> Result<Self, OpticalAdapterError> {
        let driver = {
            let usb = handle
                .usb_device()
                .ok_or(OpticalAdapterError::MissingUsbDevice)?;

            let mut driver = Cp2102Driver::attach(usb)?;

            if let Err(source) = driver.configure_uart(usb, config) {
                let cleanup = driver.close(usb).err();

                return Err(OpticalAdapterError::Initialization {
                    source: Box::new(source),
                    cleanup: cleanup.map(Box::new),
                });
            }

            driver
        };

        Ok(Self {
            handle,
            driver,
            closed: false,
        })
    }

    /// Returns whether this byte-stream bridge is closed.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Explicitly release the CP2102 interface and close the hardware session.
    ///
    /// Both cleanup operations are attempted, even if the first one fails.
    pub fn close(&mut self) -> Result<(), OpticalAdapterError> {
        if self.closed {
            return Ok(());
        }

        let driver_error = self
            .handle
            .usb_device()
            .and_then(|usb| self.driver.close(usb).err());

        let hardware_error = self.handle.close().err();

        self.closed = true;

        if driver_error.is_some() || hardware_error.is_some() {
            return Err(OpticalAdapterError::Close {
                driver: driver_error.map(Box::new),
                hardware: hardware_error.map(Box::new),
            });
        }

        Ok(())
    }

    fn not_connected() -> io::Error {
        io::Error::new(
            io::ErrorKind::NotConnected,
            "CP2102 byte-stream bridge is closed",
        )
    }
}

impl Read for Cp2102Io {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.closed {
            return Err(Self::not_connected());
        }

        let stream = self.handle.byte_stream().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotConnected,
                "hardware session does not expose a byte stream",
            )
        })?;

        self.driver.read(stream, buffer)
    }
}

impl Write for Cp2102Io {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if self.closed {
            return Err(Self::not_connected());
        }

        let stream = self.handle.byte_stream().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotConnected,
                "hardware session does not expose a byte stream",
            )
        })?;

        self.driver.write(stream, buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.closed {
            return Err(Self::not_connected());
        }

        {
            let stream = self.handle.byte_stream().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotConnected,
                    "hardware session does not expose a byte stream",
                )
            })?;

            stream.flush()?;
        }

        const TX_DRAIN_TIMEOUT: Duration = Duration::from_secs(10);
        const TX_POLL_INTERVAL: Duration = Duration::from_millis(2);
        let deadline = Instant::now() + TX_DRAIN_TIMEOUT;

        loop {
            let queued = {
                let usb = self.handle.usb_device().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotConnected,
                        "hardware session does not expose USB control",
                    )
                })?;

                self.driver
                    .tx_queue_len(usb)
                    .map_err(|error| io::Error::new(io::ErrorKind::Other, error))?
            };

            if queued == 0 {
                return Ok(());
            }

            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("CP2102 TX queue did not drain: {queued} bytes remain"),
                ));
            }

            thread::sleep(TX_POLL_INTERVAL);
        }
    }
}

impl Drop for Cp2102Io {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
