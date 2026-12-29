//! Platform-independent CP2102 USB UART driver.

use std::io;

use sdt_hardware::{HardwareIo, UsbControlTransferRequest, UsbControlTransferResult, UsbDeviceIo};

use crate::{Cp2102Error, UartConfig, is_cp2102};

const REQUEST_TYPE_HOST_TO_INTERFACE: u8 = 0x41;
const REQUEST_TYPE_INTERFACE_TO_HOST: u8 = 0xC1;
const REQUEST_GET_COMM_STATUS: u8 = 0x10;
const COMM_STATUS_LENGTH: u16 = 19;
const REQUEST_IFC_ENABLE: u8 = 0x00;
const REQUEST_SET_LINE_CTL: u8 = 0x03;
const REQUEST_SET_BAUDRATE: u8 = 0x1E;

const UART_ENABLE: u16 = 1;
const UART_DISABLE: u16 = 0;

/// An attached CP2102 device.
///
/// This structure owns no platform-specific USB handle.
/// USB control and byte-stream access are supplied separately.
pub struct Cp2102Driver {
    interface_number: u8,
    alternate_setting: u8,
    in_endpoint: u8,
    out_endpoint: u8,
    closed: bool,
}

impl Cp2102Driver {
    /// Identify, claim, and configure a CP2102 USB interface.
    pub fn attach(usb: &mut dyn UsbDeviceIo) -> Result<Self, Cp2102Error> {
        Self::verify_device(usb)?;

        let configurations = usb.get_configurations()?;
        let mut candidates = Vec::new();
        let mut found_vendor_interface = false;

        for configuration in &configurations {
            for interface in &configuration.interfaces {
                if interface.interface_class != 0xFF {
                    continue;
                }

                found_vendor_interface = true;

                let bulk_in = interface.endpoints.iter().find(|endpoint| {
                    endpoint.attributes & 0x03 == 0x02 && endpoint.address & 0x80 != 0
                });

                let bulk_out = interface.endpoints.iter().find(|endpoint| {
                    endpoint.attributes & 0x03 == 0x02 && endpoint.address & 0x80 == 0
                });

                if let (Some(input), Some(output)) = (bulk_in, bulk_out) {
                    candidates.push((
                        interface.interface_number,
                        interface.alternate_setting,
                        input.address,
                        output.address,
                    ));
                }
            }
        }

        if candidates.is_empty() {
            return Err(if found_vendor_interface {
                Cp2102Error::BulkEndpointsNotFound
            } else {
                Cp2102Error::UsbInterfaceNotFound
            });
        }

        if candidates.len() != 1 {
            return Err(Cp2102Error::AmbiguousUsbInterface);
        }

        let (interface_number, alternate_setting, in_endpoint, out_endpoint) = candidates[0];

        usb.claim_interface(interface_number)?;

        let setup_result = (|| {
            if alternate_setting != 0 {
                usb.set_alternate_setting(interface_number, alternate_setting)?;
            }

            usb.configure_bulk_endpoints(
                interface_number,
                alternate_setting,
                in_endpoint,
                out_endpoint,
            )?;

            Ok::<(), sdt_hardware::HardwareError>(())
        })();

        if let Err(error) = setup_result {
            let _ = usb.release_interface(interface_number);
            return Err(Cp2102Error::Hardware(error));
        }

        Ok(Self {
            interface_number,
            alternate_setting,
            in_endpoint,
            out_endpoint,
            closed: false,
        })
    }

    /// Configure the CP2102 UART.
    pub fn configure_uart(
        &mut self,
        usb: &mut dyn UsbDeviceIo,
        config: UartConfig,
    ) -> Result<(), Cp2102Error> {
        self.ensure_open()?;
        Self::verify_device(usb)?;

        config
            .validate()
            .map_err(Cp2102Error::InvalidConfiguration)?;

        self.set_uart_enabled(usb, true)?;

        let result = (|| {
            self.set_baud_rate(usb, config.baud_rate)?;
            self.set_line_control(usb, config.line_control_value())?;
            Ok(())
        })();

        if result.is_err() {
            let _ = self.set_uart_enabled(usb, false);
        }

        result
    }

