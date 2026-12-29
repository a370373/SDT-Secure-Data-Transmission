//! Active USB Bridge session for the Android hardware provider.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, ExitStatus};
use std::thread;
use std::time::{Duration, Instant};

use sdt_hardware::{
    HardwareCapabilityId, HardwareCapabilityStore, HardwareError, HardwareIo, HardwareSession,
    ProviderId, UsbConfigurationDescriptor as CoreUsbConfigurationDescriptor,
    UsbControlTransferRequest as CoreUsbControlTransferRequest,
    UsbControlTransferResult as CoreUsbControlTransferResult,
    UsbDeviceDescriptor as CoreUsbDeviceDescriptor, UsbDeviceIo,
    UsbEndpointDescriptor as CoreUsbEndpointDescriptor,
    UsbInterfaceDescriptor as CoreUsbInterfaceDescriptor,
};
use sdt_usb_bridge_protocol::{
    BridgeRequest, BridgeResponse, MAX_USB_TRANSFER_SIZE, PROTOCOL_VERSION,
    UsbConfigurationDescriptor, UsbDeviceDescriptor, read_frame, write_frame,
};

use crate::backend::ANDROID_PROVIDER_ID;

const USB_TRANSFER_TIMEOUT_MS: u32 = 20_000;
const IPC_READ_TIMEOUT_SECS: u64 = 15;

/// Result of a USB control transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsbControlTransferResult {
    In(Vec<u8>),
    Out { transferred: u32 },
}

/// Selected USB bulk endpoint pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BulkEndpointConfig {
    interface_number: u8,
    alternate_setting: u8,
    in_endpoint: u8,
    out_endpoint: u8,
    in_max_packet_size: usize,
}

/// Active session connected to the SDT USB Bridge.
pub struct TermuxUsbSession {
    stream: UnixStream,
    child: Option<Child>,
    descriptor: UsbDeviceDescriptor,
    core_descriptor: CoreUsbDeviceDescriptor,
    capability_store: HardwareCapabilityStore,
    claimed_interfaces: HashSet<u8>,
    active_alternate_settings: HashMap<u8, u8>,
    bulk_endpoints: Option<BulkEndpointConfig>,
    rx_buffer: VecDeque<u8>,
    closed: bool,
}

impl TermuxUsbSession {
    /// Complete the Bridge handshake and create an active session.
    pub(crate) fn connect(mut stream: UnixStream, mut child: Child) -> Result<Self, HardwareError> {
        let result = (|| {
            stream
                .set_read_timeout(Some(Duration::from_secs(IPC_READ_TIMEOUT_SECS)))
                .map_err(|error| format!("failed to set IPC read timeout: {error}"))?;

            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .map_err(|error| format!("failed to set IPC write timeout: {error}"))?;

            let response: BridgeResponse = read_frame(&mut stream)
                .map_err(|error| format!("failed to receive Bridge handshake: {error}"))?;

            match response {
                BridgeResponse::Ready {
                    protocol_version,
                    device,
                } => {
                    if protocol_version != PROTOCOL_VERSION {
                        return Err(format!(
                            "Bridge protocol version mismatch: expected {}, received {}",
                            PROTOCOL_VERSION, protocol_version
                        ));
                    }

                    Ok(device)
                }
                BridgeResponse::Error { code, message } => {
                    Err(format!("Bridge initialization failed [{code}]: {message}"))
                }
                other => Err(format!("unexpected Bridge handshake response: {other:?}")),
            }
        })();

        match result {
            Ok(descriptor) => {
                let core_descriptor = convert_device_descriptor(&descriptor);
                let mut capability_store = HardwareCapabilityStore::new();
                capability_store.insert(
                    HardwareCapabilityId::new("usb.device-descriptor"),
                    descriptor.clone(),
                );

                Ok(Self {
                    stream,
                    child: Some(child),
                    descriptor,
                    core_descriptor,
                    capability_store,
                    claimed_interfaces: HashSet::new(),
                    active_alternate_settings: HashMap::new(),
                    bulk_endpoints: None,
                    rx_buffer: VecDeque::new(),
                    closed: false,
                })
            }
            Err(message) => {
                terminate_child(&mut child);
                Err(provider_error(message))
            }
        }
    }

    /// Send one IPC request and receive its response.
    fn request(&mut self, request: &BridgeRequest) -> Result<BridgeResponse, HardwareError> {
        if self.closed {
            return Err(provider_error("USB session is closed"));
        }

        write_frame(&mut self.stream, request)
            .map_err(|error| provider_error(format!("failed to send Bridge request: {error}")))?;

        let response: BridgeResponse = read_frame(&mut self.stream).map_err(|error| {
            provider_error(format!("failed to receive Bridge response: {error}"))
        })?;

        match response {
            BridgeResponse::Error { code, message } => {
                Err(provider_error(format!("Bridge error [{code}]: {message}")))
            }
            response => Ok(response),
        }
    }

    /// Perform a generic USB control transfer.
    ///
    /// For IN transfers, `data` must be empty and the returned data is
    /// contained in `UsbControlTransferResult::In`.
    /// For OUT transfers, `data.len()` must equal `length`.
    pub fn control_transfer(
        &mut self,
        request: CoreUsbControlTransferRequest<'_>,
    ) -> Result<UsbControlTransferResult, HardwareError> {
        let CoreUsbControlTransferRequest {
            request_type,
            request,
            value,
            index,
            length,
            data,
            timeout_ms,
        } = request;

        let is_in = request_type & 0x80 != 0;

        if length as usize > MAX_USB_TRANSFER_SIZE {
            return Err(provider_error(
                "USB control transfer exceeds maximum transfer size",
            ));
        }

        if is_in && !data.is_empty() {
            return Err(provider_error(
                "IN control transfer must not contain output data",
            ));
        }

        if !is_in && data.len() != length as usize {
            return Err(provider_error("OUT control transfer data length mismatch"));
        }

        let request_data = if is_in { Vec::new() } else { data.to_vec() };

        match self.request(&BridgeRequest::ControlTransfer {
            request_type,
            request,
            value,
            index,
            length,
            data: request_data,
            timeout_ms,
        })? {
            BridgeResponse::ControlData(response_data) if is_in => {
                if response_data.len() > length as usize {
                    return Err(provider_error(
                        "Bridge returned more control data than requested",
                    ));
                }

                Ok(UsbControlTransferResult::In(response_data))
            }
            BridgeResponse::TransferComplete { transferred } if !is_in => {
                if transferred > length as u32 {
                    return Err(provider_error(
                        "Bridge reported more control data than supplied",
                    ));
                }

                Ok(UsbControlTransferResult::Out { transferred })
            }
            other => Err(provider_error(format!(
                "unexpected USB control transfer response: {other:?}"
            ))),
        }
    }

