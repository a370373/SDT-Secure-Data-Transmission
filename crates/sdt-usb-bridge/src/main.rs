//! Termux USB file-descriptor bridge.
//!
//! Receives a USB file descriptor from Termux:API and exposes
//! a framed IPC control protocol over stdin/stdout.

use std::collections::HashSet;
use std::env;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::ptr::{self, NonNull};
use std::sync::{Mutex, OnceLock};

use sdt_usb_bridge_protocol::{
    BridgeRequest, BridgeResponse, MAX_USB_TRANSFER_SIZE, PROTOCOL_VERSION,
    UsbConfigurationDescriptor, UsbDeviceDescriptor, UsbEndpointDescriptor, UsbInterfaceDescriptor,
    read_frame, write_frame,
};

const TERMUX_USB_FD_ENV: &str = "TERMUX_USB_FD";
const LIBUSB_OPTION_NO_DEVICE_DISCOVERY: c_int = 2;
const LIBUSB_SUCCESS: c_int = 0;
const LIBUSB_ERROR_TIMEOUT: c_int = -7;

const F_GETFD: c_int = 1;

static BRIDGE_LOG: OnceLock<Mutex<Option<File>>> = OnceLock::new();

fn init_bridge_log(path: Option<&str>) -> Result<(), String> {
    let file = match path {
        Some(path) => Some(
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|error| format!("failed to open Bridge log file {path:?}: {error}"))?,
        ),
        None => None,
    };

    BRIDGE_LOG
        .set(Mutex::new(file))
        .map_err(|_| "Bridge logger already initialized".to_string())?;

    Ok(())
}

macro_rules! bridge_log {
    ($($arg:tt)*) => {{
        let message = format!($($arg)*);

        eprintln!("{}", message);

        if let Some(logger) = BRIDGE_LOG.get() {
            if let Ok(mut guard) = logger.lock() {
                if let Some(file) = guard.as_mut() {
                    let _ = writeln!(file, "{}", message);
                    let _ = file.flush();
                }
            }
        }
    }};
}

/// Internal request parameters for a USB control transfer.
struct BridgeControlTransferRequest {
    request_type: u8,
    request: u8,
    value: u16,
    index: u16,
    length: u16,
    data: Vec<u8>,
    timeout_ms: u32,
}

#[repr(C)]
struct LibusbContext {
    _private: [u8; 0],
}

#[repr(C)]
struct LibusbDevice {
    _private: [u8; 0],
}

#[repr(C)]
struct LibusbDeviceHandle {
    _private: [u8; 0],
}

#[repr(C)]
union LibusbOptionValue {
    ival: c_int,
    pointer: *mut c_void,
}

#[repr(C)]
struct LibusbInitOption {
    option: c_int,
    value: LibusbOptionValue,
}

#[repr(C)]
struct LibusbDeviceDescriptor {
    length: u8,
    descriptor_type: u8,
    usb_version: u16,
    device_class: u8,
    device_subclass: u8,
    device_protocol: u8,
    max_packet_size_zero: u8,
    vendor_id: u16,
    product_id: u16,
    device_version: u16,
    manufacturer_index: u8,
    product_index: u8,
    serial_number_index: u8,
    configuration_count: u8,
}

#[repr(C)]
struct LibusbEndpointDescriptor {
    length: u8,
    descriptor_type: u8,
    endpoint_address: u8,
    attributes: u8,
    max_packet_size: u16,
    interval: u8,
    refresh: u8,
    synch_address: u8,
    extra: *const u8,
    extra_length: c_int,
}

#[repr(C)]
struct LibusbInterfaceDescriptor {
    length: u8,
    descriptor_type: u8,
    interface_number: u8,
    alternate_setting: u8,
    endpoint_count: u8,
    interface_class: u8,
    interface_subclass: u8,
    interface_protocol: u8,
    interface_string_index: u8,
    endpoint: *const LibusbEndpointDescriptor,
    extra: *const u8,
    extra_length: c_int,
}

