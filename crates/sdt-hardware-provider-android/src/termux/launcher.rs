//! Runtime launcher for the SDT USB Bridge through Termux USB API.

use super::TermuxUsbClient;
use std::fmt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// Starts an SDT USB Bridge through the installed Termux USB command.
pub struct TermuxUsbLauncher;

#[derive(Debug)]
pub enum BridgeLaunchError {
    UnsupportedCapability(&'static str),
    InvalidPath(String),
    Spawn(String),
}

impl fmt::Display for BridgeLaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedCapability(value) => {
                write!(f, "Termux USB does not support {value}")
            }
            Self::InvalidPath(value) => {
                write!(f, "invalid bridge path: {value}")
            }
            Self::Spawn(value) => {
                write!(f, "failed to launch USB Bridge: {value}")
            }
        }
    }
}

impl std::error::Error for BridgeLaunchError {}

impl TermuxUsbLauncher {
    /// Launch the bridge and return ownership of the Termux USB process.
    ///
    /// The bridge receives its USB FD either through TERMUX_USB_FD
    /// or as a positional argument, depending on detected capabilities.
    pub fn launch(
        client: &TermuxUsbClient,
        bridge_path: &Path,
        device_path: &str,
        socket_path: &Path,
    ) -> Result<Child, BridgeLaunchError> {
        let capabilities = client.capabilities();

        if !capabilities.supports_execute {
            return Err(BridgeLaunchError::UnsupportedCapability(
                "USB command execution (-e)",
            ));
        }

        let bridge = bridge_path
            .to_str()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                BridgeLaunchError::InvalidPath(
                    "bridge executable path is empty or not UTF-8".into(),
                )
            })?;

        let socket = socket_path
            .to_str()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                BridgeLaunchError::InvalidPath("socket path is empty or not UTF-8".into())
            })?;

        if device_path.trim().is_empty() {
            return Err(BridgeLaunchError::InvalidPath(
                "USB device path is empty".into(),
            ));
        }

        // The Termux API accepts a callback command string.
        // Quote paths so spaces and shell metacharacters are preserved.
        let callback = format!("{} --socket {}", shell_quote(bridge), shell_quote(socket),);

        let mut command = Command::new("termux-usb");

        // Request Android USB permission when this option is advertised.
        if supports_option(&capabilities.help_text, "-r") {
            command.arg("-r");
        }

        if capabilities.supports_env_fd {
            command.arg("-E");
        } else if !capabilities.supports_fd_argument {
            return Err(BridgeLaunchError::UnsupportedCapability(
                "USB file descriptor transfer",
            ));
        }

        command
            .arg("-e")
            .arg(callback)
            .arg(device_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        command
            .spawn()
            .map_err(|error| BridgeLaunchError::Spawn(error.to_string()))
    }
}

/// Quote one argument for a POSIX shell command string.
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn supports_option(help: &str, option: &str) -> bool {
    help.lines().any(|line| {
        let line = line.trim_start();
        line == option
            || line.starts_with(&format!("{option} "))
            || line.starts_with(&format!("{option}\t"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_plain_paths() {
        assert_eq!(
            shell_quote("/data/local/bin/bridge"),
            "'/data/local/bin/bridge'"
        );
    }

    #[test]
    fn quotes_paths_with_spaces() {
        assert_eq!(
            shell_quote("/data/my files/bridge"),
            "'/data/my files/bridge'"
        );
    }

    #[test]
    fn escapes_single_quotes() {
        assert_eq!(
            shell_quote("/data/user's/bridge"),
            "'/data/user'\\''s/bridge'"
        );
    }

    #[test]
    fn detects_optional_permission_flag() {
        assert!(supports_option(
            "Usage: termux-usb [-r] [-e command]\n-r request permission",
            "-r",
        ));

        assert!(!supports_option("Usage: termux-usb [-e command]", "-r",));
    }
}
