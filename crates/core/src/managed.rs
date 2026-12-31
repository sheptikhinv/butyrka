use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, UNIX_EPOCH};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};
use tokio::io::AsyncWriteExt;
use tracing::{info, warn};
use uuid::Uuid;
use walkdir::WalkDir;

use butyrka_db::models::{LibraryRow, TrackView};
use butyrka_db::search::upsert_track_fts;
use butyrka_media::{
    find_folder_cover, hash_file_blake3, is_supported_audio_file, probe_and_read_tags,
    split_artist_names, store_artwork, write_tags, ScannedMetadata, TagWriteSpec,
};

use crate::catalog::get_library_by_id;
use crate::error::CoreError;
use crate::scanner::{
    find_or_create_album, resolve_artist_credits, sync_album_artists, sync_track_artists,
    upsert_artwork_row,
};
use crate::state::CoreContext;

pub const DEFAULT_PATH_TEMPLATE: &str = "{album_artist}/{year} - {album}/{track} - {title}.{ext}";

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ManagedLibrarySettings {
    pub library_id: String,
    pub inbox_path: Option<String>,
    pub path_template: String,
    pub write_tags: bool,
    pub enable_metadata_worker: bool,
    pub enable_chroma: bool,
    pub auto_accept_max_distance: Option<f64>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ImportJobRow {
    pub id: String,
    pub library_id: String,
    pub uploader_user_id: Option<String>,
    pub group_name: String,
    pub source_dir: String,
    pub status: String,
    pub apply_stage: Option<String>,
    pub decision_revision: i64,
    pub selected_candidate_id: Option<String>,
    pub decision_mode: Option<String>,
    pub manual_draft_json: Option<String>,
    pub worker_recommendation: Option<String>,
    pub published_album_id: Option<String>,
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ImportItemRow {
    pub id: String,
    pub job_id: String,
    pub relative_path: String,
    pub source_path: String,
    pub file_size: i64,
    pub mtime_secs: i64,
    pub content_hash: String,
    pub original_meta_json: String,
    pub duplicate_of_track_id: Option<String>,
    pub duplicate_kind: String,
    pub duplicate_action: String,
    pub mapped_track_index: Option<i64>,
    pub proposed_meta_json: Option<String>,
    pub staged_path: Option<String>,
    pub dest_relative_path: Option<String>,
    pub placed: bool,
    pub published_track_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ImportCandidateRow {
    pub id: String,
    pub job_id: String,
    pub source: String,
    pub distance: f64,
    pub recommendation: String,
    pub release_title: String,
    pub album_artist: String,
    pub year: Option<i64>,
    pub country: Option<String>,
    pub edition: Option<String>,
    pub medium: Option<String>,
    pub musicbrainz_release_id: Option<String>,
    pub missing_tracks_count: i64,
    pub extra_tracks_count: i64,
    pub track_mappings_json: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateTrackMapping {
    pub item_id: String,
    pub disc_number: Option<i64>,
    pub track_number: Option<i64>,
    pub title: String,
    pub artist: String,
    pub duration_ms: Option<i64>,
    pub duration_diff_ms: Option<i64>,
    pub musicbrainz_recording_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemMetaSnapshot {
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    #[serde(default)]
    pub artists: Vec<String>,
    #[serde(default)]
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
}

impl ItemMetaSnapshot {
    pub fn effective_artists(&self) -> Vec<String> {
        if !self.artists.is_empty() {
            self.artists.clone()
        } else {
            split_artist_names(&self.artist)
        }
    }

    pub fn effective_album_artists(&self) -> Vec<String> {
        if !self.album_artists.is_empty() {
            self.album_artists.clone()
        } else {
            split_artist_names(&self.album_artist)
        }
    }
}

impl From<&ScannedMetadata> for ItemMetaSnapshot {
    fn from(m: &ScannedMetadata) -> Self {
        Self {
            title: m.title.clone(),
            artist: m.artist.clone(),
            album_artist: m.album_artist.clone(),
            artists: m.artists.clone(),
            album_artists: m.album_artists.clone(),
            album: m.album.clone(),
            track_number: m.track_number,
            disc_number: m.disc_number,
            year: m.year,
            genre: m.genre.clone(),
            duration_ms: m.duration_ms,
            bitrate_kbps: m.bitrate_kbps,
            sample_rate: m.sample_rate,
            channels: m.channels,
            codec: m.codec.clone(),
            container: m.container.clone(),
            mime_type: m.mime_type.clone(),
            musicbrainz_recording_id: m.musicbrainz_recording_id.clone(),
            musicbrainz_album_id: m.musicbrainz_album_id.clone(),
            musicbrainz_artist_id: m.musicbrainz_artist_id.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportItemDetail {
    #[serde(flatten)]
    pub item: ImportItemRow,
    pub original_meta: ItemMetaSnapshot,
    pub duplicate_track: Option<TrackView>,
    pub preview_dest_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportJobSummary {
    #[serde(flatten)]
    pub job: ImportJobRow,
    pub library_name: String,
    pub uploader_username: Option<String>,
    pub track_count: i64,
    pub duplicate_count: i64,
    pub candidate_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportJobDetail {
    pub summary: ImportJobSummary,
    pub settings: ManagedLibrarySettings,
    pub items: Vec<ImportItemDetail>,
    pub candidates: Vec<ImportCandidateRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionItemInput {
    pub item_id: String,
    pub duplicate_action: Option<String>,
    pub mapped_track_index: Option<i64>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    pub track_number: Option<i64>,
    pub disc_number: Option<i64>,
    pub year: Option<i64>,
    pub genre: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveDecisionInput {
    pub expected_revision: Option<i64>,
    pub decision_mode: String, // "candidate" | "manual" | "as_is" | "skip"
    pub selected_candidate_id: Option<String>,
    pub manual_draft: Option<serde_json::Value>,
    #[serde(default)]
    pub items: Vec<DecisionItemInput>,
}

/// Sanitize a single filename/path component for safe filesystem placement.
fn sanitize_component(input: &str, fallback: &str) -> String {
    let cleaned: String = input
        .trim()
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
            c if c.is_control() => ' ',
            other => other,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(120).collect()
    }
}

/// Render a managed library path template safely into a relative path.
#[allow(clippy::too_many_arguments)]
pub fn render_path_template(
    template: &str,
    album_artist: &str,
    artist: &str,
    album: &str,
    year: Option<i64>,
    disc_number: Option<i64>,
    track_number: Option<i64>,
    title: &str,
    ext: &str,
) -> String {
    let tpl = if template.trim().is_empty() {
        DEFAULT_PATH_TEMPLATE
    } else {
        template
    };
    let aa = sanitize_component(album_artist, "Unknown Artist");
    let ar = sanitize_component(artist, &aa);
    let al = sanitize_component(album, "Unknown Album");
    let yr = year
        .map(|y| y.to_string())
        .unwrap_or_else(|| "0000".to_string());
    let disc = disc_number.unwrap_or(1).to_string();
    let track = format!("{:02}", track_number.unwrap_or(0));
    let ti = sanitize_component(title, "Untitled");
    let clean_ext = ext
        .trim_start_matches('.')
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_lowercase();
    let clean_ext = if clean_ext.is_empty() {
        "audio".to_string()
    } else {
        clean_ext
    };

    let rendered = tpl
        .replace("{album_artist}", &aa)
        .replace("{artist}", &ar)
        .replace("{album}", &al)
        .replace("{year}", &yr)
        .replace("{disc}", &disc)
        .replace("{track}", &track)
        .replace("{title}", &ti)
        .replace("{ext}", &clean_ext);

    // Ensure no path traversal components
    let segments: Vec<String> = rendered
        .split(['/', '\\'])
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .map(|s| sanitize_component(s, "_"))
        .collect();

    if segments.is_empty() {
        format!("{aa}/{al}/{track} - {ti}.{clean_ext}")
    } else {
        segments.join("/")
    }
}

pub async fn get_or_default_managed_settings(
    pool: &SqlitePool,
    data_dir: &Path,
    library_id: &str,
) -> Result<ManagedLibrarySettings, CoreError> {
    if let Some(row) = sqlx::query_as::<_, ManagedLibrarySettings>(
        "SELECT * FROM managed_library_settings WHERE library_id = ?",
    )
    .bind(library_id)
    .fetch_optional(pool)
    .await?
    {
        return Ok(row);
    }

    let default_inbox = data_dir
        .join("inbox")
        .join(library_id)
        .to_string_lossy()
        .into_owned();
    let now = Utc::now().to_rfc3339();
    Ok(ManagedLibrarySettings {
        library_id: library_id.to_string(),
        inbox_path: Some(default_inbox),
        path_template: DEFAULT_PATH_TEMPLATE.to_string(),
        write_tags: false,
        enable_metadata_worker: false,
        enable_chroma: false,
        auto_accept_max_distance: None,
        updated_at: now,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn upsert_managed_settings(
    pool: &SqlitePool,
    data_dir: &Path,
    library_id: &str,
    inbox_path: Option<&str>,
    path_template: Option<&str>,
    write_tags_opt: Option<bool>,
    enable_metadata_worker: Option<bool>,
    enable_chroma: Option<bool>,
    auto_accept_max_distance: Option<Option<f64>>,
) -> Result<ManagedLibrarySettings, CoreError> {
    let lib = get_library_by_id(pool, library_id).await?;
    if lib.kind != "managed" {
        return Err(CoreError::InvalidInput(
            "settings only apply to managed libraries".into(),
        ));
    }

    let existing = get_or_default_managed_settings(pool, data_dir, library_id).await?;
    let next_inbox = inbox_path
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(existing.inbox_path);
    let next_tpl = path_template
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&existing.path_template)
        .to_string();

    // Validate inbox does not equal or sit inside library root_path
    if let (Some(inbox), Some(root)) = (&next_inbox, &lib.root_path) {
        let p_in = PathBuf::from(inbox);
        let p_root = PathBuf::from(root);
        if p_in == p_root {
            return Err(CoreError::InvalidInput(
                "inbox_path must be separate from the managed library root_path".into(),
            ));
        }
    }

    let next_write_tags = write_tags_opt.unwrap_or(existing.write_tags);
    let next_worker = enable_metadata_worker.unwrap_or(existing.enable_metadata_worker);
    let next_chroma = enable_chroma.unwrap_or(existing.enable_chroma);
    let next_auto = auto_accept_max_distance.unwrap_or(existing.auto_accept_max_distance);
    let now = Utc::now().to_rfc3339();

    sqlx::query(
        "INSERT INTO managed_library_settings
         (library_id, inbox_path, path_template, write_tags, enable_metadata_worker, enable_chroma, auto_accept_max_distance, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(library_id) DO UPDATE SET
           inbox_path = excluded.inbox_path,
           path_template = excluded.path_template,
           write_tags = excluded.write_tags,
           enable_metadata_worker = excluded.enable_metadata_worker,
           enable_chroma = excluded.enable_chroma,
           auto_accept_max_distance = excluded.auto_accept_max_distance,
           updated_at = excluded.updated_at",
    )
    .bind(library_id)
    .bind(&next_inbox)
    .bind(&next_tpl)
    .bind(next_write_tags)
    .bind(next_worker)
    .bind(next_chroma)
    .bind(next_auto)
    .bind(&now)
    .execute(pool)
    .await?;

    get_or_default_managed_settings(pool, data_dir, library_id).await
}

/// Ingest audio files inside `source_dir` into a new import job, inspect tags,
/// check exact BLAKE3 & recording duplicates, and optionally invoke the metadata worker.
pub async fn create_and_inspect_import_job(
    ctx: &CoreContext,
    library_id: &str,
    uploader_user_id: Option<&str>,
    group_name: Option<&str>,
    source_dir: &Path,
) -> Result<ImportJobDetail, CoreError> {
    let pool = ctx.db.pool();
    let lib = get_library_by_id(pool, library_id).await?;
    if lib.kind != "managed" {
        return Err(CoreError::InvalidInput(
            "imports are only supported on managed libraries".into(),
        ));
    }

    let source_dir_buf = source_dir.to_path_buf();
    let files: Vec<(PathBuf, String, i64, i64)> = tokio::task::spawn_blocking(move || {
        let mut list = Vec::new();
        for entry in WalkDir::new(&source_dir_buf)
            .follow_links(false)
            .into_iter()
            .filter_map(Result::ok)
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let p = entry.path();
            if !is_supported_audio_file(p) {
                continue;
            }
            let Ok(rel) = p.strip_prefix(&source_dir_buf) else {
                continue;
            };
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            list.push((
                p.to_path_buf(),
                rel.to_string_lossy().replace('\\', "/"),
                meta.len() as i64,
                mtime,
            ));
        }
        list.sort_by(|a, b| a.1.cmp(&b.1));
        list
    })
    .await
    .map_err(|e| CoreError::Internal(e.to_string()))?;

    if files.is_empty() {
        return Err(CoreError::InvalidInput(
            "no supported audio files found in upload/inbox batch".into(),
        ));
    }

    let job_id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    let default_group = source_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Import batch")
        .to_string();
    let initial_group = group_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or(default_group);

    sqlx::query(
        "INSERT INTO import_jobs (id, library_id, uploader_user_id, group_name, source_dir, status, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, 'inspecting', ?, ?)",
    )
    .bind(&job_id)
    .bind(library_id)
    .bind(uploader_user_id)
    .bind(&initial_group)
    .bind(source_dir.to_string_lossy().as_ref())
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    let mut derived_album_name: Option<String> = None;
    for (idx, (full_path, rel_path, file_size, mtime_secs)) in files.into_iter().enumerate() {
        let p_clone = full_path.clone();
        let (meta, hash) = tokio::task::spawn_blocking(move || {
            let m = probe_and_read_tags(&p_clone)?;
            let h = hash_file_blake3(&p_clone)?;
            Ok::<_, butyrka_media::MediaError>((m, h))
        })
        .await
        .map_err(|e| CoreError::Internal(e.to_string()))??;

        let snap = ItemMetaSnapshot::from(&meta);
        if derived_album_name.is_none() && !snap.album.is_empty() && snap.album != "Unknown Album" {
            derived_album_name = Some(format!("{} — {}", snap.album_artist, snap.album));
        }

        // Duplicate detection BEFORE external metadata lookups:
        // 1) Exact BLAKE3 hash match in this library
        let exact_dup: Option<String> = sqlx::query_scalar(
            "SELECT track_id FROM audio_sources WHERE library_id = ? AND content_hash = ? AND is_available = 1 LIMIT 1",
        )
        .bind(library_id)
        .bind(&hash)
        .fetch_optional(pool)
        .await?;

        let (dup_track_id, dup_kind) = if let Some(tid) = exact_dup {
            (Some(tid), "exact_hash")
        } else {
            // 2) MusicBrainz recording ID or (artist + album + title + close duration) match
            let rec_dup = find_recording_duplicate(pool, library_id, &snap).await?;
            match rec_dup {
                Some(tid) => (Some(tid), "recording_match"),
                None => (None, "none"),
            }
        };

        let item_id = Uuid::new_v4().to_string();
        let orig_json = serde_json::to_string(&snap)
            .map_err(|e| CoreError::Internal(e.to_string()))?;

        sqlx::query(
            "INSERT INTO import_items
             (id, job_id, relative_path, source_path, file_size, mtime_secs, content_hash, original_meta_json, duplicate_of_track_id, duplicate_kind, duplicate_action, mapped_track_index)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'keep_both', ?)",
        )
        .bind(&item_id)
        .bind(&job_id)
        .bind(&rel_path)
        .bind(full_path.to_string_lossy().as_ref())
        .bind(file_size)
        .bind(mtime_secs)
        .bind(&hash)
        .bind(&orig_json)
        .bind(&dup_track_id)
        .bind(dup_kind)
        .bind(idx as i64)
        .execute(pool)
        .await?;
    }

    if group_name.is_none()
        && let Some(ref album_label) = derived_album_name
    {
        sqlx::query("UPDATE import_jobs SET group_name = ?, updated_at = ? WHERE id = ?")
            .bind(album_label)
            .bind(Utc::now().to_rfc3339())
            .bind(&job_id)
            .execute(pool)
            .await?;
    }

    // Run metadata matching (worker if enabled, else built-in inspection candidate)
    let settings = get_or_default_managed_settings(pool, &ctx.data_dir, library_id).await?;
    if settings.enable_metadata_worker {
        if let Err(e) = run_metadata_worker_for_job(ctx, &job_id).await {
            warn!(job_id = %job_id, error = %e, "metadata worker failed; job remains ready for manual review");
            sqlx::query(
                "UPDATE import_jobs SET status = 'needs_review', error = ?, updated_at = ? WHERE id = ?",
            )
            .bind(format!("metadata worker error: {e}"))
            .bind(Utc::now().to_rfc3339())
            .bind(&job_id)
            .execute(pool)
            .await?;
        }
    } else {
        sqlx::query(
            "UPDATE import_jobs SET status = 'needs_review', decision_mode = 'as_is', updated_at = ? WHERE id = ?",
        )
        .bind(Utc::now().to_rfc3339())
        .bind(&job_id)
        .execute(pool)
        .await?;
    }

    // Check explicit auto-accept policy ONLY when enabled, strong, unambiguous, and zero duplicates
    let maybe_auto = check_auto_accept(ctx, &job_id, &settings).await?;
    if maybe_auto {
        let _ = apply_import_job(ctx, &job_id, None).await;
    }

    get_import_job_detail(ctx, &job_id).await
}

async fn find_recording_duplicate(
    pool: &SqlitePool,
    library_id: &str,
    snap: &ItemMetaSnapshot,
) -> Result<Option<String>, CoreError> {
    if let Some(ref mbid) = snap.musicbrainz_recording_id
        && let Some(tid) = sqlx::query_scalar::<_, String>(
            "SELECT id FROM tracks WHERE library_id = ? AND musicbrainz_recording_id = ? AND is_available = 1 LIMIT 1",
        )
        .bind(library_id)
        .bind(mbid)
        .fetch_optional(pool)
        .await?
    {
        return Ok(Some(tid));
    }

    let tid: Option<String> = sqlx::query_scalar(
        "SELECT id FROM tracks
         WHERE library_id = ?
           AND is_available = 1
           AND LOWER(title) = LOWER(?)
           AND LOWER(artist_name) = LOWER(?)
           AND ABS(duration_ms - ?) <= 5000
         LIMIT 1",
    )
    .bind(library_id)
    .bind(&snap.title)
    .bind(&snap.artist)
    .bind(snap.duration_ms)
    .fetch_optional(pool)
    .await?;

    Ok(tid)
}

#[derive(Deserialize)]
struct WorkerResponse {
    #[allow(dead_code)]
    job_id: String,
    recommendation: String,
    candidates: Vec<WorkerCandidate>,
    #[serde(default)]
    errors: Vec<String>,
}

#[derive(Deserialize)]
struct WorkerCandidate {
    source: String,
    distance: f64,
    recommendation: String,
    release_title: String,
    album_artist: String,
    year: Option<i64>,
    country: Option<String>,
    edition: Option<String>,
    medium: Option<String>,
    musicbrainz_release_id: Option<String>,
    #[serde(default)]
    missing_tracks_count: i64,
    #[serde(default)]
    extra_tracks_count: i64,
    #[serde(default)]
    track_mappings: Vec<CandidateTrackMapping>,
}

/// Locate the optional Python metadata worker script.
pub fn resolve_worker_script() -> Option<PathBuf> {
    if let Ok(env_path) = std::env::var("BUTYRKA_METADATA_WORKER") {
        let p = PathBuf::from(env_path);
        if p.is_file() {
            return Some(p);
        }
    }
    let candidates = [
        PathBuf::from("workers/metadata/butyrka_metadata_worker.py"),
        PathBuf::from("../../workers/metadata/butyrka_metadata_worker.py"),
        PathBuf::from("/usr/local/lib/butyrka/butyrka_metadata_worker.py"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

/// Run the short-lived JSONL Python metadata worker for a job and store candidates in SQLite.
/// The worker exits immediately after responding while the curator reviews matches.
pub async fn run_metadata_worker_for_job(
    ctx: &CoreContext,
    job_id: &str,
) -> Result<Vec<ImportCandidateRow>, CoreError> {
    let pool = ctx.db.pool();
    let job = get_import_job_row(pool, job_id).await?;
    let settings = get_or_default_managed_settings(pool, &ctx.data_dir, &job.library_id).await?;
    let items = list_import_items(pool, job_id).await?;

    let script = resolve_worker_script().ok_or_else(|| {
        CoreError::Unavailable("metadata worker script not found (configure BUTYRKA_METADATA_WORKER)".into())
    })?;

    let now = Utc::now().to_rfc3339();
    sqlx::query("UPDATE import_jobs SET status = 'matching', error = NULL, updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(job_id)
        .execute(pool)
        .await?;

    let mut files_payload = Vec::with_capacity(items.len());
    for it in &items {
        let snap: ItemMetaSnapshot = serde_json::from_str(&it.original_meta_json)
            .map_err(|e| CoreError::Internal(e.to_string()))?;
        files_payload.push(serde_json::json!({
            "item_id": it.id,
            "path": it.source_path,
            "relative_path": it.relative_path,
            "content_hash": it.content_hash,
            "duration_ms": snap.duration_ms,
            "tags": {
                "title": snap.title,
                "artist": snap.artist,
                "album_artist": snap.album_artist,
                "album": snap.album,
                "track_number": snap.track_number,
                "disc_number": snap.disc_number,
                "year": snap.year,
                "genre": snap.genre,
                "musicbrainz_recording_id": snap.musicbrainz_recording_id,
                "musicbrainz_album_id": snap.musicbrainz_album_id,
                "musicbrainz_artist_id": snap.musicbrainz_artist_id,
            }
        }));
    }

    let req_line = serde_json::to_string(&serde_json::json!({
        "job_id": job_id,
        "files": files_payload,
        "options": {
            "use_beets": true,
            "use_chroma": settings.enable_chroma,
        }
    }))
    .map_err(|e| CoreError::Internal(e.to_string()))?;

    let mut child = tokio::process::Command::new("python3")
        .arg(&script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| CoreError::Unavailable(format!("failed to spawn python3 worker: {e}")))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(format!("{req_line}\n").as_bytes())
            .await
            .map_err(|e| CoreError::Unavailable(e.to_string()))?;
        let _ = stdin.shutdown().await;
    }

    let output = tokio::time::timeout(Duration::from_secs(30), child.wait_with_output())
        .await
        .map_err(|_| CoreError::Unavailable("metadata worker timed out".into()))?
        .map_err(|e| CoreError::Unavailable(e.to_string()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(CoreError::Unavailable(format!(
            "metadata worker exited with {}: {}",
            output.status,
            stderr.trim()
        )));
    }

    let stdout_str = String::from_utf8_lossy(&output.stdout);
    let first_line = stdout_str
        .lines()
        .find(|l| !l.trim().is_empty())
        .ok_or_else(|| CoreError::Unavailable("metadata worker returned empty output".into()))?;

    let resp: WorkerResponse = serde_json::from_str(first_line)
        .map_err(|e| CoreError::Internal(format!("invalid worker JSON: {e}")))?;

    // Replace previous candidates with fresh results
    sqlx::query("DELETE FROM import_candidates WHERE job_id = ?")
        .bind(job_id)
        .execute(pool)
        .await?;

    let now2 = Utc::now().to_rfc3339();
    let mut best_cand_id: Option<String> = None;

    for (idx, c) in resp.candidates.into_iter().enumerate() {
        let cid = Uuid::new_v4().to_string();
        if idx == 0 {
            best_cand_id = Some(cid.clone());
        }
        let mappings_json = serde_json::to_string(&c.track_mappings)
            .map_err(|e| CoreError::Internal(e.to_string()))?;
        let rec_val = match c.recommendation.as_str() {
            "strong" | "medium" | "low" | "none" => c.recommendation.as_str(),
            _ => "low",
        };
        sqlx::query(
            "INSERT INTO import_candidates
             (id, job_id, source, distance, recommendation, release_title, album_artist, year, country, edition, medium, musicbrainz_release_id, missing_tracks_count, extra_tracks_count, track_mappings_json, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&cid)
        .bind(job_id)
        .bind(&c.source)
        .bind(c.distance)
        .bind(rec_val)
        .bind(&c.release_title)
        .bind(&c.album_artist)
        .bind(c.year)
        .bind(&c.country)
        .bind(&c.edition)
        .bind(&c.medium)
        .bind(&c.musicbrainz_release_id)
        .bind(c.missing_tracks_count)
        .bind(c.extra_tracks_count)
        .bind(&mappings_json)
        .bind(&now2)
        .execute(pool)
        .await?;
    }

    let err_msg = if resp.errors.is_empty() {
        None
    } else {
        Some(resp.errors.join("; "))
    };
    let mode = if best_cand_id.is_some() {
        "candidate"
    } else {
        "as_is"
    };

    sqlx::query(
        "UPDATE import_jobs
         SET status = 'needs_review',
             worker_recommendation = ?,
             selected_candidate_id = COALESCE(selected_candidate_id, ?),
             decision_mode = COALESCE(decision_mode, ?),
             error = ?,
             updated_at = ?
         WHERE id = ?",
    )
    .bind(&resp.recommendation)
    .bind(&best_cand_id)
    .bind(mode)
    .bind(&err_msg)
    .bind(&now2)
    .bind(job_id)
    .execute(pool)
    .await?;

    list_import_candidates(pool, job_id).await
}

async fn check_auto_accept(
    ctx: &CoreContext,
    job_id: &str,
    settings: &ManagedLibrarySettings,
) -> Result<bool, CoreError> {
    let Some(max_dist) = settings.auto_accept_max_distance else {
        return Ok(false);
    };
    let pool = ctx.db.pool();
    let items = list_import_items(pool, job_id).await?;
    // Never auto-accept when any duplicate exists!
    if items.iter().any(|i| i.duplicate_kind != "none") {
        return Ok(false);
    }
    let candidates = list_import_candidates(pool, job_id).await?;
    let Some(best) = candidates.first() else {
        return Ok(false);
    };
    if best.recommendation != "strong" || best.distance > max_dist {
        return Ok(false);
    }
    // Ensure unambiguous: if a second candidate is also close (within 0.05), require human review!
    if let Some(second) = candidates.get(1)
        && (second.distance - best.distance).abs() < 0.05
    {
        return Ok(false);
    }
    Ok(best.missing_tracks_count == 0 && best.extra_tracks_count == 0)
}

/// Split a mixed-folder import job into separate jobs grouped by album tag.
pub async fn split_mixed_import_job(
    ctx: &CoreContext,
    job_id: &str,
) -> Result<Vec<ImportJobSummary>, CoreError> {
    let pool = ctx.db.pool();
    let job = get_import_job_row(pool, job_id).await?;
    if job.status == "published" {
        return Err(CoreError::Conflict("cannot split an already published job".into()));
    }
    let items = list_import_items(pool, job_id).await?;
    let mut groups: BTreeMap<String, Vec<ImportItemRow>> = BTreeMap::new();
    for it in items {
        let snap: ItemMetaSnapshot = serde_json::from_str(&it.original_meta_json)
            .map_err(|e| CoreError::Internal(e.to_string()))?;
        let key = format!("{} — {}", snap.album_artist, snap.album);
        groups.entry(key).or_default().push(it);
    }
    if groups.len() <= 1 {
        return Err(CoreError::InvalidInput(
            "job contains only one album group; nothing to split".into(),
        ));
    }

    let now = Utc::now().to_rfc3339();
    let mut created_ids = Vec::new();

    for (idx, (gname, group_items)) in groups.into_iter().enumerate() {
        let target_job_id = if idx == 0 {
            sqlx::query(
                "UPDATE import_jobs SET group_name = ?, selected_candidate_id = NULL, decision_revision = decision_revision + 1, updated_at = ? WHERE id = ?",
            )
            .bind(&gname)
            .bind(&now)
            .bind(job_id)
            .execute(pool)
            .await?;
            sqlx::query("DELETE FROM import_candidates WHERE job_id = ?")
                .bind(job_id)
                .execute(pool)
                .await?;
            job_id.to_string()
        } else {
            let new_id = Uuid::new_v4().to_string();
            sqlx::query(
                "INSERT INTO import_jobs (id, library_id, uploader_user_id, group_name, source_dir, status, decision_mode, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, 'needs_review', 'as_is', ?, ?)",
            )
            .bind(&new_id)
            .bind(&job.library_id)
            .bind(&job.uploader_user_id)
            .bind(&gname)
            .bind(&job.source_dir)
            .bind(&now)
            .bind(&now)
            .execute(pool)
            .await?;
            for it in group_items {
                sqlx::query("UPDATE import_items SET job_id = ? WHERE id = ?")
                    .bind(&new_id)
                    .bind(&it.id)
                    .execute(pool)
                    .await?;
            }
            new_id
        };
        created_ids.push(target_job_id);
    }

    let mut summaries = Vec::new();
    for cid in created_ids {
        summaries.push(get_import_job_summary(pool, &cid).await?);
    }
    Ok(summaries)
}

/// Save curator review decisions (selected candidate, manual edits, duplicate actions, mappings).
pub async fn save_import_decision(
    ctx: &CoreContext,
    job_id: &str,
    input: SaveDecisionInput,
) -> Result<ImportJobDetail, CoreError> {
    let pool = ctx.db.pool();
    let job = get_import_job_row(pool, job_id).await?;
    if job.status == "published" {
        return Err(CoreError::Conflict("import job is already published".into()));
    }
    if let Some(exp) = input.expected_revision
        && exp != job.decision_revision
    {
        return Err(CoreError::Conflict(format!(
            "stale decision revision: expected {}, current is {}",
            exp, job.decision_revision
        )));
    }
    if !matches!(
        input.decision_mode.as_str(),
        "candidate" | "manual" | "as_is" | "skip"
    ) {
        return Err(CoreError::InvalidInput("invalid decision_mode".into()));
    }

    let now = Utc::now().to_rfc3339();
    let manual_json = input
        .manual_draft
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|e| CoreError::Internal(e.to_string()))?;

    let next_status = if input.decision_mode == "skip" {
        "skipped"
    } else {
        "needs_review"
    };

    sqlx::query(
        "UPDATE import_jobs
         SET decision_mode = ?,
             selected_candidate_id = ?,
             manual_draft_json = COALESCE(?, manual_draft_json),
             status = ?,
             decision_revision = decision_revision + 1,
             error = NULL,
             updated_at = ?
         WHERE id = ?",
    )
    .bind(&input.decision_mode)
    .bind(&input.selected_candidate_id)
    .bind(&manual_json)
    .bind(next_status)
    .bind(&now)
    .bind(job_id)
    .execute(pool)
    .await?;

    for item_in in input.items {
        if let Some(ref action) = item_in.duplicate_action {
            if !matches!(
                action.as_str(),
                "keep_both" | "prefer_existing" | "prefer_incoming" | "skip"
            ) {
                return Err(CoreError::InvalidInput("invalid duplicate_action".into()));
            }
            sqlx::query("UPDATE import_items SET duplicate_action = ? WHERE id = ? AND job_id = ?")
                .bind(action)
                .bind(&item_in.item_id)
                .bind(job_id)
                .execute(pool)
                .await?;
        }
        if let Some(idx) = item_in.mapped_track_index {
            sqlx::query(
                "UPDATE import_items SET mapped_track_index = ? WHERE id = ? AND job_id = ?",
            )
            .bind(idx)
            .bind(&item_in.item_id)
            .bind(job_id)
            .execute(pool)
            .await?;
        }

        // Persist per-item manual metadata overrides into proposed_meta_json if provided
        if item_in.title.is_some()
            || item_in.artist.is_some()
            || item_in.album_artist.is_some()
            || item_in.album.is_some()
            || item_in.track_number.is_some()
            || item_in.disc_number.is_some()
            || item_in.year.is_some()
            || item_in.genre.is_some()
        {
            let existing: Option<(String, Option<String>)> = sqlx::query_as(
                "SELECT original_meta_json, proposed_meta_json FROM import_items WHERE id = ? AND job_id = ?",
            )
            .bind(&item_in.item_id)
            .bind(job_id)
            .fetch_optional(pool)
            .await?;
            if let Some((orig_s, prop_s)) = existing {
                let mut meta: ItemMetaSnapshot = serde_json::from_str(
                    prop_s.as_deref().unwrap_or(&orig_s),
                )
                .map_err(|e| CoreError::Internal(e.to_string()))?;
                if let Some(v) = item_in.title {
                    meta.title = v;
                }
                if let Some(v) = item_in.artist {
                    if !v.eq_ignore_ascii_case(&meta.artist) {
                        meta.artists = split_artist_names(&v);
                    }
                    meta.artist = if meta.artists.len() > 1 {
                        meta.artists.join(", ")
                    } else {
                        v
                    };
                }
                if let Some(v) = item_in.album_artist {
                    if !v.eq_ignore_ascii_case(&meta.album_artist) {
                        meta.album_artists = split_artist_names(&v);
                    }
                    meta.album_artist = if meta.album_artists.len() > 1 {
                        meta.album_artists.join(", ")
                    } else {
                        v
                    };
                }
                if let Some(v) = item_in.album {
                    meta.album = v;
                }
                if let Some(v) = item_in.track_number {
                    meta.track_number = Some(v);
                }
                if let Some(v) = item_in.disc_number {
                    meta.disc_number = Some(v);
                }
                if let Some(v) = item_in.year {
                    meta.year = Some(v);
                }
                if let Some(v) = item_in.genre {
                    meta.genre = Some(v);
                }
                let updated_json = serde_json::to_string(&meta)
                    .map_err(|e| CoreError::Internal(e.to_string()))?;
                sqlx::query(
                    "UPDATE import_items SET proposed_meta_json = ? WHERE id = ? AND job_id = ?",
                )
                .bind(&updated_json)
                .bind(&item_in.item_id)
                .bind(job_id)
                .execute(pool)
                .await?;
            }
        }
    }

    get_import_job_detail(ctx, job_id).await
}

/// Apply and publish an import job with durable crash-safe staging, placement, and idempotent retry!
/// If `stop_after_stage` is `Some("files_placed")` (for deterministic interruption testing),
/// pauses cleanly after placing files on disk so a subsequent retry reconciles and publishes once.
pub async fn apply_import_job(
    ctx: &CoreContext,
    job_id: &str,
    stop_after_stage: Option<&str>,
) -> Result<ImportJobDetail, CoreError> {
    let pool = ctx.db.pool();
    let job = get_import_job_row(pool, job_id).await?;
    if job.status == "published" {
        return get_import_job_detail(ctx, job_id).await;
    }
    if job.decision_mode.as_deref() == Some("skip") {
        sqlx::query("UPDATE import_jobs SET status = 'skipped', updated_at = ? WHERE id = ?")
            .bind(Utc::now().to_rfc3339())
            .bind(job_id)
            .execute(pool)
            .await?;
        return get_import_job_detail(ctx, job_id).await;
    }

    let library = get_library_by_id(pool, &job.library_id).await?;
    let root_path = PathBuf::from(
        library
            .root_path
            .as_deref()
            .ok_or_else(|| CoreError::InvalidInput("managed library missing root_path".into()))?,
    );
    tokio::fs::create_dir_all(&root_path)
        .await
        .map_err(|e| CoreError::Internal(format!("failed creating library root: {e}")))?;

    let settings = get_or_default_managed_settings(pool, &ctx.data_dir, &job.library_id).await?;
    let items = list_import_items(pool, job_id).await?;
    let selected_cand = match (&job.decision_mode, &job.selected_candidate_id) {
        (Some(m), Some(cid)) if m == "candidate" => sqlx::query_as::<_, ImportCandidateRow>(
            "SELECT * FROM import_candidates WHERE id = ? AND job_id = ?",
        )
        .bind(cid)
        .bind(job_id)
        .fetch_optional(pool)
        .await?,
        _ => None,
    };

    let cand_mappings: HashMap<String, CandidateTrackMapping> = selected_cand
        .as_ref()
        .and_then(|c| serde_json::from_str::<Vec<CandidateTrackMapping>>(&c.track_mappings_json).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|m| (m.item_id.clone(), m))
        .collect();

    let now = Utc::now().to_rfc3339();
    sqlx::query("UPDATE import_jobs SET status = 'applying', error = NULL, updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(job_id)
        .execute(pool)
        .await?;

    // STEP 1: Recheck original sources (only for items not yet placed on disk!)
    for it in &items {
        if it.duplicate_action == "skip" || it.placed {
            continue;
        }
        let src_path = PathBuf::from(&it.source_path);
        let expected_hash = it.content_hash.clone();
        let recheck = tokio::task::spawn_blocking(move || -> Result<bool, String> {
            if !src_path.is_file() {
                return Ok(false);
            }
            let current_hash = hash_file_blake3(&src_path).map_err(|e| e.to_string())?;
            Ok(current_hash == expected_hash)
        })
        .await
        .map_err(|e| CoreError::Internal(e.to_string()))?;

        match recheck {
            Ok(true) => {}
            _ => {
                let msg = format!(
                    "source file '{}' changed or is missing; returned to review",
                    it.relative_path
                );
                sqlx::query(
                    "UPDATE import_jobs SET status = 'needs_review', error = ?, updated_at = ? WHERE id = ?",
                )
                .bind(&msg)
                .bind(Utc::now().to_rfc3339())
                .bind(job_id)
                .execute(pool)
                .await?;
                return Err(CoreError::Conflict(msg));
            }
        }
    }

    sqlx::query("UPDATE import_jobs SET apply_stage = 'rechecked', updated_at = ? WHERE id = ?")
        .bind(Utc::now().to_rfc3339())
        .bind(job_id)
        .execute(pool)
        .await?;

    // Resolve final metadata & destination path per item
    let staging_dir = ctx.data_dir.join("staging").join(job_id);
    tokio::fs::create_dir_all(&staging_dir)
        .await
        .map_err(|e| CoreError::Internal(e.to_string()))?;

    let mut resolved_items: Vec<(ImportItemRow, ItemMetaSnapshot, String /* dest_rel */, PathBuf /* staged */)> =
        Vec::new();

    for it in &items {
        if it.duplicate_action == "skip" {
            continue;
        }
        let final_meta = resolve_item_metadata(it, selected_cand.as_ref(), &cand_mappings)?;
        let ext = Path::new(&it.relative_path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or(&final_meta.container);

        // Reuse previously assigned dest_relative_path on retry so we never create duplicate files!
        let dest_rel = if let Some(ref existing_dest) = it.dest_relative_path {
            existing_dest.clone()
        } else {
            let base_rel = render_path_template(
                &settings.path_template,
                &final_meta.album_artist,
                &final_meta.artist,
                &final_meta.album,
                final_meta.year,
                final_meta.disc_number,
                final_meta.track_number,
                &final_meta.title,
                ext,
            );
            dedupe_dest_path(&root_path, &base_rel)
        };

        let staged_path = staging_dir.join(format!("{}.{}", it.id, ext));

        // STEP 2: Stage copy (originals stay untouched!) + opt-in tag writing on staged copy
        if !it.placed {
            let src = PathBuf::from(&it.source_path);
            let stg = staged_path.clone();
            let do_write_tags = settings.write_tags;
            let meta_for_tags = final_meta.clone();

            tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
                std::fs::copy(&src, &stg)
                    .map_err(|e| CoreError::Internal(format!("stage copy failed: {e}")))?;
                if do_write_tags {
                    let artists_list = meta_for_tags.effective_artists();
                    let album_artists_list = meta_for_tags.effective_album_artists();
                    let spec = TagWriteSpec {
                        title: Some(meta_for_tags.title),
                        artist: Some(meta_for_tags.artist),
                        album_artist: Some(meta_for_tags.album_artist),
                        artists: Some(artists_list),
                        album_artists: Some(album_artists_list),
                        album: Some(meta_for_tags.album),
                        track_number: meta_for_tags.track_number.and_then(|n| u32::try_from(n).ok()),
                        disc_number: meta_for_tags.disc_number.and_then(|n| u32::try_from(n).ok()),
                        year: meta_for_tags.year.and_then(|y| u32::try_from(y).ok()),
                        genre: meta_for_tags.genre,
                    };
                    write_tags(&stg, &spec)?;
                }
                Ok(())
            })
            .await
            .map_err(|e| CoreError::Internal(e.to_string()))??;

            let prop_json = serde_json::to_string(&final_meta)
                .map_err(|e| CoreError::Internal(e.to_string()))?;
            sqlx::query(
                "UPDATE import_items SET staged_path = ?, dest_relative_path = ?, proposed_meta_json = ? WHERE id = ?",
            )
            .bind(staged_path.to_string_lossy().as_ref())
            .bind(&dest_rel)
            .bind(&prop_json)
            .bind(&it.id)
            .execute(pool)
            .await?;
        }

        resolved_items.push((it.clone(), final_meta, dest_rel, staged_path));
    }

    sqlx::query("UPDATE import_jobs SET apply_stage = 'staged', updated_at = ? WHERE id = ?")
        .bind(Utc::now().to_rfc3339())
        .bind(job_id)
        .execute(pool)
        .await?;

    if stop_after_stage == Some("staged") {
        sqlx::query(
            "UPDATE import_jobs SET status = 'failed', error = 'interrupted after staging', updated_at = ? WHERE id = ?",
        )
        .bind(Utc::now().to_rfc3339())
        .bind(job_id)
        .execute(pool)
        .await?;
        return Err(CoreError::Unavailable("interrupted after staging".into()));
    }

    // STEP 3: Place staged files into managed destination root
    for (it, _meta, dest_rel, staged_path) in &resolved_items {
        let dest_full = root_path.join(dest_rel);
        if it.placed && dest_full.is_file() {
            continue;
        }
        if let Some(parent) = dest_full.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| CoreError::Internal(e.to_string()))?;
        }
        let stg = staged_path.clone();
        let dst = dest_full.clone();
        tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
            if std::fs::rename(&stg, &dst).is_err() {
                std::fs::copy(&stg, &dst)
                    .map_err(|e| CoreError::Internal(format!("place file failed: {e}")))?;
                let _ = std::fs::remove_file(&stg);
            }
            Ok(())
        })
        .await
        .map_err(|e| CoreError::Internal(e.to_string()))??;

        sqlx::query("UPDATE import_items SET placed = 1 WHERE id = ?")
            .bind(&it.id)
            .execute(pool)
            .await?;
    }

    sqlx::query("UPDATE import_jobs SET apply_stage = 'files_placed', updated_at = ? WHERE id = ?")
        .bind(Utc::now().to_rfc3339())
        .bind(job_id)
        .execute(pool)
        .await?;

    if stop_after_stage == Some("files_placed") {
        sqlx::query(
            "UPDATE import_jobs SET status = 'failed', error = 'interrupted after placement', updated_at = ? WHERE id = ?",
        )
        .bind(Utc::now().to_rfc3339())
        .bind(job_id)
        .execute(pool)
        .await?;
        return Err(CoreError::Unavailable("interrupted after placement".into()));
    }

    // STEP 4: Publish completed import atomically into catalog, FTS5, and federation changelog!
    let mut published_album_id: Option<String> = None;
    let pub_now = Utc::now().to_rfc3339();

    for (it, meta, dest_rel, _) in &resolved_items {
        // Idempotency guard: if this item was already published on an earlier attempt, skip!
        if it.published_track_id.is_some() {
            continue;
        }
        let dest_full = root_path.join(dest_rel);
        let (file_size, mtime_secs, final_hash, cover_art_id) = {
            let df = dest_full.clone();
            let art_dir = ctx.artwork_dir.clone();
            let src_parent = Path::new(&it.source_path).parent().map(Path::to_path_buf);
            let (sz, mt, h, stored_art) = tokio::task::spawn_blocking(move || -> Result<_, CoreError> {
                let md = std::fs::metadata(&df)
                    .map_err(|e| CoreError::Internal(format!("stat placed file: {e}")))?;
                let mt = md
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                let h = hash_file_blake3(&df)?;
                let probed = probe_and_read_tags(&df).ok();
                let emb = probed
                    .and_then(|p| p.embedded_artwork)
                    .or_else(|| src_parent.as_deref().and_then(find_folder_cover));
                let stored = emb.and_then(|e| store_artwork(&art_dir, &e.data, Some(&e.mime_type)).ok());
                Ok((md.len() as i64, mt, h, stored))
            })
            .await
            .map_err(|e| CoreError::Internal(e.to_string()))??;
            let cov = match stored_art {
                Some(s) => Some(upsert_artwork_row(pool, &s, None, None).await?),
                None => None,
            };
            (sz, mt, h, cov)
        };

        // Handle duplicate merge if duplicate_of_track_id is present and action is keep_both/prefer_*
        if let Some(ref existing_track_id) = it.duplicate_of_track_id
            && matches!(
                it.duplicate_action.as_str(),
                "keep_both" | "prefer_existing" | "prefer_incoming"
            )
        {
            let make_primary = it.duplicate_action == "prefer_incoming";
            if make_primary {
                sqlx::query("UPDATE audio_sources SET is_primary = 0 WHERE track_id = ?")
                    .bind(existing_track_id)
                    .execute(pool)
                    .await?;
            }
            let src_id = Uuid::new_v4().to_string();
            sqlx::query(
                "INSERT INTO audio_sources
                 (id, track_id, library_id, source_kind, relative_path, file_size, mtime_secs, content_hash, codec, container, mime_type, bitrate_kbps, sample_rate, channels, duration_ms, source_version, is_primary, is_available, created_at, updated_at)
                 VALUES (?, ?, ?, 'local', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
            )
            .bind(&src_id)
            .bind(existing_track_id)
            .bind(&library.id)
            .bind(dest_rel)
            .bind(file_size)
            .bind(mtime_secs)
            .bind(&final_hash)
            .bind(&meta.codec)
            .bind(&meta.container)
            .bind(&meta.mime_type)
            .bind(meta.bitrate_kbps)
            .bind(meta.sample_rate)
            .bind(meta.channels)
            .bind(meta.duration_ms)
            .bind(&final_hash[..16.min(final_hash.len())])
            .bind(make_primary)
            .bind(&pub_now)
            .bind(&pub_now)
            .execute(pool)
            .await?;

            sqlx::query("UPDATE import_items SET published_track_id = ? WHERE id = ?")
                .bind(existing_track_id)
                .bind(&it.id)
                .execute(pool)
                .await?;
            continue;
        }

        // Otherwise publish as a new track/album (idempotently checking dest_rel first!)
        if let Some((already_tid,)) = sqlx::query_as::<_, (String,)>(
            "SELECT track_id FROM audio_sources WHERE library_id = ? AND relative_path = ? LIMIT 1",
        )
        .bind(&library.id)
        .bind(dest_rel)
        .fetch_optional(pool)
        .await?
        {
            sqlx::query("UPDATE import_items SET published_track_id = ? WHERE id = ?")
                .bind(&already_tid)
                .bind(&it.id)
                .execute(pool)
                .await?;
            continue;
        }

        let album_artist_credits = resolve_artist_credits(
            pool,
            &library.owner_instance_id,
            &meta.effective_album_artists(),
            &meta.album_artist,
            meta.musicbrainz_artist_id.as_deref(),
            cover_art_id.as_deref(),
        )
        .await?;
        let album_artist_id = album_artist_credits[0].0.clone();

        let track_artist_credits = resolve_artist_credits(
            pool,
            &library.owner_instance_id,
            &meta.effective_artists(),
            &meta.artist,
            meta.musicbrainz_artist_id.as_deref(),
            cover_art_id.as_deref(),
        )
        .await?;
        let artist_id = track_artist_credits[0].0.clone();

        let album_id = find_or_create_album(
            pool,
            &library,
            &meta.album,
            &album_artist_id,
            &meta.album_artist,
            meta.year,
            meta.genre.as_deref(),
            cover_art_id.as_deref(),
            meta.musicbrainz_album_id.as_deref(),
        )
        .await?;
        sync_album_artists(pool, &album_id, &album_artist_credits).await?;
        published_album_id = Some(album_id.clone());

        let track_id = Uuid::new_v4().to_string();
        let source_id = Uuid::new_v4().to_string();
        let src_ver = &final_hash[..16.min(final_hash.len())];

        sqlx::query(
            "INSERT INTO tracks
             (id, library_id, album_id, artist_id, artist_name, album_title, title, track_number, disc_number, year, genre, duration_ms, cover_art_id, musicbrainz_recording_id, origin_instance_id, is_available, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
        )
        .bind(&track_id)
        .bind(&library.id)
        .bind(&album_id)
        .bind(&artist_id)
        .bind(&meta.artist)
        .bind(&meta.album)
        .bind(&meta.title)
        .bind(meta.track_number)
        .bind(meta.disc_number)
        .bind(meta.year)
        .bind(&meta.genre)
        .bind(meta.duration_ms)
        .bind(&cover_art_id)
        .bind(&meta.musicbrainz_recording_id)
        .bind(&library.owner_instance_id)
        .bind(&pub_now)
        .bind(&pub_now)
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
        .bind(dest_rel)
        .bind(file_size)
        .bind(mtime_secs)
        .bind(&final_hash)
        .bind(&meta.codec)
        .bind(&meta.container)
        .bind(&meta.mime_type)
        .bind(meta.bitrate_kbps)
        .bind(meta.sample_rate)
        .bind(meta.channels)
        .bind(meta.duration_ms)
        .bind(src_ver)
        .bind(&pub_now)
        .bind(&pub_now)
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

        // Emit federation changelog so connected peers receive the newly published release!
        emit_published_changelog(
            pool,
            &library,
            &track_artist_credits,
            &album_artist_credits,
            &album_id,
            &track_id,
            meta,
            cover_art_id.as_deref(),
            file_size,
            src_ver,
            &pub_now,
        )
        .await;

        sqlx::query("UPDATE import_items SET published_track_id = ? WHERE id = ?")
            .bind(&track_id)
            .bind(&it.id)
            .execute(pool)
            .await?;
    }

    let _ = tokio::fs::remove_dir_all(&staging_dir).await;
    sqlx::query(
        "UPDATE import_jobs
         SET status = 'published', apply_stage = 'published', published_album_id = ?, error = NULL, updated_at = ?
         WHERE id = ?",
    )
    .bind(&published_album_id)
    .bind(Utc::now().to_rfc3339())
    .bind(job_id)
    .execute(pool)
    .await?;

    info!(job_id = %job_id, library_id = %library.id, "published managed import job");
    get_import_job_detail(ctx, job_id).await
}

#[allow(clippy::too_many_arguments)]
async fn emit_published_changelog(
    pool: &SqlitePool,
    library: &LibraryRow,
    track_artist_credits: &[(String, String)],
    album_artist_credits: &[(String, String)],
    album_id: &str,
    track_id: &str,
    meta: &ItemMetaSnapshot,
    cover_art_id: Option<&str>,
    file_size: i64,
    src_ver: &str,
    now: &str,
) {
    let mut emitted_artists: HashSet<&str> = HashSet::new();
    for (aid, aname) in album_artist_credits.iter().chain(track_artist_credits.iter()) {
        if !emitted_artists.insert(aid.as_str()) {
            continue;
        }
        let artist_json = serde_json::json!({
            "kind": "artist",
            "id": aid,
            "name": aname,
        })
        .to_string();
        let _ = sqlx::query(
            "INSERT INTO library_changelog (library_id, op, entity_kind, entity_id, payload_json, created_at)
             VALUES (?, 'upsert', 'artist', ?, ?, ?)",
        )
        .bind(&library.id)
        .bind(aid)
        .bind(&artist_json)
        .bind(now)
        .execute(pool)
        .await;
    }

    let release_credits: Vec<_> = album_artist_credits
        .iter()
        .map(|(aid, name)| serde_json::json!({ "artist_id": aid, "name": name, "role": "album_artist" }))
        .collect();
    let release_json = serde_json::json!({
        "kind": "release",
        "id": album_id,
        "title": meta.album,
        "credits": release_credits,
        "year": meta.year,
        "genre": meta.genre,
        "artwork_id": cover_art_id,
        "musicbrainz_release_id": meta.musicbrainz_album_id,
    })
    .to_string();
    let _ = sqlx::query(
        "INSERT INTO library_changelog (library_id, op, entity_kind, entity_id, payload_json, created_at)
         VALUES (?, 'upsert', 'release', ?, ?, ?)",
    )
    .bind(&library.id)
    .bind(album_id)
    .bind(&release_json)
    .bind(now)
    .execute(pool)
    .await;

    let track_credits: Vec<_> = track_artist_credits
        .iter()
        .map(|(aid, name)| serde_json::json!({ "artist_id": aid, "name": name, "role": "artist" }))
        .collect();
    let track_json = serde_json::json!({
        "kind": "track",
        "id": track_id,
        "title": meta.title,
        "release_id": album_id,
        "disc": meta.disc_number,
        "number": meta.track_number,
        "credits": track_credits,
        "duration_ms": meta.duration_ms,
        "genre": meta.genre,
        "artwork_id": cover_art_id,
        "musicbrainz_recording_id": meta.musicbrainz_recording_id,
        "available": true,
        "source": {
            "version": src_ver,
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
    .bind(&library.id)
    .bind(track_id)
    .bind(&track_json)
    .bind(now)
    .execute(pool)
    .await;
}

fn resolve_item_metadata(
    item: &ImportItemRow,
    selected_cand: Option<&ImportCandidateRow>,
    cand_mappings: &HashMap<String, CandidateTrackMapping>,
) -> Result<ItemMetaSnapshot, CoreError> {
    if let Some(ref prop) = item.proposed_meta_json
        && let Ok(parsed) = serde_json::from_str::<ItemMetaSnapshot>(prop)
    {
        return Ok(parsed);
    }
    let mut meta: ItemMetaSnapshot = serde_json::from_str(&item.original_meta_json)
        .map_err(|e| CoreError::Internal(e.to_string()))?;

    if let Some(cand) = selected_cand {
        meta.album = cand.release_title.clone();
        if !cand.album_artist.eq_ignore_ascii_case(&meta.album_artist) {
            meta.album_artists = split_artist_names(&cand.album_artist);
            meta.album_artist = cand.album_artist.clone();
        }
        if cand.year.is_some() {
            meta.year = cand.year;
        }
        if cand.musicbrainz_release_id.is_some() {
            meta.musicbrainz_album_id = cand.musicbrainz_release_id.clone();
        }
        if let Some(m) = cand_mappings.get(&item.id) {
            meta.title = m.title.clone();
            if !m.artist.eq_ignore_ascii_case(&meta.artist) {
                meta.artists = split_artist_names(&m.artist);
                meta.artist = m.artist.clone();
            }
            if m.track_number.is_some() {
                meta.track_number = m.track_number;
            }
            if m.disc_number.is_some() {
                meta.disc_number = m.disc_number;
            }
            if m.musicbrainz_recording_id.is_some() {
                meta.musicbrainz_recording_id = m.musicbrainz_recording_id.clone();
            }
        }
    }
    Ok(meta)
}

fn dedupe_dest_path(root: &Path, rel: &str) -> String {
    if !root.join(rel).exists() {
        return rel.to_string();
    }
    let p = Path::new(rel);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("track");
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("audio");
    let parent = p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    for i in 2..=999 {
        let candidate = if parent.is_empty() {
            format!("{stem} ({i}).{ext}")
        } else {
            format!("{parent}/{stem} ({i}).{ext}")
        };
        if !root.join(&candidate).exists() {
            return candidate;
        }
    }
    format!("{stem}-{}.{ext}", Uuid::new_v4().simple())
}

pub async fn get_import_job_row(pool: &SqlitePool, job_id: &str) -> Result<ImportJobRow, CoreError> {
    sqlx::query_as::<_, ImportJobRow>("SELECT * FROM import_jobs WHERE id = ?")
        .bind(job_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::NotFound(format!("import job '{job_id}' not found")))
}

pub async fn list_import_items(pool: &SqlitePool, job_id: &str) -> Result<Vec<ImportItemRow>, CoreError> {
    Ok(sqlx::query_as::<_, ImportItemRow>(
        "SELECT * FROM import_items WHERE job_id = ? ORDER BY COALESCE(mapped_track_index, 9999) ASC, relative_path ASC",
    )
    .bind(job_id)
    .fetch_all(pool)
    .await?)
}

pub async fn list_import_candidates(
    pool: &SqlitePool,
    job_id: &str,
) -> Result<Vec<ImportCandidateRow>, CoreError> {
    Ok(sqlx::query_as::<_, ImportCandidateRow>(
        "SELECT * FROM import_candidates WHERE job_id = ? ORDER BY distance ASC",
    )
    .bind(job_id)
    .fetch_all(pool)
    .await?)
}

pub async fn get_import_job_summary(
    pool: &SqlitePool,
    job_id: &str,
) -> Result<ImportJobSummary, CoreError> {
    let job = get_import_job_row(pool, job_id).await?;
    let library_name: String = sqlx::query_scalar("SELECT name FROM libraries WHERE id = ?")
        .bind(&job.library_id)
        .fetch_optional(pool)
        .await?
        .unwrap_or_else(|| "Unknown library".into());
    let uploader_username: Option<String> = match job.uploader_user_id {
        Some(ref uid) => sqlx::query_scalar("SELECT username FROM users WHERE id = ?")
            .bind(uid)
            .fetch_optional(pool)
            .await?,
        None => None,
    };
    let (track_count, duplicate_count): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), SUM(CASE WHEN duplicate_kind != 'none' THEN 1 ELSE 0 END) FROM import_items WHERE job_id = ?",
    )
    .bind(job_id)
    .fetch_one(pool)
    .await?;
    let (candidate_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM import_candidates WHERE job_id = ?")
            .bind(job_id)
            .fetch_one(pool)
            .await?;

    Ok(ImportJobSummary {
        job,
        library_name,
        uploader_username,
        track_count,
        duplicate_count,
        candidate_count,
    })
}

pub async fn list_import_jobs_for_libraries(
    pool: &SqlitePool,
    library_ids: &[String],
    status_filter: Option<&str>,
) -> Result<Vec<ImportJobSummary>, CoreError> {
    if library_ids.is_empty() {
        return Ok(Vec::new());
    }
    let ph = std::iter::repeat_n("?", library_ids.len())
        .collect::<Vec<_>>()
        .join(",");
    let sql = if status_filter.is_some() {
        format!(
            "SELECT id FROM import_jobs WHERE library_id IN ({ph}) AND status = ? ORDER BY created_at DESC LIMIT 100"
        )
    } else {
        format!(
            "SELECT id FROM import_jobs WHERE library_id IN ({ph}) ORDER BY created_at DESC LIMIT 100"
        )
    };
    let mut q = sqlx::query_scalar::<_, String>(&sql);
    for lid in library_ids {
        q = q.bind(lid);
    }
    if let Some(st) = status_filter {
        q = q.bind(st);
    }
    let ids = q.fetch_all(pool).await?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        out.push(get_import_job_summary(pool, &id).await?);
    }
    Ok(out)
}

pub async fn get_import_job_detail(
    ctx: &CoreContext,
    job_id: &str,
) -> Result<ImportJobDetail, CoreError> {
    let pool = ctx.db.pool();
    let summary = get_import_job_summary(pool, job_id).await?;
    let settings =
        get_or_default_managed_settings(pool, &ctx.data_dir, &summary.job.library_id).await?;
    let raw_items = list_import_items(pool, job_id).await?;
    let candidates = list_import_candidates(pool, job_id).await?;

    let selected_cand = summary
        .job
        .selected_candidate_id
        .as_deref()
        .and_then(|cid| candidates.iter().find(|c| c.id == cid));
    let cand_mappings: HashMap<String, CandidateTrackMapping> = selected_cand
        .and_then(|c| serde_json::from_str::<Vec<CandidateTrackMapping>>(&c.track_mappings_json).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|m| (m.item_id.clone(), m))
        .collect();

    let mut items = Vec::with_capacity(raw_items.len());
    for it in raw_items {
        let original_meta: ItemMetaSnapshot = serde_json::from_str(&it.original_meta_json)
            .map_err(|e| CoreError::Internal(e.to_string()))?;
        let eff_meta = resolve_item_metadata(&it, selected_cand, &cand_mappings)?;
        let ext = Path::new(&it.relative_path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or(&eff_meta.container);
        let preview_dest_path = it.dest_relative_path.clone().unwrap_or_else(|| {
            render_path_template(
                &settings.path_template,
                &eff_meta.album_artist,
                &eff_meta.artist,
                &eff_meta.album,
                eff_meta.year,
                eff_meta.disc_number,
                eff_meta.track_number,
                &eff_meta.title,
                ext,
            )
        });

        let duplicate_track = if let Some(ref dup_id) = it.duplicate_of_track_id {
            sqlx::query_as::<_, TrackView>(
                "SELECT
                    t.id, t.library_id, t.album_id, t.artist_id,
                    COALESCE(ov.artist_name, t.artist_name) AS artist_name,
                    COALESCE(ov.album_title, t.album_title) AS album_title,
                    COALESCE(ov.title, t.title) AS title,
                    COALESCE(ov.track_number, t.track_number) AS track_number,
                    COALESCE(ov.disc_number, t.disc_number) AS disc_number,
                    COALESCE(ov.year, t.year) AS year,
                    COALESCE(ov.genre, t.genre) AS genre,
                    t.duration_ms, t.cover_art_id, t.musicbrainz_recording_id,
                    t.origin_instance_id, t.remote_id, t.is_available, t.created_at,
                    s.id AS source_id, s.source_kind, s.file_size, s.codec, s.container,
                    s.mime_type, s.bitrate_kbps, s.sample_rate, s.channels, s.relative_path
                 FROM tracks t
                 LEFT JOIN track_overrides ov ON ov.track_id = t.id
                 LEFT JOIN audio_sources s ON s.track_id = t.id AND s.is_primary = 1
                 WHERE t.id = ? LIMIT 1",
            )
            .bind(dup_id)
            .fetch_optional(pool)
            .await?
        } else {
            None
        };

        items.push(ImportItemDetail {
            item: it,
            original_meta,
            duplicate_track,
            preview_dest_path,
        });
    }

    Ok(ImportJobDetail {
        summary,
        settings,
        items,
        candidates,
    })
}
