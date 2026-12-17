//! CP2102 driver errors.

use sdt_hardware::HardwareError;
use std::fmt;

#[derive(Debug)]
pub enum Cp2102Error {
    UnsupportedDevice { vendor_id: u16, product_id: u16 },
    InvalidConfiguration(&'static str),
    UsbInterfaceNotFound,
    BulkEndpointsNotFound,
    AmbiguousUsbInterface,
    ControlTransferLengthMismatch { expected: u32, actual: u32 },
    UnexpectedControlTransferResult,
    DeviceClosed,
    Hardware(HardwareError),
}

impl From<HardwareError> for Cp2102Error {
    fn from(error: HardwareError) -> Self {
        Self::Hardware(error)
    }
}

impl fmt::Display for Cp2102Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedDevice {
                vendor_id,
                product_id,
            } => {
                write!(
                    f,
                    "unsupported USB device: {vendor_id:04x}:{product_id:04x}"
                )
            }
            Self::InvalidConfiguration(message) => {
                write!(f, "invalid UART configuration: {message}")
            }
            Self::UsbInterfaceNotFound => {
                write!(f, "CP2102 USB interface not found")
            }
            Self::BulkEndpointsNotFound => {
                write!(f, "CP2102 bulk IN/OUT endpoints not found")
            }
            Self::AmbiguousUsbInterface => {
                write!(f, "multiple matching CP2102 USB interfaces found")
            }
            Self::ControlTransferLengthMismatch { expected, actual } => {
                write!(
                    f,
                    "USB control transfer length mismatch: expected {expected}, received {actual}"
                )
            }
            Self::UnexpectedControlTransferResult => {
                write!(f, "unexpected USB control transfer result")
            }
            Self::DeviceClosed => {
                write!(f, "CP2102 driver is closed")
            }
            Self::Hardware(error) => write!(f, "hardware error: {error}"),
        }
    }
}

impl std::error::Error for Cp2102Error {}
