//! Cross-platform CP2102 USB-to-UART driver.

pub mod config;
pub mod device;
pub mod driver;
pub mod error;

pub use config::{DataBits, Parity, StopBits, UartConfig};
pub use device::{CP2102_PRODUCT_ID, CP2102_VENDOR_ID, is_cp2102};
pub use error::Cp2102Error;

pub use driver::Cp2102Driver;