#[repr(C)]
struct LibusbInterface {
    altsetting: *const LibusbInterfaceDescriptor,
    alternate_setting_count: c_int,
}

#[repr(C)]
struct LibusbConfigDescriptor {
    length: u8,
    descriptor_type: u8,
    total_length: u16,
    interface_count: u8,
    configuration_value: u8,
    configuration_string_index: u8,
    attributes: u8,
    max_power: u8,
    interface: *const LibusbInterface,
    extra: *const u8,
    extra_length: c_int,
}

#[link(name = "usb-1.0")]
unsafe extern "C" {
    fn libusb_init_context(
        context: *mut *mut LibusbContext,
        options: *const LibusbInitOption,
        option_count: c_int,
    ) -> c_int;

    fn libusb_exit(context: *mut LibusbContext);

    fn libusb_wrap_sys_device(
        context: *mut LibusbContext,
        system_device: isize,
        handle: *mut *mut LibusbDeviceHandle,
    ) -> c_int;

    fn libusb_get_device(handle: *mut LibusbDeviceHandle) -> *mut LibusbDevice;

    fn libusb_get_device_descriptor(
        device: *mut LibusbDevice,
        descriptor: *mut LibusbDeviceDescriptor,
    ) -> c_int;

    fn libusb_get_config_descriptor(
        device: *mut LibusbDevice,
        config_index: u8,
        config: *mut *mut LibusbConfigDescriptor,
    ) -> c_int;

    fn libusb_free_config_descriptor(config: *mut LibusbConfigDescriptor);

    fn libusb_claim_interface(handle: *mut LibusbDeviceHandle, interface_number: c_int) -> c_int;

    fn libusb_release_interface(handle: *mut LibusbDeviceHandle, interface_number: c_int) -> c_int;

    fn libusb_set_interface_alt_setting(
        handle: *mut LibusbDeviceHandle,
        interface_number: c_int,
        alternate_setting: c_int,
    ) -> c_int;

    fn libusb_bulk_transfer(
        handle: *mut LibusbDeviceHandle,
        endpoint: u8,
        data: *mut u8,
        length: c_int,
        transferred: *mut c_int,
        timeout: u32,
    ) -> c_int;

    fn libusb_control_transfer(
        handle: *mut LibusbDeviceHandle,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: *mut u8,
        length: u16,
        timeout: u32,
    ) -> c_int;

    fn libusb_close(handle: *mut LibusbDeviceHandle);

    fn libusb_error_name(error_code: c_int) -> *const c_char;
}

struct UsbBridge {
    _original_fd: OwnedFd,
    context: NonNull<LibusbContext>,
    handle: NonNull<LibusbDeviceHandle>,
    claimed_interfaces: HashSet<u8>,
}

impl UsbBridge {
    fn open(original_fd: OwnedFd) -> Result<Self, String> {
        let option = LibusbInitOption {
            option: LIBUSB_OPTION_NO_DEVICE_DISCOVERY,
            value: LibusbOptionValue { ival: 0 },
        };

        let mut context = ptr::null_mut();

        let result = unsafe { libusb_init_context(&mut context, &option, 1) };

        if result != LIBUSB_SUCCESS {
            if !context.is_null() {
                unsafe { libusb_exit(context) };
            }

            return Err(libusb_error("libusb_init_context", result));
        }

        let context =
            NonNull::new(context).ok_or_else(|| "libusb returned a null context".to_string())?;

        let mut handle = ptr::null_mut();

        let result = unsafe {
            libusb_wrap_sys_device(
                context.as_ptr(),
                original_fd.as_raw_fd() as isize,
                &mut handle,
            )
        };

        if result != LIBUSB_SUCCESS {
            unsafe { libusb_exit(context.as_ptr()) };
            return Err(libusb_error("libusb_wrap_sys_device", result));
        }

        let handle = match NonNull::new(handle) {
            Some(handle) => handle,
            None => {
                unsafe { libusb_exit(context.as_ptr()) };
                return Err("libusb returned a null device handle".into());
            }
        };

        Ok(Self {
            _original_fd: original_fd,
            context,
            handle,
            claimed_interfaces: HashSet::new(),
        })
    }

