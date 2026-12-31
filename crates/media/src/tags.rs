use std::path::Path;

use lofty::config::WriteOptions;
use lofty::file::FileType;
use lofty::picture::PictureType;
use lofty::prelude::*;
use lofty::probe::Probe;
use lofty::tag::{ItemKey, ItemValue, Tag, TagItem, TagType};
use serde::{Deserialize, Serialize};

use crate::error::MediaError;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EmbeddedArtwork {
    pub data: Vec<u8>,
    pub mime_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScannedMetadata {
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub artists: Vec<String>,
    pub album_artists: Vec<String>,
    pub album: String,
    pub track_number: Option<i64>,
    pub disc_number: Option<i64>,
    pub year: Option<i64>,
    pub genre: Option<String>,
    pub duration_ms: i64,
    pub bitrate_kbps: Option<i64>,
    pub sample_rate: Option<i64>,
    pub channels: Option<i64>,
    pub codec: String,
    pub container: String,
    pub mime_type: String,
    pub musicbrainz_recording_id: Option<String>,
    pub musicbrainz_album_id: Option<String>,
    pub musicbrainz_artist_id: Option<String>,
    pub embedded_artwork: Option<EmbeddedArtwork>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TagWriteSpec {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    #[serde(default)]
    pub artists: Option<Vec<String>>,
    #[serde(default)]
    pub album_artists: Option<Vec<String>>,
    pub album: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<u32>,
    pub genre: Option<String>,
}

/// Returns `true` if `path` has a supported audio file extension (case-insensitive).
pub fn is_supported_audio_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };

    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp3" | "flac" | "ogg" | "opus" | "m4a" | "aac" | "wav" | "aiff" | "wv" | "mpc" | "ape" | "wma"
    )
}

/// Returns the MIME type corresponding to a file extension (with or without a leading `.`).
pub fn mime_type_for_extension(ext: &str) -> &'static str {
    match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "ogg" => "audio/ogg",
        "opus" => "audio/opus",
        "m4a" | "mp4" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "aiff" | "aif" => "audio/aiff",
        "wv" => "audio/x-wavpack",
        "mpc" => "audio/x-musepack",
        "ape" => "audio/x-ape",
        "wma" => "audio/x-ms-wma",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "application/octet-stream",
    }
}

