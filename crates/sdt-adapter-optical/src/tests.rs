use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use sdt_driver_cp2102::{Cp2102Error, UartConfig};
use sdt_hardware::{
    DeviceClass, DeviceId, HardwareDevice, HardwareError, HardwareHandle, HardwareIo,
    HardwareSession, ProviderId, UsbConfigurationDescriptor, UsbControlTransferRequest,
    UsbControlTransferResult, UsbDeviceDescriptor, UsbDeviceIo, UsbEndpointDescriptor,
    UsbInterfaceDescriptor,
};
use sdt_transport::Transport;

use crate::{OpticalAdapter, OpticalAdapterError};

// ============================================================
// Mock USB
// ============================================================

#[derive(Default)]
struct MockUsbState {
    claimed: Vec<u8>,
    released: Vec<u8>,
    control_requests: Vec<u8>,
    endpoint_configs: Vec<(u8, u8, u8, u8)>,

    fail_claim: bool,
    fail_release: bool,
    fail_endpoint_setup: bool,
    fail_control_request: Option<u8>,
    short_control_transfer: bool,
    return_control_in: bool,
}

struct MockUsbDevice {
    descriptor: UsbDeviceDescriptor,
    configurations: Vec<UsbConfigurationDescriptor>,
    state: Arc<Mutex<MockUsbState>>,
}

impl MockUsbDevice {
    fn new(state: Arc<Mutex<MockUsbState>>) -> Self {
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
            state,
        }
    }

    fn failure(message: &str) -> HardwareError {
        HardwareError::ProviderFailure {
            provider_id: ProviderId::new("mock-usb".to_string()),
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
        request: UsbControlTransferRequest<'_>,
    ) -> Result<UsbControlTransferResult, HardwareError> {
        let mut state = self.state.lock().unwrap();
        state.control_requests.push(request.request);

        if state.fail_control_request == Some(request.request) {
            return Err(Self::failure("injected control transfer failure"));
        }

        if state.return_control_in {
            return Ok(UsbControlTransferResult::In(Vec::new()));
        }

        if request.request == 0x10 {
            return Ok(UsbControlTransferResult::In(vec![0; 19]));
        }

        let length = request.data.len() as u32;

        let transferred = if state.short_control_transfer && length > 0 {
            length - 1
        } else {
            length
        };

        Ok(UsbControlTransferResult::Out { transferred })
    }

    fn claim_interface(&mut self, interface_number: u8) -> Result<(), HardwareError> {
        let mut state = self.state.lock().unwrap();
        state.claimed.push(interface_number);

        if state.fail_claim {
            return Err(Self::failure("injected claim failure"));
        }

        Ok(())
    }

    fn release_interface(&mut self, interface_number: u8) -> Result<(), HardwareError> {
        let mut state = self.state.lock().unwrap();
        state.released.push(interface_number);

        if state.fail_release {
            return Err(Self::failure("injected release failure"));
        }

        Ok(())
    }

    fn set_alternate_setting(
        &mut self,
        _interface_number: u8,
        _alternate_setting: u8,
    ) -> Result<(), HardwareError> {
        Ok(())
    }

    fn configure_bulk_endpoints(
        &mut self,
        interface_number: u8,
        alternate_setting: u8,
        in_endpoint: u8,
        out_endpoint: u8,
    ) -> Result<(), HardwareError> {
        let mut state = self.state.lock().unwrap();

        state.endpoint_configs.push((
            interface_number,
            alternate_setting,
            in_endpoint,
            out_endpoint,
        ));

        if state.fail_endpoint_setup {
            return Err(Self::failure("injected endpoint setup failure"));
        }

        Ok(())
    }
}

// ============================================================
// Mock Byte Stream
// ============================================================

struct MockByteStream {
    incoming: Arc<Mutex<VecDeque<u8>>>,
    outgoing: Arc<Mutex<VecDeque<u8>>>,

    max_read: Option<usize>,
    max_write: Option<usize>,

    fail_read: bool,
    fail_write: bool,
    fail_flush: bool,

