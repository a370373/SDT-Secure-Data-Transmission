//! Platform-independent hardware event abstractions.

use crate::{DeviceId, HardwareDevice, HardwareError, ProviderId};

/// A hardware lifecycle or descriptor-change event.
///
/// Events are independent of operating systems, device families,
/// and transport protocols.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HardwareEvent {
    /// A device has become available.
    DeviceConnected(HardwareDevice),

    /// A previously available device is no longer available.
    DeviceDisconnected {
        provider_id: ProviderId,
        device_id: DeviceId,
    },

    /// A device descriptor or its reported capabilities have changed.
    DeviceChanged(HardwareDevice),
}

impl HardwareEvent {
    /// Return the provider associated with this event.
    pub fn provider_id(&self) -> &ProviderId {
        match self {
            Self::DeviceConnected(device) => &device.provider_id,
            Self::DeviceDisconnected { provider_id, .. } => provider_id,
            Self::DeviceChanged(device) => &device.provider_id,
        }
    }

    /// Return the device identifier associated with this event.
    pub fn device_id(&self) -> &DeviceId {
        match self {
            Self::DeviceConnected(device) => &device.id,
            Self::DeviceDisconnected { device_id, .. } => device_id,
            Self::DeviceChanged(device) => &device.id,
        }
    }
}

/// Optional source of hardware events.
///
/// Implementations should return immediately and must not wait for
/// future events. An empty vector means no events are currently available.
///
/// Platform-specific event waiting and notification mechanisms belong
/// inside concrete provider implementations.
pub trait HardwareEventSource {
    /// Retrieve all events currently available from this source.
    fn poll_events(&self) -> Result<Vec<HardwareEvent>, HardwareError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DeviceClass;

    fn test_device() -> HardwareDevice {
        HardwareDevice::new(
            ProviderId::new("mock-provider"),
            DeviceId::new("device-1"),
            "Mock Device",
            DeviceClass::Other("test".into()),
        )
    }

    #[test]
    fn connected_event_exposes_device_identity() {
        let device = test_device();
        let event = HardwareEvent::DeviceConnected(device.clone());

        assert_eq!(event.provider_id(), &device.provider_id);
        assert_eq!(event.device_id(), &device.id);
    }

    #[test]
    fn disconnected_event_exposes_device_identity() {
        let provider_id = ProviderId::new("mock-provider");
        let device_id = DeviceId::new("device-1");

        let event = HardwareEvent::DeviceDisconnected {
            provider_id: provider_id.clone(),
            device_id: device_id.clone(),
        };

        assert_eq!(event.provider_id(), &provider_id);
        assert_eq!(event.device_id(), &device_id);
    }

    #[test]
    fn changed_event_exposes_device_identity() {
        let device = test_device();
        let event = HardwareEvent::DeviceChanged(device.clone());

        assert_eq!(event.provider_id(), &device.provider_id);
        assert_eq!(event.device_id(), &device.id);
    }
}
