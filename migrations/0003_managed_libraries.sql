PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS managed_library_settings (
    library_id TEXT PRIMARY KEY REFERENCES libraries(id) ON DELETE CASCADE,
    inbox_path TEXT,
    path_template TEXT NOT NULL DEFAULT '{album_artist}/{year} - {album}/{track} - {title}.{ext}',
    write_tags INTEGER NOT NULL DEFAULT 0,
    enable_metadata_worker INTEGER NOT NULL DEFAULT 0,
    enable_chroma INTEGER NOT NULL DEFAULT 0,
    auto_accept_max_distance REAL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS import_jobs (
    id TEXT PRIMARY KEY,
    library_id TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    uploader_user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    group_name TEXT NOT NULL,
    source_dir TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN (
        'uploading', 'queued', 'inspecting', 'matching',
        'needs_review', 'applying', 'published', 'skipped', 'failed'
    )) DEFAULT 'queued',
    apply_stage TEXT CHECK (apply_stage IS NULL OR apply_stage IN (
        'rechecked', 'staged', 'files_placed', 'published'
    )),
    decision_revision INTEGER NOT NULL DEFAULT 1,
    selected_candidate_id TEXT,
    decision_mode TEXT CHECK (decision_mode IS NULL OR decision_mode IN (
        'candidate', 'manual', 'as_is', 'skip'
    )),
    manual_draft_json TEXT,
    worker_recommendation TEXT,
    published_album_id TEXT,
    error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_import_jobs_library_status ON import_jobs(library_id, status, created_at DESC);

CREATE TABLE IF NOT EXISTS import_items (
    id TEXT PRIMARY KEY,
    job_id TEXT NOT NULL REFERENCES import_jobs(id) ON DELETE CASCADE,
    relative_path TEXT NOT NULL,
    source_path TEXT NOT NULL,
    file_size INTEGER NOT NULL,
    mtime_secs INTEGER NOT NULL DEFAULT 0,
    content_hash TEXT NOT NULL,
    original_meta_json TEXT NOT NULL,
    duplicate_of_track_id TEXT,
    duplicate_kind TEXT NOT NULL DEFAULT 'none' CHECK (duplicate_kind IN ('none', 'exact_hash', 'recording_match')),
    duplicate_action TEXT NOT NULL DEFAULT 'keep_both' CHECK (duplicate_action IN ('keep_both', 'prefer_existing', 'prefer_incoming', 'skip')),
    mapped_track_index INTEGER,
    proposed_meta_json TEXT,
    staged_path TEXT,
    dest_relative_path TEXT,
    placed INTEGER NOT NULL DEFAULT 0,
    published_track_id TEXT
);
CREATE INDEX IF NOT EXISTS idx_import_items_job ON import_items(job_id);
CREATE INDEX IF NOT EXISTS idx_import_items_hash ON import_items(content_hash);

CREATE TABLE IF NOT EXISTS import_candidates (
    id TEXT PRIMARY KEY,
    job_id TEXT NOT NULL REFERENCES import_jobs(id) ON DELETE CASCADE,
    source TEXT NOT NULL,
    distance REAL NOT NULL,
    recommendation TEXT NOT NULL CHECK (recommendation IN ('strong', 'medium', 'low', 'none')),
    release_title TEXT NOT NULL,
    album_artist TEXT NOT NULL,
    year INTEGER,
    country TEXT,
    edition TEXT,
    medium TEXT,
    musicbrainz_release_id TEXT,
    missing_tracks_count INTEGER NOT NULL DEFAULT 0,
    extra_tracks_count INTEGER NOT NULL DEFAULT 0,
    track_mappings_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_import_candidates_job_dist ON import_candidates(job_id, distance ASC);
