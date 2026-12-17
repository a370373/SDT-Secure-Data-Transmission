//! High-level hardware management.

use crate::{
    DiscoveryReport, HardwareDevice, HardwareError, HardwareEventReport, HardwareHandle,
    HardwareProvider, HardwareRegistry, PermissionOutcome, PermissionRequest, PermissionState,
    ProviderId,
};

/// Central entry point for hardware discovery and session creation.
///
/// The manager is independent of operating systems, device families,
/// and transport protocols.
pub struct HardwareManager {
    registry: HardwareRegistry,
}

impl HardwareManager {
    pub fn new() -> Self {
        Self {
            registry: HardwareRegistry::new(),
        }
    }

    pub fn with_registry(registry: HardwareRegistry) -> Self {
        Self { registry }
    }

    /// Access the underlying provider registry.
    pub fn registry(&self) -> &HardwareRegistry {
        &self.registry
    }

    /// Mutably access the underlying provider registry.
    pub fn registry_mut(&mut self) -> &mut HardwareRegistry {
        &mut self.registry
    }

    /// Register a hardware provider.
    pub fn register<P>(&mut self, provider: P) -> Result<(), HardwareError>
    where
        P: HardwareProvider + 'static,
    {
        self.registry.register(provider)
    }

    /// Unregister a hardware provider.
    pub fn unregister(&mut self, id: &ProviderId) -> bool {
        self.registry.unregister(id)
    }

    /// Discover devices from all registered providers.
    pub fn discover(&self) -> DiscoveryReport {
        self.registry.discover_all()
    }

    /// Poll hardware lifecycle events from all registered providers.
    ///
    /// Providers without event support are skipped. Errors from individual
    /// providers are retained in the report without hiding other events.
    pub fn poll_events(&self) -> HardwareEventReport {
        self.registry.poll_events()
    }

    /// Query the state of a permission through a registered provider.
    pub fn permission_state(
        &self,
        provider_id: &ProviderId,
        request: &PermissionRequest,
    ) -> Result<PermissionState, HardwareError> {
        self.registry.permission_state(provider_id, request)
    }

    /// Request permission through a registered provider.
    ///
    /// A pending outcome means the provider accepted the request,
    /// but authorization has not completed yet.
    pub fn request_permission(
        &self,
        provider_id: &ProviderId,
        request: &PermissionRequest,
    ) -> Result<PermissionOutcome, HardwareError> {
        self.registry.request_permission(provider_id, request)
    }

    /// Open a device using an opaque reference from a discovery report.
    pub fn open_discovered(
        &self,
        discovered: &crate::DiscoveredDevice,
    ) -> Result<HardwareHandle, HardwareError> {
        let session = self.registry.open_discovered_session(discovered)?;

        Ok(HardwareHandle::new(discovered.device().clone(), session))
    }

    pub fn open(&self, device: &HardwareDevice) -> Result<HardwareHandle, HardwareError> {
        let session = self.registry.open_session(device)?;

        Ok(HardwareHandle::new(device.clone(), session))
    }

    pub fn provider_count(&self) -> usize {
        self.registry.provider_count()
    }
}

