//! Platform-independent hardware permission abstractions.

use crate::{DeviceId, HardwareCapabilityId};
use std::fmt;

/// Stable identifier for a permission.
///
/// Permission identifiers are provider-defined, allowing different
/// platforms and device families to expose their own permission types.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PermissionId(String);

impl PermissionId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PermissionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Resource scope to which a permission applies.
///
/// The provider itself is implicit because permission requests are
/// handled by a specific HardwareProvider.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PermissionScope {
    /// Permission applies to the provider as a whole.
    Provider,

    /// Permission applies to a specific device.
    Device(DeviceId),

    /// Permission applies to a capability of a specific device.
    Capability {
        device_id: DeviceId,
        capability_id: HardwareCapabilityId,
    },
}

impl PermissionScope {
    pub fn provider() -> Self {
        Self::Provider
    }

    pub fn device(device_id: DeviceId) -> Self {
        Self::Device(device_id)
    }

    pub fn capability(device_id: DeviceId, capability_id: HardwareCapabilityId) -> Self {
        Self::Capability {
            device_id,
            capability_id,
        }
    }
}

/// Current state of a permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PermissionState {
    /// Permission has not been requested or checked yet.
    NotRequested,

    /// The platform is waiting for an external authorization decision.
    Pending,

    /// Permission is currently granted.
    Granted,

    /// Permission was explicitly denied.
    Denied,

    /// A previously granted permission is no longer available.
    Revoked,

    /// The operation does not require this permission.
    NotRequired,

    /// The provider cannot inspect or manage this permission.
    Unsupported,
}

/// A request to inspect or obtain a permission.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PermissionRequest {
    permission_id: PermissionId,
    scope: PermissionScope,
}

impl PermissionRequest {
    pub fn new(permission_id: PermissionId, scope: PermissionScope) -> Self {
        Self {
            permission_id,
            scope,
        }
    }

    pub fn permission_id(&self) -> &PermissionId {
        &self.permission_id
    }

    pub fn scope(&self) -> &PermissionScope {
        &self.scope
    }
}

/// Result of attempting to obtain a permission.
///
/// `Pending` means the request was accepted but authorization has not
/// completed. The caller can query the permission state again later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PermissionOutcome {
    Granted,
    Pending,
    Denied,
    NotRequired,
    Unsupported,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_id_preserves_identifier() {
        let id = PermissionId::new("usb.device-access");

        assert_eq!(id.as_str(), "usb.device-access");
        assert_eq!(id.to_string(), "usb.device-access");
    }

    #[test]
    fn permission_scopes_represent_different_resources() {
        let device_id = DeviceId::new("device-1");
        let capability_id = HardwareCapabilityId::byte_stream();

        let provider_scope = PermissionScope::provider();
        let device_scope = PermissionScope::device(device_id.clone());
        let capability_scope = PermissionScope::capability(device_id, capability_id);

        assert_eq!(provider_scope, PermissionScope::Provider);
        assert!(matches!(device_scope, PermissionScope::Device(_)));
        assert!(matches!(
            capability_scope,
            PermissionScope::Capability { .. }
        ));
    }

    #[test]
    fn permission_request_exposes_its_data() {
        let permission_id = PermissionId::new("usb.device-access");
        let scope = PermissionScope::provider();

        let request = PermissionRequest::new(permission_id.clone(), scope.clone());

        assert_eq!(request.permission_id(), &permission_id);
        assert_eq!(request.scope(), &scope);
    }

    #[test]
    fn permission_states_are_distinct() {
        assert_ne!(PermissionState::NotRequested, PermissionState::Pending);
        assert_ne!(PermissionState::Granted, PermissionState::Revoked);
        assert_ne!(PermissionState::NotRequired, PermissionState::Unsupported);
    }

    #[test]
    fn pending_is_a_valid_permission_outcome() {
        let outcome = PermissionOutcome::Pending;

        assert_eq!(outcome, PermissionOutcome::Pending);
    }
}
