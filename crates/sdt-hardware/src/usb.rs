//! Platform-independent USB device abstractions.

use crate::HardwareError;

/// Standard USB device descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbDeviceDescriptor {
    pub usb_version: u16,
    pub device_class: u8,
    pub device_subclass: u8,
    pub device_protocol: u8,
    pub max_packet_size_zero: u8,
    pub vendor_id: u16,
    pub product_id: u16,
    pub device_version: u16,
    pub manufacturer_string_index: u8,
    pub product_string_index: u8,
    pub serial_number_string_index: u8,
    pub configuration_count: u8,
}

/// USB configuration descriptor and its interfaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbConfigurationDescriptor {
    pub configuration_value: u8,
    pub attributes: u8,
    pub max_power: u8,
    pub interfaces: Vec<UsbInterfaceDescriptor>,
}

/// USB interface descriptor, including its alternate setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbInterfaceDescriptor {
    pub interface_number: u8,
    pub alternate_setting: u8,
    pub interface_class: u8,
    pub interface_subclass: u8,
    pub interface_protocol: u8,
    pub endpoints: Vec<UsbEndpointDescriptor>,
}

/// USB endpoint descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbEndpointDescriptor {
    pub address: u8,
    /// Raw USB bmAttributes value.
    pub attributes: u8,
    pub max_packet_size: u16,
    pub interval: u8,
}

/// Result of a USB control transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsbControlTransferResult {
    In(Vec<u8>),
    Out { transferred: u32 },
}

/// Parameters for a USB control transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbControlTransferRequest<'a> {
    pub request_type: u8,
    pub request: u8,
    pub value: u16,
    pub index: u16,
    pub length: u16,
    pub data: &'a [u8],
    pub timeout_ms: u32,
}

/// Generic USB device operations.
///
/// Implementations belong to platform providers. Drivers depend only on
/// this interface and must not depend on Android, Termux, or USB backends.
pub trait UsbDeviceIo {
    /// Return the descriptor of the opened USB device.
    fn descriptor(&self) -> &UsbDeviceDescriptor;

    /// Retrieve the device's configurations and interface descriptors.
    fn get_configurations(&mut self) -> Result<Vec<UsbConfigurationDescriptor>, HardwareError>;

    /// Perform a USB control transfer.
    fn control_transfer(
        &mut self,
        request: UsbControlTransferRequest<'_>,
    ) -> Result<UsbControlTransferResult, HardwareError>;

    /// Claim an interface for exclusive access.
    fn claim_interface(&mut self, interface_number: u8) -> Result<(), HardwareError>;

    /// Release a previously claimed interface.
    fn release_interface(&mut self, interface_number: u8) -> Result<(), HardwareError>;

    /// Select an alternate setting on a claimed interface.
    fn set_alternate_setting(
        &mut self,
        interface_number: u8,
        alternate_setting: u8,
    ) -> Result<(), HardwareError>;

    /// Configure the bulk IN/OUT endpoint pair used by byte-stream I/O.
    fn configure_bulk_endpoints(
        &mut self,
        interface_number: u8,
        alternate_setting: u8,
        in_endpoint: u8,
        out_endpoint: u8,
    ) -> Result<(), HardwareError>;
}
