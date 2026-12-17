//! Android hardware backend implemented through the Termux USB API.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use crate::TermuxUsbClient;
use crate::backend::{ANDROID_PROVIDER_ID, AndroidHardwareBackend};
use crate::ipc::BridgeListener;
use crate::session::TermuxUsbSession;
use crate::termux::TermuxUsbLauncher;

use sdt_hardware::{
    DeviceClass, DeviceId, HardwareDevice, HardwareError, HardwareSession, ProviderId,
};

const BRIDGE_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const BRIDGE_ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Android USB backend using the installed Termux USB command.
pub struct TermuxUsbBackend {
    client: TermuxUsbClient,
    bridge_path: Option<PathBuf>,
}

impl TermuxUsbBackend {
    /// Detect and initialize the installed Termux USB API.
    pub fn new() -> Result<Self, HardwareError> {
        let client = TermuxUsbClient::detect().map_err(|error| {
            Self::provider_error(format!("Termux USB API initialization failed: {error}"))
        })?;

        Self::with_client(client)
    }

    /// Construct a backend using an already initialized client.
    pub fn with_client(client: TermuxUsbClient) -> Result<Self, HardwareError> {
        if !client.capabilities().is_usable() {
            return Err(Self::provider_error(
                "Termux USB API does not advertise the required capabilities",
            ));
        }

        Ok(Self {
            client,
            bridge_path: None,
        })
    }

    /// Configure the executable path of the SDT USB Bridge.
    ///
    /// The path is supplied by the application; no Termux-specific path
    /// is assumed by this backend.
    pub fn with_bridge_path(mut self, path: impl AsRef<Path>) -> Self {
        self.bridge_path = Some(path.as_ref().to_path_buf());
        self
    }

    /// Access the underlying Termux USB client.
    pub fn client(&self) -> &TermuxUsbClient {
        &self.client
    }

    fn provider_error(message: impl Into<String>) -> HardwareError {
        HardwareError::ProviderFailure {
            provider_id: ProviderId::new(ANDROID_PROVIDER_ID),
            message: message.into(),
        }
    }

    fn map_device_path(path: &str) -> HardwareDevice {
        HardwareDevice::new(
            ProviderId::new(ANDROID_PROVIDER_ID),
            DeviceId::new(format!("termux-usb:{path}")),
            "USB device",
            DeviceClass::Usb,
        )
    }

    fn extract_device_path(device: &HardwareDevice) -> Result<&str, HardwareError> {
        device
            .id
            .as_str()
            .strip_prefix("termux-usb:")
            .filter(|path| !path.is_empty())
            .ok_or_else(|| {
                Self::provider_error(format!(
                    "invalid Termux USB device identifier: {}",
                    device.id
                ))
            })
    }

    fn accept_bridge(
        listener: &BridgeListener,
        child: &mut Child,
    ) -> Result<std::os::unix::net::UnixStream, HardwareError> {
        let deadline = Instant::now() + BRIDGE_CONNECT_TIMEOUT;

        loop {
            match listener.accept_timeout(BRIDGE_ACCEPT_POLL_INTERVAL) {
                Ok(stream) => return Ok(stream),

                Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                    match child.try_wait() {
                        Ok(Some(status)) => {
                            return Err(Self::provider_error(format!(
                                "USB Bridge exited before connecting to IPC socket: {status}"
                            )));
                        }
                        Ok(None) => {}
                        Err(error) => {
                            return Err(Self::provider_error(format!(
                                "failed to inspect USB Bridge process: {error}"
                            )));
                        }
                    }

                    if Instant::now() >= deadline {
                        return Err(Self::provider_error(format!(
                            "timed out waiting for USB Bridge IPC connection after {:?}",
                            BRIDGE_CONNECT_TIMEOUT
                        )));
                    }
                }

                Err(error) => {
                    return Err(Self::provider_error(format!(
                        "failed to accept USB Bridge IPC connection: {error}"
                    )));
                }
            }
        }
    }
}

