use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use chrono::Utc;
use sqlx::SqlitePool;
use tracing::{info, warn};
use uuid::Uuid;
use walkdir::WalkDir;

use butyrka_db::models::{AudioSourceRow, LibraryRow, ScanJobRow};
use butyrka_db::search::upsert_track_fts;
use butyrka_media::{
    find_folder_cover, hash_file_blake3, is_supported_audio_file, probe_and_read_tags,
    split_artist_names, store_artwork, ScannedMetadata,
};

use crate::error::CoreError;
use crate::state::CoreContext;

#[derive(Debug, Clone)]
struct DiscoveredFile {
    full_path: PathBuf,
    relative_path: String,
    file_size: i64,
    mtime_secs: i64,
}

fn sort_key(name: &str) -> String {
    let trimmed = name.trim();
    let lower = trimmed.to_lowercase();
    for prefix in ["the ", "a ", "an "] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            return rest.trim().to_string();
        }
    }
    lower
}

/// Scan a single local library incrementally.
/// Preserves stable track IDs across rescans and file moves, respects overrides,
/// and protects user data if the library root is temporarily unmounted.
pub async fn scan_library(ctx: &CoreContext, library_id: &str) -> Result<ScanJobRow, CoreError> {
    let _permit = ctx
        .scan_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|e| CoreError::Internal(format!("scan semaphore error: {e}")))?;

    let pool = ctx.db.pool();
    let library = sqlx::query_as::<_, LibraryRow>("SELECT * FROM libraries WHERE id = ?")
        .bind(library_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::NotFound(format!("library '{library_id}' not found")))?;

    if library.kind == "remote" {
        return Err(CoreError::InvalidInput(
            "cannot run local filesystem scan on a remote library".into(),
        ));
    }

    let root_str = library
        .root_path
        .as_deref()
        .ok_or_else(|| CoreError::InvalidInput("library has no root_path configured".into()))?;
    let root_path = PathBuf::from(root_str);

    let job_id = Uuid::new_v4().to_string();
    let started_at = Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO scan_jobs (id, library_id, status, started_at) VALUES (?, ?, 'running', ?)",
    )
    .bind(&job_id)
    .bind(library_id)
    .bind(&started_at)
    .execute(pool)
    .await?;

    // Check that the mount/root is readable before touching any availability flags.
    let mount_ok = tokio::task::spawn_blocking({
        let root_path = root_path.clone();
        move || root_path.is_dir() && std::fs::read_dir(&root_path).is_ok()
    })
    .await
    .unwrap_or(false);

    if !mount_ok {
        let msg = format!("library root '{}' is unavailable or unreadable", root_path.display());
        warn!(library_id = %library_id, "{msg}");
        let finished_at = Utc::now().to_rfc3339();
        sqlx::query("UPDATE libraries SET is_available = 0, updated_at = ? WHERE id = ?")
            .bind(&finished_at)
            .bind(library_id)
            .execute(pool)
            .await?;
        sqlx::query(
            "UPDATE scan_jobs SET status = 'failed', error = ?, finished_at = ? WHERE id = ?",
        )
        .bind(&msg)
        .bind(&finished_at)
        .bind(&job_id)
        .execute(pool)
        .await?;
        return get_scan_job(pool, &job_id).await;
    }

    let now_ok = Utc::now().to_rfc3339();
    sqlx::query("UPDATE libraries SET is_available = 1, updated_at = ? WHERE id = ?")
        .bind(&now_ok)
        .bind(library_id)
        .execute(pool)
        .await?;

    // 1. Discover files on disk in blocking task
    let discovered: Vec<DiscoveredFile> = tokio::task::spawn_blocking({
        let root_path = root_path.clone();
        move || discover_audio_files(&root_path)
    })
    .await
    .map_err(|e| CoreError::Internal(format!("walkdir join error: {e}")))?;

    let files_discovered = discovered.len() as i64;
    sqlx::query("UPDATE scan_jobs SET files_discovered = ? WHERE id = ?")
        .bind(files_discovered)
        .bind(&job_id)
        .execute(pool)
        .await?;

    // 2. Load existing local audio sources for this library
    let existing_sources: Vec<AudioSourceRow> = sqlx::query_as::<_, AudioSourceRow>(
        "SELECT * FROM audio_sources WHERE library_id = ? AND source_kind = 'local'",
    )
    .bind(library_id)
    .fetch_all(pool)
    .await?;

    let mut by_path: HashMap<String, AudioSourceRow> = HashMap::new();
    let mut by_hash: HashMap<String, Vec<AudioSourceRow>> = HashMap::new();
    for src in existing_sources {
        if let Some(rel) = src.relative_path.clone() {
            by_path.insert(rel, src.clone());
        }
        if let Some(h) = src.content_hash.clone() {
            by_hash.entry(h).or_default().push(src);
        }
    }

    let mut seen_source_ids: HashSet<String> = HashSet::new();
    let mut files_scanned: i64 = 0;
    let mut tracks_added: i64 = 0;
    let mut tracks_updated: i64 = 0;
    let mut folder_cover_cache: HashMap<PathBuf, Option<String>> = HashMap::new();

    for file in &discovered {
        // Fast path: unchanged file at the same relative path
        if let Some(existing) = by_path.get(&file.relative_path)
            && existing.file_size == file.file_size
            && existing.mtime_secs == file.mtime_secs
            && existing.is_available
        {
            seen_source_ids.insert(existing.id.clone());
            files_scanned += 1;
            continue;
        }

        // Changed or new file: probe tags and hash in blocking thread
        let full_path = file.full_path.clone();
        let artwork_dir = ctx.artwork_dir.clone();
        let probed = tokio::task::spawn_blocking(move || {
            let meta = probe_and_read_tags(&full_path)?;
            let hash = hash_file_blake3(&full_path)?;
            let stored_art = if let Some(ref emb) = meta.embedded_artwork {
                store_artwork(&artwork_dir, &emb.data, Some(&emb.mime_type)).ok()
            } else {
                None
            };
            Ok::<_, butyrka_media::MediaError>((meta, hash, stored_art))
        })
        .await
        .map_err(|e| CoreError::Internal(format!("probe join error: {e}")))?;

        let (meta, content_hash, embedded_art) = match probed {
            Ok(v) => v,
            Err(err) => {
                warn!(path = %file.relative_path, error = %err, "skipping unreadable audio file");
                continue;
            }
        };

        // Resolve artwork: embedded first, then cached folder cover
        let cover_art_id = if let Some(stored) = embedded_art {
            Some(upsert_artwork_row(pool, &stored, None, None).await?)
        } else if let Some(parent) = file.full_path.parent() {
            if let Some(cached) = folder_cover_cache.get(parent) {
                cached.clone()
            } else {
                let parent_buf = parent.to_path_buf();
                let artwork_dir = ctx.artwork_dir.clone();
                let found = tokio::task::spawn_blocking(move || {
                    find_folder_cover(&parent_buf).and_then(|emb| {
                        store_artwork(&artwork_dir, &emb.data, Some(&emb.mime_type)).ok()
                    })
                })
                .await
                .ok()
                .flatten();
                let art_id = match found {
                    Some(s) => Some(upsert_artwork_row(pool, &s, None, None).await?),
                    None => None,
                };
                folder_cover_cache.insert(parent.to_path_buf(), art_id.clone());
                art_id
            }
        } else {
            None
        };

        // Check if this matches an existing source at the same path OR moved file with identical BLAKE3 hash
        let existing_same_path = by_path.get(&file.relative_path).cloned();
        let moved_match = if existing_same_path.is_none() {
            by_hash.get(&content_hash).and_then(|candidates| {
                candidates
                    .iter()
                    .find(|c| {
                        !seen_source_ids.contains(&c.id)
                            && c.relative_path
                                .as_deref()
                                .map(|old| !root_path.join(old).exists())
                                .unwrap_or(true)
                    })
                    .cloned()
            })
        } else {
            None
        };

        if let Some(existing) = existing_same_path.or(moved_match) {
            seen_source_ids.insert(existing.id.clone());
            update_existing_track_and_source(
                pool,
                &library,
                &existing,
                file,
                &meta,
                &content_hash,
                cover_art_id.as_deref(),
            )
            .await?;
            tracks_updated += 1;
        } else {
            let source_id = insert_new_track_and_source(
                pool,
                &library,
                file,
                &meta,
                &content_hash,
                cover_art_id.as_deref(),
            )
            .await?;
            seen_source_ids.insert(source_id);
            tracks_added += 1;
        }

        files_scanned += 1;
        if files_scanned % 50 == 0 {
            sqlx::query(
                "UPDATE scan_jobs SET files_scanned = ?, tracks_added = ?, tracks_updated = ? WHERE id = ?",
            )
            .bind(files_scanned)
            .bind(tracks_added)
            .bind(tracks_updated)
            .bind(&job_id)
            .execute(pool)
            .await?;
        }
    }

    // 3. Mark unseen sources as unavailable (soft-missing; preserves playlists, favorites, history!)
    let mut tracks_missing: i64 = 0;
    let now = Utc::now().to_rfc3339();
    for src in by_path.values() {
        if !seen_source_ids.contains(&src.id) && src.is_available {
            sqlx::query("UPDATE audio_sources SET is_available = 0, updated_at = ? WHERE id = ?")
                .bind(&now)
                .bind(&src.id)
                .execute(pool)
                .await?;
            // Mark track unavailable only if it has no other available audio sources
            let avail_count: (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM audio_sources WHERE track_id = ? AND is_available = 1",
            )
            .bind(&src.track_id)
            .fetch_one(pool)
            .await?;
            if avail_count.0 == 0 {
                sqlx::query("UPDATE tracks SET is_available = 0, updated_at = ? WHERE id = ?")
                    .bind(&now)
                    .bind(&src.track_id)
                    .execute(pool)
                    .await?;
                let _ = sqlx::query(
                    "INSERT INTO library_changelog (library_id, op, entity_kind, entity_id, payload_json, created_at)
                     VALUES (?, 'delete', 'track', ?, NULL, ?)",
                )
                .bind(library_id)
                .bind(&src.track_id)
                .bind(&now)
                .execute(pool)
                .await;
                tracks_missing += 1;
            }
        }
    }

    // Update album availability based on available tracks
    sqlx::query(
        "UPDATE albums SET is_available = CASE
           WHEN EXISTS (SELECT 1 FROM tracks t WHERE t.album_id = albums.id AND t.is_available = 1) THEN 1
           ELSE 0
         END
         WHERE library_id = ?",
    )
    .bind(library_id)
    .execute(pool)
    .await?;

    // Prune local artist rows no longer referenced by any album, track, credit, or favorite
    sqlx::query(
        "DELETE FROM artists
         WHERE origin_instance_id = ?
           AND NOT EXISTS (SELECT 1 FROM albums al WHERE al.album_artist_id = artists.id)
           AND NOT EXISTS (SELECT 1 FROM album_artists aa WHERE aa.artist_id = artists.id)
           AND NOT EXISTS (SELECT 1 FROM tracks t WHERE t.artist_id = artists.id)
           AND NOT EXISTS (SELECT 1 FROM track_artists ta WHERE ta.artist_id = artists.id)
           AND NOT EXISTS (SELECT 1 FROM favorites f WHERE f.item_type = 'artist' AND f.item_id = artists.id)",
    )
    .bind(&library.owner_instance_id)
    .execute(pool)
    .await?;

    sqlx::query("UPDATE libraries SET last_scanned_at = ?, updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(&now)
        .bind(library_id)
        .execute(pool)
        .await?;

    sqlx::query(
        "UPDATE scan_jobs
         SET status = 'completed', files_scanned = ?, tracks_added = ?, tracks_updated = ?, tracks_missing = ?, finished_at = ?
         WHERE id = ?",
    )
    .bind(files_scanned)
    .bind(tracks_added)
    .bind(tracks_updated)
    .bind(tracks_missing)
    .bind(&now)
    .bind(&job_id)
    .execute(pool)
    .await?;

    info!(
        library_id = %library_id,
        discovered = files_discovered,
        added = tracks_added,
        updated = tracks_updated,
        missing = tracks_missing,
        "library scan completed"
    );

    get_scan_job(pool, &job_id).await
}