    flush_count: Arc<AtomicUsize>,
}

impl MockByteStream {
    fn new(incoming: Arc<Mutex<VecDeque<u8>>>, outgoing: Arc<Mutex<VecDeque<u8>>>) -> Self {
        Self {
            incoming,
            outgoing,
            max_read: None,
            max_write: None,
            fail_read: false,
            fail_write: false,
            fail_flush: false,
            flush_count: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn pair() -> (Self, Self) {
        let a_to_b = Arc::new(Mutex::new(VecDeque::new()));
        let b_to_a = Arc::new(Mutex::new(VecDeque::new()));

        (
            Self::new(b_to_a.clone(), a_to_b.clone()),
            Self::new(a_to_b, b_to_a),
        )
    }
}

impl Read for MockByteStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.fail_read {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "injected read failure",
            ));
        }

        if buffer.is_empty() {
            return Ok(0);
        }

        let mut incoming = self.incoming.lock().unwrap();

        let limit = self.max_read.unwrap_or(buffer.len());
        let count = buffer.len().min(limit).min(incoming.len());

        for slot in buffer.iter_mut().take(count) {
            *slot = incoming.pop_front().unwrap();
        }

        Ok(count)
    }
}

impl Write for MockByteStream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if self.fail_write {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "injected write failure",
            ));
        }

        if buffer.is_empty() {
            return Ok(0);
        }

        let count = buffer.len().min(self.max_write.unwrap_or(buffer.len()));

        self.outgoing
            .lock()
            .unwrap()
            .extend(buffer[..count].iter().copied());

        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_count.fetch_add(1, Ordering::SeqCst);

        if self.fail_flush {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "injected flush failure",
            ));
        }

        Ok(())
    }
}

// ============================================================
// Mock Hardware Session
// ============================================================

struct MockHardwareSession {
    stream: Option<MockByteStream>,
    usb: Option<MockUsbDevice>,
    close_count: Arc<AtomicUsize>,
    fail_close: bool,
}

impl HardwareSession for MockHardwareSession {
    fn byte_stream(&mut self) -> Option<&mut dyn HardwareIo> {
        self.stream
            .as_mut()
            .map(|stream| stream as &mut dyn HardwareIo)
    }

    fn usb_device(&mut self) -> Option<&mut dyn UsbDeviceIo> {
        self.usb.as_mut().map(|usb| usb as &mut dyn UsbDeviceIo)
    }

    fn close(&mut self) -> Result<(), HardwareError> {
        self.close_count.fetch_add(1, Ordering::SeqCst);

        if self.fail_close {
            return Err(HardwareError::ProviderFailure {
                provider_id: ProviderId::new("mock-provider".to_string()),
                message: "injected hardware close failure".to_string(),
            });
        }

        Ok(())
    }
}

// ============================================================
// Helpers
// ============================================================

fn make_handle_with(
    stream: Option<MockByteStream>,
    usb: Option<MockUsbDevice>,
    close_count: Arc<AtomicUsize>,
    fail_close: bool,
) -> HardwareHandle {
    let device = HardwareDevice::new(
        ProviderId::new("mock-provider".to_string()),
        DeviceId::new("mock-cp2102".to_string()),
        "Mock CP2102".to_string(),
        DeviceClass::Usb,
    )
    .with_usb_ids(0x10C4, 0xEA60);

    let session = MockHardwareSession {
        stream,
        usb,
        close_count,
        fail_close,
    };

    HardwareHandle::new(device, Box::new(session))
}

fn make_handle(
    stream: Option<MockByteStream>,
    usb: Option<MockUsbDevice>,
    close_count: Arc<AtomicUsize>,
) -> HardwareHandle {
    make_handle_with(stream, usb, close_count, false)
}

fn make_usb() -> (MockUsbDevice, Arc<Mutex<MockUsbState>>) {
    let state = Arc::new(Mutex::new(MockUsbState::default()));
    (MockUsbDevice::new(state.clone()), state)
}

