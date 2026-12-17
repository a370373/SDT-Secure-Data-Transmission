//! Runtime capability detection for the Termux USB command.

use std::fmt;
use std::process::{Command, Output};

/// Capabilities advertised by the installed `termux-usb` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermuxUsbCapabilities {
    pub supports_list: bool,
    pub supports_execute: bool,
    pub supports_fd_argument: bool,
    pub supports_env_fd: bool,
    pub help_text: String,
}

impl TermuxUsbCapabilities {
    /// Detect capabilities from the installed command's help output.
    ///
    /// No Termux version number or installation path is assumed.
    pub fn detect() -> Result<Self, TermuxUsbDetectionError> {
        let help_text = obtain_help_text()?;
        Ok(Self::from_help_text(help_text))
    }

    /// Parse capabilities from help text.
    ///
    /// This is public to allow compatibility tests without a Termux runtime.
    pub fn from_help_text(help_text: String) -> Self {
        let supports_list = has_option(&help_text, "-l");
        let supports_execute = has_option(&help_text, "-e");
        let supports_fd_argument = supports_execute;
        let supports_env_fd = has_option(&help_text, "-E");

        Self {
            supports_list,
            supports_execute,
            supports_fd_argument,
            supports_env_fd,
            help_text,
        }
    }

    /// Whether the command advertises the minimum operations needed
    /// to list devices and launch a bridge with a file descriptor.
    pub fn is_usable(&self) -> bool {
        self.supports_list
            && self.supports_execute
            && (self.supports_fd_argument || self.supports_env_fd)
    }
}

fn has_option(help_text: &str, option: &str) -> bool {
    help_text.lines().any(|line| {
        let line = line.trim_start();
        line == option
            || line.starts_with(&format!("{option} "))
            || line.starts_with(&format!("{option}\t"))
    })
}

fn obtain_help_text() -> Result<String, TermuxUsbDetectionError> {
    let mut last_error = None;

    for argument in ["-h", "--help"] {
        match Command::new("termux-usb").arg(argument).output() {
            Ok(output) => {
                let text = output_text(&output);

                if looks_like_help(&text) {
                    return Ok(text);
                }

                last_error = Some(format!(
                    "`termux-usb {argument}` did not return recognizable help output"
                ));
            }
            Err(error) => {
                last_error = Some(error.to_string());
            }
        }
    }

    Err(TermuxUsbDetectionError {
        message: last_error
            .unwrap_or_else(|| "unable to inspect the termux-usb command".to_string()),
    })
}

fn output_text(output: &Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    format!("{stdout}\n{stderr}")
}

fn looks_like_help(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("usage:") && lower.contains("termux-usb")
}

/// Error returned when the Termux USB command cannot be inspected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermuxUsbDetectionError {
    message: String,
}

impl TermuxUsbDetectionError {
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for TermuxUsbDetectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Termux USB capability detection failed: {}",
            self.message
        )
    }
}

impl std::error::Error for TermuxUsbDetectionError {}

#[cfg(test)]
mod tests {
    use super::*;

    const CURRENT_STYLE_HELP: &str = "\
Usage: termux-usb [-l | [-r] [-E] [-e command] [device]]
  -l           list available devices
  -r           request permission
  -e command   execute command with a file descriptor
  -E           transfer file descriptor as TERMUX_USB_FD env var
";

    #[test]
    fn detects_current_termux_usb_capabilities() {
        let capabilities = TermuxUsbCapabilities::from_help_text(CURRENT_STYLE_HELP.to_string());

        assert!(capabilities.supports_list);
        assert!(capabilities.supports_execute);
        assert!(capabilities.supports_fd_argument);
        assert!(capabilities.supports_env_fd);
        assert!(capabilities.is_usable());
    }

    #[test]
    fn supports_argument_fd_without_environment_fd() {
        let help = "\
Usage: termux-usb [-l | [-e command] [device]]
  -l list devices
  -e command execute with file descriptor argument
";

        let capabilities = TermuxUsbCapabilities::from_help_text(help.to_string());

        assert!(capabilities.supports_list);
        assert!(capabilities.supports_execute);
        assert!(capabilities.supports_fd_argument);
        assert!(!capabilities.supports_env_fd);
        assert!(capabilities.is_usable());
    }

    #[test]
    fn rejects_list_only_command() {
        let help = "\
Usage: termux-usb -l
  -l list devices
";

        let capabilities = TermuxUsbCapabilities::from_help_text(help.to_string());

        assert!(capabilities.supports_list);
        assert!(!capabilities.supports_execute);
        assert!(!capabilities.is_usable());
    }

    #[test]
    fn rejects_help_without_recognized_options() {
        let capabilities = TermuxUsbCapabilities::from_help_text("Usage: termux-usb".to_string());

        assert!(!capabilities.is_usable());
    }
}
