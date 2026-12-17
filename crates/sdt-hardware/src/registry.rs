//! Hardware provider registry and discovery management.

use crate::{
    DeviceId, HardwareDevice, HardwareError, HardwareEvent, HardwareProvider, HardwareSession,
    PermissionOutcome, PermissionRequest, PermissionState, ProviderId,
};
use std::collections::{BTreeMap, HashSet};

/// One provider's discovery failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderDiscoveryError {
    pub provider_id: ProviderId,
    pub error: HardwareError,
}

/// Outcome of one provider during a discovery pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderDiscoveryResult {
    pub provider_id: ProviderId,
    pub device_count: usize,
    pub error: Option<HardwareError>,
}

impl ProviderDiscoveryResult {
    pub fn is_success(&self) -> bool {
        self.error.is_none()
    }

    pub fn has_error(&self) -> bool {
        self.error.is_some()
    }
}

/// One provider's event polling failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEventError {
    pub provider_id: ProviderId,
    pub error: HardwareError,
}

/// Outcome of one provider during an event polling pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEventResult {
    pub provider_id: ProviderId,
    pub event_count: usize,
    pub error: Option<HardwareError>,
}

impl ProviderEventResult {
    pub fn is_success(&self) -> bool {
        self.error.is_none()
    }

    pub fn has_error(&self) -> bool {
        self.error.is_some()
    }
}

/// Results from polling all registered provider event sources.
///
/// Providers without an event source are treated as successful providers
/// with zero events. A provider failure does not discard events from others.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HardwareEventReport {
    pub events: Vec<HardwareEvent>,
    pub errors: Vec<ProviderEventError>,
    pub provider_results: Vec<ProviderEventResult>,
}

impl HardwareEventReport {
    pub fn is_complete(&self) -> bool {
        self.errors.is_empty()
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    pub fn successful_provider_count(&self) -> usize {
        self.provider_results
            .iter()
            .filter(|result| result.is_success())
            .count()
    }

    pub fn failed_provider_count(&self) -> usize {
        self.provider_results
            .iter()
            .filter(|result| result.has_error())
            .count()
    }

    pub fn provider_result(&self, provider_id: &ProviderId) -> Option<&ProviderEventResult> {
        self.provider_results
            .iter()
            .find(|result| &result.provider_id == provider_id)
    }
}

/// Opaque reference to a device returned by a successful discovery pass.
///
/// Its internal descriptor cannot be constructed or modified by external
/// callers. Clone is allowed so applications can retain a discovered
/// reference for later use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredDevice {
    device: HardwareDevice,
}

impl DiscoveredDevice {
    fn new(device: HardwareDevice) -> Self {
        Self { device }
    }

    /// Read the immutable device descriptor.
    pub fn device(&self) -> &HardwareDevice {
        &self.device
    }

    /// Return the provider identifier.
    pub fn provider_id(&self) -> &ProviderId {
        &self.device.provider_id
    }

    /// Return the device identifier.
    pub fn id(&self) -> &DeviceId {
        &self.device.id
    }
}

/// Results from a discovery pass.
///
/// Successful devices are retained even if another provider fails.
/// Every registered provider receives an outcome, including providers
/// that successfully discover zero devices.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscoveryReport {
    /// Device descriptors retained for backward compatibility.
    ///
    /// Prefer `discovered_devices` when opening devices through the
    /// token-based API.
    pub devices: Vec<HardwareDevice>,

    /// Opaque references created by this discovery pass.
    pub discovered_devices: Vec<DiscoveredDevice>,
    pub errors: Vec<ProviderDiscoveryError>,
    pub provider_results: Vec<ProviderDiscoveryResult>,
}

