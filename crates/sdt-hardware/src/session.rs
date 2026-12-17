//! Generic hardware session abstractions.

use crate::{HardwareCapabilityStore, HardwareError, HardwareIo, UsbDeviceIo};

/// Lifecycle state of an opened hardware session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwareLifecycle {
    Open,
    Closed,
}

/// An active session with a hardware device.
///
/// A session may expose zero or more hardware capabilities.
/// Byte-stream access is optional and is not required for every device.
pub trait HardwareSession {
    /// Access provider-defined capability interfaces when supported.
    ///
    /// Implementations may return `None` when they expose no custom
    /// capabilities. The store is owned by the session implementation.
    fn capability_store(&mut self) -> Option<&mut HardwareCapabilityStore> {
        None
    }

    /// Access the byte-stream interface when supported.
    fn byte_stream(&mut self) -> Option<&mut dyn HardwareIo> {
        None
    }

    /// Access the generic USB device interface when supported.
    fn usb_device(&mut self) -> Option<&mut dyn UsbDeviceIo> {
        None
    }

    /// Explicitly close the underlying hardware session.
    ///
    /// Implementations should release their acquired resources here.
    fn close(&mut self) -> Result<(), HardwareError> {
        Ok(())
    }
}
