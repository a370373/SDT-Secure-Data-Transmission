use sdt_core::{RetryConfig, Sender};
use sdt_protocol::MAX_PAYLOAD_SIZE;

use crate::SecureTcpTransport;
use crate::channel::TcpTransferChannel;
use sdt_transfer::{ChannelError, TransferEngine, TransferEngineError};

use std::fmt;
use std::io::{Read, Seek, Write};
use std::time::Duration;

const DEFAULT_ACK_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub struct TransferError {
    message: String,
    timeout: bool,
}

impl TransferError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            timeout: false,
        }
    }

    fn timeout() -> Self {
        Self {
            message: "等待 ACK 逾時".to_string(),
            timeout: true,
        }
    }

    pub fn is_timeout(&self) -> bool {
        self.timeout
    }
}

impl fmt::Display for TransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for TransferError {}

fn debug_error(error: impl fmt::Debug) -> TransferError {
    TransferError::new(format!("{error:?}"))
}

/// 透過已建立的安全 TCP Session 傳送檔案。
pub fn send_file<R: Read + Seek>(
    transport: &mut SecureTcpTransport,
    sender: &mut Sender<R>,
    transfer_id: [u8; 16],
    retry_config: RetryConfig,
) -> Result<(), TransferError> {
    send_file_with_timeout(
        transport,
        sender,
        transfer_id,
        retry_config,
        DEFAULT_ACK_TIMEOUT,
    )
}

/// 使用預設 ACK timeout 傳送檔案，並回報進度。
pub fn send_file_with_progress<R, F>(
    transport: &mut SecureTcpTransport,
    sender: &mut Sender<R>,
    transfer_id: [u8; 16],
    retry_config: RetryConfig,
    on_progress: F,
) -> Result<(), TransferError>
where
    R: Read + Seek,
    F: FnMut(sdt_transfer::TransferProgressEvent),
{
    send_file_with_timeout_with_progress(
        transport,
        sender,
        transfer_id,
        retry_config,
        DEFAULT_ACK_TIMEOUT,
        on_progress,
    )
}

/// 使用指定 ACK timeout 傳送檔案。
pub fn send_file_with_timeout<R: Read + Seek>(
    transport: &mut SecureTcpTransport,
    sender: &mut Sender<R>,
    transfer_id: [u8; 16],
    retry_config: RetryConfig,
    ack_timeout: Duration,
) -> Result<(), TransferError> {
    send_file_with_timeout_with_progress(
        transport,
        sender,
        transfer_id,
        retry_config,
        ack_timeout,
        |_| {},
    )
}

/// 使用指定 ACK timeout 傳送檔案，並回報進度。
pub fn send_file_with_timeout_with_progress<R, F>(
    transport: &mut SecureTcpTransport,
    sender: &mut Sender<R>,
    transfer_id: [u8; 16],
    retry_config: RetryConfig,
    ack_timeout: Duration,
    on_progress: F,
) -> Result<(), TransferError>
where
    R: Read + Seek,
    F: FnMut(sdt_transfer::TransferProgressEvent),
{
    if ack_timeout.is_zero() {
        return Err(TransferError::new("ACK timeout 不可為零"));
    }

    let metadata = sender.metadata().clone();
    metadata.validate().map_err(debug_error)?;

    if metadata.chunk_size as usize > MAX_PAYLOAD_SIZE {
        return Err(TransferError::new(
            "Chunk size 超過 Protocol Payload 上限 4096 bytes",
        ));
    }

    let mut channel = TcpTransferChannel::with_ack_timeout(transport, ack_timeout);

    TransferEngine::send_with_progress(sender, &mut channel, transfer_id, retry_config, on_progress)
        .map_err(map_engine_error)
}

fn map_engine_error(error: TransferEngineError) -> TransferError {
    match error {
        TransferEngineError::Channel(ChannelError::Timeout) => TransferError::timeout(),
        other => TransferError::new(other.to_string()),
    }
}

