//! SDT Optical Transport Adapter.
//!
//! Stream-based implementation:
//! - Optical frame framing
//! - Manchester encoding / decoding
//! - CRC32 validation
//! - Read + Write backend abstraction
//! - Partial-read software simulation
//!
//! Physical optical hardware is intentionally outside this crate's
//! current implementation.

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use sdt_encoding::{EncodingError, decode, encode};
use sdt_transport::Transport;

mod fault;
mod secure;
pub use fault::{FaultConfig, FaultInjectingIo};
pub use secure::{
    MAX_SECURE_PLAINTEXT_SIZE, SECURE_ENVELOPE_OVERHEAD, SecureOpticalCodec, SecureOpticalError,
};

pub const OPTICAL_SYNC: [u8; 4] = [0x53, 0x44, 0x54, 0x4F];
pub const OPTICAL_HEADER_SIZE: usize = 8;
pub const OPTICAL_CRC_SIZE: usize = 4;
pub const MAX_OPTICAL_PAYLOAD_SIZE: usize = 64 * 1024;

/// Maximum encoded header size.
pub const ENCODED_HEADER_SIZE: usize = OPTICAL_HEADER_SIZE * 2;
pub const MAX_SYNC_SCAN_BYTES: usize = 1024 * 1024;

/// Byte-stream backend for encoded optical data.
///
/// Implementations must preserve byte order. They do not need
/// to preserve write boundaries or read boundaries.
pub trait OpticalIo: Read + Write {}

impl<T: Read + Write> OpticalIo for T {}

#[derive(Debug)]
pub enum OpticalError {
    Io(io::Error),
    Encoding(EncodingError),
    InvalidLength(usize),
    InvalidSync,
    InvalidChecksum,
    MalformedFrame,
}

impl fmt::Display for OpticalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "optical I/O error: {error}"),
            Self::Encoding(error) => write!(f, "Manchester encoding error: {error}"),
            Self::InvalidLength(length) => {
                write!(f, "invalid optical payload length: {length}")
            }
            Self::InvalidSync => write!(f, "invalid optical synchronization marker"),
            Self::InvalidChecksum => write!(f, "optical CRC32 verification failed"),
            Self::MalformedFrame => write!(f, "malformed optical frame"),
        }
    }
}

