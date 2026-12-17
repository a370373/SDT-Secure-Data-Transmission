//! Android platform backend abstraction.

use sdt_hardware::{
    HardwareDevice, HardwareError, HardwareEventSource, HardwareSession, PermissionOutcome,
    PermissionRequest, PermissionScope, PermissionState, ProviderId,
};

/// Stable identifier of the Android platform provider.
pub const ANDROID_PROVIDER_ID: &str = "platform.android";

/// Platform operations required by the Android hardware provider.
///
/// Implementations bridge these operations to Android platform APIs.
/// The trait itself does not depend on a particular runtime or device family.
pub trait AndroidHardwareBackend {
    /// Discover hardware devices available through this backend.
    ///
    /// Every returned device must use the Android provider ID.
    fn discover(&self) -> Result<Vec<HardwareDevice>, HardwareError>;

    /// Validate that a previously discovered device is still available.
    ///
    /// The default implementation checks provider ownership only.
    fn validate_device(&self, device: &HardwareDevice) -> Result<(), HardwareError> {
        let expected = sdt_hardware::ProviderId::new(ANDROID_PROVIDER_ID);

        if device.provider_id != expected {
            return Err(HardwareError::DeviceProviderMismatch {
                expected,
                actual: device.provider_id.clone(),
            });
        }

        Ok(())
    }

    /// Validate that a permission request targets a resource owned by this backend.
    ///
    /// The default implementation discovers devices and validates device and
    /// capability scopes against their descriptors. Backends may override this
    /// method to use cached or platform-native validation.
    fn validate_permission_scope(&self, request: &PermissionRequest) -> Result<(), HardwareError> {
        let (device_id, capability_id) = match request.scope() {
            PermissionScope::Provider => return Ok(()),
            PermissionScope::Device(device_id) => (device_id, None),
            PermissionScope::Capability {
                device_id,
                capability_id,
            } => (device_id, Some(capability_id)),
        };

        let expected = ProviderId::new(ANDROID_PROVIDER_ID);
        let devices = self.discover()?;

        for device in &devices {
            if device.provider_id != expected {
                return Err(HardwareError::InvalidDeviceProvider {
                    expected,
                    actual: device.provider_id.clone(),
                });
            }
        }

        let device = devices
            .iter()
            .find(|device| device.id == *device_id)
            .ok_or_else(|| HardwareError::DeviceNotFound {
                provider_id: expected.clone(),
                device_id: device_id.clone(),
            })?;

        if let Some(capability_id) = capability_id {
            let supported = device
                .capabilities
                .iter()
                .any(|capability| capability == capability_id);

            if !supported {
                return Err(HardwareError::InvalidDeviceDescriptor {
                    provider_id: expected.clone(),
                    device_id: device_id.clone(),
                    reason: format!(
                        "device does not declare requested capability: {}",
                        capability_id.as_str()
                    ),
                });
            }
        }

        Ok(())
    }

    /// Query a platform permission.
    fn permission_state(
        &self,
        _request: &PermissionRequest,
    ) -> Result<PermissionState, HardwareError> {
        Ok(PermissionState::Unsupported)
    }

    /// Request a platform permission.
    fn request_permission(
        &self,
        _request: &PermissionRequest,
    ) -> Result<PermissionOutcome, HardwareError> {
        Ok(PermissionOutcome::Unsupported)
    }

    /// Return an optional non-blocking hardware event source.
    fn event_source(&self) -> Option<&dyn HardwareEventSource> {
        None
    }

    /// Open a previously discovered hardware device.
    fn open(&self, device: &HardwareDevice) -> Result<Box<dyn HardwareSession>, HardwareError>;
}