/// Probes an audio file and reads its tags, audio properties, MusicBrainz IDs, and embedded artwork.
///
/// Missing title, album, or artist tags gracefully fall back to the filename stem (with leading
/// track numbers stripped), parent directory name, and grandparent directory name respectively.
pub fn probe_and_read_tags(path: &Path) -> Result<ScannedMetadata, MediaError> {
    let tagged_file = Probe::open(path)
        .map_err(|e| MediaError::TagRead(e.to_string()))?
        .guess_file_type()
        .map_err(|e| MediaError::TagRead(e.to_string()))?
        .read()
        .map_err(|e| MediaError::TagRead(e.to_string()))?;

    let tag = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag());
    let properties = tagged_file.properties();

    let (codec, container, mime_type) = format_info_for_file(tagged_file.file_type(), path);

    let title = tag
        .and_then(|t| t.title())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_title_from_path(path));

    let raw_artists: Vec<&str> = tag
        .map(|t| t.get_strings(&ItemKey::TrackArtist).collect())
        .unwrap_or_default();
    let mut artists = collect_artists(raw_artists);

    if artists.is_empty()
        && let Some(primary_artist) = tag.and_then(|t| t.artist())
    {
        artists = collect_artists([primary_artist.as_ref()]);
    }

    let artist_display_override = if artists.len() <= 1
        && let Some(plural) = tag.map(|t| collect_plural_artist_tag(t, "ARTISTS"))
        && plural.len() > 1
    {
        let existing_display = artists.first().cloned();
        artists = plural;
        existing_display
    } else {
        None
    };

    let artist = if !artists.is_empty() {
        artist_display_override.unwrap_or_else(|| artists.join(", "))
    } else {
        let fallback = fallback_artist_from_path(path);
        artists.push(fallback.clone());
        fallback
    };

    let raw_album_artists: Vec<&str> = tag
        .map(|t| t.get_strings(&ItemKey::AlbumArtist).collect())
        .unwrap_or_default();
    let mut album_artists = collect_artists(raw_album_artists);
    let album_artist_display_override = if album_artists.len() <= 1
        && let Some(plural) = tag.map(|t| collect_plural_artist_tag(t, "ALBUMARTISTS"))
        && plural.len() > 1
    {
        let existing_display = album_artists.first().cloned();
        album_artists = plural;
        existing_display
    } else {
        None
    };
    let album_artist = if !album_artists.is_empty() {
        album_artist_display_override.unwrap_or_else(|| album_artists.join(", "))
    } else {
        album_artists = artists.clone();
        artist.clone()
    };

    let album = tag
        .and_then(|t| t.album())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_album_from_path(path));

    let track_number = tag.and_then(|t| t.track()).map(i64::from);
    let disc_number = tag.and_then(|t| t.disk()).map(i64::from);
    let year = tag.and_then(extract_year);
    let genre = tag
        .and_then(|t| t.genre())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let musicbrainz_recording_id =
        tag.and_then(|t| non_empty_item(t, &ItemKey::MusicBrainzRecordingId));
    let musicbrainz_album_id = tag.and_then(|t| non_empty_item(t, &ItemKey::MusicBrainzReleaseId));
    let musicbrainz_artist_id = tag.and_then(|t| non_empty_item(t, &ItemKey::MusicBrainzArtistId));

    let embedded_artwork = tag.and_then(extract_embedded_artwork);

    let duration_ms = properties.duration().as_millis().min(i64::MAX as u128) as i64;
    let bitrate_kbps = properties
        .audio_bitrate()
        .or_else(|| properties.overall_bitrate())
        .map(i64::from);
    let sample_rate = properties.sample_rate().map(i64::from);
    let channels = properties.channels().map(i64::from);

    Ok(ScannedMetadata {
        title,
        artist,
        album_artist,
        artists,
        album_artists,
        album,
        track_number,
        disc_number,
        year,
        genre,
        duration_ms,
        bitrate_kbps,
        sample_rate,
        channels,
        codec,
        container,
        mime_type,
        musicbrainz_recording_id,
        musicbrainz_album_id,
        musicbrainz_artist_id,
        embedded_artwork,
    })
}

/// Searches `dir` for a folder cover image (`cover`, `folder`, `front`, `album` with
/// `.jpg`, `.jpeg`, `.png`, or `.webp`, case-insensitive).
pub fn find_folder_cover(dir: &Path) -> Option<EmbeddedArtwork> {
    const STEM_PRIORITY: [&str; 4] = ["cover", "folder", "front", "album"];

    let entries = std::fs::read_dir(dir).ok()?;
    let mut best: Option<(usize, std::path::PathBuf, &'static str)> = None;

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };

        let stem_lower = stem.to_ascii_lowercase();
        let Some(rank) = STEM_PRIORITY.iter().position(|&p| p == stem_lower) else {
            continue;
        };

        let mime = match ext.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => "image/jpeg",
            "png" => "image/png",
            "webp" => "image/webp",
            _ => continue,
        };

        let replace = match &best {
            None => true,
            Some((best_rank, _, _)) => rank < *best_rank,
        };
        if replace {
            best = Some((rank, path, mime));
        }
    }

    let (_, cover_path, mime) = best?;
    let data = std::fs::read(&cover_path).ok()?;
    if data.is_empty() {
        return None;
    }

    Some(EmbeddedArtwork {
        data,
        mime_type: mime.to_string(),
    })
}

