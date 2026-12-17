//! Managed hardware session handles.

use crate::{
    HardwareCapabilityId, HardwareDevice, HardwareError, HardwareIo, HardwareLifecycle,
    HardwareSession, UsbDeviceIo,
};
use std::any::Any;

/// Owns an opened hardware session.
///
/// The underlying session is closed explicitly through `close()`,
/// or automatically when this handle is dropped.
pub struct HardwareHandle {
    device: HardwareDevice,
    session: Option<Box<dyn HardwareSession>>,
    lifecycle: HardwareLifecycle,
}

impl HardwareHandle {
    pub fn new(device: HardwareDevice, session: Box<dyn HardwareSession>) -> Self {
        Self {
            device,
            session: Some(session),
            lifecycle: HardwareLifecycle::Open,
        }
    }

    pub fn device(&self) -> &HardwareDevice {
        &self.device
    }

    pub fn lifecycle(&self) -> HardwareLifecycle {
        self.lifecycle
    }

    pub fn is_open(&self) -> bool {
        self.lifecycle == HardwareLifecycle::Open
    }

    /// Access the active generic hardware session.
    pub fn session_mut(&mut self) -> Option<&mut (dyn HardwareSession + '_)> {
        match self.session.as_mut() {
            Some(session) => Some(session.as_mut()),
            None => None,
        }
    }

    /// Access a provider-defined capability by identifier and concrete type.
    ///
    /// For trait-object capabilities, request the stored `Box<dyn Trait>`
    /// and call `as_mut()` on the returned box.
    pub fn capability<T: Any>(&mut self, id: &HardwareCapabilityId) -> Option<&mut T> {
        self.session.as_mut()?.capability_store()?.get_mut::<T>(id)
    }

    /// Access the byte-stream capability when supported.
    pub fn byte_stream(&mut self) -> Option<&mut dyn HardwareIo> {
        self.session.as_mut()?.byte_stream()
    }

    /// Access the generic USB device interface when supported.
    pub fn usb_device(&mut self) -> Option<&mut dyn UsbDeviceIo> {
        self.session.as_mut()?.usb_device()
    }

    /// Close the session and release its resources.
    ///
    /// A handle transitions to Closed even if the provider reports
    /// a close error. The close operation is never repeated.
    pub fn close(&mut self) -> Result<(), HardwareError> {
        if self.lifecycle == HardwareLifecycle::Closed {
            return Ok(());
        }

        self.lifecycle = HardwareLifecycle::Closed;

        match self.session.take() {
            Some(mut session) => session.close(),
            None => Ok(()),
        }
    }
}

impl Drop for HardwareHandle {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    struct TrackingSession {
        close_count: Rc<Cell<usize>>,
    }

    impl HardwareSession for TrackingSession {
        fn close(&mut self) -> Result<(), HardwareError> {
            self.close_count.set(self.close_count.get() + 1);
            Ok(())
        }
    }

    trait TemperatureSensor {
        fn read_celsius(&mut self) -> f32;
    }

    struct MockTemperatureSensor {
        temperature: f32,
    }

    impl TemperatureSensor for MockTemperatureSensor {
        fn read_celsius(&mut self) -> f32 {
            self.temperature
        }
    }

    struct CapabilitySession {
        store: crate::HardwareCapabilityStore,
    }

    impl HardwareSession for CapabilitySession {
        fn capability_store(&mut self) -> Option<&mut crate::HardwareCapabilityStore> {
            Some(&mut self.store)
        }
    }

    #[test]
    fn handle_accesses_external_capability_through_session() {
        let id = HardwareCapabilityId::new("sensor.temperature");

        let mut store = crate::HardwareCapabilityStore::new();
        let sensor: Box<dyn TemperatureSensor> =
            Box::new(MockTemperatureSensor { temperature: 28.5 });

        store.insert(id.clone(), sensor);

        let session = CapabilitySession { store };
        let mut handle = HardwareHandle::new(test_device(), Box::new(session));

        let sensor = handle
            .capability::<Box<dyn TemperatureSensor>>(&id)
            .expect("handle should expose the temperature capability");

        assert_eq!(sensor.as_mut().read_celsius(), 28.5);
    }

    fn test_device() -> HardwareDevice {
        HardwareDevice::new(
            crate::ProviderId::new("test"),
            crate::DeviceId::new("device-1"),
            "Test Device",
            crate::DeviceClass::Other("test".into()),
        )
    }

    #[test]
    fn handle_starts_open() {
        let count = Rc::new(Cell::new(0));
        let session = TrackingSession { close_count: count };

        let handle = HardwareHandle::new(test_device(), Box::new(session));

        assert!(handle.is_open());
        assert_eq!(handle.lifecycle(), HardwareLifecycle::Open);
    }

    #[test]
    fn explicit_close_releases_session() {
        let count = Rc::new(Cell::new(0));
        let session = TrackingSession {
            close_count: count.clone(),
        };

        let mut handle = HardwareHandle::new(test_device(), Box::new(session));

        handle.close().unwrap();

        assert_eq!(count.get(), 1);
        assert!(!handle.is_open());
        assert_eq!(handle.lifecycle(), HardwareLifecycle::Closed);
    }

    #[test]
    fn repeated_close_does_not_close_twice() {
        let count = Rc::new(Cell::new(0));
        let session = TrackingSession {
            close_count: count.clone(),
        };

        let mut handle = HardwareHandle::new(test_device(), Box::new(session));

        handle.close().unwrap();
        handle.close().unwrap();

        assert_eq!(count.get(), 1);
    }

    #[test]
    fn drop_closes_session() {
        let count = Rc::new(Cell::new(0));
        let session = TrackingSession {
            close_count: count.clone(),
        };

        {
            let _handle = HardwareHandle::new(test_device(), Box::new(session));
        }

        assert_eq!(count.get(), 1);
    }
}
