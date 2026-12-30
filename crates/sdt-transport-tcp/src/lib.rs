use sdt_session::{EstablishedSession, SessionError, SessionHandshake};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener as StdTcpListener, TcpStream, ToSocketAddrs};
use std::time::Duration;

pub const FRAME_HEADER_SIZE: usize = 4;
pub const MAX_FRAME_SIZE: usize = 64 * 1024;

#[derive(Debug)]
pub enum FrameError {
    /// Timeout before any byte of a new frame was received.
    Timeout,

    /// Ordinary I/O error before a frame started.
    Io(io::Error),

    /// An error occurred after a frame had partially started.
    /// The connection must no longer be used.
    PartialFrame(io::Error),

    /// A previous partial-frame error made this connection unusable.
    Poisoned,

    InvalidLength(usize),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout => write!(f, "TCP read timed out before a frame started"),
            Self::Io(error) => write!(f, "TCP I/O error: {error}"),
            Self::PartialFrame(error) => {
                write!(f, "TCP I/O error during a partial frame: {error}")
            }
            Self::Poisoned => write!(f, "TCP connection is unusable after a partial frame"),
            Self::InvalidLength(length) => {
                write!(f, "invalid TCP frame length: {length}")
            }
        }
    }
}

impl std::error::Error for FrameError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) | Self::PartialFrame(error) => Some(error),
            Self::Timeout | Self::Poisoned | Self::InvalidLength(_) => None,
        }
    }
}

impl From<io::Error> for FrameError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Read one length-prefixed frame.
///
/// Returns Ok(None) only when the stream reaches EOF
/// before receiving any byte of a new frame header.
pub fn read_frame<R: Read>(reader: &mut R) -> Result<Option<Vec<u8>>, FrameError> {
    let mut header = [0u8; FRAME_HEADER_SIZE];

    loop {
        match reader.read(&mut header[..1]) {
            Ok(0) => return Ok(None),
            Ok(1) => break,
            Ok(_) => unreachable!(),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                continue;
            }
            Err(error)
                if error.kind() == io::ErrorKind::TimedOut
                    || error.kind() == io::ErrorKind::WouldBlock =>
            {
                return Err(FrameError::Timeout);
            }
            Err(error) => return Err(FrameError::Io(error)),
        }
    }

    // Once the first header byte has been consumed, any further
    // read error leaves the frame boundary uncertain.
    reader
        .read_exact(&mut header[1..])
        .map_err(FrameError::PartialFrame)?;

    let length = u32::from_be_bytes(header) as usize;

    if length == 0 || length > MAX_FRAME_SIZE {
        return Err(FrameError::InvalidLength(length));
    }

    let mut payload = vec![0u8; length];
    reader
        .read_exact(&mut payload)
        .map_err(FrameError::PartialFrame)?;

    Ok(Some(payload))
}

/// Write one length-prefixed frame.
pub fn write_frame<W: Write>(writer: &mut W, payload: &[u8]) -> Result<(), FrameError> {
    if payload.is_empty() || payload.len() > MAX_FRAME_SIZE {
        return Err(FrameError::InvalidLength(payload.len()));
    }

    let length =
        u32::try_from(payload.len()).map_err(|_| FrameError::InvalidLength(payload.len()))?;

    // A failed write_all may already have written part of the frame.
    // Conservatively treat every write failure as connection-fatal.
    writer
        .write_all(&length.to_be_bytes())
        .map_err(FrameError::PartialFrame)?;
    writer
        .write_all(payload)
        .map_err(FrameError::PartialFrame)?;

    Ok(())
}

/// A framed TCP connection.
pub struct TcpTransport {
    stream: TcpStream,
    poisoned: bool,
}

impl TcpTransport {
    pub fn connect<A: ToSocketAddrs>(address: A) -> Result<Self, FrameError> {
        let stream = TcpStream::connect(address)?;
        Ok(Self {
            stream,
            poisoned: false,
        })
    }

    pub fn from_stream(stream: TcpStream) -> Self {
        Self {
            stream,
            poisoned: false,
        }
    }

