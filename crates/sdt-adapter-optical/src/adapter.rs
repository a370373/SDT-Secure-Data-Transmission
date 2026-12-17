use std::io;

use sdt_driver_cp2102::UartConfig;
use sdt_hardware::HardwareHandle;
use sdt_transport::Transport;
use sdt_transport_optical::OpticalTransport;

use crate::error::OpticalAdapterError;
use crate::io::Cp2102Io;

/// Connects the generic Hardware Core to the optical transport.
///
/// Optical framing, Manchester encoding, synchronization and CRC handling
/// remain implemented by `sdt-transport-optical`.
pub struct OpticalAdapter {
    transport: OpticalTransport<Cp2102Io>,
}

impl OpticalAdapter {
    /// Open a CP2102-backed optical transport.
    pub fn new(handle: HardwareHandle, config: UartConfig) -> Result<Self, OpticalAdapterError> {
        let io = Cp2102Io::new(handle, config)?;

        Ok(Self {
            transport: OpticalTransport::new(io),
        })
    }

    /// Returns whether the underlying hardware bridge is closed.
    pub fn is_closed(&mut self) -> bool {
        self.transport.inner_mut().is_closed()
    }

    /// Explicitly close the CP2102 interface and hardware session.
    pub fn close(&mut self) -> Result<(), OpticalAdapterError> {
        self.transport.inner_mut().close()
    }
}

impl Transport for OpticalAdapter {
    fn send_frame(&mut self, frame: &[u8]) -> io::Result<()> {
        self.transport.send_frame(frame)
    }

    fn receive_frame(&mut self) -> io::Result<Vec<u8>> {
        self.transport.receive_frame()
    }
}
