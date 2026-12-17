//! Versioned IPC protocol shared by the SDT USB Bridge and providers.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

/// Current USB Bridge IPC protocol version.
pub const PROTOCOL_VERSION: u32 = 2;

/// Maximum serialized IPC frame size.
pub const MAX_FRAME_SIZE: usize = 1024 * 1024;

/// Maximum payload for a single USB transfer.
pub const MAX_USB_TRANSFER_SIZE: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum BridgeRequest {
    Ping,
    GetDeviceDescriptor,
    GetConfigurations,

    ClaimInterface {
        interface_number: u8,
    },
    ReleaseInterface {
        interface_number: u8,
    },
    SetAlternateSetting {
        interface_number: u8,
        alternate_setting: u8,
    },

    BulkRead {
        endpoint: u8,
        length: u32,
        timeout_ms: u32,
    },
    BulkWrite {
        endpoint: u8,
        data: Vec<u8>,
        timeout_ms: u32,
    },
    ControlTransfer {
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        length: u16,
        data: Vec<u8>,
        timeout_ms: u32,
    },

    Close,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum BridgeResponse {
    Ready {
        protocol_version: u32,
        device: UsbDeviceDescriptor,
    },
    Pong,
    DeviceDescriptor(UsbDeviceDescriptor),
    Configurations(Vec<UsbConfigurationDescriptor>),
    InterfaceClaimed,
    InterfaceReleased,
    AlternateSettingSelected,
    BulkData(Vec<u8>),
    TransferComplete {
        transferred: u32,
    },
    ControlData(Vec<u8>),
    Closed,
    Error {
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbDeviceDescriptor {
    pub usb_version: u16,
    pub device_class: u8,
    pub device_subclass: u8,
    pub device_protocol: u8,
    pub max_packet_size_zero: u8,
    pub vendor_id: u16,
    pub product_id: u16,
    pub device_version: u16,
    pub manufacturer_string_index: u8,
    pub product_string_index: u8,
    pub serial_number_string_index: u8,
    pub configuration_count: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbConfigurationDescriptor {
    pub configuration_value: u8,
    pub attributes: u8,
    pub max_power: u8,
    /// Contains every alternate setting for each interface.
    pub interfaces: Vec<UsbInterfaceDescriptor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbInterfaceDescriptor {
    pub interface_number: u8,
    pub alternate_setting: u8,
    pub interface_class: u8,
    pub interface_subclass: u8,
    pub interface_protocol: u8,
    pub endpoints: Vec<UsbEndpointDescriptor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbEndpointDescriptor {
    pub address: u8,
    /// Raw bmAttributes from the USB descriptor.
    pub attributes: u8,
    pub max_packet_size: u16,
    pub interval: u8,
}

#[derive(Debug)]
pub enum FrameError {
    Io(io::Error),
    Serialization(serde_json::Error),
    FrameTooLarge(usize),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "IPC I/O error: {error}"),
            Self::Serialization(error) => {
                write!(f, "IPC serialization error: {error}")
            }
            Self::FrameTooLarge(size) => {
                write!(f, "IPC frame too large: {size} bytes")
            }
        }
    }
}

impl std::error::Error for FrameError {}

impl From<io::Error> for FrameError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for FrameError {
    fn from(error: serde_json::Error) -> Self {
        Self::Serialization(error)
    }
}

pub fn write_frame<W, T>(writer: &mut W, message: &T) -> Result<(), FrameError>
where
    W: Write,
    T: Serialize,
{
    let payload = serde_json::to_vec(message)?;

    if payload.len() > MAX_FRAME_SIZE {
        return Err(FrameError::FrameTooLarge(payload.len()));
    }

    let length =
        u32::try_from(payload.len()).map_err(|_| FrameError::FrameTooLarge(payload.len()))?;

    writer.write_all(&length.to_be_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()?;

    Ok(())
}

pub fn read_frame<R, T>(reader: &mut R) -> Result<T, FrameError>
where
    R: Read,
    T: for<'de> Deserialize<'de>,
{
    let mut length_bytes = [0_u8; 4];
    reader.read_exact(&mut length_bytes)?;

    let length = u32::from_be_bytes(length_bytes) as usize;

    if length > MAX_FRAME_SIZE {
        return Err(FrameError::FrameTooLarge(length));
    }

    let mut payload = vec![0_u8; length];
    reader.read_exact(&mut payload)?;

    Ok(serde_json::from_slice(&payload)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn test_descriptor() -> UsbDeviceDescriptor {
        UsbDeviceDescriptor {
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
        }
    }

    fn roundtrip<T>(value: &T) -> T
    where
        T: Serialize + for<'de> Deserialize<'de>,
    {
        let mut buffer = Vec::new();
        write_frame(&mut buffer, value).unwrap();
        read_frame(&mut Cursor::new(buffer)).unwrap()
    }

    #[test]
    fn request_roundtrip() {
        let request = BridgeRequest::BulkWrite {
            endpoint: 0x02,
            data: vec![1, 2, 3, 4],
            timeout_ms: 1000,
        };

        assert_eq!(roundtrip(&request), request);
    }

    #[test]
    fn control_transfer_roundtrip() {
        let request = BridgeRequest::ControlTransfer {
            request_type: 0x80,
            request: 6,
            value: 0x0100,
            index: 0,
            length: 18,
            data: Vec::new(),
            timeout_ms: 1000,
        };

        assert_eq!(roundtrip(&request), request);
    }

    #[test]
    fn configuration_descriptor_roundtrip() {
        let configurations = vec![UsbConfigurationDescriptor {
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
                        address: 0x02,
                        attributes: 0x02,
                        max_packet_size: 64,
                        interval: 0,
                    },
                ],
            }],
        }];

        assert_eq!(roundtrip(&configurations), configurations);
    }

    #[test]
    fn ready_response_roundtrip() {
        let response = BridgeResponse::Ready {
            protocol_version: PROTOCOL_VERSION,
            device: test_descriptor(),
        };

        assert_eq!(roundtrip(&response), response);
    }

    #[test]
    fn multiple_frames_share_a_stream() {
        let mut buffer = Vec::new();

        write_frame(&mut buffer, &BridgeRequest::Ping).unwrap();
        write_frame(&mut buffer, &BridgeRequest::Close).unwrap();

        let mut cursor = Cursor::new(buffer);
        let first: BridgeRequest = read_frame(&mut cursor).unwrap();
        let second: BridgeRequest = read_frame(&mut cursor).unwrap();

        assert_eq!(first, BridgeRequest::Ping);
        assert_eq!(second, BridgeRequest::Close);
    }

    #[test]
    fn rejects_oversized_frame_before_allocating_payload() {
        let length = (MAX_FRAME_SIZE as u32 + 1).to_be_bytes();
        let mut cursor = Cursor::new(length);

        let result: Result<BridgeRequest, FrameError> = read_frame(&mut cursor);

        assert!(matches!(result, Err(FrameError::FrameTooLarge(_))));
    }

    #[test]
    fn rejects_truncated_frame() {
        let mut cursor = Cursor::new(vec![0, 0, 0, 5, b'{']);

        let result: Result<BridgeRequest, FrameError> = read_frame(&mut cursor);

        assert!(matches!(result, Err(FrameError::Io(_))));
    }
}