impl DiscoveryReport {
    pub fn is_complete(&self) -> bool {
        self.errors.is_empty()
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    pub fn provider_result(&self, provider_id: &ProviderId) -> Option<&ProviderDiscoveryResult> {
        self.provider_results
            .iter()
            .find(|result| &result.provider_id == provider_id)
    }

    pub fn successful_provider_count(&self) -> usize {
        self.provider_results
            .iter()
            .filter(|result| result.is_success())
            .count()
    }

    pub fn failed_provider_count(&self) -> usize {
        self.provider_results
            .iter()
            .filter(|result| result.has_error())
            .count()
    }
}

/// Registry for platform-independent hardware providers.
pub struct HardwareRegistry {
    providers: BTreeMap<ProviderId, Box<dyn HardwareProvider>>,
}

impl HardwareRegistry {
    pub fn new() -> Self {
        Self {
            providers: BTreeMap::new(),
        }
    }

    /// Register a provider.
    ///
    /// Duplicate provider identifiers are rejected.
    pub fn register<P>(&mut self, provider: P) -> Result<(), HardwareError>
    where
        P: HardwareProvider + 'static,
    {
        let id = provider.id();

        if self.providers.contains_key(&id) {
            return Err(HardwareError::DuplicateProvider(id));
        }

        self.providers.insert(id, Box::new(provider));
        Ok(())
    }

    /// Unregister a provider. Returns whether it existed.
    pub fn unregister(&mut self, id: &ProviderId) -> bool {
        self.providers.remove(id).is_some()
    }

    /// Check whether a provider is registered.
    pub fn contains_provider(&self, id: &ProviderId) -> bool {
        self.providers.contains_key(id)
    }

    /// Number of registered providers.
    pub fn provider_count(&self) -> usize {
        self.providers.len()
    }

    /// Return registered provider identifiers.
    pub fn provider_ids(&self) -> impl Iterator<Item = &ProviderId> {
        self.providers.keys()
    }

    /// Discover devices from every registered provider.
    ///
    /// A failure in one provider does not discard results from others.
    /// Results from a provider are accepted atomically: if that provider
    /// returns invalid or duplicate devices, none of its devices are added.
    pub fn discover_all(&self) -> DiscoveryReport {
        let mut report = DiscoveryReport::default();

        for (registered_id, provider) in &self.providers {
            let discovered = match provider.discover() {
                Ok(devices) => devices,
                Err(error) => {
                    report.errors.push(ProviderDiscoveryError {
                        provider_id: registered_id.clone(),
                        error: error.clone(),
                    });

                    report.provider_results.push(ProviderDiscoveryResult {
                        provider_id: registered_id.clone(),
                        device_count: 0,
                        error: Some(error),
                    });

                    continue;
                }
            };

            let mut seen = HashSet::<DeviceId>::new();
            let mut validation_error = None;

            for device in &discovered {
                if device.provider_id != *registered_id {
                    validation_error = Some(HardwareError::InvalidDeviceProvider {
                        expected: registered_id.clone(),
                        actual: device.provider_id.clone(),
                    });
                    break;
                }

                if !seen.insert(device.id.clone()) {
                    validation_error = Some(HardwareError::DuplicateDevice {
                        provider_id: registered_id.clone(),
                        device_id: device.id.clone(),
                    });
                    break;
                }
            }

            if let Some(error) = validation_error {
                report.errors.push(ProviderDiscoveryError {
                    provider_id: registered_id.clone(),
                    error: error.clone(),
                });

                report.provider_results.push(ProviderDiscoveryResult {
                    provider_id: registered_id.clone(),
                    device_count: 0,
                    error: Some(error),
                });
            } else {
                let device_count = discovered.len();

                report
                    .discovered_devices
                    .extend(discovered.iter().cloned().map(DiscoveredDevice::new));

                report.devices.extend(discovered);

                report.provider_results.push(ProviderDiscoveryResult {
                    provider_id: registered_id.clone(),
                    device_count,
                    error: None,
                });
            }
        }

        report
    }