    fn verify_device(usb: &dyn UsbDeviceIo) -> Result<(), Cp2102Error> {
        let descriptor = usb.descriptor();

        if !is_cp2102(descriptor) {
            return Err(Cp2102Error::UnsupportedDevice {
                vendor_id: descriptor.vendor_id,
                product_id: descriptor.product_id,
            });
        }

        Ok(())
    }

    fn ensure_open(&self) -> Result<(), Cp2102Error> {
        if self.closed {
            return Err(Cp2102Error::DeviceClosed);
        }

        Ok(())
    }

    fn set_uart_enabled(
        &self,
        usb: &mut dyn UsbDeviceIo,
        enabled: bool,
    ) -> Result<(), Cp2102Error> {
        let value = if enabled { UART_ENABLE } else { UART_DISABLE };

        self.control_out(usb, REQUEST_IFC_ENABLE, value, &[])
    }

    fn set_baud_rate(&self, usb: &mut dyn UsbDeviceIo, baud_rate: u32) -> Result<(), Cp2102Error> {
        self.control_out(usb, REQUEST_SET_BAUDRATE, 0, &baud_rate.to_le_bytes())
    }

    fn set_line_control(&self, usb: &mut dyn UsbDeviceIo, value: u16) -> Result<(), Cp2102Error> {
        self.control_out(usb, REQUEST_SET_LINE_CTL, value, &[])
    }

    fn control_out(
        &self,
        usb: &mut dyn UsbDeviceIo,
        request: u8,
        value: u16,
        data: &[u8],
    ) -> Result<(), Cp2102Error> {
        let length = u16::try_from(data.len()).map_err(|_| {
            Cp2102Error::InvalidConfiguration("control transfer payload is too large")
        })?;

        match usb.control_transfer(UsbControlTransferRequest {
            request_type: REQUEST_TYPE_HOST_TO_INTERFACE,
            request,
            value,
            index: self.interface_number as u16,
            length,
            data,
            timeout_ms: 1_000,
        })? {
            UsbControlTransferResult::Out { transferred } if transferred == data.len() as u32 => {
                Ok(())
            }
            UsbControlTransferResult::Out { transferred } => {
                Err(Cp2102Error::ControlTransferLengthMismatch {
                    expected: data.len() as u32,
                    actual: transferred,
                })
            }
            UsbControlTransferResult::In(_) => Err(Cp2102Error::UnexpectedControlTransferResult),
        }
    }

    /// Return the number of bytes still waiting in the CP2102 TX queue.
    ///
    /// Uses the CP210x GET_COMM_STATUS interface request.
    pub fn tx_queue_len(&self, usb: &mut dyn UsbDeviceIo) -> Result<u32, Cp2102Error> {
        self.ensure_open()?;
        Self::verify_device(usb)?;

        match usb.control_transfer(UsbControlTransferRequest {
            request_type: REQUEST_TYPE_INTERFACE_TO_HOST,
            request: REQUEST_GET_COMM_STATUS,
            value: 0,
            index: self.interface_number as u16,
            length: COMM_STATUS_LENGTH,
            data: &[],
            timeout_ms: 1_000,
        })? {
            UsbControlTransferResult::In(data) if data.len() == COMM_STATUS_LENGTH as usize => {
                let bytes: [u8; 4] = data[12..16]
                    .try_into()
                    .expect("validated CP210x status length");
                Ok(u32::from_le_bytes(bytes))
            }
            UsbControlTransferResult::In(data) => Err(Cp2102Error::ControlTransferLengthMismatch {
                expected: COMM_STATUS_LENGTH as u32,
                actual: data.len() as u32,
            }),
            UsbControlTransferResult::Out { .. } => {
                Err(Cp2102Error::UnexpectedControlTransferResult)
            }
        }
    }