    /// Retrieve all USB configurations and their interface descriptors.
    pub fn get_configurations(&mut self) -> Result<Vec<UsbConfigurationDescriptor>, HardwareError> {
        match self.request(&BridgeRequest::GetConfigurations)? {
            BridgeResponse::Configurations(configurations) => Ok(configurations),
            other => Err(provider_error(format!(
                "unexpected GetConfigurations response: {other:?}"
            ))),
        }
    }

    /// Claim a USB interface for exclusive access.
    pub fn claim_interface(&mut self, interface_number: u8) -> Result<(), HardwareError> {
        if self.claimed_interfaces.contains(&interface_number) {
            return Err(provider_error(format!(
                "USB interface {interface_number} is already claimed"
            )));
        }

        match self.request(&BridgeRequest::ClaimInterface { interface_number })? {
            BridgeResponse::InterfaceClaimed => {
                self.claimed_interfaces.insert(interface_number);
                self.active_alternate_settings.insert(interface_number, 0);
                Ok(())
            }
            other => Err(provider_error(format!(
                "unexpected ClaimInterface response: {other:?}"
            ))),
        }
    }

    /// Release a previously claimed USB interface.
    pub fn release_interface(&mut self, interface_number: u8) -> Result<(), HardwareError> {
        if !self.claimed_interfaces.contains(&interface_number) {
            return Err(provider_error(format!(
                "USB interface {interface_number} is not claimed"
            )));
        }

        match self.request(&BridgeRequest::ReleaseInterface { interface_number })? {
            BridgeResponse::InterfaceReleased => {
                self.claimed_interfaces.remove(&interface_number);
                self.active_alternate_settings.remove(&interface_number);

                if self
                    .bulk_endpoints
                    .is_some_and(|endpoints| endpoints.interface_number == interface_number)
                {
                    self.bulk_endpoints = None;
                    self.rx_buffer.clear();
                }

                Ok(())
            }
            other => Err(provider_error(format!(
                "unexpected ReleaseInterface response: {other:?}"
            ))),
        }
    }

    /// Select an alternate setting on a claimed USB interface.
    pub fn set_alternate_setting(
        &mut self,
        interface_number: u8,
        alternate_setting: u8,
    ) -> Result<(), HardwareError> {
        if !self.claimed_interfaces.contains(&interface_number) {
            return Err(provider_error(format!(
                "USB interface {interface_number} must be claimed first"
            )));
        }

        match self.request(&BridgeRequest::SetAlternateSetting {
            interface_number,
            alternate_setting,
        })? {
            BridgeResponse::AlternateSettingSelected => {
                self.active_alternate_settings
                    .insert(interface_number, alternate_setting);
                if self
                    .bulk_endpoints
                    .is_some_and(|endpoints| endpoints.interface_number == interface_number)
                {
                    self.bulk_endpoints = None;
                    self.rx_buffer.clear();
                }

                Ok(())
            }
            other => Err(provider_error(format!(
                "unexpected SetAlternateSetting response: {other:?}"
            ))),
        }
    }

    /// Check whether this session currently owns an interface.
    pub fn is_interface_claimed(&self, interface_number: u8) -> bool {
        self.claimed_interfaces.contains(&interface_number)
    }

    /// Configure an explicitly selected bulk IN/OUT endpoint pair.
    ///
    /// The interface must already be claimed and its alternate setting
    /// must already have been selected.
    pub fn configure_bulk_endpoints(
        &mut self,
        interface_number: u8,
        alternate_setting: u8,
        in_endpoint: u8,
        out_endpoint: u8,
    ) -> Result<(), HardwareError> {
        if !self.claimed_interfaces.contains(&interface_number) {
            return Err(provider_error(format!(
                "USB interface {interface_number} must be claimed first"
            )));
        }

        if in_endpoint & 0x80 == 0 {
            return Err(provider_error(
                "Bulk IN endpoint must have the USB IN direction bit set",
            ));
        }

        if out_endpoint & 0x80 != 0 {
            return Err(provider_error(
                "Bulk OUT endpoint must have the USB IN direction bit cleared",
            ));
        }

        if self.active_alternate_settings.get(&interface_number) != Some(&alternate_setting) {
            return Err(provider_error(format!(
                "USB interface {interface_number} alternate setting {alternate_setting} is not active"
            )));
        }

        let configurations = self.get_configurations()?;

        let interface = configurations
            .iter()
            .flat_map(|configuration| configuration.interfaces.iter())
            .find(|interface| {
                interface.interface_number == interface_number
                    && interface.alternate_setting == alternate_setting
            })
            .ok_or_else(|| {
                provider_error(format!(
                    "USB interface {interface_number}, alternate setting                      {alternate_setting} was not found"
                ))
            })?;

        let find_bulk_endpoint = |address: u8| {
            interface
                .endpoints
                .iter()
                .find(|endpoint| endpoint.address == address && endpoint.attributes & 0x03 == 0x02)
        };

        let in_descriptor = find_bulk_endpoint(in_endpoint).ok_or_else(|| {
            provider_error(format!(
                "Endpoint 0x{in_endpoint:02x} is not a bulk endpoint in the selected interface"
            ))
        })?;

        if find_bulk_endpoint(out_endpoint).is_none() {
            return Err(provider_error(format!(
                "Endpoint 0x{out_endpoint:02x} is not a bulk endpoint in the selected interface"
            )));
        }

        let in_max_packet_size = usize::from(in_descriptor.max_packet_size);
        if in_max_packet_size == 0 || in_max_packet_size > MAX_USB_TRANSFER_SIZE {
            return Err(provider_error(format!(
                "Invalid USB IN endpoint max packet size: {in_max_packet_size}"
            )));
        }

        self.rx_buffer.clear();
        self.bulk_endpoints = Some(BulkEndpointConfig {
            interface_number,
            alternate_setting,
            in_endpoint,
            out_endpoint,
            in_max_packet_size,
        });

        Ok(())
    }