    /// Poll all registered providers that expose an event source.
    ///
    /// Providers without event support are skipped and reported as
    /// successful with zero events. Each provider's event batch is
    /// validated atomically: events with mismatched provider identities
    /// cause that provider's entire batch to be rejected.
    ///
    /// A failure in one provider does not prevent polling other providers.
    pub fn poll_events(&self) -> HardwareEventReport {
        let mut report = HardwareEventReport::default();

        for (registered_id, provider) in &self.providers {
            let actual_id = provider.id();

            if actual_id != *registered_id {
                let error = HardwareError::ProviderFailure {
                    provider_id: registered_id.clone(),
                    message: format!(
                        "registered provider identity mismatch: provider reports '{}'",
                        actual_id
                    ),
                };

                report.errors.push(ProviderEventError {
                    provider_id: registered_id.clone(),
                    error: error.clone(),
                });

                report.provider_results.push(ProviderEventResult {
                    provider_id: registered_id.clone(),
                    event_count: 0,
                    error: Some(error),
                });

                continue;
            }

            let Some(event_source) = provider.event_source() else {
                report.provider_results.push(ProviderEventResult {
                    provider_id: registered_id.clone(),
                    event_count: 0,
                    error: None,
                });

                continue;
            };

            let events = match event_source.poll_events() {
                Ok(events) => events,
                Err(error) => {
                    report.errors.push(ProviderEventError {
                        provider_id: registered_id.clone(),
                        error: error.clone(),
                    });

                    report.provider_results.push(ProviderEventResult {
                        provider_id: registered_id.clone(),
                        event_count: 0,
                        error: Some(error),
                    });

                    continue;
                }
            };

            let invalid_event = events
                .iter()
                .find(|event| event.provider_id() != registered_id);

            if let Some(event) = invalid_event {
                let error = HardwareError::ProviderFailure {
                    provider_id: registered_id.clone(),
                    message: format!(
                        "provider emitted an event belonging to '{}'",
                        event.provider_id()
                    ),
                };

                report.errors.push(ProviderEventError {
                    provider_id: registered_id.clone(),
                    error: error.clone(),
                });

                report.provider_results.push(ProviderEventResult {
                    provider_id: registered_id.clone(),
                    event_count: 0,
                    error: Some(error),
                });

                continue;
            }

            let event_count = events.len();
            report.events.extend(events);

            report.provider_results.push(ProviderEventResult {
                provider_id: registered_id.clone(),
                event_count,
                error: None,
            });
        }

        report
    }

    /// Query the state of a permission through a registered provider.
    pub fn permission_state(
        &self,
        provider_id: &ProviderId,
        request: &PermissionRequest,
    ) -> Result<PermissionState, HardwareError> {
        let provider = self
            .providers
            .get(provider_id)
            .ok_or_else(|| HardwareError::ProviderNotFound(provider_id.clone()))?;

        let actual = provider.id();

        if actual != *provider_id {
            return Err(HardwareError::DeviceProviderMismatch {
                expected: provider_id.clone(),
                actual,
            });
        }

        provider.permission_state(request)
    }

    /// Request permission through a registered provider.
    ///
    /// The provider determines whether authorization completes
    /// immediately or remains pending.
    pub fn request_permission(
        &self,
        provider_id: &ProviderId,
        request: &PermissionRequest,
    ) -> Result<PermissionOutcome, HardwareError> {
        let provider = self
            .providers
            .get(provider_id)
            .ok_or_else(|| HardwareError::ProviderNotFound(provider_id.clone()))?;

        let actual = provider.id();

        if actual != *provider_id {
            return Err(HardwareError::DeviceProviderMismatch {
                expected: provider_id.clone(),
                actual,
            });
        }

        provider.request_permission(request)
    }

    /// Open a device and obtain its generic hardware session.
    ///
    /// The device does not need to support byte-stream I/O.
    pub fn open_session(
        &self,
        device: &HardwareDevice,
    ) -> Result<Box<dyn HardwareSession>, HardwareError> {
        let provider = self
            .providers
            .get(&device.provider_id)
            .ok_or_else(|| HardwareError::ProviderNotFound(device.provider_id.clone()))?;

        let actual = provider.id();

        if actual != device.provider_id {
            return Err(HardwareError::DeviceProviderMismatch {
                expected: device.provider_id.clone(),
                actual,
            });
        }

        provider.validate_device(device)?;

        provider.open(device)
    }