    /// Read bytes from the configured CP2102 byte stream.
    ///
    /// A successful read may return fewer bytes than requested.
    pub fn read(&self, stream: &mut dyn HardwareIo, buffer: &mut [u8]) -> io::Result<usize> {
        if self.closed {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "CP2102 driver is closed",
            ));
        }

        stream.read(buffer)
    }

    /// Write bytes to the configured CP2102 byte stream.
    ///
    /// A successful write may write fewer bytes than supplied.
    /// Use `write_all()` when the complete buffer must be sent.
    pub fn write(&self, stream: &mut dyn HardwareIo, buffer: &[u8]) -> io::Result<usize> {
        if self.closed {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "CP2102 driver is closed",
            ));
        }

        stream.write(buffer)
    }

    pub fn interface_number(&self) -> u8 {
        self.interface_number
    }

    pub fn alternate_setting(&self) -> u8 {
        self.alternate_setting
    }

    pub fn bulk_in_endpoint(&self) -> u8 {
        self.in_endpoint
    }

    pub fn bulk_out_endpoint(&self) -> u8 {
        self.out_endpoint
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Release the claimed USB interface.
    pub fn close(&mut self, usb: &mut dyn UsbDeviceIo) -> Result<(), Cp2102Error> {
        if self.closed {
            return Ok(());
        }

        Self::verify_device(usb)?;
        usb.release_interface(self.interface_number)?;
        self.closed = true;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdt_hardware::{
        HardwareError, ProviderId, UsbConfigurationDescriptor, UsbDeviceDescriptor,
        UsbEndpointDescriptor, UsbInterfaceDescriptor,
    };

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(super) struct ControlCall {
        pub(super) request_type: u8,
        pub(super) request: u8,
        pub(super) value: u16,
        pub(super) index: u16,
        pub(super) length: u16,
        pub(super) data: Vec<u8>,
        pub(super) timeout_ms: u32,
    }

    pub(super) struct MockUsbDevice {
        pub(super) descriptor: UsbDeviceDescriptor,
        pub(super) configurations: Vec<UsbConfigurationDescriptor>,
        pub(super) control_calls: Vec<ControlCall>,
        pub(super) claimed: Vec<u8>,
        pub(super) released: Vec<u8>,
        pub(super) fail_claim: bool,
        pub(super) fail_alternate_setting: bool,
        pub(super) fail_release: bool,
        pub(super) fail_endpoint_setup: bool,
        pub(super) fail_control_request: Option<u8>,
        pub(super) short_control_transfer: bool,
        pub(super) return_control_in: bool,
        pub(super) comm_status: Vec<u8>,
        pub(super) alternate_settings: Vec<(u8, u8)>,
        pub(super) endpoint_configs: Vec<(u8, u8, u8, u8)>,
    }

    impl MockUsbDevice {
        pub(super) fn new() -> Self {
            Self {
                descriptor: UsbDeviceDescriptor {
                    usb_version: 0x0200,
                    device_class: 0,
                    device_subclass: 0,
                    device_protocol: 0,
                    max_packet_size_zero: 64,
                    vendor_id: 0x10C4,
                    product_id: 0xEA60,
                    device_version: 0x0100,
                    manufacturer_string_index: 1,
                    product_string_index: 2,
                    serial_number_string_index: 3,
                    configuration_count: 1,
                },
                configurations: vec![UsbConfigurationDescriptor {
                    configuration_value: 1,
                    attributes: 0x80,
                    max_power: 50,
                    interfaces: vec![UsbInterfaceDescriptor {
                        interface_number: 0,
                        alternate_setting: 0,
                        interface_class: 0xFF,
                        interface_subclass: 0,
                        interface_protocol: 0,
                        endpoints: vec![
                            UsbEndpointDescriptor {
                                address: 0x81,
                                attributes: 0x02,
                                max_packet_size: 64,
                                interval: 0,
                            },
                            UsbEndpointDescriptor {
                                address: 0x01,
                                attributes: 0x02,
                                max_packet_size: 64,
                                interval: 0,
                            },
                        ],
                    }],
                }],
                control_calls: Vec::new(),
                claimed: Vec::new(),
                released: Vec::new(),
                fail_claim: false,
                fail_alternate_setting: false,
                fail_release: false,
                fail_endpoint_setup: false,
                fail_control_request: None,
                short_control_transfer: false,
                return_control_in: false,
                comm_status: vec![0; 19],
                alternate_settings: Vec::new(),
                endpoint_configs: Vec::new(),
            }
        }

        fn failure(message: &str) -> HardwareError {
            HardwareError::ProviderFailure {
                provider_id: ProviderId::new("mock-usb"),
                message: message.to_string(),
            }
        }
    }

    impl UsbDeviceIo for MockUsbDevice {
        fn descriptor(&self) -> &UsbDeviceDescriptor {
            &self.descriptor
        }

        fn get_configurations(&mut self) -> Result<Vec<UsbConfigurationDescriptor>, HardwareError> {
            Ok(self.configurations.clone())
        }

        fn control_transfer(
            &mut self,
            transfer: UsbControlTransferRequest<'_>,
        ) -> Result<UsbControlTransferResult, HardwareError> {
            let UsbControlTransferRequest {
                request_type,
                request,
                value,
                index,
                length,
                data,
                timeout_ms,
            } = transfer;

            self.control_calls.push(ControlCall {
                request_type,
                request,
                value,
                index,
                length,
                data: data.to_vec(),
                timeout_ms,
            });

            if self.fail_control_request == Some(request) {
                return Err(Self::failure("control transfer failed"));
            }

            if self.return_control_in {
                return Ok(UsbControlTransferResult::In(Vec::new()));
            }

            if request == REQUEST_GET_COMM_STATUS {
                return Ok(UsbControlTransferResult::In(self.comm_status.clone()));
            }

            let transferred = if self.short_control_transfer && !data.is_empty() {
                data.len().saturating_sub(1) as u32
            } else {
                data.len() as u32
            };

            Ok(UsbControlTransferResult::Out { transferred })
        }

        fn claim_interface(&mut self, interface_number: u8) -> Result<(), HardwareError> {
            if self.fail_claim {
                return Err(Self::failure("claim failed"));
            }

            self.claimed.push(interface_number);
            Ok(())
        }

        fn release_interface(&mut self, interface_number: u8) -> Result<(), HardwareError> {
            if self.fail_release {
                return Err(Self::failure("release failed"));
            }

            self.released.push(interface_number);
            Ok(())
        }

        fn set_alternate_setting(
            &mut self,
            interface_number: u8,
            alternate_setting: u8,
        ) -> Result<(), HardwareError> {
            self.alternate_settings
                .push((interface_number, alternate_setting));

            if self.fail_alternate_setting {
                return Err(Self::failure("alternate setting failed"));
            }

            Ok(())
        }

        fn configure_bulk_endpoints(
            &mut self,
            interface_number: u8,
            alternate_setting: u8,
            in_endpoint: u8,
            out_endpoint: u8,
        ) -> Result<(), HardwareError> {
            self.endpoint_configs.push((
                interface_number,
                alternate_setting,
                in_endpoint,
                out_endpoint,
            ));

            if self.fail_endpoint_setup {
                return Err(Self::failure("endpoint setup failed"));
            }

            Ok(())
        }
    }

    #[test]
    fn attach_identifies_and_claims_cp2102() {
        let mut usb = MockUsbDevice::new();

        let driver = Cp2102Driver::attach(&mut usb).unwrap();

        assert_eq!(driver.interface_number(), 0);
        assert_eq!(driver.alternate_setting(), 0);
        assert_eq!(driver.bulk_in_endpoint(), 0x81);
        assert_eq!(driver.bulk_out_endpoint(), 0x01);
        assert!(!driver.is_closed());

        assert_eq!(usb.claimed, vec![0]);
        assert!(usb.released.is_empty());
    }

    #[test]
    fn attach_rejects_unsupported_device() {
        let mut usb = MockUsbDevice::new();
        usb.descriptor.product_id = 0xEA61;

        let result = Cp2102Driver::attach(&mut usb);

        assert!(matches!(result, Err(Cp2102Error::UnsupportedDevice { .. })));

        assert!(usb.claimed.is_empty());
    }

    #[test]
    fn attach_releases_interface_when_endpoint_setup_fails() {
        let mut usb = MockUsbDevice::new();
        usb.fail_endpoint_setup = true;

        let result = Cp2102Driver::attach(&mut usb);

        assert!(matches!(result, Err(Cp2102Error::Hardware(_))));
        assert_eq!(usb.claimed, vec![0]);
        assert_eq!(usb.released, vec![0]);
    }

    #[test]
    fn attach_returns_error_when_claim_fails() {
        let mut usb = MockUsbDevice::new();
        usb.fail_claim = true;

        let result = Cp2102Driver::attach(&mut usb);

        assert!(matches!(result, Err(Cp2102Error::Hardware(_))));
        assert!(usb.claimed.is_empty());
        assert!(usb.released.is_empty());
    }

    #[test]
    fn configure_uart_sends_expected_control_requests() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        driver
            .configure_uart(&mut usb, UartConfig::default())
            .unwrap();

        assert_eq!(usb.control_calls.len(), 3);

        // Enable UART.
        assert_eq!(usb.control_calls[0].request_type, 0x41);
        assert_eq!(usb.control_calls[0].request, 0x00);
        assert_eq!(usb.control_calls[0].value, 1);

        // Set baud rate to 9600.
        assert_eq!(usb.control_calls[1].request, 0x1E);
        assert_eq!(usb.control_calls[1].value, 0);
        assert_eq!(usb.control_calls[1].length, 4);
        assert_eq!(usb.control_calls[1].data, 9600u32.to_le_bytes());

        // Set line control.
        assert_eq!(usb.control_calls[2].request, 0x03);
        assert_eq!(
            usb.control_calls[2].value,
            UartConfig::default().line_control_value()
        );
    }

    #[test]
    fn tx_queue_len_reads_little_endian_status_field() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        usb.comm_status[12..16].copy_from_slice(&0x1234_5678u32.to_le_bytes());

        assert_eq!(driver.tx_queue_len(&mut usb).unwrap(), 0x1234_5678);

        let call = usb.control_calls.last().unwrap();
        assert_eq!(call.request_type, 0xC1);
        assert_eq!(call.request, 0x10);
        assert_eq!(call.value, 0);
        assert_eq!(call.index, 0);
        assert_eq!(call.length, 19);
        assert!(call.data.is_empty());
    }

    #[test]
    fn tx_queue_len_rejects_short_status_response() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();
        usb.comm_status.truncate(18);

        assert!(matches!(
            driver.tx_queue_len(&mut usb),
            Err(Cp2102Error::ControlTransferLengthMismatch {
                expected: 19,
                actual: 18
            })
        ));
    }

    #[test]
    fn close_releases_interface() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        driver.close(&mut usb).unwrap();

        assert!(driver.is_closed());
        assert_eq!(usb.released, vec![0]);
    }

    #[test]
    fn close_is_idempotent() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        driver.close(&mut usb).unwrap();
        driver.close(&mut usb).unwrap();

        assert_eq!(usb.released, vec![0]);
    }
}