    fn claim_interface(&mut self, interface_number: u8) -> Result<(), String> {
        if self.claimed_interfaces.contains(&interface_number) {
            return Ok(());
        }

        let result =
            unsafe { libusb_claim_interface(self.handle.as_ptr(), interface_number as c_int) };

        if result != LIBUSB_SUCCESS {
            return Err(libusb_error("libusb_claim_interface", result));
        }

        self.claimed_interfaces.insert(interface_number);
        Ok(())
    }

    fn release_interface(&mut self, interface_number: u8) -> Result<(), String> {
        if !self.claimed_interfaces.contains(&interface_number) {
            return Ok(());
        }

        let result =
            unsafe { libusb_release_interface(self.handle.as_ptr(), interface_number as c_int) };

        if result != LIBUSB_SUCCESS {
            return Err(libusb_error("libusb_release_interface", result));
        }

        self.claimed_interfaces.remove(&interface_number);
        Ok(())
    }

    fn set_alternate_setting(
        &self,
        interface_number: u8,
        alternate_setting: u8,
    ) -> Result<(), String> {
        if !self.claimed_interfaces.contains(&interface_number) {
            return Err(format!(
                "interface {interface_number} must be claimed first"
            ));
        }

        let result = unsafe {
            libusb_set_interface_alt_setting(
                self.handle.as_ptr(),
                interface_number as c_int,
                alternate_setting as c_int,
            )
        };

        if result != LIBUSB_SUCCESS {
            return Err(libusb_error("libusb_set_interface_alt_setting", result));
        }

        Ok(())
    }

    fn bulk_read(
        &self,
        endpoint: u8,
        length: u32,
        timeout_ms: u32,
    ) -> Result<BridgeResponse, String> {
        let length = usize::try_from(length).map_err(|_| "invalid USB read length".to_string())?;

        if length > MAX_USB_TRANSFER_SIZE {
            return Err("USB read exceeds maximum transfer size".into());
        }

        let mut data = vec![0u8; length];
        let mut transferred: c_int = 0;

        bridge_log!(
            "[SDT-USB][BRIDGE][IN] request endpoint=0x{:02x} requested={} timeout_ms={}",
            endpoint,
            length,
            timeout_ms
        );

        let result = unsafe {
            libusb_bulk_transfer(
                self.handle.as_ptr(),
                endpoint,
                data.as_mut_ptr(),
                length as c_int,
                &mut transferred,
                timeout_ms,
            )
        };

        bridge_log!(
            "[SDT-USB][BRIDGE][IN] result={} transferred={}/{} bytes endpoint=0x{:02x}",
            result,
            transferred,
            length,
            endpoint
        );

        if transferred < 0 || transferred as usize > data.len() {
            return Err("libusb returned an invalid read length".into());
        }

        if result != LIBUSB_SUCCESS {
            // Preserve partial data returned together with a timeout.
            if result != LIBUSB_ERROR_TIMEOUT || transferred == 0 {
                return Err(libusb_error("libusb_bulk_transfer (read)", result));
            }

            bridge_log!(
                "[SDT-USB][BRIDGE][IN] partial data preserved after timeout: {} bytes",
                transferred
            );
        }

        data.truncate(transferred as usize);
        Ok(BridgeResponse::BulkData(data))
    }