    /// Return the currently configured bulk endpoint addresses.
    pub fn bulk_endpoint_addresses(&self) -> Option<(u8, u8)> {
        self.bulk_endpoints
            .map(|endpoints| (endpoints.in_endpoint, endpoints.out_endpoint))
    }

    /// Return the USB descriptor reported by the Bridge.
    pub fn descriptor(&self) -> &UsbDeviceDescriptor {
        &self.descriptor
    }

    fn wait_for_child(&mut self, timeout: Duration) -> Result<(), String> {
        let Some(child) = self.child.as_mut() else {
            return Ok(());
        };

        let deadline = Instant::now() + timeout;

        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    self.child = None;
                    return check_exit_status(status);
                }
                Ok(None) => {}
                Err(error) => {
                    return Err(format!("failed to check Bridge process: {error}"));
                }
            }

            if Instant::now() >= deadline {
                terminate_child(child);
                self.child = None;
                return Err("Bridge process did not exit before timeout".into());
            }

            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Read for TermuxUsbSession {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }

        let endpoints = self.bulk_endpoints.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotConnected,
                "USB bulk endpoints are not configured",
            )
        })?;

        if !self
            .claimed_interfaces
            .contains(&endpoints.interface_number)
        {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "USB interface is no longer claimed",
            ));
        }

        if self.rx_buffer.is_empty() {
            let length = buffer
                .len()
                .max(endpoints.in_max_packet_size)
                .min(MAX_USB_TRANSFER_SIZE);

            eprintln!(
                "[SDT-USB][PROVIDER][IN] request endpoint=0x{:02x} requested={} timeout_ms={}",
                endpoints.in_endpoint, length, USB_TRANSFER_TIMEOUT_MS
            );

            let response = self
                .request(&BridgeRequest::BulkRead {
                    endpoint: endpoints.in_endpoint,
                    length: length as u32,
                    timeout_ms: USB_TRANSFER_TIMEOUT_MS,
                })
                .map_err(|error| {
                    let message = error.to_string();
                    let kind = if message.contains("LIBUSB_ERROR_TIMEOUT") {
                        io::ErrorKind::TimedOut
                    } else {
                        io::ErrorKind::Other
                    };
                    eprintln!(
                        "[SDT-USB][PROVIDER][IN] error endpoint=0x{:02x}: {}",
                        endpoints.in_endpoint, message
                    );
                    io::Error::new(kind, message)
                })?;

            match response {
                BridgeResponse::BulkData(data) => {
                    eprintln!(
                        "[SDT-USB][PROVIDER][IN] response endpoint=0x{:02x} received={} bytes",
                        endpoints.in_endpoint,
                        data.len()
                    );
                    if data.len() > length {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "Bridge returned more USB data than requested",
                        ));
                    }

                    if data.is_empty() {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            format!(
                                "USB bulk read returned no data: endpoint=0x{:02x}, requested={} bytes",
                                endpoints.in_endpoint, length
                            ),
                        ));
                    }

                    self.rx_buffer.extend(data);
                }
                other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("unexpected BulkRead response: {other:?}"),
                    ));
                }
            }
        }

        let count = buffer.len().min(self.rx_buffer.len());
        for slot in &mut buffer[..count] {
            *slot = self
                .rx_buffer
                .pop_front()
                .expect("count is bounded by queue length");
        }

        Ok(count)
    }
}

impl Write for TermuxUsbSession {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }

        let endpoints = self.bulk_endpoints.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotConnected,
                "USB bulk endpoints are not configured",
            )
        })?;

        if !self
            .claimed_interfaces
            .contains(&endpoints.interface_number)
        {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "USB interface is no longer claimed",
            ));
        }

        let length = buffer.len().min(MAX_USB_TRANSFER_SIZE);

        eprintln!(
            "[SDT-USB][PROVIDER][OUT] request endpoint=0x{:02x} requested={} timeout_ms={}",
            endpoints.out_endpoint, length, USB_TRANSFER_TIMEOUT_MS
        );

        let response = self
            .request(&BridgeRequest::BulkWrite {
                endpoint: endpoints.out_endpoint,
                data: buffer[..length].to_vec(),
                timeout_ms: USB_TRANSFER_TIMEOUT_MS,
            })
            .map_err(|error| {
                eprintln!(
                    "[SDT-USB][PROVIDER][OUT] error endpoint=0x{:02x}: {}",
                    endpoints.out_endpoint, error
                );
                io::Error::other(error.to_string())
            })?;

        match response {
            BridgeResponse::TransferComplete { transferred } => {
                let transferred = transferred as usize;
                eprintln!(
                    "[SDT-USB][PROVIDER][OUT] completed endpoint=0x{:02x} transferred={}/{} bytes",
                    endpoints.out_endpoint, transferred, length
                );

                if transferred > length {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Bridge reported more bytes written than supplied",
                    ));
                }

                Ok(transferred)
            }
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected BulkWrite response: {other:?}"),
            )),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.closed {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "USB session is closed",
            ));
        }

        Ok(())
    }
}

impl UsbDeviceIo for TermuxUsbSession {
    fn descriptor(&self) -> &CoreUsbDeviceDescriptor {
        &self.core_descriptor
    }

    fn get_configurations(&mut self) -> Result<Vec<CoreUsbConfigurationDescriptor>, HardwareError> {
        TermuxUsbSession::get_configurations(self).map(|configurations| {
            configurations
                .iter()
                .map(convert_configuration_descriptor)
                .collect()
        })
    }