#[cfg(test)]
mod additional_tests {
    use super::tests::MockUsbDevice;
    use super::*;

    #[test]
    fn invalid_uart_config_sends_no_control_requests() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        let config = UartConfig {
            baud_rate: 0,
            ..UartConfig::default()
        };

        let result = driver.configure_uart(&mut usb, config);

        assert!(matches!(result, Err(Cp2102Error::InvalidConfiguration(_))));
        assert!(usb.control_calls.is_empty());
    }

    #[test]
    fn baud_rate_failure_attempts_to_disable_uart() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        usb.fail_control_request = Some(0x1E);

        let result = driver.configure_uart(&mut usb, UartConfig::default());

        assert!(matches!(result, Err(Cp2102Error::Hardware(_))));

        assert_eq!(usb.control_calls.len(), 3);
        assert_eq!(usb.control_calls[0].request, 0x00);
        assert_eq!(usb.control_calls[1].request, 0x1E);
        assert_eq!(usb.control_calls[2].request, 0x00);
        assert_eq!(usb.control_calls[2].value, 0);
    }

    #[test]
    fn short_control_transfer_is_rejected() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        usb.short_control_transfer = true;

        let result = driver.configure_uart(&mut usb, UartConfig::default());

        assert!(matches!(
            result,
            Err(Cp2102Error::ControlTransferLengthMismatch {
                expected: 4,
                actual: 3,
            })
        ));
    }

    #[test]
    fn unexpected_control_transfer_direction_is_rejected() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        usb.return_control_in = true;

        let result = driver.configure_uart(&mut usb, UartConfig::default());

        assert!(matches!(
            result,
            Err(Cp2102Error::UnexpectedControlTransferResult)
        ));
    }

    #[test]
    fn closed_driver_rejects_uart_configuration() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        driver.close(&mut usb).unwrap();

        let result = driver.configure_uart(&mut usb, UartConfig::default());

        assert!(matches!(result, Err(Cp2102Error::DeviceClosed)));
        assert!(usb.control_calls.is_empty());
    }
}