    fn bulk_write(
        &self,
        endpoint: u8,
        mut data: Vec<u8>,
        timeout_ms: u32,
    ) -> Result<BridgeResponse, String> {
        if data.len() > MAX_USB_TRANSFER_SIZE {
            return Err("USB write exceeds maximum transfer size".into());
        }

        let mut transferred: c_int = 0;

        bridge_log!(
            "[SDT-USB][BRIDGE][OUT] request endpoint=0x{:02x} requested={} timeout_ms={}",
            endpoint,
            data.len(),
            timeout_ms
        );

        let result = unsafe {
            libusb_bulk_transfer(
                self.handle.as_ptr(),
                endpoint,
                data.as_mut_ptr(),
                data.len() as c_int,
                &mut transferred,
                timeout_ms,
            )
        };

        bridge_log!(
            "[SDT-USB][BRIDGE][OUT] result={} transferred={}/{} bytes endpoint=0x{:02x}",
            result,
            transferred,
            data.len(),
            endpoint
        );

        if transferred < 0 || transferred as usize > data.len() {
            return Err("libusb returned an invalid write length".into());
        }

        if result != LIBUSB_SUCCESS {
            if result == LIBUSB_ERROR_TIMEOUT && transferred > 0 {
                bridge_log!(
                    "[SDT-USB][BRIDGE][OUT] partial data preserved after timeout: {}/{} bytes",
                    transferred,
                    data.len()
                );
            } else {
                return Err(format!(
                    "{}; endpoint=0x{:02x}; transferred={}/{} bytes",
                    libusb_error("libusb_bulk_transfer (write)", result),
                    endpoint,
                    transferred,
                    data.len(),
                ));
            }
        }

        Ok(BridgeResponse::TransferComplete {
            transferred: transferred as u32,
        })
    }

    fn control_transfer(
        &self,
        request: BridgeControlTransferRequest,
    ) -> Result<BridgeResponse, String> {
        let BridgeControlTransferRequest {
            request_type,
            request,
            value,
            index,
            length,
            mut data,
            timeout_ms,
        } = request;

        let is_in = request_type & 0x80 != 0;
        let transfer_length = length as usize;

        if transfer_length > MAX_USB_TRANSFER_SIZE {
            return Err("USB control transfer exceeds maximum size".into());
        }

        if is_in {
            if !data.is_empty() {
                return Err("IN control transfer must not contain output data".into());
            }
            data.resize(transfer_length, 0);
        } else if data.len() != transfer_length {
            return Err("OUT control transfer data length mismatch".into());
        }

        let result = unsafe {
            libusb_control_transfer(
                self.handle.as_ptr(),
                request_type,
                request,
                value,
                index,
                data.as_mut_ptr(),
                length,
                timeout_ms,
            )
        };

        if result < 0 {
            return Err(libusb_error("libusb_control_transfer", result));
        }

        let transferred = result as usize;
        if transferred > data.len() {
            return Err("libusb returned an invalid control transfer length".into());
        }

        if is_in {
            data.truncate(transferred);
            Ok(BridgeResponse::ControlData(data))
        } else {
            Ok(BridgeResponse::TransferComplete {
                transferred: transferred as u32,
            })
        }
    }

    fn read_device_descriptor(&self) -> Result<UsbDeviceDescriptor, String> {
        let device = unsafe { libusb_get_device(self.handle.as_ptr()) };

        let device =
            NonNull::new(device).ok_or_else(|| "libusb_get_device returned null".to_string())?;

        let mut descriptor = MaybeUninit::<LibusbDeviceDescriptor>::zeroed();

        let result =
            unsafe { libusb_get_device_descriptor(device.as_ptr(), descriptor.as_mut_ptr()) };

        if result != LIBUSB_SUCCESS {
            return Err(libusb_error("libusb_get_device_descriptor", result));
        }

        let descriptor = unsafe { descriptor.assume_init() };

        Ok(UsbDeviceDescriptor {
            usb_version: descriptor.usb_version,
            device_class: descriptor.device_class,
            device_subclass: descriptor.device_subclass,
            device_protocol: descriptor.device_protocol,
            max_packet_size_zero: descriptor.max_packet_size_zero,
            vendor_id: descriptor.vendor_id,
            product_id: descriptor.product_id,
            device_version: descriptor.device_version,
            manufacturer_string_index: descriptor.manufacturer_index,
            product_string_index: descriptor.product_index,
            serial_number_string_index: descriptor.serial_number_index,
            configuration_count: descriptor.configuration_count,
        })
    }

