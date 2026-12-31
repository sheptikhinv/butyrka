pub mod artwork;
pub mod error;
pub mod hash;
pub mod streaming;
pub mod tags;
pub mod transcode;

pub use artwork::{StoredArtwork, load_artwork_resized, store_artwork};
pub use error::MediaError;
pub use hash::{hash_bytes_blake3, hash_file_blake3};
pub use streaming::{ByteRange, ByteStream, open_range_stream, parse_range_header};
pub use tags::{
    EmbeddedArtwork, ScannedMetadata, TagWriteSpec, find_folder_cover, is_supported_audio_file,
    mime_type_for_extension, probe_and_read_tags, split_artist_names, write_tags,
};
pub use transcode::{
    TranscodeLimiter, TranscodeRequest, ffmpeg_available, mime_type_for_transcode_format,
    spawn_transcode_stream,
};

#[cfg(test)]
pub(crate) mod test_util {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    pub(crate) struct TestTempDir {
        path: PathBuf,
    }

    impl TestTempDir {
        pub(crate) fn new(prefix: &str) -> Self {
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path =
                std::env::temp_dir().join(format!("butyrka-media-{prefix}-{pid}-{nanos}-{id}"));
            std::fs::create_dir_all(&path).expect("create test temp dir");
            Self { path }
        }

        pub(crate) fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TestTempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    /// Generates a 16-bit PCM mono WAV file containing a 440Hz sine wave.
    pub(crate) fn write_sine_wav(path: &Path, duration_secs: f32, sample_rate: u32) {
        let num_samples = (duration_secs * sample_rate as f32) as u32;
        let data_size = num_samples * 2;
        let riff_size = 36 + data_size;

        let mut buf = Vec::with_capacity((44 + data_size) as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&riff_size.to_le_bytes());
        buf.extend_from_slice(b"WAVE");
        buf.extend_from_slice(b"fmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        buf.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        buf.extend_from_slice(&2u16.to_le_bytes());
        buf.extend_from_slice(&16u16.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_size.to_le_bytes());

        for i in 0..num_samples {
            let t = i as f32 / sample_rate as f32;
            let sample = (2.0 * std::f32::consts::PI * 440.0 * t).sin();
            let pcm = (sample * 16_000.0) as i16;
            buf.extend_from_slice(&pcm.to_le_bytes());
        }

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create wav parent dir");
        }
        std::fs::write(path, buf).expect("write sine wav");
    }
}