    fn control_transfer(
        &mut self,
        request: CoreUsbControlTransferRequest<'_>,
    ) -> Result<CoreUsbControlTransferResult, HardwareError> {
        TermuxUsbSession::control_transfer(self, request).map(|result| match result {
            UsbControlTransferResult::In(data) => CoreUsbControlTransferResult::In(data),
            UsbControlTransferResult::Out { transferred } => {
                CoreUsbControlTransferResult::Out { transferred }
            }
        })
    }

    fn claim_interface(&mut self, interface_number: u8) -> Result<(), HardwareError> {
        TermuxUsbSession::claim_interface(self, interface_number)
    }

    fn release_interface(&mut self, interface_number: u8) -> Result<(), HardwareError> {
        TermuxUsbSession::release_interface(self, interface_number)
    }

    fn set_alternate_setting(
        &mut self,
        interface_number: u8,
        alternate_setting: u8,
    ) -> Result<(), HardwareError> {
        TermuxUsbSession::set_alternate_setting(self, interface_number, alternate_setting)
    }

    fn configure_bulk_endpoints(
        &mut self,
        interface_number: u8,
        alternate_setting: u8,
        in_endpoint: u8,
        out_endpoint: u8,
    ) -> Result<(), HardwareError> {
        TermuxUsbSession::configure_bulk_endpoints(
            self,
            interface_number,
            alternate_setting,
            in_endpoint,
            out_endpoint,
        )
    }
}

fn convert_device_descriptor(descriptor: &UsbDeviceDescriptor) -> CoreUsbDeviceDescriptor {
    CoreUsbDeviceDescriptor {
        usb_version: descriptor.usb_version,
        device_class: descriptor.device_class,
        device_subclass: descriptor.device_subclass,
        device_protocol: descriptor.device_protocol,
        max_packet_size_zero: descriptor.max_packet_size_zero,
        vendor_id: descriptor.vendor_id,
        product_id: descriptor.product_id,
        device_version: descriptor.device_version,
        manufacturer_string_index: descriptor.manufacturer_string_index,
        product_string_index: descriptor.product_string_index,
        serial_number_string_index: descriptor.serial_number_string_index,
        configuration_count: descriptor.configuration_count,
    }
}

fn convert_configuration_descriptor(
    descriptor: &UsbConfigurationDescriptor,
) -> CoreUsbConfigurationDescriptor {
    CoreUsbConfigurationDescriptor {
        configuration_value: descriptor.configuration_value,
        attributes: descriptor.attributes,
        max_power: descriptor.max_power,
        interfaces: descriptor
            .interfaces
            .iter()
            .map(|interface| CoreUsbInterfaceDescriptor {
                interface_number: interface.interface_number,
                alternate_setting: interface.alternate_setting,
                interface_class: interface.interface_class,
                interface_subclass: interface.interface_subclass,
                interface_protocol: interface.interface_protocol,
                endpoints: interface
                    .endpoints
                    .iter()
                    .map(|endpoint| CoreUsbEndpointDescriptor {
                        address: endpoint.address,
                        attributes: endpoint.attributes,
                        max_packet_size: endpoint.max_packet_size,
                        interval: endpoint.interval,
                    })
                    .collect(),
            })
            .collect(),
    }
}

impl HardwareSession for TermuxUsbSession {
    fn capability_store(&mut self) -> Option<&mut HardwareCapabilityStore> {
        Some(&mut self.capability_store)
    }

    fn usb_device(&mut self) -> Option<&mut dyn UsbDeviceIo> {
        if self.closed {
            return None;
        }

        Some(self)
    }

    fn byte_stream(&mut self) -> Option<&mut dyn HardwareIo> {
        let endpoints = self.bulk_endpoints?;

        if self.closed
            || !self
                .claimed_interfaces
                .contains(&endpoints.interface_number)
        {
            return None;
        }

        Some(self)
    }

    fn close(&mut self) -> Result<(), HardwareError> {
        if self.closed {
            return Ok(());
        }

        write_frame(&mut self.stream, &BridgeRequest::Close)
            .map_err(|error| provider_error(format!("failed to send Close: {error}")))?;

        let response: BridgeResponse = read_frame(&mut self.stream)
            .map_err(|error| provider_error(format!("failed to receive Closed: {error}")))?;

        match response {
            BridgeResponse::Closed => {}
            BridgeResponse::Error { code, message } => {
                return Err(provider_error(format!(
                    "Bridge rejected Close [{code}]: {message}"
                )));
            }
            other => {
                return Err(provider_error(format!(
                    "unexpected response to Close: {other:?}"
                )));
            }
        }

        self.closed = true;

        self.wait_for_child(Duration::from_secs(2))
            .map_err(provider_error)?;

        Ok(())
    }
}

impl Drop for TermuxUsbSession {
    fn drop(&mut self) {
        if !self.closed {
            let _ = self.close();
        }

        if let Some(child) = self.child.as_mut() {
            terminate_child(child);
        }

        self.child = None;
    }
}

fn provider_error(message: impl Into<String>) -> HardwareError {
    HardwareError::ProviderFailure {
        provider_id: ProviderId::new(ANDROID_PROVIDER_ID),
        message: message.into(),
    }
}

fn check_exit_status(status: ExitStatus) -> Result<(), String> {
    if status.success() {
        Ok(())
    } else {
        Err(format!("Bridge process exited unsuccessfully: {status}"))
    }
}

fn terminate_child(child: &mut Child) {
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
    }

    let _ = child.wait();
}

