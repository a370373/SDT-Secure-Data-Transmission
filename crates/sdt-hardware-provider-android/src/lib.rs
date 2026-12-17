//! Android platform hardware provider.
//!
//! This crate adapts Android platform backends to the platform-independent
//! SDT hardware provider interface. It does not depend on Termux or any
//! specific hardware family.

mod backend;
mod ipc;
mod provider;
mod session;

pub use backend::AndroidHardwareBackend;
pub use provider::{ANDROID_PROVIDER_ID, AndroidHardwareProvider};

mod termux;

pub use termux::{
    TermuxUsbCapabilities, TermuxUsbClient, TermuxUsbClientError, TermuxUsbDetectionError,
    TermuxUsbDevice,
};
mod termux_backend;
pub use termux_backend::TermuxUsbBackend;

pub use session::{TermuxUsbSession, UsbControlTransferResult};

pub use termux::{BridgeLaunchError, TermuxUsbLauncher};