impl std::error::Error for OpticalError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Encoding(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for OpticalError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<EncodingError> for OpticalError {
    fn from(error: EncodingError) -> Self {
        Self::Encoding(error)
    }
}

/// Optical transport over a byte-stream backend.
pub struct OpticalTransport<I> {
    io: I,
    pending: VecDeque<u8>,
}

impl<I: OpticalIo> OpticalTransport<I> {
    pub fn new(io: I) -> Self {
        Self {
            io,
            pending: VecDeque::new(),
        }
    }

    pub fn into_inner(self) -> I {
        self.io
    }

    /// Read an exact amount of data while allowing temporary USB timeouts.
    ///
    /// The timeout is an idle timeout: receiving bytes resets the deadline.
    /// A real EOF remains an error and is never treated as temporary silence.
    fn read_exact_with_idle_timeout(&mut self, buffer: &mut [u8], context: &str) -> io::Result<()> {
        const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

        let mut offset = 0;
        let mut last_progress = Instant::now();

        while offset < buffer.len() {
            match self.io.read(&mut buffer[offset..]) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        format!("{context}: stream reached EOF"),
                    ));
                }
                Ok(count) => {
                    offset += count;
                    last_progress = Instant::now();
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    continue;
                }
                Err(error)
                    if error.kind() == io::ErrorKind::TimedOut
                        || error.kind() == io::ErrorKind::WouldBlock =>
                {
                    if last_progress.elapsed() >= IDLE_TIMEOUT {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            format!(
                                "{context}: no data received for {} seconds",
                                IDLE_TIMEOUT.as_secs()
                            ),
                        ));
                    }

                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => {
                    return Err(io::Error::new(error.kind(), format!("{context}: {error}")));
                }
            }
        }

        Ok(())
    }

    pub fn inner_mut(&mut self) -> &mut I {
        &mut self.io
    }

    fn read_next_byte(&mut self) -> io::Result<u8> {
        if let Some(byte) = self.pending.pop_front() {
            return Ok(byte);
        }

        let mut byte = [0u8; 1];
        self.read_exact_with_idle_timeout(&mut byte, "reading optical sync byte")?;
        Ok(byte[0])
    }

    fn restore_candidate_tail(&mut self, candidate: &[u8]) {
        for &byte in candidate[1..].iter().rev() {
            self.pending.push_front(byte);
        }
    }

    fn read_optical_frame(&mut self) -> Result<Vec<u8>, OpticalError> {
        let encoded_sync = encode(&OPTICAL_SYNC);
        let mut window = Vec::with_capacity(encoded_sync.len());
        let mut scanned = 0usize;

        while scanned < MAX_SYNC_SCAN_BYTES {
            let byte = self.read_next_byte()?;
            scanned += 1;

            if window.len() == encoded_sync.len() {
                window.remove(0);
            }
            window.push(byte);

            if window != encoded_sync {
                continue;
            }

            let mut candidate = encoded_sync.clone();
            candidate.resize(ENCODED_HEADER_SIZE, 0);

            for slot in candidate.iter_mut().skip(encoded_sync.len()) {
                *slot = self.read_next_byte().map_err(|error| {
                    io::Error::new(
                        error.kind(),
                        format!("reading optical encoded header: {error}"),
                    )
                })?;
                scanned = scanned.saturating_add(1);
            }

            let decoded_header = match decode(&candidate) {
                Ok(header) if header.len() == OPTICAL_HEADER_SIZE => header,
                _ => {
                    self.restore_candidate_tail(&candidate);
                    window.clear();
                    continue;
                }
            };

            if decoded_header[..4] != OPTICAL_SYNC {
                self.restore_candidate_tail(&candidate);
                window.clear();
                continue;
            }

            let payload_length = u32::from_be_bytes(
                decoded_header[4..8]
                    .try_into()
                    .map_err(|_| OpticalError::MalformedFrame)?,
            ) as usize;

            if payload_length > MAX_OPTICAL_PAYLOAD_SIZE {
                self.restore_candidate_tail(&candidate);
                window.clear();
                continue;
            }

            let remaining_decoded_length = payload_length
                .checked_add(OPTICAL_CRC_SIZE)
                .ok_or(OpticalError::MalformedFrame)?;

            let remaining_encoded_length = remaining_decoded_length
                .checked_mul(2)
                .ok_or(OpticalError::MalformedFrame)?;

            let mut encoded_remaining = vec![0u8; remaining_encoded_length];
            self.read_exact_with_idle_timeout(
                &mut encoded_remaining,
                "reading optical encoded payload",
            )?;

            let decoded_remaining = decode(&encoded_remaining)?;
            let mut complete_frame = decoded_header;
            complete_frame.extend_from_slice(&decoded_remaining);

            return Ok(complete_frame);
        }

        Err(OpticalError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "optical synchronization search limit exceeded",
        )))
    }
}

impl<I: OpticalIo> Transport for OpticalTransport<I> {
    fn send_frame(&mut self, frame: &[u8]) -> io::Result<()> {
        let optical_frame = encode_optical_frame(frame).map_err(optical_error_to_io)?;

        let encoded = encode(&optical_frame);

        self.io.write_all(&encoded)?;
        self.io.flush()
    }

    fn receive_frame(&mut self) -> io::Result<Vec<u8>> {
        let optical_frame = self.read_optical_frame().map_err(optical_error_to_io)?;

        decode_optical_frame(&optical_frame).map_err(optical_error_to_io)
    }
}

fn optical_error_to_io(error: OpticalError) -> io::Error {
    match error {
        OpticalError::Io(error) => error,
        other => io::Error::new(io::ErrorKind::InvalidData, other),
    }
}

/// Optical frame layout:
///
/// Sync (4) + Payload Length (4) + Payload + CRC32 (4).
fn encode_optical_frame(payload: &[u8]) -> Result<Vec<u8>, OpticalError> {
    if payload.len() > MAX_OPTICAL_PAYLOAD_SIZE {
        return Err(OpticalError::InvalidLength(payload.len()));
    }

    let length =
        u32::try_from(payload.len()).map_err(|_| OpticalError::InvalidLength(payload.len()))?;

    let mut frame = Vec::with_capacity(OPTICAL_HEADER_SIZE + payload.len() + OPTICAL_CRC_SIZE);

    frame.extend_from_slice(&OPTICAL_SYNC);
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(payload);

    let checksum = crc32(&frame);
    frame.extend_from_slice(&checksum.to_be_bytes());

    Ok(frame)
}

