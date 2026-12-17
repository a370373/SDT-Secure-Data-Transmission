//! Android implementation of the generic hardware provider interface.

use crate::backend::AndroidHardwareBackend;
use sdt_hardware::{
    HardwareDevice, HardwareError, HardwareEventSource, HardwareProvider, HardwareSession,
    PermissionOutcome, PermissionRequest, PermissionState, ProviderId,
};

/// Stable identifier of this provider.
pub const ANDROID_PROVIDER_ID: &str = crate::backend::ANDROID_PROVIDER_ID;

/// Hardware provider backed by Android platform operations.
pub struct AndroidHardwareProvider<B> {
    backend: B,
}

impl<B: AndroidHardwareBackend> AndroidHardwareProvider<B> {
    /// Create an Android provider using the supplied platform backend.
    pub fn new(backend: B) -> Self {
        Self { backend }
    }

    /// Access the underlying platform backend.
    pub fn backend(&self) -> &B {
        &self.backend
    }
}

impl<B: AndroidHardwareBackend> HardwareProvider for AndroidHardwareProvider<B> {
    fn id(&self) -> ProviderId {
        ProviderId::new(ANDROID_PROVIDER_ID)
    }

    fn discover(&self) -> Result<Vec<HardwareDevice>, HardwareError> {
        let expected = self.id();
        let devices = self.backend.discover()?;

        for device in &devices {
            if device.provider_id != expected {
                return Err(HardwareError::InvalidDeviceProvider {
                    expected,
                    actual: device.provider_id.clone(),
                });
            }
        }

        Ok(devices)
    }

    fn event_source(&self) -> Option<&dyn HardwareEventSource> {
        self.backend.event_source()
    }

    fn validate_device(&self, device: &HardwareDevice) -> Result<(), HardwareError> {
        let expected = self.id();

        if device.provider_id != expected {
            return Err(HardwareError::DeviceProviderMismatch {
                expected,
                actual: device.provider_id.clone(),
            });
        }

        self.backend.validate_device(device)
    }

    fn permission_state(
        &self,
        request: &PermissionRequest,
    ) -> Result<PermissionState, HardwareError> {
        self.backend.validate_permission_scope(request)?;
        self.backend.permission_state(request)
    }

    fn request_permission(
        &self,
        request: &PermissionRequest,
    ) -> Result<PermissionOutcome, HardwareError> {
        self.backend.validate_permission_scope(request)?;
        self.backend.request_permission(request)
    }