    pub fn send_frame(&mut self, payload: &[u8]) -> Result<(), FrameError> {
        if self.poisoned {
            return Err(FrameError::Poisoned);
        }

        match write_frame(&mut self.stream, payload) {
            Ok(()) => Ok(()),
            Err(error @ FrameError::PartialFrame(_)) => {
                self.poisoned = true;
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    pub fn receive_frame(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        if self.poisoned {
            return Err(FrameError::Poisoned);
        }

        match read_frame(&mut self.stream) {
            Ok(frame) => Ok(frame),
            Err(error @ FrameError::PartialFrame(_))
            | Err(error @ FrameError::InvalidLength(_)) => {
                self.poisoned = true;
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    /// Set the maximum time spent waiting for socket reads.
    ///
    /// A timeout before a frame starts is recoverable.
    /// A timeout during a partial frame makes the connection unusable.
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<(), FrameError> {
        self.stream.set_read_timeout(timeout)?;
        Ok(())
    }

    /// Set the maximum time spent waiting for socket writes.
    ///
    /// A write timeout may occur after partial frame data was written.
    /// Such an error makes the connection unusable.
    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> Result<(), FrameError> {
        self.stream.set_write_timeout(timeout)?;
        Ok(())
    }

    pub fn set_nodelay(&self, enabled: bool) -> Result<(), FrameError> {
        self.stream.set_nodelay(enabled)?;
        Ok(())
    }

    pub fn local_addr(&self) -> Result<SocketAddr, FrameError> {
        Ok(self.stream.local_addr()?)
    }

    pub fn peer_addr(&self) -> Result<SocketAddr, FrameError> {
        Ok(self.stream.peer_addr()?)
    }

    pub fn shutdown(&self, how: std::net::Shutdown) -> Result<(), FrameError> {
        self.stream.shutdown(how)?;
        Ok(())
    }
}

/// TCP server endpoint.
pub struct TcpListener {
    listener: StdTcpListener,
}

impl TcpListener {
    pub fn bind<A: ToSocketAddrs>(address: A) -> Result<Self, FrameError> {
        let listener = StdTcpListener::bind(address)?;
        Ok(Self { listener })
    }

    pub fn accept(&self) -> Result<(TcpTransport, SocketAddr), FrameError> {
        let (stream, address) = self.listener.accept()?;

        Ok((TcpTransport::from_stream(stream), address))
    }

    pub fn local_addr(&self) -> Result<SocketAddr, FrameError> {
        Ok(self.listener.local_addr()?)
    }
}

#[derive(Debug)]
pub enum SecureTcpError {
    Frame(FrameError),
    Session(SessionError),
    UnexpectedEof,
}

impl std::fmt::Display for SecureTcpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Frame(error) => write!(f, "TCP frame error: {error}"),
            Self::Session(error) => write!(f, "secure session error: {error}"),
            Self::UnexpectedEof => write!(f, "connection closed during handshake"),
        }
    }
}

impl std::error::Error for SecureTcpError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Frame(error) => Some(error),
            Self::Session(error) => Some(error),
            Self::UnexpectedEof => None,
        }
    }
}

impl From<FrameError> for SecureTcpError {
    fn from(error: FrameError) -> Self {
        Self::Frame(error)
    }
}

impl From<SessionError> for SecureTcpError {
    fn from(error: SessionError) -> Self {
        Self::Session(error)
    }
}

/// TCP transport with an established Noise session.
pub struct SecureTcpTransport {
    transport: TcpTransport,
    session: EstablishedSession,
}

impl SecureTcpTransport {
    /// Connect as Noise initiator and complete the handshake.
    pub fn connect<A: ToSocketAddrs>(address: A, psk: &[u8]) -> Result<Self, SecureTcpError> {
        let transport = TcpTransport::connect(address)?;
        Self::initiator(transport, psk)
    }

    /// Complete the Noise handshake as initiator.
    pub fn initiator(mut transport: TcpTransport, psk: &[u8]) -> Result<Self, SecureTcpError> {
        let mut handshake = SessionHandshake::initiator(psk)?;

        // Message 1: Initiator -> Responder.
        let first = handshake.write_message(&[])?;
        transport.send_frame(&first)?;

        // Message 2: Responder -> Initiator.
        let second = transport
            .receive_frame()?
            .ok_or(SecureTcpError::UnexpectedEof)?;

        handshake.read_message(&second)?;

        let session = handshake.into_established()?;

        Ok(Self { transport, session })
    }

