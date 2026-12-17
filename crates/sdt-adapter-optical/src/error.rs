use std::fmt;

use sdt_driver_cp2102::Cp2102Error;
use sdt_hardware::HardwareError;

#[derive(Debug)]
pub enum OpticalAdapterError {
    MissingUsbDevice,
    MissingByteStream,
    Closed,
    Hardware(HardwareError),
    Driver(Cp2102Error),
    Initialization {
        source: Box<Cp2102Error>,
        cleanup: Option<Box<Cp2102Error>>,
    },
    Close {
        driver: Option<Box<Cp2102Error>>,
        hardware: Option<Box<HardwareError>>,
    },
}

impl fmt::Display for OpticalAdapterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingUsbDevice => {
                write!(f, "hardware session does not expose a USB device")
            }
            Self::MissingByteStream => {
                write!(f, "hardware session does not expose a byte stream")
            }
            Self::Closed => write!(f, "optical adapter is closed"),
            Self::Hardware(error) => write!(f, "hardware error: {error}"),
            Self::Driver(error) => write!(f, "CP2102 driver error: {error}"),
            Self::Initialization { source, cleanup } => {
                write!(f, "CP2102 initialization failed: {source}")?;
                if let Some(cleanup) = cleanup {
                    write!(f, "; interface cleanup also failed: {cleanup}")?;
                }
                Ok(())
            }
            Self::Close { driver, hardware } => {
                write!(f, "optical adapter close failed")?;
                if let Some(error) = driver {
                    write!(f, "; CP2102: {error}")?;
                }
                if let Some(error) = hardware {
                    write!(f, "; hardware session: {error}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for OpticalAdapterError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Hardware(error) => Some(error),
            Self::Driver(error) => Some(error),
            Self::Initialization { source, .. } => Some(source.as_ref()),
            _ => None,
        }
    }
}

impl From<HardwareError> for OpticalAdapterError {
    fn from(error: HardwareError) -> Self {
        Self::Hardware(error)
    }
}

impl From<Cp2102Error> for OpticalAdapterError {
    fn from(error: Cp2102Error) -> Self {
        Self::Driver(error)
    }
}