#[cfg(test)]
mod io_tests {
    use super::*;
    use std::io::{self, Read, Write};

    struct MockStream {
        input: Vec<u8>,
        position: usize,
        output: Vec<u8>,
        max_read: usize,
        max_write: usize,
        fail_read: bool,
        fail_write: bool,
    }

    impl MockStream {
        fn new(input: &[u8]) -> Self {
            Self {
                input: input.to_vec(),
                position: 0,
                output: Vec::new(),
                max_read: usize::MAX,
                max_write: usize::MAX,
                fail_read: false,
                fail_write: false,
            }
        }
    }

    impl Read for MockStream {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.fail_read {
                return Err(io::Error::other("mock read failure"));
            }

            let remaining = self.input.len().saturating_sub(self.position);
            let count = buffer.len().min(remaining).min(self.max_read);

            buffer[..count].copy_from_slice(&self.input[self.position..self.position + count]);

            self.position += count;
            Ok(count)
        }
    }

    impl Write for MockStream {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            if self.fail_write {
                return Err(io::Error::other("mock write failure"));
            }

            let count = buffer.len().min(self.max_write);
            self.output.extend_from_slice(&buffer[..count]);

            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn make_driver(closed: bool) -> Cp2102Driver {
        Cp2102Driver {
            interface_number: 0,
            alternate_setting: 0,
            in_endpoint: 0x81,
            out_endpoint: 0x01,
            closed,
        }
    }

    #[test]
    fn reads_data_successfully() {
        let driver = make_driver(false);
        let mut stream = MockStream::new(b"hello");
        let mut buffer = [0u8; 5];

        let count = driver.read(&mut stream, &mut buffer).unwrap();

        assert_eq!(count, 5);
        assert_eq!(&buffer, b"hello");
    }

    #[test]
    fn supports_partial_reads() {
        let driver = make_driver(false);
        let mut stream = MockStream::new(b"hello");
        stream.max_read = 2;

        let mut buffer = [0u8; 5];
        let count = driver.read(&mut stream, &mut buffer).unwrap();

        assert_eq!(count, 2);
        assert_eq!(&buffer[..2], b"he");
    }

    #[test]
    fn writes_data_successfully() {
        let driver = make_driver(false);
        let mut stream = MockStream::new(b"");

        let count = driver.write(&mut stream, b"hello").unwrap();

        assert_eq!(count, 5);
        assert_eq!(stream.output, b"hello");
    }

    #[test]
    fn supports_partial_writes() {
        let driver = make_driver(false);
        let mut stream = MockStream::new(b"");
        stream.max_write = 2;

        let count = driver.write(&mut stream, b"hello").unwrap();

        assert_eq!(count, 2);
        assert_eq!(stream.output, b"he");
    }

    #[test]
    fn handles_empty_buffers() {
        let driver = make_driver(false);
        let mut stream = MockStream::new(b"hello");

        let read_count = driver.read(&mut stream, &mut []).unwrap();
        let write_count = driver.write(&mut stream, &[]).unwrap();

        assert_eq!(read_count, 0);
        assert_eq!(write_count, 0);
        assert!(stream.output.is_empty());
    }

    #[test]
    fn propagates_read_errors() {
        let driver = make_driver(false);
        let mut stream = MockStream::new(b"hello");
        stream.fail_read = true;

        let error = driver.read(&mut stream, &mut [0u8; 5]).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::Other);
    }

    #[test]
    fn propagates_write_errors() {
        let driver = make_driver(false);
        let mut stream = MockStream::new(b"");
        stream.fail_write = true;

        let error = driver.write(&mut stream, b"hello").unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::Other);
    }

    #[test]
    fn closed_driver_rejects_read_and_write() {
        let driver = make_driver(true);
        let mut stream = MockStream::new(b"hello");

        let read_error = driver.read(&mut stream, &mut [0u8; 5]).unwrap_err();
        let write_error = driver.write(&mut stream, b"hello").unwrap_err();

        assert_eq!(read_error.kind(), io::ErrorKind::NotConnected);
        assert_eq!(write_error.kind(), io::ErrorKind::NotConnected);
    }
}

