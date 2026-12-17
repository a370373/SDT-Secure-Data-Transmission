//! Client for the Termux USB command-line API.

use super::{TermuxUsbCapabilities, TermuxUsbDetectionError};
use std::fmt;
use std::io::ErrorKind;
use std::process::Command;

/// A USB device reported by Termux USB API.
///
/// The path is an opaque identifier. It is not itself an open USB handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermuxUsbDevice {
    path: String,
}

impl TermuxUsbDevice {
    pub fn path(&self) -> &str {
        &self.path
    }
}

/// Client for the installed Termux USB command.
#[derive(Debug, Clone)]
pub struct TermuxUsbClient {
    capabilities: TermuxUsbCapabilities,
}

impl TermuxUsbClient {
    /// Detect the installed command and its advertised capabilities.
    pub fn detect() -> Result<Self, TermuxUsbClientError> {
        let capabilities =
            TermuxUsbCapabilities::detect().map_err(TermuxUsbClientError::Detection)?;

        Ok(Self { capabilities })
    }

    /// Create a client from previously detected capabilities.
    ///
    /// Useful for testing and for callers that manage detection themselves.
    pub fn from_capabilities(capabilities: TermuxUsbCapabilities) -> Self {
        Self { capabilities }
    }

    pub fn capabilities(&self) -> &TermuxUsbCapabilities {
        &self.capabilities
    }

    /// Execute `termux-usb -l` and parse the returned JSON device list.
    ///
    /// An empty list is a successful response and means that no USB devices
    /// are currently available to this API.
    pub fn list_devices(&self) -> Result<Vec<TermuxUsbDevice>, TermuxUsbClientError> {
        if !self.capabilities.supports_list {
            return Err(TermuxUsbClientError::UnsupportedCapability(
                "USB device listing (-l)",
            ));
        }

        let output = Command::new("termux-usb")
            .arg("-l")
            .output()
            .map_err(|error| {
                if error.kind() == ErrorKind::NotFound {
                    TermuxUsbClientError::CommandNotFound
                } else {
                    TermuxUsbClientError::CommandExecution(error.to_string())
                }
            })?;

        if !output.status.success() {
            return Err(TermuxUsbClientError::CommandFailed {
                exit_code: output.status.code(),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            });
        }

        let paths: Vec<String> = serde_json::from_slice(&output.stdout).map_err(|error| {
            TermuxUsbClientError::InvalidJson {
                message: error.to_string(),
                output: String::from_utf8_lossy(&output.stdout).into_owned(),
            }
        })?;

        paths
            .into_iter()
            .map(|path| {
                if path.trim().is_empty() {
                    return Err(TermuxUsbClientError::InvalidDevicePath(
                        "device path must not be empty".into(),
                    ));
                }

                Ok(TermuxUsbDevice { path })
            })
            .collect()
    }
}

/// Errors returned by the Termux USB client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermuxUsbClientError {
    Detection(TermuxUsbDetectionError),
    UnsupportedCapability(&'static str),
    CommandNotFound,
    CommandExecution(String),
    CommandFailed {
        exit_code: Option<i32>,
        stdout: String,
        stderr: String,
    },
    InvalidJson {
        message: String,
        output: String,
    },
    InvalidDevicePath(String),
}

impl fmt::Display for TermuxUsbClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Detection(error) => write!(f, "{error}"),
            Self::UnsupportedCapability(capability) => {
                write!(f, "Termux USB does not support {capability}")
            }
            Self::CommandNotFound => {
                write!(f, "termux-usb command was not found in PATH")
            }
            Self::CommandExecution(message) => {
                write!(f, "failed to execute termux-usb: {message}")
            }
            Self::CommandFailed {
                exit_code,
                stdout,
                stderr,
            } => {
                write!(
                    f,
                    "termux-usb failed (exit code: {exit_code:?}); stdout: {stdout:?}; stderr: {stderr:?}"
                )
            }
            Self::InvalidJson { message, output } => {
                write!(
                    f,
                    "termux-usb returned invalid JSON: {message}; output: {output:?}"
                )
            }
            Self::InvalidDevicePath(message) => {
                write!(f, "invalid USB device path: {message}")
            }
        }
    }
}

impl std::error::Error for TermuxUsbClientError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn client_with_list_support() -> TermuxUsbClient {
        let capabilities = TermuxUsbCapabilities::from_help_text(
            "Usage: termux-usb -l\n  -l list devices\n".to_string(),
        );

        TermuxUsbClient::from_capabilities(capabilities)
    }

    #[test]
    fn accepts_empty_device_list() {
        let paths: Vec<String> = serde_json::from_str("[]").unwrap();
        assert!(paths.is_empty());
    }

    #[test]
    fn parses_device_path_list() {
        let paths: Vec<String> =
            serde_json::from_str(r#"["/dev/bus/usb/001/002","/dev/bus/usb/001/003"]"#).unwrap();

        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0], "/dev/bus/usb/001/002");
        assert_eq!(paths[1], "/dev/bus/usb/001/003");
    }

    #[test]
    fn rejects_non_string_device_entries() {
        let result: Result<Vec<String>, _> = serde_json::from_str(r#"["/dev/bus/usb/001/002",42]"#);

        assert!(result.is_err());
    }

    #[test]
    fn rejects_non_array_response() {
        let result: Result<Vec<String>, _> =
            serde_json::from_str(r#"{"device":"/dev/bus/usb/001/002"}"#);

        assert!(result.is_err());
    }

    #[test]
    fn exposes_capabilities() {
        let client = client_with_list_support();
        assert!(client.capabilities().supports_list);
    }
}
