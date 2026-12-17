//! Generic hardware device descriptions.

use std::fmt;

/// Unique identifier of a hardware provider.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProviderId(String);

impl ProviderId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Device identifier within its provider.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeviceId(String);

impl DeviceId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Identifier of a hardware capability.
///
/// Capability identifiers are open-ended. The core defines common
/// identifiers, while providers and extensions may define their own.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HardwareCapabilityId(String);

impl HardwareCapabilityId {
    pub const BYTE_STREAM: &'static str = "io.byte-stream";
    pub const USB_CONTROL: &'static str = "usb.control";
    pub const HOTPLUG: &'static str = "device.hotplug";

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn byte_stream() -> Self {
        Self::new(Self::BYTE_STREAM)
    }

    pub fn usb_control() -> Self {
        Self::new(Self::USB_CONTROL)
    }

    pub fn hotplug() -> Self {
        Self::new(Self::HOTPLUG)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HardwareCapabilityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// General hardware classification.
///
/// These are broad categories, not operating-system device types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceClass {
    Usb,
    Serial,
    Sensor,
    Other(String),
}

/// Platform-independent description of a discovered device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HardwareDevice {
    pub provider_id: ProviderId,
    pub id: DeviceId,
    pub name: String,
    pub class: DeviceClass,
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
    pub serial_number: Option<String>,
    pub capabilities: Vec<HardwareCapabilityId>,
}

impl HardwareDevice {
    pub fn new(
        provider_id: ProviderId,
        id: DeviceId,
        name: impl Into<String>,
        class: DeviceClass,
    ) -> Self {
        Self {
            provider_id,
            id,
            name: name.into(),
            class,
            vendor_id: None,
            product_id: None,
            serial_number: None,
            capabilities: Vec::new(),
        }
    }

    pub fn with_usb_ids(mut self, vendor_id: u16, product_id: u16) -> Self {
        self.vendor_id = Some(vendor_id);
        self.product_id = Some(product_id);
        self
    }

    pub fn with_serial_number(mut self, serial: impl Into<String>) -> Self {
        self.serial_number = Some(serial.into());
        self
    }

    pub fn with_capability(mut self, capability: HardwareCapabilityId) -> Self {
        if !self.capabilities.contains(&capability) {
            self.capabilities.push(capability);
        }

        self
    }

    pub fn has_capability(&self, capability: &HardwareCapabilityId) -> bool {
        self.capabilities.contains(capability)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_capabilities_are_supported() {
        let capability = HardwareCapabilityId::new("sensor.temperature");

        let device = HardwareDevice::new(
            ProviderId::new("test"),
            DeviceId::new("sensor-1"),
            "Temperature Sensor",
            DeviceClass::Sensor,
        )
        .with_capability(capability.clone());

        assert!(device.has_capability(&capability));
    }

    #[test]
    fn duplicate_capabilities_are_not_added() {
        let capability = HardwareCapabilityId::byte_stream();

        let device = HardwareDevice::new(
            ProviderId::new("test"),
            DeviceId::new("device-1"),
            "Test Device",
            DeviceClass::Other("test".into()),
        )
        .with_capability(capability.clone())
        .with_capability(capability);

        assert_eq!(device.capabilities.len(), 1);
    }
}
