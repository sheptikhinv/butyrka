use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::error::MediaError;

const HASH_CHUNK_SIZE: usize = 64 * 1024;

/// Computes the lowercase hex-encoded BLAKE3 digest of a file by streaming 64 KiB chunks.
pub fn hash_file_blake3(path: &Path) -> Result<String, MediaError> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; HASH_CHUNK_SIZE];

    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }

    Ok(hasher.finalize().to_hex().to_string())
}

/// Computes the lowercase hex-encoded BLAKE3 digest of an in-memory byte slice.
pub fn hash_bytes_blake3(data: &[u8]) -> String {
    blake3::hash(data).to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TestTempDir;

    #[test]
    fn hashes_empty_bytes_to_known_blake3_vector() {
        assert_eq!(
            hash_bytes_blake3(b""),
            "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
        );
    }

    #[test]
    fn file_hash_matches_in_memory_hash_across_multiple_chunks() {
        let dir = TestTempDir::new("hash");
        let path = dir.path().join("payload.bin");

        // Larger than 64 KiB so the streaming loop iterates multiple times.
        let payload: Vec<u8> = (0..(HASH_CHUNK_SIZE * 3 + 123))
            .map(|i| (i % 251) as u8)
            .collect();
        std::fs::write(&path, &payload).expect("write payload");

        let file_hash = hash_file_blake3(&path).expect("hash file");
        let bytes_hash = hash_bytes_blake3(&payload);

        assert_eq!(file_hash, bytes_hash);
        assert_eq!(file_hash.len(), 64);
    }

    #[test]
    fn missing_file_returns_io_error() {
        let dir = TestTempDir::new("hash-missing");
        let err = hash_file_blake3(&dir.path().join("does-not-exist.bin")).unwrap_err();
        assert!(matches!(err, MediaError::Io(_)));
    }
}