    fn read_configurations(&self) -> Result<Vec<UsbConfigurationDescriptor>, String> {
        let device = unsafe { libusb_get_device(self.handle.as_ptr()) };
        let device =
            NonNull::new(device).ok_or_else(|| "libusb_get_device returned null".to_string())?;

        let device_descriptor = self.read_device_descriptor()?;
        let mut configurations = Vec::new();

        for index in 0..device_descriptor.configuration_count {
            let mut raw_config = ptr::null_mut();

            let result =
                unsafe { libusb_get_config_descriptor(device.as_ptr(), index, &mut raw_config) };

            if result != LIBUSB_SUCCESS {
                return Err(libusb_error("libusb_get_config_descriptor", result));
            }

            let raw_config = NonNull::new(raw_config)
                .ok_or_else(|| "libusb returned a null configuration descriptor".to_string())?;

            let parsed = unsafe { parse_configuration_descriptor(raw_config.as_ref()) };

            unsafe {
                libusb_free_config_descriptor(raw_config.as_ptr());
            }

            configurations.push(parsed?);
        }

        Ok(configurations)
    }
}

fn parse_configuration_descriptor(
    config: &LibusbConfigDescriptor,
) -> Result<UsbConfigurationDescriptor, String> {
    let mut interfaces = Vec::new();

    if config.interface_count > 0 && config.interface.is_null() {
        return Err("configuration has a null interface array".into());
    }

    let raw_interfaces = if config.interface_count == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(config.interface, config.interface_count as usize) }
    };

    for interface in raw_interfaces {
        if interface.alternate_setting_count < 0 || interface.alternate_setting_count > 255 {
            return Err("invalid alternate setting count".into());
        }

        if interface.alternate_setting_count > 0 && interface.altsetting.is_null() {
            return Err("interface has a null alternate setting array".into());
        }

        let alternate_settings = if interface.alternate_setting_count == 0 {
            &[][..]
        } else {
            unsafe {
                std::slice::from_raw_parts(
                    interface.altsetting,
                    interface.alternate_setting_count as usize,
                )
            }
        };

        for alternate in alternate_settings {
            if alternate.endpoint_count > 0 && alternate.endpoint.is_null() {
                return Err("alternate setting has a null endpoint array".into());
            }

            let raw_endpoints = if alternate.endpoint_count == 0 {
                &[][..]
            } else {
                unsafe {
                    std::slice::from_raw_parts(
                        alternate.endpoint,
                        alternate.endpoint_count as usize,
                    )
                }
            };

            let endpoints = raw_endpoints
                .iter()
                .map(|endpoint| UsbEndpointDescriptor {
                    address: endpoint.endpoint_address,
                    attributes: endpoint.attributes,
                    max_packet_size: endpoint.max_packet_size,
                    interval: endpoint.interval,
                })
                .collect();

            interfaces.push(UsbInterfaceDescriptor {
                interface_number: alternate.interface_number,
                alternate_setting: alternate.alternate_setting,
                interface_class: alternate.interface_class,
                interface_subclass: alternate.interface_subclass,
                interface_protocol: alternate.interface_protocol,
                endpoints,
            });
        }
    }

    Ok(UsbConfigurationDescriptor {
        configuration_value: config.configuration_value,
        attributes: config.attributes,
        max_power: config.max_power,
        interfaces,
    })
}