fn discover_audio_files(root: &Path) -> Vec<DiscoveredFile> {
    let mut results = Vec::new();
    for entry in WalkDir::new(root)
        .follow_links(true)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if !is_supported_audio_file(path) {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let mtime_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        results.push(DiscoveredFile {
            full_path: path.to_path_buf(),
            relative_path: rel.to_string_lossy().replace('\\', "/"),
            file_size: meta.len() as i64,
            mtime_secs,
        });
    }
    results.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    results
}

pub async fn upsert_artwork_row(
    pool: &SqlitePool,
    stored: &butyrka_media::StoredArtwork,
    origin_instance_id: Option<&str>,
    remote_artwork_id: Option<&str>,
) -> Result<String, CoreError> {
    if let Some((existing_id,)) =
        sqlx::query_as::<_, (String,)>("SELECT id FROM artworks WHERE content_hash = ?")
            .bind(&stored.content_hash)
            .fetch_optional(pool)
            .await?
    {
        return Ok(existing_id);
    }

    let id = format!("art-{}", &stored.content_hash[..16]);
    let now = Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO artworks (id, content_hash, mime_type, width, height, file_path, origin_instance_id, remote_artwork_id, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(content_hash) DO NOTHING",
    )
    .bind(&id)
    .bind(&stored.content_hash)
    .bind(&stored.mime_type)
    .bind(stored.width)
    .bind(stored.height)
    .bind(&stored.relative_path)
    .bind(origin_instance_id)
    .bind(remote_artwork_id)
    .bind(&now)
    .execute(pool)
    .await?;

    let (actual_id,) =
        sqlx::query_as::<_, (String,)>("SELECT id FROM artworks WHERE content_hash = ?")
            .bind(&stored.content_hash)
            .fetch_one(pool)
            .await?;
    Ok(actual_id)
}