    /// Complete the Noise handshake as responder.
    pub fn responder(mut transport: TcpTransport, psk: &[u8]) -> Result<Self, SecureTcpError> {
        let mut handshake = SessionHandshake::responder(psk)?;

        // Message 1: Initiator -> Responder.
        let first = transport
            .receive_frame()?
            .ok_or(SecureTcpError::UnexpectedEof)?;

        handshake.read_message(&first)?;

        // Message 2: Responder -> Initiator.
        let second = handshake.write_message(&[])?;
        transport.send_frame(&second)?;

        let session = handshake.into_established()?;

        Ok(Self { transport, session })
    }

    /// Encrypt and send one application message.
    pub fn send_encrypted(&mut self, plaintext: &[u8]) -> Result<(), SecureTcpError> {
        let ciphertext = self.session.seal(plaintext)?;
        self.transport.send_frame(&ciphertext)?;
        Ok(())
    }

    /// Encrypt and send a protocol control message.
    pub fn send_control(
        &mut self,
        message: &sdt_protocol::ControlMessage,
    ) -> Result<(), SecureTcpError> {
        let ciphertext = self.session.seal_control(message)?;
        self.transport.send_frame(&ciphertext)?;
        Ok(())
    }

    /// Receive and authenticate one application message.
    ///
    /// Returns None when the peer closes the connection cleanly
    /// before another frame begins.
    pub fn receive_decrypted(&mut self) -> Result<Option<Vec<u8>>, SecureTcpError> {
        let Some(ciphertext) = self.transport.receive_frame()? else {
            return Ok(None);
        };

        let plaintext = self.session.open(&ciphertext)?;

        Ok(Some(plaintext))
    }

    /// Receive, authenticate, decrypt, and decode a control message.
    pub fn receive_control(
        &mut self,
    ) -> Result<Option<sdt_protocol::ControlMessage>, SecureTcpError> {
        let Some(ciphertext) = self.transport.receive_frame()? else {
            return Ok(None);
        };

        let message = self.session.open_control(&ciphertext)?;

        Ok(Some(message))
    }

    /// Configure the underlying TCP read timeout.
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<(), SecureTcpError> {
        self.transport.set_read_timeout(timeout)?;
        Ok(())
    }

    /// Configure the underlying TCP write timeout.
    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> Result<(), SecureTcpError> {
        self.transport.set_write_timeout(timeout)?;
        Ok(())
    }

    pub fn peer_addr(&self) -> Result<SocketAddr, SecureTcpError> {
        Ok(self.transport.peer_addr()?)
    }

    pub fn local_addr(&self) -> Result<SocketAddr, SecureTcpError> {
        Ok(self.transport.local_addr()?)
    }

    pub fn session_id(&self) -> sdt_session::SessionId {
        self.session.session_id()
    }

    /// Return the Noise handshake role for directional key derivation.
    pub fn role(&self) -> sdt_session::HandshakeRole {
        self.session.role()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::net::Shutdown;
    use std::thread;

    #[test]
    fn frame_roundtrip() {
        let original = b"SDT TCP frame test";

        let mut buffer = Vec::new();
        write_frame(&mut buffer, original).unwrap();

        let mut reader = Cursor::new(buffer);
        let received = read_frame(&mut reader).unwrap().unwrap();

        assert_eq!(received, original);
    }

    #[test]
    fn frame_length_uses_big_endian() {
        let mut buffer = Vec::new();

        write_frame(&mut buffer, b"AB").unwrap();

        assert_eq!(&buffer[..4], &[0, 0, 0, 2]);
    }

    #[test]
    fn empty_frame_is_rejected() {
        let mut buffer = Vec::new();

        let result = write_frame(&mut buffer, b"");

        assert!(matches!(result, Err(FrameError::InvalidLength(0))));
    }

    #[test]
    fn oversized_frame_is_rejected() {
        let payload = vec![0u8; MAX_FRAME_SIZE + 1];
        let mut buffer = Vec::new();

        let result = write_frame(&mut buffer, &payload);

        assert!(matches!(result, Err(FrameError::InvalidLength(_))));
    }

    #[test]
    fn invalid_received_length_is_rejected() {
        let mut reader = Cursor::new(0u32.to_be_bytes().to_vec());

        let result = read_frame(&mut reader);

        assert!(matches!(result, Err(FrameError::InvalidLength(0))));
    }

    #[test]
    fn truncated_header_is_rejected() {
        let mut reader = Cursor::new(vec![0, 0]);

        assert!(matches!(
            read_frame(&mut reader),
            Err(FrameError::PartialFrame(_))
        ));
    }

    #[test]
    fn truncated_payload_is_rejected() {
        let mut reader = Cursor::new(vec![0, 0, 0, 4, 1, 2]);

        assert!(matches!(
            read_frame(&mut reader),
            Err(FrameError::PartialFrame(_))
        ));
    }

    #[test]
    fn clean_eof_returns_none() {
        let mut reader = Cursor::new(Vec::<u8>::new());

        assert!(read_frame(&mut reader).unwrap().is_none());
    }

    #[test]
    fn tcp_loopback_roundtrip() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (mut connection, _) = listener.accept().unwrap();

            let received = connection.receive_frame().unwrap().unwrap();

            assert_eq!(received, b"hello from client");

            connection.send_frame(b"hello from server").unwrap();
        });

        let mut client = TcpTransport::connect(address).unwrap();

        client.send_frame(b"hello from client").unwrap();

        let response = client.receive_frame().unwrap().unwrap();

        assert_eq!(response, b"hello from server");

        client.shutdown(Shutdown::Both).unwrap();

        server.join().unwrap();
    }
}