fn decode_optical_frame(frame: &[u8]) -> Result<Vec<u8>, OpticalError> {
    if frame.len() < OPTICAL_HEADER_SIZE + OPTICAL_CRC_SIZE {
        return Err(OpticalError::MalformedFrame);
    }

    if frame[..4] != OPTICAL_SYNC {
        return Err(OpticalError::InvalidSync);
    }

    let length = u32::from_be_bytes(
        frame[4..8]
            .try_into()
            .map_err(|_| OpticalError::MalformedFrame)?,
    ) as usize;

    if length > MAX_OPTICAL_PAYLOAD_SIZE {
        return Err(OpticalError::InvalidLength(length));
    }

    let expected_length = OPTICAL_HEADER_SIZE
        .checked_add(length)
        .and_then(|value| value.checked_add(OPTICAL_CRC_SIZE))
        .ok_or(OpticalError::MalformedFrame)?;

    if frame.len() != expected_length {
        return Err(OpticalError::MalformedFrame);
    }

    let checksum_offset = OPTICAL_HEADER_SIZE + length;

    let expected_checksum = u32::from_be_bytes(
        frame[checksum_offset..]
            .try_into()
            .map_err(|_| OpticalError::MalformedFrame)?,
    );

    let actual_checksum = crc32(&frame[..checksum_offset]);

    if actual_checksum != expected_checksum {
        return Err(OpticalError::InvalidChecksum);
    }

    Ok(frame[OPTICAL_HEADER_SIZE..checksum_offset].to_vec())
}

/// CRC-32/ISO-HDLC (IEEE 802.3).
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;

    for &byte in data {
        crc ^= byte as u32;

        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }

    !crc
}

/// One endpoint of an in-memory full-duplex byte stream.
pub struct SimulatedOpticalIo {
    tx: Sender<Vec<u8>>,
    rx: Receiver<Vec<u8>>,
    pending: Vec<u8>,
    offset: usize,
    max_read_size: usize,
}

impl SimulatedOpticalIo {
    pub fn pair() -> (Self, Self) {
        Self::pair_with_max_read_size(usize::MAX)
    }

    /// Create a link that limits each read to at most `max_read_size`.
    ///
    /// This simulates partial reads from a continuous byte stream.
    pub fn pair_with_max_read_size(max_read_size: usize) -> (Self, Self) {
        let (a_to_b_tx, a_to_b_rx) = mpsc::channel();
        let (b_to_a_tx, b_to_a_rx) = mpsc::channel();

        let limit = max_read_size.max(1);

        let a = Self {
            tx: a_to_b_tx,
            rx: b_to_a_rx,
            pending: Vec::new(),
            offset: 0,
            max_read_size: limit,
        };

        let b = Self {
            tx: b_to_a_tx,
            rx: a_to_b_rx,
            pending: Vec::new(),
            offset: 0,
            max_read_size: limit,
        };

        (a, b)
    }
}

impl Read for SimulatedOpticalIo {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }

        while self.offset >= self.pending.len() {
            match self.rx.recv() {
                Ok(data) => {
                    self.pending = data;
                    self.offset = 0;

                    if self.pending.is_empty() {
                        continue;
                    }
                }
                Err(_) => return Ok(0),
            }
        }

        let available = self.pending.len() - self.offset;
        let count = available.min(output.len()).min(self.max_read_size);

        output[..count].copy_from_slice(&self.pending[self.offset..self.offset + count]);

        self.offset += count;

        Ok(count)
    }
}

impl Write for SimulatedOpticalIo {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        if input.is_empty() {
            return Ok(0);
        }