#[allow(dead_code)]
fn _io_error_message(error: io::Error) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdt_usb_bridge_protocol::{UsbEndpointDescriptor, UsbInterfaceDescriptor};
    use std::os::unix::net::UnixStream;
    use std::process::Command;

    fn test_descriptor() -> UsbDeviceDescriptor {
        UsbDeviceDescriptor {
            usb_version: 0x0200,
            device_class: 0,
            device_subclass: 0,
            device_protocol: 0,
            max_packet_size_zero: 64,
            vendor_id: 0x1234,
            product_id: 0x5678,
            device_version: 0x0100,
            manufacturer_string_index: 1,
            product_string_index: 2,
            serial_number_string_index: 3,
            configuration_count: 1,
        }
    }

    fn test_configurations() -> Vec<UsbConfigurationDescriptor> {
        vec![UsbConfigurationDescriptor {
            configuration_value: 1,
            attributes: 0x80,
            max_power: 50,
            interfaces: vec![UsbInterfaceDescriptor {
                interface_number: 0,
                alternate_setting: 0,
                interface_class: 0xff,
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
                        address: 0x02,
                        attributes: 0x02,
                        max_packet_size: 64,
                        interval: 0,
                    },
                ],
            }],
        }]
    }

    fn long_running_child() -> Child {
        Command::new("sh")
            .arg("-c")
            .arg("sleep 30")
            .spawn()
            .expect("test child should start")
    }

    #[test]
    fn completes_handshake_and_closes_session() {
        let (client, mut bridge) = UnixStream::pair().expect("socket pair should be created");

        let bridge_thread = thread::spawn(move || {
            write_frame(
                &mut bridge,
                &BridgeResponse::Ready {
                    protocol_version: PROTOCOL_VERSION,
                    device: test_descriptor(),
                },
            )
            .expect("Ready should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("Close should be received");

            assert!(matches!(request, BridgeRequest::Close));

            write_frame(&mut bridge, &BridgeResponse::Closed).expect("Closed should be sent");
        });

        let child = Command::new("sh")
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .expect("test child should start");

        let mut session =
            TermuxUsbSession::connect(client, child).expect("handshake should succeed");

        assert_eq!(session.descriptor().vendor_id, 0x1234);
        assert_eq!(session.descriptor().product_id, 0x5678);

        session.close().expect("session should close");
        session.close().expect("repeated close should be harmless");

        bridge_thread.join().expect("bridge thread should finish");
    }

    #[test]
    fn stores_usb_descriptor_in_hardware_capabilities() {
        let (client, mut bridge) = UnixStream::pair().expect("socket pair should be created");

        let bridge_thread = thread::spawn(move || {
            write_frame(
                &mut bridge,
                &BridgeResponse::Ready {
                    protocol_version: PROTOCOL_VERSION,
                    device: test_descriptor(),
                },
            )
            .expect("Ready should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("Close should be received");
            assert!(matches!(request, BridgeRequest::Close));

            write_frame(&mut bridge, &BridgeResponse::Closed).expect("Closed should be sent");
        });

        let child = Command::new("sh")
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .expect("test child should start");

        let mut session =
            TermuxUsbSession::connect(client, child).expect("handshake should succeed");

        let descriptor = session
            .capability_store()
            .expect("capability store should exist")
            .get::<UsbDeviceDescriptor>(&HardwareCapabilityId::new("usb.device-descriptor"))
            .expect("USB descriptor capability should exist");

        assert_eq!(descriptor.vendor_id, 0x1234);
        assert_eq!(descriptor.product_id, 0x5678);

        session.close().expect("session should close");
        bridge_thread.join().expect("bridge thread should finish");
    }

    #[test]
    fn rejects_bulk_endpoints_for_inactive_alternate_setting() {
        let (client, mut bridge) = UnixStream::pair().expect("socket pair should be created");

        let bridge_thread = thread::spawn(move || {
            write_frame(
                &mut bridge,
                &BridgeResponse::Ready {
                    protocol_version: PROTOCOL_VERSION,
                    device: test_descriptor(),
                },
            )
            .expect("Ready should be sent");

            let request: BridgeRequest =
                read_frame(&mut bridge).expect("ClaimInterface should arrive");
            assert!(matches!(
                request,
                BridgeRequest::ClaimInterface {
                    interface_number: 0
                }
            ));
            write_frame(&mut bridge, &BridgeResponse::InterfaceClaimed)
                .expect("Claim response should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("Close should arrive");
            assert!(matches!(request, BridgeRequest::Close));

            write_frame(&mut bridge, &BridgeResponse::Closed).expect("Closed should be sent");
        });

        let child = Command::new("sh")
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .expect("test child should start");

        let mut session =
            TermuxUsbSession::connect(client, child).expect("handshake should succeed");

        session.claim_interface(0).expect("claim should succeed");

        let result = session.configure_bulk_endpoints(0, 1, 0x81, 0x02);

        assert!(result.is_err());
        assert_eq!(session.bulk_endpoint_addresses(), None);

        session.close().expect("session should close");
        bridge_thread.join().expect("Bridge thread should finish");
    }

    #[test]
    fn control_transfer_supports_in_out_and_zero_length() {
        let (client, mut bridge) = UnixStream::pair().expect("socket pair should be created");

        let bridge_thread = thread::spawn(move || {
            write_frame(
                &mut bridge,
                &BridgeResponse::Ready {
                    protocol_version: PROTOCOL_VERSION,
                    device: test_descriptor(),
                },
            )
            .expect("Ready should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("Control IN should arrive");
            assert!(matches!(
                request,
                BridgeRequest::ControlTransfer {
                    request_type: 0x80,
                    request: 6,
                    value: 0x0100,
                    index: 0,
                    length: 2,
                    ref data,
                    timeout_ms: 500,
                } if data.is_empty()
            ));
            write_frame(&mut bridge, &BridgeResponse::ControlData(vec![0x12, 0x34]))
                .expect("Control IN response should be sent");

            let request: BridgeRequest =
                read_frame(&mut bridge).expect("Control OUT should arrive");
            assert!(matches!(
                request,
                BridgeRequest::ControlTransfer {
                    request_type: 0x00,
                    request: 9,
                    value: 1,
                    index: 0,
                    length: 2,
                    ref data,
                    timeout_ms: 700,
                } if data == &[7, 8]
            ));
            write_frame(
                &mut bridge,
                &BridgeResponse::TransferComplete { transferred: 2 },
            )
            .expect("Control OUT response should be sent");

            let request: BridgeRequest =
                read_frame(&mut bridge).expect("Zero-length transfer should arrive");
            assert!(matches!(
                request,
                BridgeRequest::ControlTransfer {
                    request_type: 0x00,
                    request: 1,
                    length: 0,
                    ref data,
                    ..
                } if data.is_empty()
            ));
            write_frame(
                &mut bridge,
                &BridgeResponse::TransferComplete { transferred: 0 },
            )
            .expect("Zero-length response should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("Close should arrive");
            assert!(matches!(request, BridgeRequest::Close));
            write_frame(&mut bridge, &BridgeResponse::Closed).expect("Closed should be sent");
        });

        let child = Command::new("sh")
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .expect("test child should start");

        let mut session =
            TermuxUsbSession::connect(client, child).expect("handshake should succeed");

        assert_eq!(
            session
                .control_transfer(CoreUsbControlTransferRequest {
                    request_type: 0x80,
                    request: 6,
                    value: 0x0100,
                    index: 0,
                    length: 2,
                    data: &[],
                    timeout_ms: 500,
                })
                .expect("Control IN should succeed"),
            UsbControlTransferResult::In(vec![0x12, 0x34])
        );

        assert_eq!(
            session
                .control_transfer(CoreUsbControlTransferRequest {
                    request_type: 0x00,
                    request: 9,
                    value: 1,
                    index: 0,
                    length: 2,
                    data: &[7, 8],
                    timeout_ms: 700,
                })
                .expect("Control OUT should succeed"),
            UsbControlTransferResult::Out { transferred: 2 }
        );

        assert_eq!(
            session
                .control_transfer(CoreUsbControlTransferRequest {
                    request_type: 0x00,
                    request: 1,
                    value: 0,
                    index: 0,
                    length: 0,
                    data: &[],
                    timeout_ms: 500,
                })
                .expect("zero-length Control OUT should succeed"),
            UsbControlTransferResult::Out { transferred: 0 }
        );

        session.close().expect("session should close");
        bridge_thread.join().expect("Bridge thread should finish");
    }

    #[test]
    fn rejects_invalid_control_transfer_input_before_ipc() {
        let (client, mut bridge) = UnixStream::pair().expect("socket pair should be created");

        let bridge_thread = thread::spawn(move || {
            write_frame(
                &mut bridge,
                &BridgeResponse::Ready {
                    protocol_version: PROTOCOL_VERSION,
                    device: test_descriptor(),
                },
            )
            .expect("Ready should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("Close should arrive");
            assert!(matches!(request, BridgeRequest::Close));
            write_frame(&mut bridge, &BridgeResponse::Closed).expect("Closed should be sent");
        });

        let child = Command::new("sh")
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .expect("test child should start");

        let mut session =
            TermuxUsbSession::connect(client, child).expect("handshake should succeed");

        assert!(
            session
                .control_transfer(CoreUsbControlTransferRequest {
                    request_type: 0x80,
                    request: 6,
                    value: 0,
                    index: 0,
                    length: 2,
                    data: &[1],
                    timeout_ms: 500,
                })
                .is_err()
        );
        assert!(
            session
                .control_transfer(CoreUsbControlTransferRequest {
                    request_type: 0x00,
                    request: 9,
                    value: 0,
                    index: 0,
                    length: 2,
                    data: &[1],
                    timeout_ms: 500,
                })
                .is_err()
        );
        assert!(
            session
                .control_transfer(CoreUsbControlTransferRequest {
                    request_type: 0x00,
                    request: 9,
                    value: 0,
                    index: 0,
                    length: 0,
                    data: &[1],
                    timeout_ms: 500,
                })
                .is_err()
        );

        session.close().expect("session should close");
        bridge_thread.join().expect("Bridge thread should finish");
    }

    #[test]
    fn rejects_control_in_response_longer_than_requested() {
        let (client, mut bridge) = UnixStream::pair().expect("socket pair should be created");

        let bridge_thread = thread::spawn(move || {
            write_frame(
                &mut bridge,
                &BridgeResponse::Ready {
                    protocol_version: PROTOCOL_VERSION,
                    device: test_descriptor(),
                },
            )
            .expect("Ready should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("Control IN should arrive");
            assert!(matches!(
                request,
                BridgeRequest::ControlTransfer {
                    request_type: 0x80,
                    length: 2,
                    ..
                }
            ));

            write_frame(&mut bridge, &BridgeResponse::ControlData(vec![1, 2, 3]))
                .expect("oversized response should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("Close should arrive");
            assert!(matches!(request, BridgeRequest::Close));
            write_frame(&mut bridge, &BridgeResponse::Closed).expect("Closed should be sent");
        });

        let child = Command::new("sh")
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .expect("test child should start");

        let mut session =
            TermuxUsbSession::connect(client, child).expect("handshake should succeed");

        assert!(
            session
                .control_transfer(CoreUsbControlTransferRequest {
                    request_type: 0x80,
                    request: 6,
                    value: 0,
                    index: 0,
                    length: 2,
                    data: &[],
                    timeout_ms: 500,
                })
                .is_err()
        );

        session.close().expect("session should close");
        bridge_thread.join().expect("Bridge thread should finish");
    }

    #[test]
    fn byte_stream_requires_claimed_interface_and_configured_bulk_endpoints() {
        let (client, mut bridge) = UnixStream::pair().expect("socket pair should be created");

        let bridge_thread = thread::spawn(move || {
            write_frame(
                &mut bridge,
                &BridgeResponse::Ready {
                    protocol_version: PROTOCOL_VERSION,
                    device: test_descriptor(),
                },
            )
            .expect("Ready should be sent");

            let request: BridgeRequest =
                read_frame(&mut bridge).expect("ClaimInterface should arrive");
            assert!(matches!(
                request,
                BridgeRequest::ClaimInterface {
                    interface_number: 0
                }
            ));
            write_frame(&mut bridge, &BridgeResponse::InterfaceClaimed)
                .expect("Claim response should be sent");

            let request: BridgeRequest =
                read_frame(&mut bridge).expect("SetAlternateSetting should arrive");
            assert!(matches!(
                request,
                BridgeRequest::SetAlternateSetting {
                    interface_number: 0,
                    alternate_setting: 0
                }
            ));
            write_frame(&mut bridge, &BridgeResponse::AlternateSettingSelected)
                .expect("Alternate setting response should be sent");

            let request: BridgeRequest =
                read_frame(&mut bridge).expect("GetConfigurations should arrive");
            assert!(matches!(request, BridgeRequest::GetConfigurations));
            write_frame(
                &mut bridge,
                &BridgeResponse::Configurations(test_configurations()),
            )
            .expect("Configurations should be sent");

            let request: BridgeRequest =
                read_frame(&mut bridge).expect("ReleaseInterface should arrive");
            assert!(matches!(
                request,
                BridgeRequest::ReleaseInterface {
                    interface_number: 0
                }
            ));
            write_frame(&mut bridge, &BridgeResponse::InterfaceReleased)
                .expect("Release response should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("Close should arrive");
            assert!(matches!(request, BridgeRequest::Close));
            write_frame(&mut bridge, &BridgeResponse::Closed).expect("Closed should be sent");
        });

        let child = Command::new("sh")
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .expect("test child should start");

        let mut session =
            TermuxUsbSession::connect(client, child).expect("handshake should succeed");

        assert!(session.byte_stream().is_none());

        session.claim_interface(0).expect("claim should succeed");
        assert!(session.byte_stream().is_none());

        session
            .set_alternate_setting(0, 0)
            .expect("alternate setting should succeed");

        session
            .configure_bulk_endpoints(0, 0, 0x81, 0x02)
            .expect("bulk endpoints should configure");

        assert_eq!(session.bulk_endpoint_addresses(), Some((0x81, 0x02)));
        assert!(session.byte_stream().is_some());

        session
            .release_interface(0)
            .expect("release should succeed");

        assert!(session.byte_stream().is_none());
        assert_eq!(session.bulk_endpoint_addresses(), None);

        session.close().expect("session should close");
        bridge_thread.join().expect("Bridge thread should finish");
    }

    #[test]
    fn transfers_bulk_data_through_bridge_ipc() {
        let (client, mut bridge) = UnixStream::pair().expect("socket pair should be created");

        let bridge_thread = thread::spawn(move || {
            write_frame(
                &mut bridge,
                &BridgeResponse::Ready {
                    protocol_version: PROTOCOL_VERSION,
                    device: test_descriptor(),
                },
            )
            .expect("Ready should be sent");

            let request: BridgeRequest =
                read_frame(&mut bridge).expect("ClaimInterface should arrive");
            assert!(matches!(
                request,
                BridgeRequest::ClaimInterface {
                    interface_number: 0
                }
            ));
            write_frame(&mut bridge, &BridgeResponse::InterfaceClaimed)
                .expect("Claim response should be sent");

            let request: BridgeRequest =
                read_frame(&mut bridge).expect("SetAlternateSetting should arrive");
            assert!(matches!(
                request,
                BridgeRequest::SetAlternateSetting {
                    interface_number: 0,
                    alternate_setting: 0
                }
            ));
            write_frame(&mut bridge, &BridgeResponse::AlternateSettingSelected)
                .expect("Alternate setting response should be sent");

            let request: BridgeRequest =
                read_frame(&mut bridge).expect("GetConfigurations should arrive");
            assert!(matches!(request, BridgeRequest::GetConfigurations));
            write_frame(
                &mut bridge,
                &BridgeResponse::Configurations(test_configurations()),
            )
            .expect("Configurations should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("BulkRead should arrive");
            assert!(matches!(
                request,
                BridgeRequest::BulkRead {
                    endpoint: 0x81,
                    length: 64,
                    timeout_ms: USB_TRANSFER_TIMEOUT_MS,
                }
            ));
            write_frame(&mut bridge, &BridgeResponse::BulkData(vec![10, 20, 30, 40]))
                .expect("BulkRead data should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("BulkWrite should arrive");
            assert!(matches!(
                request,
                BridgeRequest::BulkWrite {
                    endpoint: 0x02,
                    data,
                    timeout_ms: USB_TRANSFER_TIMEOUT_MS,
                } if data == vec![1, 2, 3, 4, 5]
            ));
            write_frame(
                &mut bridge,
                &BridgeResponse::TransferComplete { transferred: 5 },
            )
            .expect("BulkWrite result should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("Close should arrive");
            assert!(matches!(request, BridgeRequest::Close));
            write_frame(&mut bridge, &BridgeResponse::Closed).expect("Closed should be sent");
        });

        let child = Command::new("sh")
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .expect("test child should start");

        let mut session =
            TermuxUsbSession::connect(client, child).expect("handshake should succeed");

        session.claim_interface(0).expect("claim should succeed");
        session
            .set_alternate_setting(0, 0)
            .expect("alternate setting should succeed");
        session
            .configure_bulk_endpoints(0, 0, 0x81, 0x02)
            .expect("bulk endpoints should configure");

        let mut read_buffer = [0u8; 8];
        let bytes_read = session
            .read(&mut read_buffer)
            .expect("BulkRead should succeed");

        assert_eq!(bytes_read, 4);
        assert_eq!(&read_buffer[..bytes_read], &[10, 20, 30, 40]);

        let write_data = [1, 2, 3, 4, 5];
        let bytes_written = session
            .write(&write_data)
            .expect("BulkWrite should succeed");

        assert_eq!(bytes_written, write_data.len());

        session.close().expect("session should close");
        bridge_thread.join().expect("Bridge thread should finish");
    }

    #[test]
    fn rejects_bulk_io_without_configured_endpoints() {
        let (client, mut bridge) = UnixStream::pair().expect("socket pair should be created");

        let bridge_thread = thread::spawn(move || {
            write_frame(
                &mut bridge,
                &BridgeResponse::Ready {
                    protocol_version: PROTOCOL_VERSION,
                    device: test_descriptor(),
                },
            )
            .expect("Ready should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("Close should arrive");
            assert!(matches!(request, BridgeRequest::Close));

            write_frame(&mut bridge, &BridgeResponse::Closed).expect("Closed should be sent");
        });

        let child = Command::new("sh")
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .expect("test child should start");

        let mut session =
            TermuxUsbSession::connect(client, child).expect("handshake should succeed");

        let mut read_buffer = [0u8; 8];
        let read_error = session
            .read(&mut read_buffer)
            .expect_err("read without endpoints should fail");
        assert_eq!(read_error.kind(), io::ErrorKind::NotConnected);

        let write_error = session
            .write(&[1, 2, 3])
            .expect_err("write without endpoints should fail");
        assert_eq!(write_error.kind(), io::ErrorKind::NotConnected);

        session.close().expect("session should close");
        bridge_thread.join().expect("Bridge thread should finish");
    }

    #[test]
    fn rejects_invalid_bulk_transfer_lengths() {
        let (client, mut bridge) = UnixStream::pair().expect("socket pair should be created");

        let bridge_thread = thread::spawn(move || {
            write_frame(
                &mut bridge,
                &BridgeResponse::Ready {
                    protocol_version: PROTOCOL_VERSION,
                    device: test_descriptor(),
                },
            )
            .expect("Ready should be sent");

            let request: BridgeRequest =
                read_frame(&mut bridge).expect("ClaimInterface should arrive");
            assert!(matches!(
                request,
                BridgeRequest::ClaimInterface {
                    interface_number: 0
                }
            ));
            write_frame(&mut bridge, &BridgeResponse::InterfaceClaimed)
                .expect("Claim response should be sent");

            let request: BridgeRequest =
                read_frame(&mut bridge).expect("SetAlternateSetting should arrive");
            assert!(matches!(
                request,
                BridgeRequest::SetAlternateSetting {
                    interface_number: 0,
                    alternate_setting: 0
                }
            ));
            write_frame(&mut bridge, &BridgeResponse::AlternateSettingSelected)
                .expect("Alternate setting response should be sent");

            let request: BridgeRequest =
                read_frame(&mut bridge).expect("GetConfigurations should arrive");
            assert!(matches!(request, BridgeRequest::GetConfigurations));
            write_frame(
                &mut bridge,
                &BridgeResponse::Configurations(test_configurations()),
            )
            .expect("Configurations should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("BulkRead should arrive");
            assert!(matches!(
                request,
                BridgeRequest::BulkRead {
                    endpoint: 0x81,
                    length: 64,
                    timeout_ms: USB_TRANSFER_TIMEOUT_MS,
                }
            ));
            write_frame(&mut bridge, &BridgeResponse::BulkData(vec![0; 65]))
                .expect("Oversized BulkRead response should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("BulkWrite should arrive");
            assert!(matches!(
                request,
                BridgeRequest::BulkWrite {
                    endpoint: 0x02,
                    data,
                    timeout_ms: USB_TRANSFER_TIMEOUT_MS,
                } if data == vec![7, 8, 9]
            ));
            write_frame(
                &mut bridge,
                &BridgeResponse::TransferComplete { transferred: 4 },
            )
            .expect("Invalid BulkWrite result should be sent");

            let request: BridgeRequest = read_frame(&mut bridge).expect("Close should arrive");
            assert!(matches!(request, BridgeRequest::Close));
            write_frame(&mut bridge, &BridgeResponse::Closed).expect("Closed should be sent");
        });

        let child = Command::new("sh")
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .expect("test child should start");

        let mut session =
            TermuxUsbSession::connect(client, child).expect("handshake should succeed");

        session.claim_interface(0).expect("claim should succeed");
        session
            .set_alternate_setting(0, 0)
            .expect("alternate setting should succeed");
        session
            .configure_bulk_endpoints(0, 0, 0x81, 0x02)
            .expect("bulk endpoints should configure");

        let mut read_buffer = [0u8; 4];
        let read_error = session
            .read(&mut read_buffer)
            .expect_err("oversized read response should fail");
        assert_eq!(read_error.kind(), io::ErrorKind::InvalidData);

        let write_error = session
            .write(&[7, 8, 9])
            .expect_err("oversized write result should fail");
        assert_eq!(write_error.kind(), io::ErrorKind::InvalidData);

        session.close().expect("session should close");
        bridge_thread.join().expect("Bridge thread should finish");
    }

    #[test]
    fn rejects_incompatible_protocol_version() {
        let (client, mut bridge) = UnixStream::pair().expect("socket pair should be created");

        let bridge_thread = thread::spawn(move || {
            write_frame(
                &mut bridge,
                &BridgeResponse::Ready {
                    protocol_version: PROTOCOL_VERSION + 1,
                    device: test_descriptor(),
                },
            )
            .expect("Ready should be sent");
        });

        let child = long_running_child();

        let result = TermuxUsbSession::connect(client, child);

        assert!(result.is_err());
        bridge_thread.join().expect("bridge thread should finish");
    }

    #[test]
    fn rejects_bridge_initialization_error() {
        let (client, mut bridge) = UnixStream::pair().expect("socket pair should be created");

        let bridge_thread = thread::spawn(move || {
            write_frame(
                &mut bridge,
                &BridgeResponse::Error {
                    code: "LIBUSB_INIT_FAILED".into(),
                    message: "libusb initialization failed".into(),
                },
            )
            .expect("Error response should be sent");
        });

        let child = long_running_child();

        let result = TermuxUsbSession::connect(client, child);

        assert!(result.is_err());
        bridge_thread.join().expect("bridge thread should finish");
    }

    #[test]
    fn rejects_unexpected_handshake_response() {
        let (client, mut bridge) = UnixStream::pair().expect("socket pair should be created");

        let bridge_thread = thread::spawn(move || {
            write_frame(&mut bridge, &BridgeResponse::Pong).expect("Pong should be sent");
        });

        let child = long_running_child();

        let result = TermuxUsbSession::connect(client, child);

        assert!(result.is_err());
        bridge_thread.join().expect("bridge thread should finish");
    }
}
