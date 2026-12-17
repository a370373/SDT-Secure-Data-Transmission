//! Cross-platform hardware discovery and management abstractions.
//!
//! This crate is independent of operating systems, device models,
//! and transport protocols.

pub mod capability;
pub mod device;
pub mod error;
pub mod events;
pub mod handle;
pub mod manager;
pub mod permission;
pub mod provider;
pub mod registry;
pub mod session;
pub mod usb;

pub use capability::HardwareCapabilityStore;

pub use device::{DeviceClass, DeviceId, HardwareCapabilityId, HardwareDevice, ProviderId};

pub use error::HardwareError;

pub use provider::{HardwareIo, HardwareProvider};

pub use registry::{
    DiscoveredDevice, DiscoveryReport, HardwareEventReport, HardwareRegistry,
    ProviderDiscoveryError, ProviderDiscoveryResult, ProviderEventError, ProviderEventResult,
};

pub use handle::HardwareHandle;
pub use manager::HardwareManager;
pub use session::{HardwareLifecycle, HardwareSession};

pub use usb::{
    UsbConfigurationDescriptor, UsbControlTransferRequest, UsbControlTransferResult,
    UsbDeviceDescriptor, UsbDeviceIo, UsbEndpointDescriptor, UsbInterfaceDescriptor,
};

pub use permission::{
    PermissionId, PermissionOutcome, PermissionRequest, PermissionScope, PermissionState,
};

pub use events::{HardwareEvent, HardwareEventSource};
