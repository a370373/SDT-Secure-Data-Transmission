//! CP2102 USB device identification.

use sdt_hardware::UsbDeviceDescriptor;

pub const CP2102_VENDOR_ID: u16 = 0x10C4;
pub const CP2102_PRODUCT_ID: u16 = 0xEA60;

/// Returns whether a USB descriptor matches the supported CP2102 ID.
pub fn is_cp2102(descriptor: &UsbDeviceDescriptor) -> bool {
    descriptor.vendor_id == CP2102_VENDOR_ID && descriptor.product_id == CP2102_PRODUCT_ID
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(vendor_id: u16, product_id: u16) -> UsbDeviceDescriptor {
        UsbDeviceDescriptor {
            usb_version: 0x0200,
            device_class: 0,
            device_subclass: 0,
            device_protocol: 0,
            max_packet_size_zero: 64,
            vendor_id,
            product_id,
            device_version: 0x0100,
            manufacturer_string_index: 1,
            product_string_index: 2,
            serial_number_string_index: 3,
            configuration_count: 1,
        }
    }

    #[test]
    fn identifies_cp2102() {
        assert!(is_cp2102(&descriptor(CP2102_VENDOR_ID, CP2102_PRODUCT_ID)));
    }

    #[test]
    fn rejects_other_usb_devices() {
        assert!(!is_cp2102(&descriptor(0x1234, 0x5678)));
    }

    #[test]
    fn rejects_other_silicon_labs_products() {
        assert!(!is_cp2102(&descriptor(CP2102_VENDOR_ID, 0xEA70)));
    }
}