#[cfg(test)]
mod interface_tests {
    use super::tests::MockUsbDevice;
    use super::*;

    #[test]
    fn attach_rejects_missing_vendor_specific_interface() {
        let mut usb = MockUsbDevice::new();

        usb.configurations[0].interfaces[0].interface_class = 0x02;

        let result = Cp2102Driver::attach(&mut usb);

        assert!(matches!(result, Err(Cp2102Error::UsbInterfaceNotFound)));
        assert!(usb.claimed.is_empty());
    }

    #[test]
    fn attach_rejects_missing_bulk_in_endpoint() {
        let mut usb = MockUsbDevice::new();

        usb.configurations[0].interfaces[0]
            .endpoints
            .retain(|endpoint| endpoint.address & 0x80 == 0);

        let result = Cp2102Driver::attach(&mut usb);

        assert!(matches!(result, Err(Cp2102Error::BulkEndpointsNotFound)));
        assert!(usb.claimed.is_empty());
    }

    #[test]
    fn attach_rejects_missing_bulk_out_endpoint() {
        let mut usb = MockUsbDevice::new();

        usb.configurations[0].interfaces[0]
            .endpoints
            .retain(|endpoint| endpoint.address & 0x80 != 0);

        let result = Cp2102Driver::attach(&mut usb);

        assert!(matches!(result, Err(Cp2102Error::BulkEndpointsNotFound)));
        assert!(usb.claimed.is_empty());
    }