/// Updates metadata tags on an audio file according to `spec` and saves them in place.
pub fn write_tags(path: &Path, spec: &TagWriteSpec) -> Result<(), MediaError> {
    let mut tagged_file = Probe::open(path)
        .map_err(|e| MediaError::TagWrite(e.to_string()))?
        .guess_file_type()
        .map_err(|e| MediaError::TagWrite(e.to_string()))?
        .read()
        .map_err(|e| MediaError::TagWrite(e.to_string()))?;

    let primary_type = tagged_file.primary_tag_type();
    if tagged_file.primary_tag().is_none() && tagged_file.first_tag().is_none() {
        tagged_file.insert_tag(Tag::new(primary_type));
    }

    let tag = if tagged_file.primary_tag().is_some() {
        tagged_file.primary_tag_mut()
    } else {
        tagged_file.first_tag_mut()
    }
    .ok_or_else(|| MediaError::TagWrite("failed to access tag container".into()))?;

    apply_tag_write_spec(tag, spec);

    tag.save_to_path(path, WriteOptions::default())
        .map_err(|e| MediaError::TagWrite(e.to_string()))?;

    Ok(())
}

fn apply_tag_write_spec(tag: &mut Tag, spec: &TagWriteSpec) {
    if let Some(ref title) = spec.title {
        tag.set_title(title.clone());
    }
    write_artist_key(
        tag,
        ItemKey::TrackArtist,
        spec.artists.as_deref(),
        spec.artist.as_deref(),
    );
    write_artist_key(
        tag,
        ItemKey::AlbumArtist,
        spec.album_artists.as_deref(),
        spec.album_artist.as_deref(),
    );
    if let Some(ref album) = spec.album {
        tag.set_album(album.clone());
    }
    if let Some(track) = spec.track_number {
        tag.set_track(track);
    }
    if let Some(disc) = spec.disc_number {
        tag.set_disk(disc);
    }
    if let Some(year) = spec.year {
        tag.set_year(year);
    }
    if let Some(ref genre) = spec.genre {
        tag.set_genre(genre.clone());
    }
}

fn write_artist_key(
    tag: &mut Tag,
    key: ItemKey,
    explicit_list: Option<&[String]>,
    display: Option<&str>,
) {
    let list: Vec<String> = match explicit_list {
        Some(items) => collect_artists(items.iter().map(String::as_str)),
        None => match display {
            Some(raw) => split_artist_names(raw),
            None => return,
        },
    };
    if list.is_empty() {
        return;
    }

    tag.remove_key(&key);
    let supports_multi_frame = matches!(
        tag.tag_type(),
        TagType::VorbisComments | TagType::Ape | TagType::Mp4Ilst
    );
    if supports_multi_frame && list.len() > 1 {
        for artist in list {
            tag.push(TagItem::new(key.clone(), ItemValue::Text(artist)));
        }
    } else if list.len() > 1 {
        // Semicolon preserves multi-artist separation across ID3/RIFF without breaking commas in band names.
        tag.insert_text(key, list.join("; "));
    } else {
        tag.insert_text(key, list[0].clone());
    }
}

fn collect_plural_artist_tag(tag: &Tag, key_name: &str) -> Vec<String> {
    let raw: Vec<&str> = tag
        .items()
        .filter(|item| match item.key() {
            ItemKey::Unknown(k) => k.eq_ignore_ascii_case(key_name),
            _ => false,
        })
        .filter_map(|item| item.value().text())
        .collect();
    collect_artists(raw)
}