impl Drop for UsbBridge {
    fn drop(&mut self) {
        for interface_number in self.claimed_interfaces.drain() {
            unsafe {
                libusb_release_interface(self.handle.as_ptr(), interface_number as c_int);
            }
        }

        unsafe {
            libusb_close(self.handle.as_ptr());
            libusb_exit(self.context.as_ptr());
        }

        // original_fd is closed automatically by OwnedFd.
    }
}

fn libusb_error(operation: &str, code: c_int) -> String {
    let name = unsafe {
        let pointer = libusb_error_name(code);

        if pointer.is_null() {
            "UNKNOWN"
        } else {
            CStr::from_ptr(pointer).to_str().unwrap_or("UNKNOWN")
        }
    };

    format!("{operation} failed: {name} ({code})")
}

fn parse_fd(value: &str) -> Result<c_int, String> {
    let fd = value
        .parse::<c_int>()
        .map_err(|_| format!("invalid file descriptor: {value:?}"))?;

    if fd < 3 {
        return Err(format!("refusing file descriptor {fd}"));
    }

    Ok(fd)
}

fn obtain_fd() -> Result<(OwnedFd, String, Option<String>), String> {
    let mut args = env::args().skip(1);
    let mut socket_path = None;
    let mut fd_argument = None;
    let mut log_file = None;

    while let Some(argument) = args.next() {
        if argument == "--socket" {
            if socket_path.is_some() {
                return Err("duplicate --socket argument".into());
            }

            socket_path = Some(args.next().ok_or("--socket requires a path")?);
        } else if argument == "--log-file" {
            if log_file.is_some() {
                return Err("duplicate --log-file argument".into());
            }

            let value = args.next().ok_or("--log-file requires a path")?;
            if value.is_empty() {
                return Err("--log-file path cannot be empty".into());
            }
            log_file = Some(value);
        } else if fd_argument.is_none() {
            fd_argument = Some(argument);
        } else {
            return Err("unexpected extra argument".into());
        }
    }

    let socket_path = socket_path
        .filter(|path| !path.is_empty())
        .ok_or("missing required --socket path")?;

    let fd = match (env::var(TERMUX_USB_FD_ENV), fd_argument) {
        (Ok(value), None) => parse_fd(&value)?,

        (Ok(_), Some(_)) => {
            return Err("both environment FD and argument were provided".into());
        }

        (Err(env::VarError::NotPresent), Some(value)) => parse_fd(&value)?,

        (Err(env::VarError::NotPresent), None) => {
            return Err(format!("missing {TERMUX_USB_FD_ENV}"));
        }

        (Err(env::VarError::NotUnicode(_)), _) => {
            return Err(format!("{TERMUX_USB_FD_ENV} is not valid Unicode"));
        }
    };

    let validation = unsafe { libc::fcntl(fd, F_GETFD) };

    if validation == -1 {
        return Err(format!(
            "invalid USB file descriptor {fd}: {}",
            io::Error::last_os_error()
        ));
    }

    Ok((unsafe { OwnedFd::from_raw_fd(fd) }, socket_path, log_file))
}