    #[test]
    fn attach_rejects_ambiguous_interfaces() {
        let mut usb = MockUsbDevice::new();

        let mut second = usb.configurations[0].interfaces[0].clone();
        second.interface_number = 1;

        usb.configurations[0].interfaces.push(second);

        let result = Cp2102Driver::attach(&mut usb);

        assert!(matches!(result, Err(Cp2102Error::AmbiguousUsbInterface)));
        assert!(usb.claimed.is_empty());
    }

    #[test]
    fn attach_configures_nonzero_alternate_setting() {
        let mut usb = MockUsbDevice::new();

        usb.configurations[0].interfaces[0].alternate_setting = 1;

        let driver = Cp2102Driver::attach(&mut usb).unwrap();

        assert_eq!(driver.interface_number(), 0);
        assert_eq!(driver.alternate_setting(), 1);

        assert_eq!(usb.claimed, vec![0]);
        assert_eq!(usb.alternate_settings, vec![(0, 1)]);

        assert_eq!(usb.endpoint_configs, vec![(0, 1, 0x81, 0x01)]);

        assert!(usb.released.is_empty());
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::tests::MockUsbDevice;
    use super::*;

    #[test]
    fn attach_releases_interface_when_alternate_setting_fails() {
        let mut usb = MockUsbDevice::new();
        usb.configurations[0].interfaces[0].alternate_setting = 1;
        usb.fail_alternate_setting = true;

        let result = Cp2102Driver::attach(&mut usb);

        assert!(matches!(result, Err(Cp2102Error::Hardware(_))));
        assert_eq!(usb.claimed, vec![0]);
        assert_eq!(usb.alternate_settings, vec![(0, 1)]);
        assert_eq!(usb.released, vec![0]);
        assert!(usb.endpoint_configs.is_empty());
    }

    #[test]
    fn close_remains_open_when_release_fails() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        usb.fail_release = true;

        let result = driver.close(&mut usb);

        assert!(matches!(result, Err(Cp2102Error::Hardware(_))));
        assert!(!driver.is_closed());
        assert!(usb.released.is_empty());
    }