#[cfg(test)]
mod secure_tcp_tests {
    use super::*;
    use std::net::Shutdown;
    use std::thread;

    #[test]
    fn noise_handshake_and_encrypted_tcp_roundtrip() {
        let psk = [0x42u8; 32];

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (transport, _) = listener.accept().unwrap();

            let mut secure = SecureTcpTransport::responder(transport, &psk).unwrap();

            let received = secure.receive_decrypted().unwrap().unwrap();

            assert_eq!(received, b"encrypted hello");

            secure.send_encrypted(b"encrypted response").unwrap();

            secure.session_id()
        });

        let mut client = SecureTcpTransport::connect(address, &psk).unwrap();

        client.send_encrypted(b"encrypted hello").unwrap();

        let response = client.receive_decrypted().unwrap().unwrap();

        assert_eq!(response, b"encrypted response");

        let client_session_id = client.session_id();

        client.transport.shutdown(Shutdown::Both).unwrap();

        let server_session_id = server.join().unwrap();

        assert_eq!(client_session_id, server_session_id);
    }

    #[test]
    fn encrypted_control_roundtrip() {
        let psk = [0x42u8; 32];

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (transport, _) = listener.accept().unwrap();

            let mut secure = SecureTcpTransport::responder(transport, &psk).unwrap();

            let received = secure.receive_control().unwrap().unwrap();

            assert!(matches!(
                received,
                sdt_protocol::ControlMessage::Ack { sequence: 17, .. }
            ));

            secure
                .send_control(&sdt_protocol::ControlMessage::Nack {
                    transfer_id: [0x31; 16],
                    sequence: 17,
                    reason: sdt_protocol::NackReason::InvalidChunk,
                })
                .unwrap();
        });

        let mut client = SecureTcpTransport::connect(address, &psk).unwrap();

        client
            .send_control(&sdt_protocol::ControlMessage::Ack {
                transfer_id: [0x31; 16],
                sequence: 17,
            })
            .unwrap();

        let response = client.receive_control().unwrap().unwrap();

        assert!(matches!(
            response,
            sdt_protocol::ControlMessage::Nack {
                sequence: 17,
                reason: sdt_protocol::NackReason::InvalidChunk,
                ..
            }
        ));

        client.transport.shutdown(Shutdown::Both).unwrap();

        server.join().unwrap();
    }

    #[test]
    fn wrong_psk_rejects_handshake() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (transport, _) = listener.accept().unwrap();

            SecureTcpTransport::responder(transport, &[0x22u8; 32]).is_err()
        });

        let client_result = SecureTcpTransport::connect(address, &[0x11u8; 32]);

        let server_rejected = server.join().unwrap();

        assert!(server_rejected);
        assert!(client_result.is_err());
    }
}

mod channel;
mod transfer;

pub use transfer::{
    TCP_CHUNK_POLICY, TransferError, receive_file, receive_file_with_progress, send_file,
    send_file_with_progress, send_file_with_timeout, send_file_with_timeout_with_progress,
};
