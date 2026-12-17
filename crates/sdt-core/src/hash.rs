use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

const BUFFER_SIZE: usize = 64 * 1024;

/// 使用固定大小緩衝區計算串流資料的 SHA-256。
pub fn sha256_reader<R: Read>(mut reader: R) -> io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; BUFFER_SIZE];

    loop {
        let bytes_read = reader.read(&mut buffer)?;

        if bytes_read == 0 {
            break;
        }

        hasher.update(&buffer[..bytes_read]);
    }

    Ok(hasher.finalize().into())
}

/// 計算檔案的 SHA-256，不會一次載入整個檔案。
pub fn sha256_file<P: AsRef<Path>>(path: P) -> io::Result<[u8; 32]> {
    let file = File::open(path)?;
    sha256_reader(file)
}

/// 計算記憶體中位元組資料的 SHA-256。
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// 將 SHA-256 轉換成 64 字元十六進位字串。
pub fn hash_to_hex(hash: &[u8; 32]) -> String {
    let mut output = String::with_capacity(64);

    for byte in hash {
        use std::fmt::Write;
        write!(&mut output, "{byte:02x}").unwrap();
    }

    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn hashes_empty_data() {
        let hash = sha256_bytes(b"");

        assert_eq!(
            hash_to_hex(&hash),
            "e3b0c44298fc1c149afbf4c8996fb924\
             27ae41e4649b934ca495991b7852b855"
                .replace(' ', "")
        );
    }

    #[test]
    fn hashes_abc() {
        let hash = sha256_bytes(b"abc");

        assert_eq!(
            hash_to_hex(&hash),
            "ba7816bf8f01cfea414140de5dae2223\
             b00361a396177a9cb410ff61f20015ad"
                .replace(' ', "")
        );
    }

    #[test]
    fn hashes_stream_data() {
        let data = b"SDT Secure Data Transmission";

        let expected = sha256_bytes(data);
        let actual = sha256_reader(Cursor::new(data)).unwrap();

        assert_eq!(actual, expected);
    }

    #[test]
    fn produces_64_character_hex() {
        let hash = sha256_bytes(b"test");

        assert_eq!(hash_to_hex(&hash).len(), 64);
    }

    #[test]
    fn detects_different_data() {
        let first = sha256_bytes(b"original");
        let second = sha256_bytes(b"modified");

        assert_ne!(first, second);
    }
}