    #[test]
    fn close_can_be_retried_after_release_failure() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        usb.fail_release = true;
        let first = driver.close(&mut usb);

        assert!(first.is_err());
        assert!(!driver.is_closed());

        usb.fail_release = false;
        let second = driver.close(&mut usb);

        assert!(second.is_ok());
        assert!(driver.is_closed());
        assert_eq!(usb.released, vec![0]);
    }

    #[test]
    fn close_rejects_unsupported_device_without_releasing_interface() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        usb.descriptor.product_id = 0xEA61;

        let result = driver.close(&mut usb);

        assert!(matches!(result, Err(Cp2102Error::UnsupportedDevice { .. })));
        assert!(!driver.is_closed());
        assert!(usb.released.is_empty());
    }
}

#[cfg(test)]
mod protocol_tests {
    use super::tests::MockUsbDevice;
    use super::*;

    #[test]
    fn baud_rate_is_encoded_as_little_endian() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        let config = UartConfig {
            baud_rate: 115_200,
            ..UartConfig::default()
        };

        driver.configure_uart(&mut usb, config).unwrap();

        let baud_call = &usb.control_calls[1];

        assert_eq!(baud_call.request, 0x1E);
        assert_eq!(baud_call.value, 0);
        assert_eq!(baud_call.length, 4);
        assert_eq!(baud_call.data, vec![0x00, 0xC2, 0x01, 0x00]);
    }

    #[test]
    fn control_requests_use_selected_interface_index() {
        let mut usb = MockUsbDevice::new();
        usb.configurations[0].interfaces[0].interface_number = 3;

        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        assert_eq!(driver.interface_number(), 3);
        assert_eq!(usb.claimed, vec![3]);

        driver
            .configure_uart(&mut usb, UartConfig::default())
            .unwrap();

        assert_eq!(usb.control_calls.len(), 3);

        for call in &usb.control_calls {
            assert_eq!(call.index, 3);
            assert_eq!(call.request_type, 0x41);
            assert_eq!(call.timeout_ms, 1_000);
        }
    }

    #[test]
    fn line_control_failure_attempts_to_disable_uart() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        usb.fail_control_request = Some(0x03);

        let result = driver.configure_uart(&mut usb, UartConfig::default());

        assert!(matches!(result, Err(Cp2102Error::Hardware(_))));
        assert_eq!(usb.control_calls.len(), 4);

        assert_eq!(usb.control_calls[0].request, 0x00);
        assert_eq!(usb.control_calls[0].value, 1);

        assert_eq!(usb.control_calls[1].request, 0x1E);
        assert_eq!(usb.control_calls[2].request, 0x03);

        assert_eq!(usb.control_calls[3].request, 0x00);
        assert_eq!(usb.control_calls[3].value, 0);
    }

    #[test]
    fn configure_uart_rejects_wrong_device_without_control_requests() {
        let mut usb = MockUsbDevice::new();
        let mut driver = Cp2102Driver::attach(&mut usb).unwrap();

        usb.descriptor.product_id = 0xEA61;

        let result = driver.configure_uart(&mut usb, UartConfig::default());

        assert!(matches!(result, Err(Cp2102Error::UnsupportedDevice { .. })));
        assert!(usb.control_calls.is_empty());
    }
}