pub async fn find_or_create_artist(
    pool: &SqlitePool,
    origin_instance_id: &str,
    name: &str,
    mbid: Option<&str>,
    cover_art_id: Option<&str>,
) -> Result<String, CoreError> {
    let clean = name.trim();
    let clean = if clean.is_empty() { "Unknown Artist" } else { clean };
    if let Some((id,)) = sqlx::query_as::<_, (String,)>(
        "SELECT id FROM artists WHERE origin_instance_id = ? AND name = ? COLLATE NOCASE LIMIT 1",
    )
    .bind(origin_instance_id)
    .bind(clean)
    .fetch_optional(pool)
    .await?
    {
        if let Some(art) = cover_art_id {
            sqlx::query("UPDATE artists SET cover_art_id = COALESCE(cover_art_id, ?) WHERE id = ?")
                .bind(art)
                .bind(&id)
                .execute(pool)
                .await?;
        }
        return Ok(id);
    }

    let id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO artists (id, name, sort_name, musicbrainz_id, cover_art_id, origin_instance_id, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(clean)
    .bind(sort_key(clean))
    .bind(mbid)
    .bind(cover_art_id)
    .bind(origin_instance_id)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(id)
}

pub async fn resolve_artist_credits(
    pool: &SqlitePool,
    origin_instance_id: &str,
    names: &[String],
    fallback_display: &str,
    primary_mbid: Option<&str>,
    cover_art_id: Option<&str>,
) -> Result<Vec<(String, String)>, CoreError> {
    let mut parsed: Vec<String> = Vec::new();
    for raw in names {
        for part in split_artist_names(raw) {
            if !parsed.iter().any(|existing| existing.eq_ignore_ascii_case(&part)) {
                parsed.push(part);
            }
        }
    }
    if parsed.is_empty() {
        for part in split_artist_names(fallback_display) {
            if !parsed.iter().any(|existing| existing.eq_ignore_ascii_case(&part)) {
                parsed.push(part);
            }
        }
    }
    if parsed.is_empty() {
        parsed.push("Unknown Artist".to_string());
    }

    let mut credits = Vec::with_capacity(parsed.len());
    for (idx, name) in parsed.into_iter().enumerate() {
        let mbid = if idx == 0 { primary_mbid } else { None };
        let id =
            find_or_create_artist(pool, origin_instance_id, &name, mbid, cover_art_id).await?;
        credits.push((id, name));
    }
    Ok(credits)
}

pub async fn sync_album_artists(
    pool: &SqlitePool,
    album_id: &str,
    credits: &[(String, String)],
) -> Result<(), CoreError> {
    sqlx::query("DELETE FROM album_artists WHERE album_id = ? AND role = 'album_artist'")
        .bind(album_id)
        .execute(pool)
        .await?;
    for (pos, (artist_id, _)) in credits.iter().enumerate() {
        sqlx::query(
            "INSERT OR IGNORE INTO album_artists (album_id, artist_id, role, position) VALUES (?, ?, 'album_artist', ?)",
        )
        .bind(album_id)
        .bind(artist_id)
        .bind(pos as i64)
        .execute(pool)
        .await?;
    }
    Ok(())
}

pub async fn sync_track_artists(
    pool: &SqlitePool,
    track_id: &str,
    credits: &[(String, String)],
) -> Result<(), CoreError> {
    sqlx::query("DELETE FROM track_artists WHERE track_id = ? AND role = 'artist'")
        .bind(track_id)
        .execute(pool)
        .await?;
    for (pos, (artist_id, _)) in credits.iter().enumerate() {
        sqlx::query(
            "INSERT OR IGNORE INTO track_artists (track_id, artist_id, role, position) VALUES (?, ?, 'artist', ?)",
        )
        .bind(track_id)
        .bind(artist_id)
        .bind(pos as i64)
        .execute(pool)
        .await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn find_or_create_album(
    pool: &SqlitePool,
    library: &LibraryRow,
    title: &str,
    album_artist_id: &str,
    album_artist_name: &str,
    year: Option<i64>,
    genre: Option<&str>,
    cover_art_id: Option<&str>,
    mbid: Option<&str>,
) -> Result<String, CoreError> {
    let clean = title.trim();
    let clean = if clean.is_empty() { "Unknown Album" } else { clean };

    if let Some((id,)) = sqlx::query_as::<_, (String,)>(
        "SELECT id FROM albums
         WHERE library_id = ? AND title = ? COLLATE NOCASE AND album_artist_name = ? COLLATE NOCASE
         LIMIT 1",
    )
    .bind(&library.id)
    .bind(clean)
    .bind(album_artist_name)
    .fetch_optional(pool)
    .await?
    {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "UPDATE albums
             SET album_artist_id = ?,
                 cover_art_id = COALESCE(cover_art_id, ?),
                 year = COALESCE(year, ?),
                 genre = COALESCE(genre, ?),
                 is_available = 1,
                 updated_at = ?
             WHERE id = ?",
        )
        .bind(album_artist_id)
        .bind(cover_art_id)
        .bind(year)
        .bind(genre)
        .bind(&now)
        .bind(&id)
        .execute(pool)
        .await?;
        return Ok(id);
    }

    let id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO albums
         (id, library_id, title, sort_title, album_artist_id, album_artist_name, year, genre, cover_art_id, musicbrainz_id, origin_instance_id, is_available, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    )
    .bind(&id)
    .bind(&library.id)
    .bind(clean)
    .bind(sort_key(clean))
    .bind(album_artist_id)
    .bind(album_artist_name)
    .bind(year)
    .bind(genre)
    .bind(cover_art_id)
    .bind(mbid)
    .bind(&library.owner_instance_id)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    sqlx::query(
        "INSERT OR IGNORE INTO album_artists (album_id, artist_id, role, position) VALUES (?, ?, 'album_artist', 0)",
    )
    .bind(&id)
    .bind(album_artist_id)
    .execute(pool)
    .await?;

    Ok(id)
}

async fn insert_new_track_and_source(
    pool: &SqlitePool,
    library: &LibraryRow,
    file: &DiscoveredFile,
    meta: &ScannedMetadata,
    content_hash: &str,
    cover_art_id: Option<&str>,
) -> Result<String, CoreError> {
    let album_artist_credits = resolve_artist_credits(
        pool,
        &library.owner_instance_id,
        &meta.album_artists,
        &meta.album_artist,
        meta.musicbrainz_artist_id.as_deref(),
        cover_art_id,
    )
    .await?;
    let album_artist_id = album_artist_credits[0].0.clone();

    let track_artist_credits = resolve_artist_credits(
        pool,
        &library.owner_instance_id,
        &meta.artists,
        &meta.artist,
        meta.musicbrainz_artist_id.as_deref(),
        cover_art_id,
    )
    .await?;
    let primary_artist_id = track_artist_credits[0].0.clone();

    let album_id = find_or_create_album(
        pool,
        library,
        &meta.album,
        &album_artist_id,
        &meta.album_artist,
        meta.year,
        meta.genre.as_deref(),
        cover_art_id,
        meta.musicbrainz_album_id.as_deref(),
    )
    .await?;
    sync_album_artists(pool, &album_id, &album_artist_credits).await?;

    let track_id = Uuid::new_v4().to_string();
    let source_id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();

    sqlx::query(
        "INSERT INTO tracks
         (id, library_id, album_id, artist_id, artist_name, album_title, title, track_number, disc_number, year, genre, duration_ms, cover_art_id, musicbrainz_recording_id, origin_instance_id, is_available, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    )
    .bind(&track_id)
    .bind(&library.id)
    .bind(&album_id)
    .bind(&primary_artist_id)
    .bind(&meta.artist)
    .bind(&meta.album)
    .bind(&meta.title)
    .bind(meta.track_number)
    .bind(meta.disc_number)
    .bind(meta.year)
    .bind(&meta.genre)
    .bind(meta.duration_ms)
    .bind(cover_art_id)
    .bind(&meta.musicbrainz_recording_id)
    .bind(&library.owner_instance_id)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    sync_track_artists(pool, &track_id, &track_artist_credits).await?;

    sqlx::query(
        "INSERT INTO audio_sources
         (id, track_id, library_id, source_kind, relative_path, file_size, mtime_secs, content_hash, codec, container, mime_type, bitrate_kbps, sample_rate, channels, duration_ms, source_version, is_primary, is_available, created_at, updated_at)
         VALUES (?, ?, ?, 'local', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, 1, ?, ?)",
    )
    .bind(&source_id)
    .bind(&track_id)
    .bind(&library.id)
    .bind(&file.relative_path)
    .bind(file.file_size)
    .bind(file.mtime_secs)
    .bind(content_hash)
    .bind(&meta.codec)
    .bind(&meta.container)
    .bind(&meta.mime_type)
    .bind(meta.bitrate_kbps)
    .bind(meta.sample_rate)
    .bind(meta.channels)
    .bind(meta.duration_ms)
    .bind(&content_hash[..16.min(content_hash.len())])
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    upsert_track_fts(
        pool,
        &track_id,
        &library.id,
        &meta.title,
        &meta.artist,
        &meta.album,
        meta.genre.as_deref(),
    )
    .await?;

    // Append federation changelog entries for incremental peer sync
    append_track_upsert_changelog(
        pool,
        &library.id,
        &track_artist_credits,
        &album_id,
        &meta.album,
        &album_artist_credits,
        meta.year,
        meta.genre.as_deref(),
        cover_art_id,
        &track_id,
        meta,
        file.file_size,
        &content_hash[..16.min(content_hash.len())],
        &now,
    )
    .await;

    Ok(source_id)
}

#[allow(clippy::too_many_arguments)]
async fn append_track_upsert_changelog(
    pool: &SqlitePool,
    library_id: &str,
    track_artist_credits: &[(String, String)],
    album_id: &str,
    album_title: &str,
    album_artist_credits: &[(String, String)],
    year: Option<i64>,
    genre: Option<&str>,
    cover_art_id: Option<&str>,
    track_id: &str,
    meta: &ScannedMetadata,
    file_size: i64,
    source_version: &str,
    now: &str,
) {
    let mut emitted_artists: HashSet<&str> = HashSet::new();
    for (aid, aname) in album_artist_credits.iter().chain(track_artist_credits.iter()) {
        if !emitted_artists.insert(aid.as_str()) {
            continue;
        }
        let artist_payload = serde_json::json!({
            "kind": "artist",
            "id": aid,
            "name": aname,
        })
        .to_string();
        let _ = sqlx::query(
            "INSERT INTO library_changelog (library_id, op, entity_kind, entity_id, payload_json, created_at)
             VALUES (?, 'upsert', 'artist', ?, ?, ?)",
        )
        .bind(library_id)
        .bind(aid)
        .bind(&artist_payload)
        .bind(now)
        .execute(pool)
        .await;
    }

    if let Some(cov_id) = cover_art_id {
        let art_payload = serde_json::json!({
            "kind": "artwork",
            "id": cov_id,
            "mime": "image/jpeg",
        })
        .to_string();
        let _ = sqlx::query(
            "INSERT INTO library_changelog (library_id, op, entity_kind, entity_id, payload_json, created_at)
             VALUES (?, 'upsert', 'artwork', ?, ?, ?)",
        )
        .bind(library_id)
        .bind(cov_id)
        .bind(&art_payload)
        .bind(now)
        .execute(pool)
        .await;
    }

    let release_credits: Vec<_> = album_artist_credits
        .iter()
        .map(|(aid, name)| serde_json::json!({ "artist_id": aid, "name": name, "role": "album_artist" }))
        .collect();
    let release_payload = serde_json::json!({
        "kind": "release",
        "id": album_id,
        "title": album_title,
        "credits": release_credits,
        "year": year,
        "genre": genre,
        "artwork_id": cover_art_id,
        "musicbrainz_release_id": meta.musicbrainz_album_id,
    })
    .to_string();
    let _ = sqlx::query(
        "INSERT INTO library_changelog (library_id, op, entity_kind, entity_id, payload_json, created_at)
         VALUES (?, 'upsert', 'release', ?, ?, ?)",
    )
    .bind(library_id)
    .bind(album_id)
    .bind(&release_payload)
    .bind(now)
    .execute(pool)
    .await;

    let track_credits: Vec<_> = track_artist_credits
        .iter()
        .map(|(aid, name)| serde_json::json!({ "artist_id": aid, "name": name, "role": "artist" }))
        .collect();
    let track_payload = serde_json::json!({
        "kind": "track",
        "id": track_id,
        "title": meta.title,
        "release_id": album_id,
        "disc": meta.disc_number,
        "number": meta.track_number,
        "credits": track_credits,
        "duration_ms": meta.duration_ms,
        "genre": genre,
        "artwork_id": cover_art_id,
        "musicbrainz_recording_id": meta.musicbrainz_recording_id,
        "available": true,
        "source": {
            "version": source_version,
            "codec": meta.codec,
            "mime": meta.mime_type,
            "bitrate_kbps": meta.bitrate_kbps,
            "size_bytes": file_size,
        }
    })
    .to_string();
    let _ = sqlx::query(
        "INSERT INTO library_changelog (library_id, op, entity_kind, entity_id, payload_json, created_at)
         VALUES (?, 'upsert', 'track', ?, ?, ?)",
    )
    .bind(library_id)
    .bind(track_id)
    .bind(&track_payload)
    .bind(now)
    .execute(pool)
    .await;
}

async fn update_existing_track_and_source(
    pool: &SqlitePool,
    library: &LibraryRow,
    existing: &AudioSourceRow,
    file: &DiscoveredFile,
    meta: &ScannedMetadata,
    content_hash: &str,
    cover_art_id: Option<&str>,
) -> Result<(), CoreError> {
    let album_artist_credits = resolve_artist_credits(
        pool,
        &library.owner_instance_id,
        &meta.album_artists,
        &meta.album_artist,
        meta.musicbrainz_artist_id.as_deref(),
        cover_art_id,
    )
    .await?;
    let album_artist_id = album_artist_credits[0].0.clone();

    let track_artist_credits = resolve_artist_credits(
        pool,
        &library.owner_instance_id,
        &meta.artists,
        &meta.artist,
        meta.musicbrainz_artist_id.as_deref(),
        cover_art_id,
    )
    .await?;
    let primary_artist_id = track_artist_credits[0].0.clone();

    let album_id = find_or_create_album(
        pool,
        library,
        &meta.album,
        &album_artist_id,
        &meta.album_artist,
        meta.year,
        meta.genre.as_deref(),
        cover_art_id,
        meta.musicbrainz_album_id.as_deref(),
    )
    .await?;
    sync_album_artists(pool, &album_id, &album_artist_credits).await?;

    let now = Utc::now().to_rfc3339();
    sqlx::query(
        "UPDATE tracks
         SET album_id = ?, artist_id = ?, artist_name = ?, album_title = ?, title = ?,
             track_number = ?, disc_number = ?, year = ?, genre = ?, duration_ms = ?,
             cover_art_id = COALESCE(?, cover_art_id),
             musicbrainz_recording_id = COALESCE(?, musicbrainz_recording_id),
             is_available = 1, updated_at = ?
         WHERE id = ?",
    )
    .bind(&album_id)
    .bind(&primary_artist_id)
    .bind(&meta.artist)
    .bind(&meta.album)
    .bind(&meta.title)
    .bind(meta.track_number)
    .bind(meta.disc_number)
    .bind(meta.year)
    .bind(&meta.genre)
    .bind(meta.duration_ms)
    .bind(cover_art_id)
    .bind(&meta.musicbrainz_recording_id)
    .bind(&now)
    .bind(&existing.track_id)
    .execute(pool)
    .await?;

    sync_track_artists(pool, &existing.track_id, &track_artist_credits).await?;

    sqlx::query(
        "UPDATE audio_sources
         SET relative_path = ?, file_size = ?, mtime_secs = ?, content_hash = ?,
             codec = ?, container = ?, mime_type = ?, bitrate_kbps = ?, sample_rate = ?, channels = ?,
             duration_ms = ?, source_version = ?, is_available = 1, updated_at = ?
         WHERE id = ?",
    )
    .bind(&file.relative_path)
    .bind(file.file_size)
    .bind(file.mtime_secs)
    .bind(content_hash)
    .bind(&meta.codec)
    .bind(&meta.container)
    .bind(&meta.mime_type)
    .bind(meta.bitrate_kbps)
    .bind(meta.sample_rate)
    .bind(meta.channels)
    .bind(meta.duration_ms)
    .bind(&content_hash[..16.min(content_hash.len())])
    .bind(&now)
    .bind(&existing.id)
    .execute(pool)
    .await?;

    // Respect track_overrides when updating FTS index so curator edits survive rescans
    let eff: (String, String, String, Option<String>) = sqlx::query_as(
        "SELECT
           COALESCE(ov.title, t.title),
           COALESCE(ov.artist_name, t.artist_name),
           COALESCE(ov.album_title, t.album_title),
           COALESCE(ov.genre, t.genre)
         FROM tracks t
         LEFT JOIN track_overrides ov ON ov.track_id = t.id
         WHERE t.id = ?",
    )
    .bind(&existing.track_id)
    .fetch_one(pool)
    .await?;

    upsert_track_fts(
        pool,
        &existing.track_id,
        &library.id,
        &eff.0,
        &eff.1,
        &eff.2,
        eff.3.as_deref(),
    )
    .await?;

    Ok(())
}

pub async fn is_scanning(pool: &SqlitePool) -> Result<bool, CoreError> {
    let (running,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM scan_jobs WHERE status = 'running'")
            .fetch_one(pool)
            .await?;
    Ok(running > 0)
}

pub async fn get_scan_job(pool: &SqlitePool, job_id: &str) -> Result<ScanJobRow, CoreError> {
    sqlx::query_as::<_, ScanJobRow>("SELECT * FROM scan_jobs WHERE id = ?")
        .bind(job_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::NotFound(format!("scan job '{job_id}' not found")))
}

pub async fn list_scan_jobs(
    pool: &SqlitePool,
    library_id: Option<&str>,
    limit: i64,
) -> Result<Vec<ScanJobRow>, CoreError> {
    if let Some(lib_id) = library_id {
        Ok(sqlx::query_as::<_, ScanJobRow>(
            "SELECT * FROM scan_jobs WHERE library_id = ? ORDER BY started_at DESC LIMIT ?",
        )
        .bind(lib_id)
        .bind(limit)
        .fetch_all(pool)
        .await?)
    } else {
        Ok(sqlx::query_as::<_, ScanJobRow>(
            "SELECT * FROM scan_jobs ORDER BY started_at DESC LIMIT ?",
        )
        .bind(limit)
        .fetch_all(pool)
        .await?)
    }
}
