use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::task::{Context, Poll};

use bytes::Bytes;
use futures::Stream;
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::io::ReaderStream;

use crate::error::MediaError;
use crate::streaming::ByteStream;

const TRANSCODE_CHUNK_SIZE: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct TranscodeRequest {
    pub input_path: PathBuf,
    pub format: String,
    pub max_bitrate_kbps: Option<u32>,
    pub time_offset_secs: Option<u32>,
}

#[derive(Clone)]
pub struct TranscodeLimiter {
    semaphore: Arc<Semaphore>,
}

impl TranscodeLimiter {
    pub fn new(max_concurrent: usize) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(max_concurrent)),
        }
    }

    pub fn available_permits(&self) -> usize {
        self.semaphore.available_permits()
    }
}

/// Checks whether the `ffmpeg` executable is installed and runnable in `PATH`.
pub fn ffmpeg_available() -> bool {
    std::process::Command::new("ffmpeg")
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Maps a requested transcode target format to `(ffmpeg_muxer, ffmpeg_codec, mime_type)`.
pub fn mime_type_for_transcode_format(format: &str) -> (&'static str, &'static str, &'static str) {
    match format.trim().to_ascii_lowercase().as_str() {
        "mp3" => ("mp3", "libmp3lame", "audio/mpeg"),
        "opus" | "ogg" => ("ogg", "libopus", "audio/ogg"),
        "aac" | "m4a" => ("adts", "aac", "audio/aac"),
        "flac" => ("flac", "flac", "audio/flac"),
        "wav" => ("wav", "pcm_s16le", "audio/wav"),
        _ => ("mp3", "libmp3lame", "audio/mpeg"),
    }
}

/// Spawns an FFmpeg transcode process bounded by `limiter` and streams its stdout.
///
/// Dropping the returned stream kills the FFmpeg child process immediately and releases the
/// concurrency permit back to `limiter`.
pub async fn spawn_transcode_stream(
    limiter: &TranscodeLimiter,
    req: TranscodeRequest,
) -> Result<(String, ByteStream), MediaError> {
    let permit = Arc::clone(&limiter.semaphore)
        .acquire_owned()
        .await
        .map_err(|_| MediaError::FfmpegFailed("transcode limiter closed".into()))?;

    let (muxer, codec, mime_type) = mime_type_for_transcode_format(&req.format);

    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);

    if let Some(offset) = req.time_offset_secs.filter(|&s| s > 0) {
        cmd.args(["-ss", &offset.to_string()]);
    }

    cmd.arg("-i").arg(&req.input_path);
    cmd.args(["-vn", "-map", "0:a:0", "-c:a", codec]);

    if let Some(kbps) = req.max_bitrate_kbps.filter(|&b| b > 0)
        && codec != "flac"
        && codec != "pcm_s16le"
    {
        cmd.args(["-b:a", &format!("{kbps}k")]);
    }

    cmd.args(["-f", muxer, "pipe:1"]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    let mut child = cmd.spawn().map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            MediaError::FfmpegUnavailable("ffmpeg executable not found in PATH".into())
        } else {
            MediaError::FfmpegFailed(err.to_string())
        }
    })?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| MediaError::FfmpegFailed("failed to capture ffmpeg stdout".into()))?;

    let stream = TranscodeStream {
        inner: ReaderStream::with_capacity(stdout, TRANSCODE_CHUNK_SIZE),
        child,
        _permit: permit,
    };

    Ok((mime_type.to_string(), Box::pin(stream)))
}

struct TranscodeStream {
    inner: ReaderStream<ChildStdout>,
    child: Child,
    _permit: OwnedSemaphorePermit,
}

impl Stream for TranscodeStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.inner).poll_next(cx)
    }
}

impl Drop for TranscodeStream {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

#[cfg(test)]
mod tests {
    use futures::TryStreamExt;

    use super::*;
    use crate::test_util::{TestTempDir, write_sine_wav};

    #[test]
    fn maps_transcode_formats() {
        assert_eq!(mime_type_for_transcode_format("mp3"), ("mp3", "libmp3lame", "audio/mpeg"));
        assert_eq!(mime_type_for_transcode_format("opus"), ("ogg", "libopus", "audio/ogg"));
        assert_eq!(mime_type_for_transcode_format("OGG"), ("ogg", "libopus", "audio/ogg"));
        assert_eq!(mime_type_for_transcode_format("aac"), ("adts", "aac", "audio/aac"));
        assert_eq!(mime_type_for_transcode_format("m4a"), ("adts", "aac", "audio/aac"));
        assert_eq!(mime_type_for_transcode_format("flac"), ("flac", "flac", "audio/flac"));
        assert_eq!(mime_type_for_transcode_format("wav"), ("wav", "pcm_s16le", "audio/wav"));
        assert_eq!(mime_type_for_transcode_format("unknown"), ("mp3", "libmp3lame", "audio/mpeg"));
    }

    #[tokio::test]
    async fn transcodes_sine_wave_and_releases_permit_on_drop() {
        if !ffmpeg_available() {
            return;
        }

        let dir = TestTempDir::new("transcode");
        let wav_path = dir.path().join("sine.wav");
        write_sine_wav(&wav_path, 1.0, 44_100);

        let limiter = TranscodeLimiter::new(2);
        assert_eq!(limiter.available_permits(), 2);

        let (mime, stream) = spawn_transcode_stream(
            &limiter,
            TranscodeRequest {
                input_path: wav_path,
                format: "mp3".into(),
                max_bitrate_kbps: Some(128),
                time_offset_secs: None,
            },
        )
        .await
        .expect("spawn ffmpeg transcode");

        assert_eq!(mime, "audio/mpeg");
        assert_eq!(limiter.available_permits(), 1);

        let chunks: Vec<Bytes> = stream.try_collect().await.expect("read transcoded stream");
        let total_bytes: usize = chunks.iter().map(Bytes::len).sum();
        assert!(total_bytes > 0, "expected non-empty mp3 output");
        assert_eq!(limiter.available_permits(), 2);

        // Verify dropping a stream early immediately frees its concurrency permit.
        let (_, early_stream) = spawn_transcode_stream(
            &limiter,
            TranscodeRequest {
                input_path: dir.path().join("sine.wav"),
                format: "opus".into(),
                max_bitrate_kbps: Some(96),
                time_offset_secs: None,
            },
        )
        .await
        .expect("spawn second ffmpeg transcode");
        assert_eq!(limiter.available_permits(), 1);
        drop(early_stream);
        assert_eq!(limiter.available_permits(), 2);
    }
}