fn non_empty_item(tag: &Tag, key: &ItemKey) -> Option<String> {
    tag.get_string(key)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn extract_year(tag: &Tag) -> Option<i64> {
    if let Some(y) = tag.year() {
        return Some(i64::from(y));
    }

    for key in [ItemKey::RecordingDate, ItemKey::Year] {
        if let Some(raw) = tag.get_string(&key) {
            let trimmed = raw.trim();
            if trimmed.len() >= 4
                && let Ok(parsed) = trimmed[..4].parse::<i64>()
                && (1000..=9999).contains(&parsed)
            {
                return Some(parsed);
            }
        }
    }

    None
}

fn extract_embedded_artwork(tag: &Tag) -> Option<EmbeddedArtwork> {
    let pictures = tag.pictures();
    let picture = pictures
        .iter()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| pictures.first())?;

    let data = picture.data();
    if data.is_empty() {
        return None;
    }

    let mime_type = picture
        .mime_type()
        .map(|m| m.as_str().to_string())
        .unwrap_or_else(|| guess_image_mime(data).to_string());

    Some(EmbeddedArtwork {
        data: data.to_vec(),
        mime_type,
    })
}

fn guess_image_mime(data: &[u8]) -> &'static str {
    match image::guess_format(data) {
        Ok(image::ImageFormat::Png) => "image/png",
        Ok(image::ImageFormat::WebP) => "image/webp",
        Ok(image::ImageFormat::Gif) => "image/gif",
        _ => "image/jpeg",
    }
}

fn format_info_for_file(file_type: FileType, path: &Path) -> (String, String, String) {
    match file_type {
        FileType::Mpeg => ("mp3".into(), "mp3".into(), "audio/mpeg".into()),
        FileType::Flac => ("flac".into(), "flac".into(), "audio/flac".into()),
        FileType::Vorbis => ("vorbis".into(), "ogg".into(), "audio/ogg".into()),
        FileType::Opus => ("opus".into(), "ogg".into(), "audio/opus".into()),
        FileType::Mp4 => ("aac".into(), "mp4".into(), "audio/mp4".into()),
        FileType::Aac => ("aac".into(), "aac".into(), "audio/aac".into()),
        FileType::Wav => ("pcm".into(), "wav".into(), "audio/wav".into()),
        FileType::Aiff => ("pcm".into(), "aiff".into(), "audio/aiff".into()),
        FileType::WavPack => ("wavpack".into(), "wv".into(), "audio/x-wavpack".into()),
        FileType::Mpc => ("musepack".into(), "mpc".into(), "audio/x-musepack".into()),
        FileType::Ape => ("ape".into(), "ape".into(), "audio/x-ape".into()),
        FileType::Speex => ("speex".into(), "ogg".into(), "audio/ogg".into()),
        _ => {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_else(|| "unknown".into());
            let mime = mime_type_for_extension(&ext).to_string();
            (ext.clone(), ext, mime)
        }
    }
}

/// Splits a single artist tag value on explicit multi-value delimiters (`\0`, `;`, ` / `)
/// while preserving band names containing commas, ampersands, or unspaced slashes
/// (e.g. `AC/DC`, `Simon & Garfunkel`, `Earth, Wind & Fire`).
pub fn split_artist_names(raw: &str) -> Vec<String> {
    collect_artists([raw])
}

/// Splits multi-value artist frames cleanly while preserving band names containing
/// commas, ampersands, or unspaced slashes (e.g. `AC/DC`, `Simon & Garfunkel`, `Earth, Wind & Fire`).
fn collect_artists<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out = Vec::new();
    for raw in values {
        for nul_part in raw.split('\0') {
            for semi_part in nul_part.split(';') {
                for part in semi_part.split(" / ") {
                    let trimmed = part.trim();
                    if !trimmed.is_empty() && !out.iter().any(|existing: &String| existing == trimmed) {
                        out.push(trimmed.to_string());
                    }
                }
            }
        }
    }
    out
}

fn fallback_title_from_path(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Unknown Track");

    clean_filename_title(stem)
}

fn fallback_album_from_path(path: &Path) -> String {
    path.parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Unknown Album")
        .to_string()
}

fn fallback_artist_from_path(path: &Path) -> String {
    path.parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Unknown Artist")
        .to_string()
}

