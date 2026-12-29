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

        // The Termux callback expands its command string without shell quoting.
        // Restrict callback arguments to safe path characters.
        let log_file = match std::env::var_os("SDT_USB_BRIDGE_LOG") {
            Some(value) => {
                let value = value
                    .to_str()
                    .ok_or_else(|| {
                        BridgeLaunchError::InvalidPath("USB Bridge log path is not UTF-8".into())
                    })?
                    .to_owned();

                if value.is_empty() {
                    return Err(BridgeLaunchError::InvalidPath(
                        "USB Bridge log path is empty".into(),
                    ));
                }

                Some(value)
            }
            None => None,
        };

        for (name, value) in [("bridge", bridge), ("socket", socket)] {
            if !is_safe_callback_path(value) {
                return Err(BridgeLaunchError::InvalidPath(format!(
                    "{name} path contains unsupported characters"
                )));
            }
        }

        if let Some(value) = log_file.as_deref() {
            if !is_safe_callback_path(value) {
                return Err(BridgeLaunchError::InvalidPath(
                    "USB Bridge log path contains unsupported characters".into(),
                ));
            }
        }

        let callback = build_callback(bridge, socket, log_file.as_deref());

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

/// Build the command string consumed by Termux's callback script.
fn build_callback(bridge: &str, socket: &str, log_file: Option<&str>) -> String {
    let mut callback = format!("{bridge} --socket {socket}");

    if let Some(log_file) = log_file {
        callback.push_str(&format!(" --log-file {log_file}"));
    }

    callback
}

/// The Termux callback expands TERMUX_CALLBACK as an unquoted command.
/// Only permit simple absolute/relative path characters.
fn is_safe_callback_path(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(&byte))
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
    fn builds_termux_callback_without_shell_quotes() {
        assert_eq!(
            build_callback(
                "/data/data/com.termux/files/home/sdt-usb-bridge",
                "/data/data/com.termux/files/usr/tmp/sdt-123-0.sock",
                None,
            ),
            "/data/data/com.termux/files/home/sdt-usb-bridge --socket /data/data/com.termux/files/usr/tmp/sdt-123-0.sock"
        );
    }

    #[test]
    fn builds_callback_with_log_file() {
        assert_eq!(
            build_callback(
                "/data/data/com.termux/files/home/bridge",
                "/tmp/sdt.sock",
                Some("/data/data/com.termux/files/home/logs/usb-bridge.log")
            ),
            "/data/data/com.termux/files/home/bridge --socket /tmp/sdt.sock --log-file /data/data/com.termux/files/home/logs/usb-bridge.log"
        );
    }

    #[test]
    fn rejects_unsafe_callback_paths() {
        assert!(is_safe_callback_path("/tmp/usb-bridge.log"));
        assert!(!is_safe_callback_path("/tmp/my logs/usb.log"));
        assert!(!is_safe_callback_path("/tmp/usb.log;id"));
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