fn make_adapter(
    stream: Option<MockByteStream>,
    close_count: Arc<AtomicUsize>,
) -> (OpticalAdapter, Arc<Mutex<MockUsbState>>) {
    let (usb, state) = make_usb();
    let handle = make_handle(stream, Some(usb), close_count);

    let adapter = OpticalAdapter::new(handle, UartConfig::default()).unwrap();

    (adapter, state)
}

fn adapter_is_closed(mut adapter: OpticalAdapter) -> bool {
    let result = adapter.is_closed();
    let _ = adapter.close();
    result
}

// ============================================================
// Initialization Tests
// ============================================================

#[test]
fn adapter_initializes_cp2102_successfully() {
    let (stream, _) = MockByteStream::pair();
    let close_count = Arc::new(AtomicUsize::new(0));

    let (adapter, state) = make_adapter(Some(stream), close_count);

    assert!(!adapter_is_closed(adapter));

    let state = state.lock().unwrap();

    assert_eq!(state.claimed, vec![0]);
    assert_eq!(state.control_requests, vec![0x00, 0x1E, 0x03]);
    assert_eq!(state.endpoint_configs, vec![(0, 0, 0x81, 0x01)]);
}

#[test]
fn adapter_rejects_missing_usb_device() {
    let close_count = Arc::new(AtomicUsize::new(0));
    let handle = make_handle(None, None, close_count.clone());

    let result = OpticalAdapter::new(handle, UartConfig::default());

    assert!(matches!(result, Err(OpticalAdapterError::MissingUsbDevice)));

    assert_eq!(close_count.load(Ordering::SeqCst), 1);
}

#[test]
fn adapter_rejects_unsupported_usb_device() {
    let (mut usb, _) = make_usb();
    usb.descriptor.product_id = 0xFFFF;

    let close_count = Arc::new(AtomicUsize::new(0));
    let handle = make_handle(None, Some(usb), close_count.clone());

    let result = OpticalAdapter::new(handle, UartConfig::default());

    assert!(matches!(
        result,
        Err(OpticalAdapterError::Driver(
            Cp2102Error::UnsupportedDevice { .. }
        ))
    ));

    assert_eq!(close_count.load(Ordering::SeqCst), 1);
}

#[test]
fn adapter_initialization_reports_claim_failure() {
    let (usb, state) = make_usb();
    state.lock().unwrap().fail_claim = true;

    let close_count = Arc::new(AtomicUsize::new(0));
    let handle = make_handle(None, Some(usb), close_count.clone());

    let result = OpticalAdapter::new(handle, UartConfig::default());

    assert!(matches!(
        result,
        Err(OpticalAdapterError::Driver(Cp2102Error::Hardware(_)))
    ));

    assert_eq!(close_count.load(Ordering::SeqCst), 1);
    assert!(state.lock().unwrap().released.is_empty());
}

#[test]
fn adapter_initialization_releases_interface_after_endpoint_failure() {
    let (usb, state) = make_usb();
    state.lock().unwrap().fail_endpoint_setup = true;

    let close_count = Arc::new(AtomicUsize::new(0));
    let handle = make_handle(None, Some(usb), close_count.clone());

    let result = OpticalAdapter::new(handle, UartConfig::default());

    assert!(matches!(
        result,
        Err(OpticalAdapterError::Driver(Cp2102Error::Hardware(_)))
    ));

    assert_eq!(state.lock().unwrap().released, vec![0]);
    assert_eq!(close_count.load(Ordering::SeqCst), 1);
}

#[test]
fn adapter_initialization_reports_uart_control_failure() {
    let (usb, state) = make_usb();
    state.lock().unwrap().fail_control_request = Some(0x1E);

    let close_count = Arc::new(AtomicUsize::new(0));
    let handle = make_handle(None, Some(usb), close_count.clone());

    let result = OpticalAdapter::new(handle, UartConfig::default());

    assert!(
        matches!(result, Err(OpticalAdapterError::Initialization { source, cleanup: None }) if matches!(*source, Cp2102Error::Hardware(_)))
    );

    let state = state.lock().unwrap();

    assert_eq!(state.control_requests, vec![0x00, 0x1E, 0x00]);
    assert_eq!(state.released, vec![0]);
    assert_eq!(close_count.load(Ordering::SeqCst), 1);
}