/// Removes common leading track number prefixes such as `01 - Song`, `01. Song`,
/// `1-02 - Song`, or `01_Song`, preserving numeric titles like `1984`.
fn clean_filename_title(stem: &str) -> String {
    let trimmed = stem.trim();
    let bytes = trimmed.as_bytes();
    let mut idx = 0;

    // Leading track (or disc) digits.
    while idx < bytes.len() && bytes[idx].is_ascii_digit() {
        idx += 1;
    }

    if idx == 0 || idx == bytes.len() {
        return trimmed.to_string();
    }

    // Optional disc-track separator like `1-02` or `1.02`.
    if (bytes[idx] == b'-' || bytes[idx] == b'.')
        && idx + 1 < bytes.len()
        && bytes[idx + 1].is_ascii_digit()
    {
        let mut next = idx + 1;
        while next < bytes.len() && bytes[next].is_ascii_digit() {
            next += 1;
        }
        idx = next;
    }

    // Require at least one separator character between the number and the song title.
    let rest = &trimmed[idx..];
    let stripped = rest.trim_start_matches([' ', '\t', '-', '.', '_']);
    if stripped.len() == rest.len() || stripped.is_empty() {
        return trimmed.to_string();
    }

    stripped.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{TestTempDir, write_sine_wav};

    #[test]
    fn recognizes_supported_audio_extensions_case_insensitively() {
        for name in [
            "track.mp3",
            "track.FLAC",
            "track.ogg",
            "track.Opus",
            "track.m4a",
            "track.AAC",
            "track.wav",
            "track.aiff",
            "track.wv",
            "track.mpc",
            "track.ape",
            "track.WMA",
        ] {
            assert!(is_supported_audio_file(Path::new(name)), "expected {name} supported");
        }

        for name in ["cover.jpg", "notes.txt", "playlist.m3u", "no_extension"] {
            assert!(!is_supported_audio_file(Path::new(name)), "expected {name} unsupported");
        }
    }

    #[test]
    fn maps_extensions_to_mime_types() {
        assert_eq!(mime_type_for_extension("mp3"), "audio/mpeg");
        assert_eq!(mime_type_for_extension(".FLAC"), "audio/flac");
        assert_eq!(mime_type_for_extension("opus"), "audio/opus");
        assert_eq!(mime_type_for_extension("m4a"), "audio/mp4");
        assert_eq!(mime_type_for_extension("unknown"), "application/octet-stream");
    }

    #[test]
    fn cleans_filename_track_prefixes() {
        assert_eq!(clean_filename_title("01 - Bohemian Rhapsody"), "Bohemian Rhapsody");
        assert_eq!(clean_filename_title("02. Don't Stop Me Now"), "Don't Stop Me Now");
        assert_eq!(clean_filename_title("1-03 - Track Name"), "Track Name");
        assert_eq!(clean_filename_title("04_Underscore_Title"), "Underscore_Title");
        assert_eq!(clean_filename_title("1984"), "1984");
        assert_eq!(clean_filename_title("21st Century Schizoid Man"), "21st Century Schizoid Man");
    }

    #[test]
    fn splits_multi_value_artists_without_breaking_band_names() {
        assert_eq!(
            collect_artists(["Daft Punk; Pharrell Williams / Nile Rodgers"]),
            vec!["Daft Punk", "Pharrell Williams", "Nile Rodgers"]
        );
        assert_eq!(
            collect_artists(["AC/DC", "Simon & Garfunkel", "Earth, Wind & Fire"]),
            vec!["AC/DC", "Simon & Garfunkel", "Earth, Wind & Fire"]
        );
        assert_eq!(
            collect_artists(["Artist A\0Artist B", "Artist A"]),
            vec!["Artist A", "Artist B"]
        );
    }

    #[test]
    fn finds_folder_cover_with_priority_and_case_insensitivity() {
        let dir = TestTempDir::new("folder-cover");
        std::fs::write(dir.path().join("Album.PNG"), b"album-bytes").expect("write album");
        std::fs::write(dir.path().join("COVER.JPG"), b"cover-bytes").expect("write cover");

        let cover = find_folder_cover(dir.path()).expect("should find cover");
        assert_eq!(cover.data, b"cover-bytes");
        assert_eq!(cover.mime_type, "image/jpeg");
    }

    #[test]
    fn probes_fallback_metadata_and_round_trips_written_tags() {
        let dir = TestTempDir::new("tags-wav");
        let wav_path = dir
            .path()
            .join("Boards of Canada")
            .join("Music Has the Right to Children")
            .join("01 - Wildlife Analysis.wav");
        write_sine_wav(&wav_path, 1.0, 44_100);

        let initial = probe_and_read_tags(&wav_path).expect("probe untagged wav");
        assert_eq!(initial.title, "Wildlife Analysis");
        assert_eq!(initial.album, "Music Has the Right to Children");
        assert_eq!(initial.artist, "Boards of Canada");
        assert_eq!(initial.album_artist, "Boards of Canada");
        assert_eq!(initial.codec, "pcm");
        assert_eq!(initial.container, "wav");
        assert_eq!(initial.mime_type, "audio/wav");
        assert_eq!(initial.sample_rate, Some(44_100));
        assert_eq!(initial.channels, Some(1));
        assert!((initial.duration_ms - 1000).abs() <= 50);

        write_tags(
            &wav_path,
            &TagWriteSpec {
                title: Some("Roygbiv".into()),
                artist: Some("Boards of Canada".into()),
                album_artist: Some("Boards of Canada".into()),
                artists: None,
                album_artists: None,
                album: Some("MHTRTC".into()),
                track_number: Some(7),
                disc_number: Some(1),
                year: Some(1998),
                genre: Some("Electronic".into()),
            },
        )
        .expect("write wav tags");

        let updated = probe_and_read_tags(&wav_path).expect("re-read tagged wav");
        assert_eq!(updated.title, "Roygbiv");
        assert_eq!(updated.artist, "Boards of Canada");
        assert_eq!(updated.album_artist, "Boards of Canada");
        assert_eq!(updated.album, "MHTRTC");
        assert_eq!(updated.track_number, Some(7));
        assert_eq!(updated.disc_number, Some(1));
        assert_eq!(updated.year, Some(1998));
        assert_eq!(updated.genre.as_deref(), Some("Electronic"));
    }

    #[test]
    fn preserves_multi_artist_frames_on_vorbis_and_semicolon_on_single_frame_tags() {
        let spec = TagWriteSpec {
            title: Some("CULTURE".into()),
            artist: Some("Aarne, Markul, Toxi$".into()),
            album_artist: Some("Aarne, Toxi$".into()),
            artists: Some(vec!["Aarne".into(), "Markul".into(), "Toxi$".into()]),
            album_artists: Some(vec!["Aarne".into(), "Toxi$".into()]),
            album: Some("SLAANG".into()),
            track_number: Some(2),
            disc_number: Some(1),
            year: Some(2025),
            genre: Some("Hip-Hop/Rap".into()),
        };

        let mut vorbis = Tag::new(TagType::VorbisComments);
        apply_tag_write_spec(&mut vorbis, &spec);
        let written_artists: Vec<&str> = vorbis.get_strings(&ItemKey::TrackArtist).collect();
        let written_album_artists: Vec<&str> = vorbis.get_strings(&ItemKey::AlbumArtist).collect();
        assert_eq!(written_artists, vec!["Aarne", "Markul", "Toxi$"]);
        assert_eq!(written_album_artists, vec!["Aarne", "Toxi$"]);

        let mut id3 = Tag::new(TagType::Id3v2);
        apply_tag_write_spec(&mut id3, &spec);
        let id3_artists: Vec<&str> = id3.get_strings(&ItemKey::TrackArtist).collect();
        assert_eq!(collect_artists(id3_artists), vec!["Aarne", "Markul", "Toxi$"]);
    }
}
