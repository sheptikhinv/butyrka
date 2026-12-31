use std::io::SeekFrom;
use std::path::Path;
use std::pin::Pin;

use bytes::Bytes;
use futures::Stream;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use crate::error::MediaError;

const STREAM_CHUNK_SIZE: usize = 64 * 1024;

pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    pub start: u64,
    pub end: u64,
    pub total: u64,
}

impl ByteRange {
    pub fn len(&self) -> u64 {
        self.end - self.start + 1
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn content_range_header(&self) -> String {
        format!("bytes {}-{}/{}", self.start, self.end, self.total)
    }
}

/// Parses an RFC 9110 single byte range header (`bytes=start-end`, `bytes=start-`, `bytes=-suffix`).
///
/// Returns `Ok(None)` for empty headers or multi-range headers (allowing callers to serve the
/// complete representation), and `Err(MediaError::InvalidRange)` for malformed or unsatisfiable
/// ranges or when `total_size == 0`.
pub fn parse_range_header(header: &str, total_size: u64) -> Result<Option<ByteRange>, MediaError> {
    let trimmed = header.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    if total_size == 0 {
        return Err(MediaError::InvalidRange);
    }

    if trimmed.len() < 6 || !trimmed[..6].eq_ignore_ascii_case("bytes=") {
        return Err(MediaError::InvalidRange);
    }

    let range_set = trimmed[6..].trim();
    if range_set.is_empty() {
        return Err(MediaError::InvalidRange);
    }

    // Multiple byte ranges are not coalesced; let the caller fall back to a full response.
    if range_set.contains(',') {
        return Ok(None);
    }

    let Some((start_raw, end_raw)) = range_set.split_once('-') else {
        return Err(MediaError::InvalidRange);
    };

    let start_str = start_raw.trim();
    let end_str = end_raw.trim();

    if start_str.is_empty() && end_str.is_empty() {
        return Err(MediaError::InvalidRange);
    }

    if start_str.is_empty() {
        let suffix: u64 = end_str.parse().map_err(|_| MediaError::InvalidRange)?;
        if suffix == 0 {
            return Err(MediaError::InvalidRange);
        }
        let start = total_size.saturating_sub(suffix);
        let end = total_size - 1;
        return Ok(Some(ByteRange {
            start,
            end,
            total: total_size,
        }));
    }

    let start: u64 = start_str.parse().map_err(|_| MediaError::InvalidRange)?;
    if start >= total_size {
        return Err(MediaError::InvalidRange);
    }

    let end = if end_str.is_empty() {
        total_size - 1
    } else {
        let parsed_end: u64 = end_str.parse().map_err(|_| MediaError::InvalidRange)?;
        if parsed_end < start {
            return Err(MediaError::InvalidRange);
        }
        parsed_end.min(total_size - 1)
    };

    Ok(Some(ByteRange {
        start,
        end,
        total: total_size,
    }))
}

/// Opens a file and returns its streamed byte length along with a bounded 64 KiB chunk stream.
pub async fn open_range_stream(
    path: &Path,
    range: Option<ByteRange>,
) -> Result<(u64, ByteStream), MediaError> {
    let mut file = File::open(path).await?;

    if let Some(range) = range {
        if range.start > range.end {
            return Err(MediaError::InvalidRange);
        }
        file.seek(SeekFrom::Start(range.start)).await?;
        let length = range.len();
        let limited = file.take(length);
        let stream = ReaderStream::with_capacity(limited, STREAM_CHUNK_SIZE);
        Ok((length, Box::pin(stream)))
    } else {
        let length = file.metadata().await?.len();
        let stream = ReaderStream::with_capacity(file, STREAM_CHUNK_SIZE);
        Ok((length, Box::pin(stream)))
    }
}

#[cfg(test)]
mod tests {
    use futures::TryStreamExt;

    use super::*;
    use crate::test_util::TestTempDir;

    #[test]
    fn parses_valid_single_byte_ranges() {
        let bounded = parse_range_header("bytes=0-99", 1000)
            .expect("valid bounded range")
            .expect("some range");
        assert_eq!(bounded, ByteRange { start: 0, end: 99, total: 1000 });
        assert_eq!(bounded.len(), 100);
        assert_eq!(bounded.content_range_header(), "bytes 0-99/1000");

        let clamped = parse_range_header("bytes=500-5000", 1000)
            .expect("valid clamped range")
            .expect("some range");
        assert_eq!(clamped, ByteRange { start: 500, end: 999, total: 1000 });

        let open_end = parse_range_header("bytes=900-", 1000)
            .expect("valid open-ended range")
            .expect("some range");
        assert_eq!(open_end, ByteRange { start: 900, end: 999, total: 1000 });
        assert_eq!(open_end.len(), 100);

        let suffix = parse_range_header("bytes=-250", 1000)
            .expect("valid suffix range")
            .expect("some range");
        assert_eq!(suffix, ByteRange { start: 750, end: 999, total: 1000 });

        let huge_suffix = parse_range_header("bytes=-5000", 100)
            .expect("valid oversized suffix")
            .expect("some range");
        assert_eq!(huge_suffix, ByteRange { start: 0, end: 99, total: 100 });
    }

    #[test]
    fn handles_empty_multi_and_invalid_ranges() {
        assert_eq!(parse_range_header("", 100).unwrap(), None);
        assert_eq!(parse_range_header("bytes=0-10, 20-30", 100).unwrap(), None);

        for invalid in [
            "items=0-10",
            "bytes=",
            "bytes=-",
            "bytes=-0",
            "bytes=100-",
            "bytes=50-40",
            "bytes=abc-def",
            "bytes=10",
        ] {
            let err = parse_range_header(invalid, 100).unwrap_err();
            assert!(matches!(err, MediaError::InvalidRange), "expected InvalidRange for {invalid}");
        }

        let zero_err = parse_range_header("bytes=0-0", 0).unwrap_err();
        assert!(matches!(zero_err, MediaError::InvalidRange));
    }

    #[tokio::test]
    async fn streams_full_and_partial_file_ranges() {
        let dir = TestTempDir::new("streaming");
        let path = dir.path().join("sample.bin");
        let content: Vec<u8> = (0..1000u32).map(|i| (i % 256) as u8).collect();
        std::fs::write(&path, &content).expect("write sample");

        let (full_len, full_stream) = open_range_stream(&path, None).await.expect("open full");
        assert_eq!(full_len, 1000);
        let full_chunks: Vec<Bytes> = full_stream.try_collect().await.expect("collect full");
        let full_data: Vec<u8> = full_chunks.into_iter().flat_map(|b| b.to_vec()).collect();
        assert_eq!(full_data, content);

        let range = parse_range_header("bytes=100-249", 1000)
            .unwrap()
            .unwrap();
        let (part_len, part_stream) = open_range_stream(&path, Some(range))
            .await
            .expect("open range");
        assert_eq!(part_len, 150);
        let part_chunks: Vec<Bytes> = part_stream.try_collect().await.expect("collect range");
        let part_data: Vec<u8> = part_chunks.into_iter().flat_map(|b| b.to_vec()).collect();
        assert_eq!(part_data, &content[100..250]);
    }
}