fn run_ipc<S: Read + Write>(bridge: &mut UsbBridge, stream: &mut S) -> Result<(), String> {
    let descriptor = bridge.read_device_descriptor()?;

    write_frame(
        stream,
        &BridgeResponse::Ready {
            protocol_version: PROTOCOL_VERSION,
            device: descriptor,
        },
    )
    .map_err(|error| format!("failed to send Ready: {error}"))?;

    loop {
        let request: BridgeRequest = match read_frame(stream) {
            Ok(request) => request,
            Err(sdt_usb_bridge_protocol::FrameError::Io(error))
                if error.kind() == ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(error) => {
                return Err(format!("failed to read IPC request: {error}"));
            }
        };

        let response = match request {
            BridgeRequest::Ping => BridgeResponse::Pong,

            BridgeRequest::GetDeviceDescriptor => match bridge.read_device_descriptor() {
                Ok(descriptor) => BridgeResponse::DeviceDescriptor(descriptor),
                Err(message) => BridgeResponse::Error {
                    code: "USB_DESCRIPTOR_READ_FAILED".into(),
                    message,
                },
            },

            BridgeRequest::GetConfigurations => match bridge.read_configurations() {
                Ok(configurations) => BridgeResponse::Configurations(configurations),
                Err(message) => BridgeResponse::Error {
                    code: "USB_CONFIGURATIONS_READ_FAILED".into(),
                    message,
                },
            },

            BridgeRequest::ClaimInterface { interface_number } => {
                match bridge.claim_interface(interface_number) {
                    Ok(()) => BridgeResponse::InterfaceClaimed,
                    Err(message) => BridgeResponse::Error {
                        code: "USB_INTERFACE_CLAIM_FAILED".into(),
                        message,
                    },
                }
            }

            BridgeRequest::ReleaseInterface { interface_number } => {
                match bridge.release_interface(interface_number) {
                    Ok(()) => BridgeResponse::InterfaceReleased,
                    Err(message) => BridgeResponse::Error {
                        code: "USB_INTERFACE_RELEASE_FAILED".into(),
                        message,
                    },
                }
            }

            BridgeRequest::SetAlternateSetting {
                interface_number,
                alternate_setting,
            } => match bridge.set_alternate_setting(interface_number, alternate_setting) {
                Ok(()) => BridgeResponse::AlternateSettingSelected,
                Err(message) => BridgeResponse::Error {
                    code: "USB_ALTERNATE_SETTING_FAILED".into(),
                    message,
                },
            },

            BridgeRequest::BulkRead {
                endpoint,
                length,
                timeout_ms,
            } => match bridge.bulk_read(endpoint, length, timeout_ms) {
                Ok(response) => response,
                Err(message) => BridgeResponse::Error {
                    code: "USB_BULK_READ_FAILED".into(),
                    message,
                },
            },

            BridgeRequest::BulkWrite {
                endpoint,
                data,
                timeout_ms,
            } => match bridge.bulk_write(endpoint, data, timeout_ms) {
                Ok(response) => response,
                Err(message) => BridgeResponse::Error {
                    code: "USB_BULK_WRITE_FAILED".into(),
                    message,
                },
            },

            BridgeRequest::ControlTransfer {
                request_type,
                request,
                value,
                index,
                length,
                data,
                timeout_ms,
            } => {
                match bridge.control_transfer(BridgeControlTransferRequest {
                    request_type,
                    request,
                    value,
                    index,
                    length,
                    data,
                    timeout_ms,
                }) {
                    Ok(response) => response,
                    Err(message) => BridgeResponse::Error {
                        code: "USB_CONTROL_TRANSFER_FAILED".into(),
                        message,
                    },
                }
            }

            BridgeRequest::Close => {
                write_frame(stream, &BridgeResponse::Closed).map_err(|error| error.to_string())?;
                break;
            }
        };

        write_frame(stream, &response)
            .map_err(|error| format!("failed to send IPC response: {error}"))?;
    }

    Ok(())
}

fn run() -> Result<(), String> {
    let (fd, socket_path, log_file) = obtain_fd()?;

    init_bridge_log(log_file.as_deref())?;

    bridge_log!("sdt-usb-bridge: received USB FD {}", fd.as_raw_fd());

    let mut bridge = UsbBridge::open(fd)?;

    let mut stream = UnixStream::connect(&socket_path)
        .map_err(|error| format!("failed to connect to provider socket: {error}"))?;

    bridge_log!("sdt-usb-bridge: connected to provider");

    run_ipc(&mut bridge, &mut stream)?;

    bridge_log!("sdt-usb-bridge: IPC session closed");

    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,

        Err(error) => {
            bridge_log!("sdt-usb-bridge: {error}");
            ExitCode::FAILURE
        }
    }
}