#[test]
fn adapter_initialization_reports_invalid_uart_configuration() {
    let (usb, state) = make_usb();

    let close_count = Arc::new(AtomicUsize::new(0));
    let handle = make_handle(None, Some(usb), close_count.clone());

    let config = UartConfig {
        baud_rate: 0,
        ..UartConfig::default()
    };

    let result = OpticalAdapter::new(handle, config);

    assert!(
        matches!(result, Err(OpticalAdapterError::Initialization { source, cleanup: None }) if matches!(*source, Cp2102Error::InvalidConfiguration(_)))
    );

    assert!(state.lock().unwrap().control_requests.is_empty());
    assert_eq!(state.lock().unwrap().released, vec![0]);
    assert_eq!(close_count.load(Ordering::SeqCst), 1);
}

#[test]
fn adapter_initialization_reports_short_control_transfer() {
    let (usb, state) = make_usb();
    state.lock().unwrap().short_control_transfer = true;

    let close_count = Arc::new(AtomicUsize::new(0));
    let handle = make_handle(None, Some(usb), close_count.clone());

    let result = OpticalAdapter::new(handle, UartConfig::default());

    assert!(
        matches!(result, Err(OpticalAdapterError::Initialization { source, .. }) if matches!(*source, Cp2102Error::ControlTransferLengthMismatch { .. }))
    );

    assert_eq!(state.lock().unwrap().released, vec![0]);
    assert_eq!(close_count.load(Ordering::SeqCst), 1);
}

#[test]
fn adapter_initialization_rejects_unexpected_control_result() {
    let (usb, state) = make_usb();
    state.lock().unwrap().return_control_in = true;

    let close_count = Arc::new(AtomicUsize::new(0));
    let handle = make_handle(None, Some(usb), close_count.clone());

    let result = OpticalAdapter::new(handle, UartConfig::default());

    assert!(
        matches!(result, Err(OpticalAdapterError::Initialization { source, .. }) if matches!(*source, Cp2102Error::UnexpectedControlTransferResult))
    );

    assert_eq!(state.lock().unwrap().released, vec![0]);
    assert_eq!(close_count.load(Ordering::SeqCst), 1);
}

// ============================================================
// Optical Transport Integration Tests
// ============================================================

#[test]
fn adapter_transmits_and_receives_optical_frame() {
    let (stream_a, stream_b) = MockByteStream::pair();

    let close_a = Arc::new(AtomicUsize::new(0));
    let close_b = Arc::new(AtomicUsize::new(0));

    let (mut sender, _) = make_adapter(Some(stream_a), close_a);
    let (mut receiver, _) = make_adapter(Some(stream_b), close_b);

    let payload = b"SDT Optical Adapter integration test";

    sender.send_frame(payload).unwrap();
    let received = receiver.receive_frame().unwrap();

    assert_eq!(received, payload);

    sender.close().unwrap();
    receiver.close().unwrap();
}

#[test]
fn adapter_supports_bidirectional_transmission() {
    let (stream_a, stream_b) = MockByteStream::pair();

    let (mut a, _) = make_adapter(Some(stream_a), Arc::new(AtomicUsize::new(0)));

    let (mut b, _) = make_adapter(Some(stream_b), Arc::new(AtomicUsize::new(0)));

    a.send_frame(b"from A to B").unwrap();
    assert_eq!(b.receive_frame().unwrap(), b"from A to B");

    b.send_frame(b"from B to A").unwrap();
    assert_eq!(a.receive_frame().unwrap(), b"from B to A");
}

