//! Hardware provider abstraction.

use crate::{
    HardwareDevice, HardwareError, HardwareEventSource, HardwareSession, PermissionOutcome,
    PermissionRequest, PermissionState, ProviderId,
};
use std::io::{Read, Write};

/// Generic byte-stream interface for hardware backends.
///
/// This is an optional capability, not the universal hardware interface.
pub trait HardwareIo: Read + Write {}

impl<T: Read + Write> HardwareIo for T {}

/// Platform or device-family hardware provider.
pub trait HardwareProvider {
    /// Stable identifier for this provider.
    fn id(&self) -> ProviderId;

    /// Discover devices available through this provider.
    fn discover(&self) -> Result<Vec<HardwareDevice>, HardwareError>;

    /// Return an optional source of hardware lifecycle events.
    ///
    /// Providers that do not support event monitoring may keep the
    /// default implementation. Event sources are owned by the provider,
    /// while the registry only polls them when requested.
    fn event_source(&self) -> Option<&dyn HardwareEventSource> {
        None
    }

    /// Validate a device descriptor before opening it.
    ///
    /// The default implementation verifies provider ownership only.
    /// Concrete providers should override this method to verify that the
    /// device still exists and that its descriptor matches the actual
    /// device currently exposed by the operating system.
    ///
    /// This is important for handling unplugged devices, stale descriptors,
    /// and descriptors modified by callers.
    fn validate_device(&self, device: &HardwareDevice) -> Result<(), HardwareError> {
        let actual = self.id();

        if device.provider_id != actual {
            return Err(HardwareError::DeviceProviderMismatch {
                expected: actual,
                actual: device.provider_id.clone(),
            });
        }

        Ok(())
    }

    /// Query the current state of a permission.
    ///
    /// Providers that do not implement permission management return
    /// `PermissionState::Unsupported` by default.
    ///
    /// The request scope is interpreted by the provider. Implementations
    /// should validate that the requested resource belongs to this provider.
    fn permission_state(
        &self,
        _request: &PermissionRequest,
    ) -> Result<PermissionState, HardwareError> {
        Ok(PermissionState::Unsupported)
    }

    /// Request authorization for a permission.
    ///
    /// A provider may return `Pending` when the platform requires an
    /// external user interaction. Callers can query `permission_state`
    /// again later to determine whether authorization has completed.
    ///
    /// Providers that do not implement permission management return
    /// `PermissionOutcome::Unsupported` by default.
    fn request_permission(
        &self,
        _request: &PermissionRequest,
    ) -> Result<PermissionOutcome, HardwareError> {
        Ok(PermissionOutcome::Unsupported)
    }

    /// Open a previously discovered device.
    ///
    /// The returned session may expose different capabilities depending
    /// on the actual device.
    fn open(&self, device: &HardwareDevice) -> Result<Box<dyn HardwareSession>, HardwareError>;
}