impl Default for HardwareManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        DeviceClass, DeviceId, HardwareCapabilityId, HardwareEvent, HardwareEventSource,
        HardwareIo, HardwareSession, PermissionId, PermissionOutcome, PermissionRequest,
        PermissionScope, PermissionState,
    };
    use std::io::Cursor;

    struct MockSession {
        io: Cursor<Vec<u8>>,
    }

    impl HardwareSession for MockSession {
        fn byte_stream(&mut self) -> Option<&mut dyn HardwareIo> {
            Some(&mut self.io)
        }
    }

    struct MockProvider {
        id: ProviderId,
    }

    impl HardwareProvider for MockProvider {
        fn id(&self) -> ProviderId {
            self.id.clone()
        }

        fn discover(&self) -> Result<Vec<HardwareDevice>, HardwareError> {
            Ok(vec![
                HardwareDevice::new(
                    self.id.clone(),
                    DeviceId::new("device-1"),
                    "Mock Device",
                    DeviceClass::Other("test".into()),
                )
                .with_capability(HardwareCapabilityId::byte_stream()),
            ])
        }

        fn open(
            &self,
            _device: &HardwareDevice,
        ) -> Result<Box<dyn HardwareSession>, HardwareError> {
            Ok(Box::new(MockSession {
                io: Cursor::new(Vec::new()),
            }))
        }
    }

    #[test]
    fn manager_registers_and_discovers() {
        let mut manager = HardwareManager::new();

        manager
            .register(MockProvider {
                id: ProviderId::new("mock"),
            })
            .unwrap();

        let report = manager.discover();

        assert_eq!(manager.provider_count(), 1);
        assert_eq!(report.devices.len(), 1);
        assert!(report.is_complete());
    }

    #[test]
    fn manager_opens_managed_handle() {
        let mut manager = HardwareManager::new();

        manager
            .register(MockProvider {
                id: ProviderId::new("mock"),
            })
            .unwrap();

        let report = manager.discover();
        let mut handle = manager.open(&report.devices[0]).unwrap();

        assert!(handle.is_open());
        assert!(handle.byte_stream().is_some());

        handle.close().unwrap();

        assert!(!handle.is_open());
    }

    #[test]
    fn manager_rejects_unknown_provider() {
        let manager = HardwareManager::new();

        let device = HardwareDevice::new(
            ProviderId::new("missing"),
            DeviceId::new("device-1"),
            "Unknown",
            DeviceClass::Other("test".into()),
        );

        assert!(matches!(
            manager.open(&device),
            Err(HardwareError::ProviderNotFound(_))
        ));
    }

    #[test]
    fn manager_opens_discovered_token() {
        let mut manager = HardwareManager::new();

        manager
            .register(MockProvider {
                id: ProviderId::new("mock"),
            })
            .unwrap();

        let report = manager.discover();
        let mut handle = manager
            .open_discovered(&report.discovered_devices[0])
            .unwrap();

        assert!(handle.is_open());
        assert!(handle.byte_stream().is_some());

        handle.close().unwrap();
        assert!(!handle.is_open());
    }

    struct MockEventSource {
        events: Vec<HardwareEvent>,
    }

    impl HardwareEventSource for MockEventSource {
        fn poll_events(&self) -> Result<Vec<HardwareEvent>, HardwareError> {
            Ok(self.events.clone())
        }
    }

    struct EventMockProvider {
        id: ProviderId,
        event_source: MockEventSource,
    }

    impl HardwareProvider for EventMockProvider {
        fn id(&self) -> ProviderId {
            self.id.clone()
        }

        fn discover(&self) -> Result<Vec<HardwareDevice>, HardwareError> {
            Ok(Vec::new())
        }

        fn event_source(&self) -> Option<&dyn HardwareEventSource> {
            Some(&self.event_source)
        }

        fn open(
            &self,
            _device: &HardwareDevice,
        ) -> Result<Box<dyn HardwareSession>, HardwareError> {
            Err(HardwareError::ProviderFailure {
                provider_id: self.id.clone(),
                message: "Not used by event tests".into(),
            })
        }
    }

    struct PermissionMockProvider {
        id: ProviderId,
        state: PermissionState,
        outcome: PermissionOutcome,
    }

    impl HardwareProvider for PermissionMockProvider {
        fn id(&self) -> ProviderId {
            self.id.clone()
        }

        fn discover(&self) -> Result<Vec<HardwareDevice>, HardwareError> {
            Ok(Vec::new())
        }

        fn permission_state(
            &self,
            _request: &PermissionRequest,
        ) -> Result<PermissionState, HardwareError> {
            Ok(self.state)
        }

        fn request_permission(
            &self,
            _request: &PermissionRequest,
        ) -> Result<PermissionOutcome, HardwareError> {
            Ok(self.outcome)
        }

        fn open(
            &self,
            _device: &HardwareDevice,
        ) -> Result<Box<dyn HardwareSession>, HardwareError> {
            Err(HardwareError::ProviderFailure {
                provider_id: self.id.clone(),
                message: "Not used by permission tests".into(),
            })
        }
    }

    #[test]
    fn manager_forwards_hardware_events_from_providers() {
        let mut manager = HardwareManager::new();

        let event_provider_id = ProviderId::new("event-mock");
        let device = HardwareDevice::new(
            event_provider_id.clone(),
            DeviceId::new("event-device"),
            "Event Mock Device",
            DeviceClass::Other("test".into()),
        );

        manager
            .register(EventMockProvider {
                id: event_provider_id.clone(),
                event_source: MockEventSource {
                    events: vec![HardwareEvent::DeviceConnected(device.clone())],
                },
            })
            .unwrap();

        // This provider has no event source; it must not prevent polling.
        manager
            .register(MockProvider {
                id: ProviderId::new("ordinary-mock"),
            })
            .unwrap();

        let report = manager.poll_events();

        assert_eq!(report.events.len(), 1);
        assert!(report.errors.is_empty());
        assert!(matches!(
            &report.events[0],
            HardwareEvent::DeviceConnected(event_device)
                if event_device == &device
        ));
        assert_eq!(report.successful_provider_count(), 2);
        assert_eq!(report.failed_provider_count(), 0);
    }

    fn test_permission_request() -> PermissionRequest {
        PermissionRequest::new(
            PermissionId::new("hardware.access"),
            PermissionScope::provider(),
        )
    }

    #[test]
    fn manager_uses_default_unsupported_permission_behavior() {
        let mut manager = HardwareManager::new();
        let provider_id = ProviderId::new("mock");

        manager
            .register(MockProvider {
                id: provider_id.clone(),
            })
            .unwrap();

        let request = test_permission_request();

        assert_eq!(
            manager.permission_state(&provider_id, &request).unwrap(),
            PermissionState::Unsupported,
        );

        assert_eq!(
            manager.request_permission(&provider_id, &request).unwrap(),
            PermissionOutcome::Unsupported,
        );
    }

    #[test]
    fn manager_forwards_custom_permission_results() {
        let mut manager = HardwareManager::new();
        let provider_id = ProviderId::new("permission-mock");

        manager
            .register(PermissionMockProvider {
                id: provider_id.clone(),
                state: PermissionState::Granted,
                outcome: PermissionOutcome::Pending,
            })
            .unwrap();

        let request = test_permission_request();

        assert_eq!(
            manager.permission_state(&provider_id, &request).unwrap(),
            PermissionState::Granted,
        );

        assert_eq!(
            manager.request_permission(&provider_id, &request).unwrap(),
            PermissionOutcome::Pending,
        );
    }

    #[test]
    fn manager_rejects_permission_operations_for_unknown_provider() {
        let manager = HardwareManager::new();
        let provider_id = ProviderId::new("missing");
        let request = test_permission_request();

        assert!(matches!(
            manager.permission_state(&provider_id, &request),
            Err(HardwareError::ProviderNotFound(_)),
        ));

        assert!(matches!(
            manager.request_permission(&provider_id, &request),
            Err(HardwareError::ProviderNotFound(_)),
        ));
    }
}