#[test]
fn adapter_transmits_empty_payload() {
    let (stream_a, stream_b) = MockByteStream::pair();

    let (mut sender, _) = make_adapter(Some(stream_a), Arc::new(AtomicUsize::new(0)));

    let (mut receiver, _) = make_adapter(Some(stream_b), Arc::new(AtomicUsize::new(0)));

    sender.send_frame(b"").unwrap();

    assert!(receiver.receive_frame().unwrap().is_empty());
}

#[test]
fn adapter_transmits_large_payload() {
    let (stream_a, stream_b) = MockByteStream::pair();

    let (mut sender, _) = make_adapter(Some(stream_a), Arc::new(AtomicUsize::new(0)));

    let (mut receiver, _) = make_adapter(Some(stream_b), Arc::new(AtomicUsize::new(0)));

    let payload: Vec<u8> = (0..64 * 1024).map(|index| (index % 251) as u8).collect();

    sender.send_frame(&payload).unwrap();

    let received = receiver.receive_frame().unwrap();

    assert_eq!(received, payload);
}

#[test]
fn adapter_supports_partial_reads_and_writes() {
    let (mut stream_a, mut stream_b) = MockByteStream::pair();

    stream_a.max_write = Some(3);
    stream_b.max_read = Some(2);

    let (mut sender, _) = make_adapter(Some(stream_a), Arc::new(AtomicUsize::new(0)));

    let (mut receiver, _) = make_adapter(Some(stream_b), Arc::new(AtomicUsize::new(0)));

    let payload = b"partial read and write integration test";

    sender.send_frame(payload).unwrap();

    assert_eq!(receiver.receive_frame().unwrap(), payload);
}

// ============================================================
// Missing Byte Stream Tests
// ============================================================

#[test]
fn adapter_reports_missing_byte_stream_on_send() {
    let (usb, _) = make_usb();
    let close_count = Arc::new(AtomicUsize::new(0));

    let handle = make_handle(None, Some(usb), close_count);

    let mut adapter = OpticalAdapter::new(handle, UartConfig::default()).unwrap();

    let result = adapter.send_frame(b"test");

    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotConnected);

    adapter.close().unwrap();
}

#[test]
fn adapter_reports_missing_byte_stream_on_receive() {
    let (usb, _) = make_usb();
    let close_count = Arc::new(AtomicUsize::new(0));

    let handle = make_handle(None, Some(usb), close_count);

    let mut adapter = OpticalAdapter::new(handle, UartConfig::default()).unwrap();

    let result = adapter.receive_frame();

    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotConnected);

    adapter.close().unwrap();
}

// ============================================================
// Underlying I/O Failure Tests
// ============================================================

#[test]
fn adapter_propagates_read_failure() {
    let (mut stream, _) = MockByteStream::pair();
    stream.fail_read = true;

    let (mut adapter, _) = make_adapter(Some(stream), Arc::new(AtomicUsize::new(0)));

    let result = adapter.receive_frame();

    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
}

#[test]
fn adapter_propagates_write_failure() {
    let (mut stream, _) = MockByteStream::pair();
    stream.fail_write = true;

    let (mut adapter, _) = make_adapter(Some(stream), Arc::new(AtomicUsize::new(0)));

    let result = adapter.send_frame(b"write failure test");

    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
}

#[test]
fn adapter_propagates_flush_failure() {
    let (mut stream, _) = MockByteStream::pair();
    stream.fail_flush = true;

    let (mut adapter, _) = make_adapter(Some(stream), Arc::new(AtomicUsize::new(0)));

    let result = adapter.send_frame(b"flush failure test");

    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
}

// ============================================================
// Lifecycle Tests
// ============================================================

#[test]
fn adapter_close_releases_usb_and_session_once() {
    let (stream, _) = MockByteStream::pair();
    let close_count = Arc::new(AtomicUsize::new(0));

    let (mut adapter, state) = make_adapter(Some(stream), close_count.clone());

    adapter.close().unwrap();
    adapter.close().unwrap();

    assert!(adapter.is_closed());
    assert_eq!(close_count.load(Ordering::SeqCst), 1);

    assert_eq!(state.lock().unwrap().released, vec![0]);
}