    fn open(&self, device: &HardwareDevice) -> Result<Box<dyn HardwareSession>, HardwareError> {
        self.validate_device(device)?;
        self.backend.open(device)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::io::Cursor;
    use std::rc::Rc;

    use sdt_hardware::{
        DeviceClass, DeviceId, HardwareCapabilityId, HardwareEvent, HardwareIo, HardwareManager,
        PermissionId, PermissionScope,
    };

    struct MockSession {
        closed: Rc<Cell<bool>>,
        io: Cursor<Vec<u8>>,
    }

    impl HardwareSession for MockSession {
        fn byte_stream(&mut self) -> Option<&mut dyn HardwareIo> {
            Some(&mut self.io)
        }

        fn close(&mut self) -> Result<(), HardwareError> {
            self.closed.set(true);
            Ok(())
        }
    }

    struct MockEventSource {
        events: Rc<RefCell<Vec<HardwareEvent>>>,
    }

    impl HardwareEventSource for MockEventSource {
        fn poll_events(&self) -> Result<Vec<HardwareEvent>, HardwareError> {
            Ok(std::mem::take(&mut *self.events.borrow_mut()))
        }
    }

    struct MockBackend {
        devices: Vec<HardwareDevice>,
        events: MockEventSource,
        permission_state: PermissionState,
        permission_outcome: PermissionOutcome,
        opened: Cell<usize>,
        closed: Rc<Cell<bool>>,
    }

    impl MockBackend {
        fn new(devices: Vec<HardwareDevice>) -> Self {
            Self {
                devices,
                events: MockEventSource {
                    events: Rc::new(RefCell::new(Vec::new())),
                },
                permission_state: PermissionState::Unsupported,
                permission_outcome: PermissionOutcome::Unsupported,
                opened: Cell::new(0),
                closed: Rc::new(Cell::new(false)),
            }
        }
    }

    impl AndroidHardwareBackend for MockBackend {
        fn discover(&self) -> Result<Vec<HardwareDevice>, HardwareError> {
            Ok(self.devices.clone())
        }

        fn validate_device(&self, device: &HardwareDevice) -> Result<(), HardwareError> {
            let expected = ProviderId::new(ANDROID_PROVIDER_ID);

            if device.provider_id != expected {
                return Err(HardwareError::DeviceProviderMismatch {
                    expected,
                    actual: device.provider_id.clone(),
                });
            }

            if !self.devices.iter().any(|known| known == device) {
                return Err(HardwareError::DeviceNotFound {
                    provider_id: expected,
                    device_id: device.id.clone(),
                });
            }

            Ok(())
        }

        fn permission_state(
            &self,
            _request: &PermissionRequest,
        ) -> Result<PermissionState, HardwareError> {
            Ok(self.permission_state)
        }

        fn request_permission(
            &self,
            _request: &PermissionRequest,
        ) -> Result<PermissionOutcome, HardwareError> {
            Ok(self.permission_outcome)
        }

        fn event_source(&self) -> Option<&dyn HardwareEventSource> {
            Some(&self.events)
        }

        fn open(&self, device: &HardwareDevice) -> Result<Box<dyn HardwareSession>, HardwareError> {
            self.validate_device(device)?;
            self.opened.set(self.opened.get() + 1);

            Ok(Box::new(MockSession {
                closed: self.closed.clone(),
                io: Cursor::new(b"android-mock-byte-stream".to_vec()),
            }))
        }
    }

    fn sample_device() -> HardwareDevice {
        HardwareDevice::new(
            ProviderId::new(ANDROID_PROVIDER_ID),
            DeviceId::new("android-device-1"),
            "Mock Android Device",
            DeviceClass::Other("mock".into()),
        )
        .with_capability(HardwareCapabilityId::byte_stream())
    }

    #[test]
    fn provider_has_stable_android_identity() {
        let provider = AndroidHardwareProvider::new(MockBackend::new(Vec::new()));

        assert_eq!(provider.id().as_str(), ANDROID_PROVIDER_ID);
    }

    #[test]
    fn discovers_android_devices() {
        let device = sample_device();
        let provider = AndroidHardwareProvider::new(MockBackend::new(vec![device.clone()]));

        let discovered = provider.discover().unwrap();

        assert_eq!(discovered, vec![device]);
    }

    #[test]
    fn rejects_devices_from_another_provider_during_discovery() {
        let foreign_device = HardwareDevice::new(
            ProviderId::new("platform.other"),
            DeviceId::new("foreign-device"),
            "Foreign Device",
            DeviceClass::Other("mock".into()),
        );

        let provider = AndroidHardwareProvider::new(MockBackend::new(vec![foreign_device]));

        assert!(matches!(
            provider.discover(),
            Err(HardwareError::InvalidDeviceProvider { .. })
        ));
    }

    #[test]
    fn rejects_unknown_or_stale_devices() {
        let known_device = sample_device();
        let stale_device = HardwareDevice::new(
            ProviderId::new(ANDROID_PROVIDER_ID),
            DeviceId::new("removed-device"),
            "Removed Device",
            DeviceClass::Other("mock".into()),
        );

        let provider = AndroidHardwareProvider::new(MockBackend::new(vec![known_device]));

        assert!(matches!(
            provider.validate_device(&stale_device),
            Err(HardwareError::DeviceNotFound { .. })
        ));
    }

    #[test]
    fn rejects_device_owned_by_another_provider() {
        let provider = AndroidHardwareProvider::new(MockBackend::new(Vec::new()));

        let foreign_device = HardwareDevice::new(
            ProviderId::new("platform.other"),
            DeviceId::new("foreign-device"),
            "Foreign Device",
            DeviceClass::Other("mock".into()),
        );

        assert!(matches!(
            provider.validate_device(&foreign_device),
            Err(HardwareError::DeviceProviderMismatch { .. })
        ));
    }

    #[test]
    fn provider_scope_permission_does_not_require_device_discovery() {
        struct ProviderOnlyBackend;

        impl AndroidHardwareBackend for ProviderOnlyBackend {
            fn discover(&self) -> Result<Vec<HardwareDevice>, HardwareError> {
                panic!("provider scope must not discover devices");
            }

            fn permission_state(
                &self,
                _request: &PermissionRequest,
            ) -> Result<PermissionState, HardwareError> {
                Ok(PermissionState::Granted)
            }

            fn request_permission(
                &self,
                _request: &PermissionRequest,
            ) -> Result<PermissionOutcome, HardwareError> {
                Ok(PermissionOutcome::Granted)
            }

            fn open(
                &self,
                _device: &HardwareDevice,
            ) -> Result<Box<dyn HardwareSession>, HardwareError> {
                unreachable!()
            }
        }

        let provider = AndroidHardwareProvider::new(ProviderOnlyBackend);
        let request = PermissionRequest::new(
            PermissionId::new("android.provider-access"),
            PermissionScope::provider(),
        );

        assert_eq!(
            provider.permission_state(&request).unwrap(),
            PermissionState::Granted
        );
        assert_eq!(
            provider.request_permission(&request).unwrap(),
            PermissionOutcome::Granted
        );
    }

    #[test]
    fn rejects_permission_scope_for_unknown_device() {
        let provider = AndroidHardwareProvider::new(MockBackend::new(vec![sample_device()]));
        let request = PermissionRequest::new(
            PermissionId::new("android.device-access"),
            PermissionScope::device(DeviceId::new("unknown-device")),
        );

        assert!(matches!(
            provider.permission_state(&request),
            Err(HardwareError::DeviceNotFound { .. })
        ));

        assert!(matches!(
            provider.request_permission(&request),
            Err(HardwareError::DeviceNotFound { .. })
        ));
    }

    #[test]
    fn rejects_permission_scope_for_unsupported_capability() {
        let provider = AndroidHardwareProvider::new(MockBackend::new(vec![sample_device()]));
        let request = PermissionRequest::new(
            PermissionId::new("android.capability-access"),
            PermissionScope::capability(
                DeviceId::new("android-device-1"),
                HardwareCapabilityId::new("sensor.temperature"),
            ),
        );

        assert!(matches!(
            provider.permission_state(&request),
            Err(HardwareError::InvalidDeviceDescriptor { .. })
        ));

        assert!(matches!(
            provider.request_permission(&request),
            Err(HardwareError::InvalidDeviceDescriptor { .. })
        ));
    }

    #[test]
    fn accepts_permission_scope_for_existing_device_and_capability() {
        let provider = AndroidHardwareProvider::new(MockBackend::new(vec![sample_device()]));

        let device_request = PermissionRequest::new(
            PermissionId::new("android.device-access"),
            PermissionScope::device(DeviceId::new("android-device-1")),
        );

        let capability_request = PermissionRequest::new(
            PermissionId::new("android.byte-stream-access"),
            PermissionScope::capability(
                DeviceId::new("android-device-1"),
                HardwareCapabilityId::byte_stream(),
            ),
        );

        assert_eq!(
            provider.permission_state(&device_request).unwrap(),
            PermissionState::Unsupported
        );
        assert_eq!(
            provider.request_permission(&device_request).unwrap(),
            PermissionOutcome::Unsupported
        );
        assert_eq!(
            provider.permission_state(&capability_request).unwrap(),
            PermissionState::Unsupported
        );
        assert_eq!(
            provider.request_permission(&capability_request).unwrap(),
            PermissionOutcome::Unsupported
        );
    }

    #[test]
    fn delegates_permission_operations() {
        let mut backend = MockBackend::new(Vec::new());
        backend.permission_state = PermissionState::Granted;
        backend.permission_outcome = PermissionOutcome::Granted;

        let provider = AndroidHardwareProvider::new(backend);
        let request = PermissionRequest::new(
            PermissionId::new("android.device-access"),
            PermissionScope::provider(),
        );

        assert_eq!(
            provider.permission_state(&request).unwrap(),
            PermissionState::Granted
        );

        assert_eq!(
            provider.request_permission(&request).unwrap(),
            PermissionOutcome::Granted
        );
    }

    #[test]
    fn opens_and_closes_hardware_session() {
        let device = sample_device();
        let backend = MockBackend::new(vec![device.clone()]);
        let closed = backend.closed.clone();

        let provider = AndroidHardwareProvider::new(backend);

        let mut session = provider.open(&device).unwrap();

        assert!(!closed.get());

        let stream = session
            .byte_stream()
            .expect("byte stream should be available");
        let mut received = Vec::new();
        stream.read_to_end(&mut received).unwrap();

        assert_eq!(received, b"android-mock-byte-stream");

        session.close().unwrap();
        assert!(closed.get());
        assert_eq!(provider.backend().opened.get(), 1);
    }

    #[test]
    fn exposes_hardware_event_source() {
        let device = sample_device();
        let backend = MockBackend::new(Vec::new());

        backend
            .events
            .events
            .borrow_mut()
            .push(HardwareEvent::DeviceConnected(device.clone()));

        let provider = AndroidHardwareProvider::new(backend);
        let events = provider.event_source().unwrap().poll_events().unwrap();

        assert_eq!(events, vec![HardwareEvent::DeviceConnected(device)]);
    }

    #[test]
    fn event_polling_returns_empty_after_events_are_consumed() {
        let backend = MockBackend::new(Vec::new());

        backend
            .events
            .events
            .borrow_mut()
            .push(HardwareEvent::DeviceDisconnected {
                provider_id: ProviderId::new(ANDROID_PROVIDER_ID),
                device_id: DeviceId::new("removed-device"),
            });

        let provider = AndroidHardwareProvider::new(backend);
        let source = provider.event_source().unwrap();

        assert_eq!(source.poll_events().unwrap().len(), 1);
        assert!(source.poll_events().unwrap().is_empty());
    }

    #[test]
    fn manager_discovers_opens_reads_and_closes_android_device() {
        let device = sample_device();
        let backend = MockBackend::new(vec![device.clone()]);
        let closed = backend.closed.clone();

        let mut manager = HardwareManager::new();
        manager
            .register(AndroidHardwareProvider::new(backend))
            .unwrap();

        assert_eq!(manager.provider_count(), 1);

        let report = manager.discover();

        assert!(report.is_complete());
        assert_eq!(report.devices, vec![device]);
        assert_eq!(report.discovered_devices.len(), 1);

        let mut handle = manager
            .open_discovered(&report.discovered_devices[0])
            .unwrap();

        assert!(handle.is_open());
        assert!(!closed.get());
        assert_eq!(handle.device().id.as_str(), "android-device-1");

        let stream = handle
            .byte_stream()
            .expect("managed device should expose byte stream");

        let mut received = Vec::new();
        stream.read_to_end(&mut received).unwrap();

        assert_eq!(received, b"android-mock-byte-stream");

        handle.close().unwrap();

        assert!(!handle.is_open());
        assert!(closed.get());
    }

    #[test]
    fn manager_receives_android_device_lifecycle_events() {
        let device = sample_device();
        let backend = MockBackend::new(vec![device.clone()]);
        let event_queue = backend.events.events.clone();

        let mut manager = HardwareManager::new();
        manager
            .register(AndroidHardwareProvider::new(backend))
            .unwrap();

        event_queue.borrow_mut().extend([
            HardwareEvent::DeviceConnected(device.clone()),
            HardwareEvent::DeviceDisconnected {
                provider_id: ProviderId::new(ANDROID_PROVIDER_ID),
                device_id: device.id.clone(),
            },
            HardwareEvent::DeviceChanged(device.clone()),
        ]);

        let report = manager.poll_events();

        assert!(report.is_complete());
        assert_eq!(report.events.len(), 3);
        assert_eq!(report.successful_provider_count(), 1);
        assert_eq!(report.failed_provider_count(), 0);

        assert_eq!(
            report.events,
            vec![
                HardwareEvent::DeviceConnected(device.clone()),
                HardwareEvent::DeviceDisconnected {
                    provider_id: ProviderId::new(ANDROID_PROVIDER_ID),
                    device_id: device.id.clone(),
                },
                HardwareEvent::DeviceChanged(device),
            ]
        );

        let next_report = manager.poll_events();

        assert!(next_report.is_complete());
        assert!(next_report.events.is_empty());
        assert_eq!(next_report.successful_provider_count(), 1);
    }
}