        self.tx.send(input.to_vec()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::BrokenPipe,
                "simulated optical receiver disconnected",
            )
        })?;

        Ok(input.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn optical_frame_roundtrip() {
        let original = b"SDT optical transport";

        let encoded = encode_optical_frame(original).unwrap();
        let decoded = decode_optical_frame(&encoded).unwrap();

        assert_eq!(decoded, original);
    }

    #[test]
    fn optical_frame_supports_empty_payload() {
        let encoded = encode_optical_frame(&[]).unwrap();
        let decoded = decode_optical_frame(&encoded).unwrap();

        assert!(decoded.is_empty());
    }

    #[test]
    fn rejects_invalid_sync() {
        let mut frame = encode_optical_frame(b"test").unwrap();
        frame[0] ^= 0xFF;

        assert!(matches!(
            decode_optical_frame(&frame),
            Err(OpticalError::InvalidSync)
        ));
    }

    #[test]
    fn rejects_corrupted_payload() {
        let mut frame = encode_optical_frame(b"test").unwrap();
        frame[OPTICAL_HEADER_SIZE] ^= 0x01;

        assert!(matches!(
            decode_optical_frame(&frame),
            Err(OpticalError::InvalidChecksum)
        ));
    }

    #[test]
    fn rejects_truncated_frame() {
        let mut frame = encode_optical_frame(b"test").unwrap();
        frame.pop();

        assert!(matches!(
            decode_optical_frame(&frame),
            Err(OpticalError::MalformedFrame)
        ));
    }

    #[test]
    fn rejects_oversized_payload() {
        let payload = vec![0u8; MAX_OPTICAL_PAYLOAD_SIZE + 1];

        assert!(matches!(
            encode_optical_frame(&payload),
            Err(OpticalError::InvalidLength(_))
        ));
    }

    #[test]
    fn simulated_optical_transport_roundtrip() {
        let (sender_io, receiver_io) = SimulatedOpticalIo::pair();

        let mut sender = OpticalTransport::new(sender_io);
        let mut receiver = OpticalTransport::new(receiver_io);

        let original = b"SDT simulated optical transmission";

        sender.send_frame(original).unwrap();
        let received = receiver.receive_frame().unwrap();

        assert_eq!(received, original);
    }

    #[test]
    fn simulated_link_is_bidirectional() {
        let (a_io, b_io) = SimulatedOpticalIo::pair();

        let mut a = OpticalTransport::new(a_io);
        let mut b = OpticalTransport::new(b_io);

        a.send_frame(b"from A to B").unwrap();
        assert_eq!(b.receive_frame().unwrap(), b"from A to B");

        b.send_frame(b"from B to A").unwrap();
        assert_eq!(a.receive_frame().unwrap(), b"from B to A");
    }

    #[test]
    fn handles_partial_stream_reads() {
        let (sender_io, receiver_io) = SimulatedOpticalIo::pair_with_max_read_size(3);

        let mut sender = OpticalTransport::new(sender_io);
        let mut receiver = OpticalTransport::new(receiver_io);

        let original = vec![0xA5; 1024];

        sender.send_frame(&original).unwrap();
        let received = receiver.receive_frame().unwrap();

        assert_eq!(received, original);
    }

    #[test]
    fn rejects_invalid_manchester_symbols() {
        // An encoded header must contain valid Manchester symbols.
        let invalid_stream = Cursor::new(vec![0x00; ENCODED_HEADER_SIZE]);

        let mut receiver = OpticalTransport::new(invalid_stream);
        let result = receiver.receive_frame();

        assert!(result.is_err());
    }

    #[test]
    fn recovers_after_noise_before_frame() {
        let payload = b"recovered optical frame";
        let frame = encode_optical_frame(payload).unwrap();
        let encoded_frame = encode(&frame);

        let mut stream = vec![0, 0xFF, 0xAA, 0x55];
        stream.extend_from_slice(&encoded_frame);

        let mut receiver = OpticalTransport::new(Cursor::new(stream));

        assert_eq!(receiver.receive_frame().unwrap(), payload);
    }

    #[test]
    fn recovers_after_corrupted_sync_frame() {
        let bad_frame = encode_optical_frame(b"bad frame").unwrap();
        let mut bad_encoded = encode(&bad_frame);
        bad_encoded[0] ^= 0xFF;

        let good_frame = encode_optical_frame(b"good frame").unwrap();
        let good_encoded = encode(&good_frame);

        let mut stream = bad_encoded;
        stream.extend_from_slice(&good_encoded);

        let mut receiver = OpticalTransport::new(Cursor::new(stream));

        assert_eq!(receiver.receive_frame().unwrap(), b"good frame");
    }

    #[test]
    fn rejects_stream_without_sync_within_limit() {
        let stream = vec![0; MAX_SYNC_SCAN_BYTES + 16];
        let mut receiver = OpticalTransport::new(Cursor::new(stream));

        assert!(receiver.receive_frame().is_err());
    }

    #[test]
    fn recovers_next_frame_after_crc_failure() {
        let mut bad_frame = encode_optical_frame(b"corrupted").unwrap();
        bad_frame[OPTICAL_HEADER_SIZE] ^= 1;

        let good_frame = encode_optical_frame(b"valid").unwrap();

        let mut stream = encode(&bad_frame);
        stream.extend_from_slice(&encode(&good_frame));

        let mut receiver = OpticalTransport::new(Cursor::new(stream));

        assert!(receiver.receive_frame().is_err());
        assert_eq!(receiver.receive_frame().unwrap(), b"valid");
    }
}
