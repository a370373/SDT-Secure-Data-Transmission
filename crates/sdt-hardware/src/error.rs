//! Hardware abstraction errors.

use crate::{DeviceId, ProviderId};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HardwareError {
    DuplicateProvider(ProviderId),
    ProviderNotFound(ProviderId),

    DeviceProviderMismatch {
        expected: ProviderId,
        actual: ProviderId,
    },

    DuplicateDevice {
        provider_id: ProviderId,
        device_id: DeviceId,
    },

    InvalidDeviceProvider {
        expected: ProviderId,
        actual: ProviderId,
    },

    DeviceNotFound {
        provider_id: ProviderId,
        device_id: DeviceId,
    },

    InvalidDeviceDescriptor {
        provider_id: ProviderId,
        device_id: DeviceId,
        reason: String,
    },

    DeviceDoesNotSupportByteStream {
        provider_id: ProviderId,
        device_id: DeviceId,
    },

    ProviderFailure {
        provider_id: ProviderId,
        message: String,
    },
}

impl fmt::Display for HardwareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateProvider(id) => {
                write!(f, "Provider already registered: {id}")
            }
            Self::ProviderNotFound(id) => {
                write!(f, "Provider not found: {id}")
            }
            Self::DeviceProviderMismatch { expected, actual } => {
                write!(f, "Device belongs to provider {actual}, not {expected}")
            }
            Self::DuplicateDevice {
                provider_id,
                device_id,
            } => {
                write!(
                    f,
                    "Provider {provider_id} returned duplicate device ID: {device_id}"
                )
            }
            Self::InvalidDeviceProvider { expected, actual } => {
                write!(
                    f,
                    "Provider {expected} returned a device belonging to {actual}"
                )
            }
            Self::DeviceNotFound {
                provider_id,
                device_id,
            } => {
                write!(
                    f,
                    "Device {device_id} was not found by provider {provider_id}"
                )
            }
            Self::InvalidDeviceDescriptor {
                provider_id,
                device_id,
                reason,
            } => {
                write!(
                    f,
                    "Invalid descriptor for device {device_id} from provider {provider_id}: {reason}"
                )
            }
            Self::DeviceDoesNotSupportByteStream {
                provider_id,
                device_id,
            } => {
                write!(
                    f,
                    "Device {device_id} from provider {provider_id} does not support byte-stream I/O"
                )
            }
            Self::ProviderFailure {
                provider_id,
                message,
            } => {
                write!(f, "Provider {provider_id} failed: {message}")
            }
        }
    }
}

impl std::error::Error for HardwareError {}