/// 透過已建立的安全 TCP Session 接收檔案。
pub fn receive_file<W: Read + Write + Seek>(
    transport: &mut SecureTcpTransport,
    writer: W,
) -> Result<W, TransferError> {
    receive_file_with_progress(transport, writer, |_| {})
}

/// 透過安全 TCP Session 接收檔案，並回報進度。
pub fn receive_file_with_progress<W, F>(
    transport: &mut SecureTcpTransport,
    writer: W,
    on_progress: F,
) -> Result<W, TransferError>
where
    W: Read + Write + Seek,
    F: FnMut(sdt_transfer::TransferProgressEvent),
{
    let mut channel = TcpTransferChannel::new(transport);

    TransferEngine::receive_with_progress(writer, &mut channel, on_progress)
        .map_err(map_engine_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    use sdt_protocol::{ControlMessage, Packet};

    use crate::{TcpListener, TcpTransport};
    use std::io::Cursor;
    use std::thread;

    #[test]
    fn transfers_file_over_secure_tcp() {
        let psk = [0x42u8; 32];
        let original: Vec<u8> = (0..=255).cycle().take(20_000).collect();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (connection, _) = listener.accept().unwrap();

            let mut secure = SecureTcpTransport::responder(connection, &psk).unwrap();

            let result = receive_file(&mut secure, Cursor::new(Vec::<u8>::new())).unwrap();

            result.into_inner()
        });

        let connection = TcpTransport::connect(address).unwrap();

        let mut secure = SecureTcpTransport::initiator(connection, &psk).unwrap();

        let mut sender = Sender::new(Cursor::new(original.clone()), 4096).unwrap();

        send_file(&mut secure, &mut sender, [0x31; 16], RetryConfig::default()).unwrap();

        let received = server.join().unwrap();

        assert_eq!(received, original);
        assert!(sender.is_verified());
    }

    #[test]
    fn re_acks_identical_duplicate_chunk() {
        let psk = [0x73u8; 32];
        let original = b"abcdefgh".to_vec();

        let sender = Sender::new(Cursor::new(original.clone()), 4).unwrap();
        let metadata = sender.metadata().clone();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (connection, _) = listener.accept().unwrap();
            let mut secure = SecureTcpTransport::responder(connection, &psk).unwrap();

            receive_file(&mut secure, Cursor::new(Vec::<u8>::new()))
                .unwrap()
                .into_inner()
        });

        let connection = TcpTransport::connect(address).unwrap();
        let mut secure = SecureTcpTransport::initiator(connection, &psk).unwrap();

        let transfer_id = [0x74; 16];

        secure
            .send_control(&ControlMessage::TransferStart {
                transfer_id,
                file_size: metadata.file_size,
                chunk_size: metadata.chunk_size,
                total_chunks: metadata.total_chunks,
                sha256: metadata.sha256,
            })
            .unwrap();

        assert!(matches!(
            secure.receive_control().unwrap(),
            Some(ControlMessage::TransferAccepted { transfer_id: id })
                if id == transfer_id
        ));

        // 傳送第一個 Chunk。
        let first = Packet::new(0, original[0..4].to_vec())
            .unwrap()
            .encode()
            .unwrap();

        secure.send_encrypted(&first).unwrap();

        assert!(matches!(
            secure.receive_control().unwrap(),
            Some(ControlMessage::Ack { transfer_id: id, sequence: 0 })
                if id == transfer_id
        ));

        // 模擬 ACK 已送達後，第一個 Chunk 又被重送。
        secure.send_encrypted(&first).unwrap();

        // 接收端必須重新 ACK，而不是中止連線。
        assert!(matches!(
            secure.receive_control().unwrap(),
            Some(ControlMessage::Ack { transfer_id: id, sequence: 0 })
                if id == transfer_id
        ));

        // 繼續傳送第二個 Chunk。
        let second = Packet::new(1, original[4..8].to_vec())
            .unwrap()
            .encode()
            .unwrap();

        secure.send_encrypted(&second).unwrap();

        assert!(matches!(
            secure.receive_control().unwrap(),
            Some(ControlMessage::Ack { transfer_id: id, sequence: 1 })
                if id == transfer_id
        ));

        assert!(matches!(
            secure.receive_control().unwrap(),
            Some(ControlMessage::TransferComplete {
                transfer_id: id,
                sha256,
            }) if id == transfer_id && sha256 == metadata.sha256
        ));

        assert_eq!(server.join().unwrap(), original);
    }

    #[test]
    fn transfers_empty_file_over_secure_tcp() {
        let psk = [0x52u8; 32];

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (connection, _) = listener.accept().unwrap();

            let mut secure = SecureTcpTransport::responder(connection, &psk).unwrap();

            receive_file(&mut secure, Cursor::new(Vec::<u8>::new()))
                .unwrap()
                .into_inner()
        });

        let connection = TcpTransport::connect(address).unwrap();

        let mut secure = SecureTcpTransport::initiator(connection, &psk).unwrap();

        let mut sender = Sender::new(Cursor::new(Vec::<u8>::new()), 4096).unwrap();

        send_file(&mut secure, &mut sender, [0x61; 16], RetryConfig::default()).unwrap();

        assert!(server.join().unwrap().is_empty());
        assert!(sender.is_verified());
    }

    #[test]
    fn reports_transfer_progress_on_both_sides() {
        let psk = [0x82u8; 32];
        let original: Vec<u8> = (0..=255).cycle().take(20_000).collect();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (connection, _) = listener.accept().unwrap();
            let mut secure = SecureTcpTransport::responder(connection, &psk).unwrap();

            let mut receiver_events = Vec::new();

            let received =
                receive_file_with_progress(&mut secure, Cursor::new(Vec::<u8>::new()), |event| {
                    receiver_events.push(event)
                })
                .unwrap()
                .into_inner();

            (received, receiver_events)
        });

        let connection = TcpTransport::connect(address).unwrap();
        let mut secure = SecureTcpTransport::initiator(connection, &psk).unwrap();

        let mut sender = Sender::new(Cursor::new(original.clone()), 4096).unwrap();
        let mut sender_events = Vec::new();

        send_file_with_progress(
            &mut secure,
            &mut sender,
            [0x83; 16],
            RetryConfig::default(),
            |event| sender_events.push(event),
        )
        .unwrap();

        let (received, receiver_events) = server.join().unwrap();

        assert_eq!(received, original);
        assert!(sender.is_verified());

        // Sender events
        assert!(matches!(
            sender_events.first(),
            Some(sdt_transfer::TransferProgressEvent::Started(_))
        ));

        assert!(
            sender_events
                .iter()
                .any(|event| matches!(event, sdt_transfer::TransferProgressEvent::Updated(_)))
        );

        assert!(
            sender_events
                .iter()
                .any(|event| matches!(event, sdt_transfer::TransferProgressEvent::Verifying(_)))
        );

        assert!(matches!(
            sender_events.last(),
            Some(sdt_transfer::TransferProgressEvent::Completed(progress))
                if progress.transferred_bytes == original.len() as u64
                    && progress.completed_chunks == progress.total_chunks
        ));

        // Receiver events
        assert!(matches!(
            receiver_events.first(),
            Some(sdt_transfer::TransferProgressEvent::Started(_))
        ));

        assert!(
            receiver_events
                .iter()
                .any(|event| matches!(event, sdt_transfer::TransferProgressEvent::Updated(_)))
        );

        assert!(
            receiver_events
                .iter()
                .any(|event| matches!(event, sdt_transfer::TransferProgressEvent::Verifying(_)))
        );

        assert!(matches!(
            receiver_events.last(),
            Some(sdt_transfer::TransferProgressEvent::Completed(progress))
                if progress.transferred_bytes == original.len() as u64
                    && progress.completed_chunks == progress.total_chunks
        ));
    }
}
