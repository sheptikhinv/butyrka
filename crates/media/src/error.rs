use thiserror::Error;

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("failed to read tags: {0}")]
    TagRead(String),

    #[error("failed to write tags: {0}")]
    TagWrite(String),

    #[error("image processing error: {0}")]
    Image(String),

    #[error("ffmpeg unavailable: {0}")]
    FfmpegUnavailable(String),

    #[error("ffmpeg failed: {0}")]
    FfmpegFailed(String),

    #[error("invalid byte range")]
    InvalidRange,

    #[error("unsupported media format: {0}")]
    UnsupportedFormat(String),
}