    /// Open a device using an opaque reference from a discovery report.
    ///
    /// The provider still performs its own validation before opening.
    pub fn open_discovered_session(
        &self,
        discovered: &DiscoveredDevice,
    ) -> Result<Box<dyn HardwareSession>, HardwareError> {
        self.open_session(discovered.device())
    }
}

impl Default for HardwareRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DeviceClass, HardwareCapabilityId, HardwareEventSource, HardwareIo};
    use std::io::Cursor;

    struct MockProvider {
        id: ProviderId,
        devices: Vec<HardwareDevice>,
        fail: bool,
    }

    impl MockProvider {
        fn new(id: &str) -> Self {
            let provider_id = ProviderId::new(id);

            Self {
                devices: vec![
                    HardwareDevice::new(
                        provider_id.clone(),
                        DeviceId::new("device-1"),
                        "Mock Byte Stream Device",
                        DeviceClass::Other("test".into()),
                    )
                    .with_capability(HardwareCapabilityId::byte_stream()),
                ],
                id: provider_id,
                fail: false,
            }
        }

        fn failing(id: &str) -> Self {
            let mut provider = Self::new(id);
            provider.fail = true;
            provider
        }
    }

    struct EventMockProvider {
        id: ProviderId,
        events: Option<Result<Vec<HardwareEvent>, HardwareError>>,
    }

    impl HardwareEventSource for EventMockProvider {
        fn poll_events(&self) -> Result<Vec<HardwareEvent>, HardwareError> {
            self.events
                .as_ref()
                .expect("event source should only be exposed when configured")
                .clone()
        }
    }

    impl HardwareProvider for EventMockProvider {
        fn id(&self) -> ProviderId {
            self.id.clone()
        }

        fn discover(&self) -> Result<Vec<HardwareDevice>, HardwareError> {
            Ok(Vec::new())
        }

        fn event_source(&self) -> Option<&dyn HardwareEventSource> {
            self.events
                .as_ref()
                .map(|_| self as &dyn HardwareEventSource)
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

    fn event_test_device(provider_id: &str, device_id: &str) -> HardwareDevice {
        HardwareDevice::new(
            ProviderId::new(provider_id),
            DeviceId::new(device_id),
            "Event Test Device",
            DeviceClass::Other("event-test".into()),
        )
    }

    struct MockSession {
        io: Cursor<Vec<u8>>,
    }

    impl HardwareSession for MockSession {
        fn byte_stream(&mut self) -> Option<&mut dyn HardwareIo> {
            Some(&mut self.io)
        }
    }

    impl HardwareProvider for MockProvider {
        fn id(&self) -> ProviderId {
            self.id.clone()
        }

        fn discover(&self) -> Result<Vec<HardwareDevice>, HardwareError> {
            if self.fail {
                return Err(HardwareError::ProviderFailure {
                    provider_id: self.id.clone(),
                    message: "mock discovery failure".into(),
                });
            }

            Ok(self.devices.clone())
        }

        fn validate_device(&self, device: &HardwareDevice) -> Result<(), HardwareError> {
            if device.provider_id != self.id {
                return Err(HardwareError::DeviceProviderMismatch {
                    expected: self.id.clone(),
                    actual: device.provider_id.clone(),
                });
            }

            let actual = self
                .devices
                .iter()
                .find(|known| known.id == device.id)
                .ok_or_else(|| HardwareError::DeviceNotFound {
                    provider_id: self.id.clone(),
                    device_id: device.id.clone(),
                })?;

            if actual != device {
                return Err(HardwareError::InvalidDeviceDescriptor {
                    provider_id: self.id.clone(),
                    device_id: device.id.clone(),
                    reason: "descriptor does not match the provider's discovered device".into(),
                });
            }

            Ok(())
        }

        fn open(
            &self,
            _device: &HardwareDevice,
        ) -> Result<Box<dyn HardwareSession>, HardwareError> {
            Ok(Box::new(MockSession {
                io: Cursor::new(Vec::<u8>::new()),
            }))
        }
    }

    #[test]
    fn poll_events_skips_providers_without_event_source() {
        let mut registry = HardwareRegistry::new();
        registry.register(MockProvider::new("mock")).unwrap();

        let report = registry.poll_events();

        assert!(report.events.is_empty());
        assert!(report.errors.is_empty());
        assert!(report.is_complete());
        assert_eq!(report.successful_provider_count(), 1);
        assert_eq!(report.failed_provider_count(), 0);
        assert_eq!(
            report
                .provider_result(&ProviderId::new("mock"))
                .unwrap()
                .event_count,
            0
        );
    }

    #[test]
    fn poll_events_collects_all_supported_event_types() {
        let mut registry = HardwareRegistry::new();
        let provider_id = ProviderId::new("event-provider");

        let connected = event_test_device("event-provider", "device-1");
        let changed = event_test_device("event-provider", "device-2");

        registry
            .register(EventMockProvider {
                id: provider_id.clone(),
                events: Some(Ok(vec![
                    HardwareEvent::DeviceConnected(connected),
                    HardwareEvent::DeviceDisconnected {
                        provider_id: provider_id.clone(),
                        device_id: DeviceId::new("device-3"),
                    },
                    HardwareEvent::DeviceChanged(changed),
                ])),
            })
            .unwrap();

        let report = registry.poll_events();

        assert_eq!(report.events.len(), 3);
        assert!(report.is_complete());
        assert_eq!(report.successful_provider_count(), 1);
        assert_eq!(report.provider_result(&provider_id).unwrap().event_count, 3);
    }

    #[test]
    fn poll_event_failure_does_not_hide_other_provider_events() {
        let mut registry = HardwareRegistry::new();

        registry
            .register(EventMockProvider {
                id: ProviderId::new("failing"),
                events: Some(Err(HardwareError::ProviderFailure {
                    provider_id: ProviderId::new("failing"),
                    message: "mock event failure".into(),
                })),
            })
            .unwrap();

        registry
            .register(EventMockProvider {
                id: ProviderId::new("working"),
                events: Some(Ok(vec![HardwareEvent::DeviceConnected(event_test_device(
                    "working", "device-1",
                ))])),
            })
            .unwrap();

        let report = registry.poll_events();

        assert_eq!(report.events.len(), 1);
        assert_eq!(report.errors.len(), 1);
        assert!(report.has_errors());
        assert_eq!(report.successful_provider_count(), 1);
        assert_eq!(report.failed_provider_count(), 1);
        assert_eq!(report.events[0].provider_id(), &ProviderId::new("working"));
    }

    #[test]
    fn poll_events_rejects_mismatched_provider_identity() {
        let mut registry = HardwareRegistry::new();

        registry
            .register(EventMockProvider {
                id: ProviderId::new("provider-a"),
                events: Some(Ok(vec![HardwareEvent::DeviceConnected(event_test_device(
                    "provider-b",
                    "foreign-device",
                ))])),
            })
            .unwrap();

        let report = registry.poll_events();

        assert!(report.events.is_empty());
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.failed_provider_count(), 1);

        assert!(matches!(
            &report.errors[0].error,
            HardwareError::ProviderFailure { .. }
        ));
    }

    #[test]
    fn register_and_query_provider() {
        let mut registry = HardwareRegistry::new();
        let id = ProviderId::new("mock");

        registry.register(MockProvider::new("mock")).unwrap();

        assert!(registry.contains_provider(&id));
        assert_eq!(registry.provider_count(), 1);
        assert_eq!(registry.provider_ids().count(), 1);
    }

    #[test]
    fn reject_duplicate_provider() {
        let mut registry = HardwareRegistry::new();

        registry.register(MockProvider::new("mock")).unwrap();

        assert!(matches!(
            registry.register(MockProvider::new("mock")),
            Err(HardwareError::DuplicateProvider(_))
        ));
    }

    #[test]
    fn unregister_provider() {
        let mut registry = HardwareRegistry::new();
        let id = ProviderId::new("mock");

        registry.register(MockProvider::new("mock")).unwrap();

        assert!(registry.unregister(&id));
        assert!(!registry.unregister(&id));
        assert!(!registry.contains_provider(&id));
        assert_eq!(registry.provider_count(), 0);
    }

    #[test]
    fn discover_all_devices() {
        let mut registry = HardwareRegistry::new();

        registry.register(MockProvider::new("mock-a")).unwrap();
        registry.register(MockProvider::new("mock-b")).unwrap();

        let report = registry.discover_all();

        assert_eq!(report.devices.len(), 2);
        assert!(report.is_complete());
    }

    #[test]
    fn discovery_failure_does_not_hide_other_devices() {
        let mut registry = HardwareRegistry::new();

        registry.register(MockProvider::new("working")).unwrap();
        registry.register(MockProvider::failing("failing")).unwrap();

        let report = registry.discover_all();

        assert_eq!(report.devices.len(), 1);
        assert_eq!(report.errors.len(), 1);
        assert!(report.has_errors());
    }

    #[test]
    fn reject_device_from_wrong_provider() {
        let mut registry = HardwareRegistry::new();

        registry.register(MockProvider::new("mock")).unwrap();

        let mut provider = MockProvider::new("mock");
        provider.devices[0].provider_id = ProviderId::new("forged");

        let mut invalid_registry = HardwareRegistry::new();
        invalid_registry.register(provider).unwrap();

        let report = invalid_registry.discover_all();

        assert!(report.devices.is_empty());
        assert!(matches!(
            report.errors[0].error,
            HardwareError::InvalidDeviceProvider { .. }
        ));

        let _ = &mut registry;
    }

    #[test]
    fn reject_duplicate_device_ids() {
        let mut provider = MockProvider::new("mock");
        provider.devices.push(provider.devices[0].clone());

        let mut registry = HardwareRegistry::new();
        registry.register(provider).unwrap();

        let report = registry.discover_all();

        assert!(report.devices.is_empty());
        assert!(matches!(
            report.errors[0].error,
            HardwareError::DuplicateDevice { .. }
        ));
    }

    #[test]
    fn open_discovered_byte_stream_device() {
        let mut registry = HardwareRegistry::new();
        registry.register(MockProvider::new("mock")).unwrap();

        let report = registry.discover_all();
        let session = registry.open_session(&report.devices[0]);

        assert!(session.is_ok());
    }

    #[test]
    fn open_session_does_not_require_byte_stream_capability() {
        let mut provider = MockProvider::new("mock");
        provider.devices[0].capabilities.clear();

        let mut registry = HardwareRegistry::new();
        registry.register(provider).unwrap();

        let device = registry.discover_all().devices.remove(0);

        assert!(!device.has_capability(&HardwareCapabilityId::byte_stream()));
        assert!(registry.open_session(&device).is_ok());
    }

    #[test]
    fn discovery_report_tracks_every_provider_outcome() {
        let mut registry = HardwareRegistry::new();

        registry.register(MockProvider::new("working")).unwrap();

        let mut empty = MockProvider::new("empty");
        empty.devices.clear();
        registry.register(empty).unwrap();

        registry.register(MockProvider::failing("failing")).unwrap();

        let report = registry.discover_all();

        assert_eq!(report.provider_results.len(), 3);
        assert_eq!(report.successful_provider_count(), 2);
        assert_eq!(report.failed_provider_count(), 1);

        let working = report.provider_result(&ProviderId::new("working")).unwrap();
        assert!(working.is_success());
        assert_eq!(working.device_count, 1);

        let empty = report.provider_result(&ProviderId::new("empty")).unwrap();
        assert!(empty.is_success());
        assert_eq!(empty.device_count, 0);

        let failing = report.provider_result(&ProviderId::new("failing")).unwrap();
        assert!(failing.has_error());
        assert_eq!(failing.device_count, 0);

        assert_eq!(report.devices.len(), 1);
        assert_eq!(report.errors.len(), 1);
    }

    #[test]
    fn reject_device_not_found_during_open() {
        let mut registry = HardwareRegistry::new();
        registry.register(MockProvider::new("mock")).unwrap();

        let mut device = registry.discover_all().devices.remove(0);
        device.id = DeviceId::new("missing-device");

        assert!(matches!(
            registry.open_session(&device),
            Err(HardwareError::DeviceNotFound { .. })
        ));
    }

    #[test]
    fn reject_modified_device_descriptor_during_open() {
        let mut registry = HardwareRegistry::new();
        registry.register(MockProvider::new("mock")).unwrap();

        let mut device = registry.discover_all().devices.remove(0);
        device.name = "Forged Device Name".into();

        assert!(matches!(
            registry.open_session(&device),
            Err(HardwareError::InvalidDeviceDescriptor { .. })
        ));
    }

    #[test]
    fn accept_unchanged_device_descriptor_during_open() {
        let mut registry = HardwareRegistry::new();
        registry.register(MockProvider::new("mock")).unwrap();

        let device = registry.discover_all().devices.remove(0);

        assert!(registry.open_session(&device).is_ok());
    }

    #[test]
    fn reject_unknown_provider() {
        let registry = HardwareRegistry::new();

        let device = HardwareDevice::new(
            ProviderId::new("missing"),
            DeviceId::new("device-1"),
            "Unknown device",
            DeviceClass::Other("test".into()),
        )
        .with_capability(HardwareCapabilityId::byte_stream());

        assert!(matches!(
            registry.open_session(&device),
            Err(HardwareError::ProviderNotFound(_))
        ));
    }

    #[test]
    fn discovery_tokens_match_legacy_device_descriptors() {
        let mut registry = HardwareRegistry::new();
        registry.register(MockProvider::new("mock")).unwrap();

        let report = registry.discover_all();

        assert_eq!(report.discovered_devices.len(), report.devices.len());

        for (token, device) in report.discovered_devices.iter().zip(&report.devices) {
            assert_eq!(token.device(), device);
            assert_eq!(token.provider_id(), &device.provider_id);
            assert_eq!(token.id(), &device.id);
        }
    }

    #[test]
    fn open_discovered_session_accepts_valid_token() {
        let mut registry = HardwareRegistry::new();
        registry.register(MockProvider::new("mock")).unwrap();

        let report = registry.discover_all();
        let token = &report.discovered_devices[0];

        assert!(registry.open_discovered_session(token).is_ok());
    }

    #[test]
    fn failed_provider_does_not_produce_discovery_tokens() {
        let mut registry = HardwareRegistry::new();
        registry.register(MockProvider::new("working")).unwrap();
        registry.register(MockProvider::failing("failing")).unwrap();

        let report = registry.discover_all();

        assert_eq!(report.devices.len(), 1);
        assert_eq!(report.discovered_devices.len(), 1);
        assert_eq!(
            report.discovered_devices[0].provider_id(),
            &ProviderId::new("working")
        );
        assert_eq!(report.errors.len(), 1);
    }

    #[test]
    fn discovered_token_cannot_open_after_provider_is_unregistered() {
        let mut registry = HardwareRegistry::new();
        let provider_id = ProviderId::new("mock");

        registry.register(MockProvider::new("mock")).unwrap();

        let report = registry.discover_all();
        let token = report.discovered_devices[0].clone();

        assert!(registry.unregister(&provider_id));

        assert!(matches!(
            registry.open_discovered_session(&token),
            Err(HardwareError::ProviderNotFound(_))
        ));
    }

    #[test]
    fn discovered_token_is_revalidated_against_current_provider() {
        let mut registry = HardwareRegistry::new();
        let provider_id = ProviderId::new("mock");

        registry.register(MockProvider::new("mock")).unwrap();

        let report = registry.discover_all();
        let token = report.discovered_devices[0].clone();

        assert!(registry.unregister(&provider_id));

        let mut replacement = MockProvider::new("mock");
        replacement.devices[0].name = "Replacement Device".into();
        registry.register(replacement).unwrap();

        assert!(matches!(
            registry.open_discovered_session(&token),
            Err(HardwareError::InvalidDeviceDescriptor { .. })
        ));
    }
}