#[test]
fn adapter_drop_closes_hardware_session() {
    let (stream, _) = MockByteStream::pair();
    let close_count = Arc::new(AtomicUsize::new(0));

    let (adapter, _) = make_adapter(Some(stream), close_count.clone());

    drop(adapter);

    assert_eq!(close_count.load(Ordering::SeqCst), 1);
}

#[test]
fn adapter_rejects_send_after_close() {
    let (stream, _) = MockByteStream::pair();

    let (mut adapter, _) = make_adapter(Some(stream), Arc::new(AtomicUsize::new(0)));

    adapter.close().unwrap();

    let result = adapter.send_frame(b"after close");

    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotConnected);
}

#[test]
fn adapter_rejects_receive_after_close() {
    let (stream, _) = MockByteStream::pair();

    let (mut adapter, _) = make_adapter(Some(stream), Arc::new(AtomicUsize::new(0)));

    adapter.close().unwrap();

    let result = adapter.receive_frame();

    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotConnected);
}

// ============================================================
// Cleanup Failure Tests
// ============================================================

#[test]
fn adapter_close_reports_usb_release_failure() {
    let (stream, _) = MockByteStream::pair();
    let (usb, state) = make_usb();

    state.lock().unwrap().fail_release = true;

    let close_count = Arc::new(AtomicUsize::new(0));
    let handle = make_handle(Some(stream), Some(usb), close_count.clone());

    let mut adapter = OpticalAdapter::new(handle, UartConfig::default()).unwrap();

    let result = adapter.close();

    assert!(
        matches!(result, Err(OpticalAdapterError::Close { driver: Some(driver), hardware: None }) if matches!(*driver, Cp2102Error::Hardware(_)))
    );

    // Hardware cleanup must still be attempted.
    assert_eq!(close_count.load(Ordering::SeqCst), 1);
    assert!(adapter.is_closed());

    // Close is idempotent even after a cleanup error.
    adapter.close().unwrap();
    assert_eq!(close_count.load(Ordering::SeqCst), 1);
}

#[test]
fn adapter_close_reports_hardware_session_failure() {
    let (stream, _) = MockByteStream::pair();
    let (usb, state) = make_usb();

    let close_count = Arc::new(AtomicUsize::new(0));

    let handle = make_handle_with(Some(stream), Some(usb), close_count.clone(), true);

    let mut adapter = OpticalAdapter::new(handle, UartConfig::default()).unwrap();

    let result = adapter.close();

    assert!(matches!(
        result,
        Err(OpticalAdapterError::Close {
            driver: None,
            hardware: Some(_),
        })
    ));

    assert_eq!(state.lock().unwrap().released, vec![0]);
    assert_eq!(close_count.load(Ordering::SeqCst), 1);
    assert!(adapter.is_closed());
}

#[test]
fn adapter_close_reports_both_cleanup_failures() {
    let (stream, _) = MockByteStream::pair();
    let (usb, state) = make_usb();

    state.lock().unwrap().fail_release = true;

    let close_count = Arc::new(AtomicUsize::new(0));

    let handle = make_handle_with(Some(stream), Some(usb), close_count.clone(), true);

    let mut adapter = OpticalAdapter::new(handle, UartConfig::default()).unwrap();

    let result = adapter.close();

    assert!(matches!(
        result,
        Err(OpticalAdapterError::Close {
            driver: Some(_),
            hardware: Some(_),
        })
    ));

    assert_eq!(close_count.load(Ordering::SeqCst), 1);
    assert!(adapter.is_closed());
}

// ============================================================
// Error Interface Tests
// ============================================================

#[test]
fn adapter_error_display_is_available() {
    let error = OpticalAdapterError::MissingUsbDevice;

    assert_eq!(
        error.to_string(),
        "hardware session does not expose a USB device"
    );
}

#[test]
fn adapter_error_implements_std_error() {
    let error = OpticalAdapterError::MissingUsbDevice;

    let source = std::error::Error::source(&error);

    assert!(source.is_none());
}