impl AndroidHardwareBackend for TermuxUsbBackend {
    fn discover(&self) -> Result<Vec<HardwareDevice>, HardwareError> {
        let devices = self.client.list_devices().map_err(|error| {
            Self::provider_error(format!("USB device discovery failed: {error}"))
        })?;

        Ok(devices
            .iter()
            .map(|device| Self::map_device_path(device.path()))
            .collect())
    }

    fn validate_device(&self, device: &HardwareDevice) -> Result<(), HardwareError> {
        let expected = ProviderId::new(ANDROID_PROVIDER_ID);

        if device.provider_id != expected {
            return Err(HardwareError::DeviceProviderMismatch {
                expected,
                actual: device.provider_id.clone(),
            });
        }

        let current_devices = self.discover()?;

        if current_devices.iter().any(|current| current == device) {
            return Ok(());
        }

        Err(HardwareError::DeviceNotFound {
            provider_id: ProviderId::new(ANDROID_PROVIDER_ID),
            device_id: device.id.clone(),
        })
    }

    fn open(&self, device: &HardwareDevice) -> Result<Box<dyn HardwareSession>, HardwareError> {
        // Validate ownership and ensure the device is still present.
        self.validate_device(device)?;

        let device_path = Self::extract_device_path(device)?;

        let bridge_path = self.bridge_path.as_deref().ok_or_else(|| {
            Self::provider_error(
                "USB Bridge executable path is not configured; \
                 configure it with TermuxUsbBackend::with_bridge_path()",
            )
        })?;

        let listener = BridgeListener::bind_unique().map_err(|error| {
            Self::provider_error(format!("failed to create USB Bridge IPC listener: {error}"))
        })?;

        let mut child =
            TermuxUsbLauncher::launch(&self.client, bridge_path, device_path, listener.path())
                .map_err(|error| {
                    Self::provider_error(format!("failed to launch USB Bridge: {error:?}"))
                })?;

        let stream = match Self::accept_bridge(&listener, &mut child) {
            Ok(stream) => stream,
            Err(error) => {
                terminate_child(&mut child);
                return Err(error);
            }
        };

        // connect() owns the child from this point onward and cleans it up
        // if the Bridge handshake fails.
        let session = TermuxUsbSession::connect(stream, child)?;

        Ok(Box::new(session))
    }
}

fn terminate_child(child: &mut Child) {
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
    }

    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_usb_path_without_fabricating_descriptors() {
        let device = TermuxUsbBackend::map_device_path("/dev/bus/usb/001/002");

        assert_eq!(device.provider_id.as_str(), ANDROID_PROVIDER_ID);
        assert_eq!(device.id.as_str(), "termux-usb:/dev/bus/usb/001/002");
        assert_eq!(device.name, "USB device");
        assert_eq!(device.class, DeviceClass::Usb);
        assert_eq!(device.vendor_id, None);
        assert_eq!(device.product_id, None);
        assert_eq!(device.serial_number, None);
        assert!(device.capabilities.is_empty());
    }

    #[test]
    fn extracts_device_path_from_provider_identifier() {
        let device = TermuxUsbBackend::map_device_path("/dev/bus/usb/001/002");

        assert_eq!(
            TermuxUsbBackend::extract_device_path(&device).unwrap(),
            "/dev/bus/usb/001/002"
        );
    }

    #[test]
    fn rejects_device_identifier_without_termux_prefix() {
        let mut device = TermuxUsbBackend::map_device_path("/dev/bus/usb/001/002");
        device.id = DeviceId::new("some-other-provider:device");

        assert!(TermuxUsbBackend::extract_device_path(&device).is_err());
    }

    #[test]
    fn rejects_empty_termux_device_path() {
        let mut device = TermuxUsbBackend::map_device_path("/dev/bus/usb/001/002");
        device.id = DeviceId::new("termux-usb:");

        assert!(TermuxUsbBackend::extract_device_path(&device).is_err());
    }
}
