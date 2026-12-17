//! Unix Domain Socket IPC connection to the SDT USB Bridge.

use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

static SOCKET_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Provider-side listener for a single USB Bridge session.
pub(crate) struct BridgeListener {
    listener: UnixListener,
    socket_path: PathBuf,
}

impl BridgeListener {
    /// Bind a listener at the supplied socket path.
    pub(crate) fn bind(path: impl AsRef<Path>) -> io::Result<Self> {
        let socket_path = path.as_ref().to_path_buf();
        let listener = UnixListener::bind(&socket_path)?;
        listener.set_nonblocking(true)?;

        Ok(Self {
            listener,
            socket_path,
        })
    }

    /// Create a listener using a unique temporary socket path.
    pub(crate) fn bind_unique() -> io::Result<Self> {
        let directory = std::env::temp_dir();

        for _ in 0..32 {
            let id = SOCKET_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = directory.join(format!("sdt-{}-{id}.sock", std::process::id()));

            match Self::bind(&path) {
                Ok(listener) => return Ok(listener),
                Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                    continue;
                }
                Err(error) => return Err(error),
            }
        }

        Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "could not allocate a unique SDT bridge socket path",
        ))
    }

    /// Wait for the Bridge to connect, up to the supplied timeout.
    pub(crate) fn accept_timeout(&self, timeout: Duration) -> io::Result<UnixStream> {
        let deadline = Instant::now() + timeout;

        loop {
            match self.listener.accept() {
                Ok((stream, _)) => return Ok(stream),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    continue;
                }
                Err(error) => return Err(error),
            }

            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "timed out waiting for SDT USB Bridge connection",
                ));
            }

            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Return the socket path used by the listener.
    pub(crate) fn path(&self) -> &Path {
        &self.socket_path
    }
}

impl Drop for BridgeListener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_and_removes_socket() {
        let listener = BridgeListener::bind_unique().unwrap();
        let path = listener.path().to_path_buf();

        assert!(path.exists());

        drop(listener);

        assert!(!path.exists());
    }

    #[test]
    fn creates_unique_socket_paths() {
        let first = BridgeListener::bind_unique().unwrap();
        let second = BridgeListener::bind_unique().unwrap();

        assert_ne!(first.path(), second.path());
    }

    #[test]
    fn accept_times_out() {
        let listener = BridgeListener::bind_unique().unwrap();

        let result = listener.accept_timeout(Duration::from_millis(30));

        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn accepts_bridge_connection() {
        let listener = BridgeListener::bind_unique().unwrap();
        let path = listener.path().to_path_buf();

        let connector = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            UnixStream::connect(path).unwrap();
        });

        let stream = listener.accept_timeout(Duration::from_secs(1)).unwrap();

        assert!(stream.peer_addr().is_ok());
        connector.join().unwrap();
    }
}
