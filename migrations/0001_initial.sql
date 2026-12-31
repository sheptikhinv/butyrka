PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS instance_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    instance_id TEXT NOT NULL,
    server_name TEXT NOT NULL,
    secret_key_hex TEXT NOT NULL,
    signing_private_key_b64 TEXT NOT NULL,
    signing_public_key_b64 TEXT NOT NULL,
    registration_open INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL UNIQUE COLLATE NOCASE,
    display_name TEXT,
    email TEXT,
    role TEXT NOT NULL CHECK (role IN ('admin', 'curator', 'listener')),
    password_hash TEXT NOT NULL,
    subsonic_secret_enc TEXT NOT NULL,
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL UNIQUE,
    expires_at TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);
CREATE INDEX IF NOT EXISTS idx_sessions_expires ON sessions(expires_at);

CREATE TABLE IF NOT EXISTS libraries (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('external', 'managed', 'remote')) DEFAULT 'external',
    root_path TEXT,
    owner_instance_id TEXT NOT NULL,
    remote_library_id TEXT,
    is_available INTEGER NOT NULL DEFAULT 1,
    last_scanned_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_libraries_owner ON libraries(owner_instance_id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_libraries_remote_unique
    ON libraries(owner_instance_id, remote_library_id)
    WHERE remote_library_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS library_access (
    library_id TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    can_curate INTEGER NOT NULL DEFAULT 0,
    can_delete_originals INTEGER NOT NULL DEFAULT 0,
    granted_at TEXT NOT NULL,
    PRIMARY KEY (library_id, user_id)
);
CREATE INDEX IF NOT EXISTS idx_library_access_user ON library_access(user_id);

CREATE TABLE IF NOT EXISTS artworks (
    id TEXT PRIMARY KEY,
    content_hash TEXT NOT NULL UNIQUE,
    mime_type TEXT NOT NULL,
    width INTEGER,
    height INTEGER,
    file_path TEXT NOT NULL,
    origin_instance_id TEXT,
    remote_artwork_id TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_artworks_remote
    ON artworks(origin_instance_id, remote_artwork_id)
    WHERE remote_artwork_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS artists (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    sort_name TEXT NOT NULL,
    musicbrainz_id TEXT,
    cover_art_id TEXT REFERENCES artworks(id) ON DELETE SET NULL,
    origin_instance_id TEXT NOT NULL,
    remote_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_artists_name ON artists(name COLLATE NOCASE);
CREATE UNIQUE INDEX IF NOT EXISTS idx_artists_origin_remote
    ON artists(origin_instance_id, remote_id)
    WHERE remote_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS albums (
    id TEXT PRIMARY KEY,
    library_id TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    sort_title TEXT NOT NULL,
    album_artist_id TEXT REFERENCES artists(id) ON DELETE SET NULL,
    album_artist_name TEXT NOT NULL,
    year INTEGER,
    genre TEXT,
    cover_art_id TEXT REFERENCES artworks(id) ON DELETE SET NULL,
    musicbrainz_id TEXT,
    origin_instance_id TEXT NOT NULL,
    remote_id TEXT,
    is_available INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_albums_library ON albums(library_id);
CREATE INDEX IF NOT EXISTS idx_albums_artist ON albums(album_artist_id);
CREATE INDEX IF NOT EXISTS idx_albums_title ON albums(title COLLATE NOCASE);
CREATE UNIQUE INDEX IF NOT EXISTS idx_albums_origin_remote
    ON albums(origin_instance_id, remote_id)
    WHERE remote_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS album_artists (
    album_id TEXT NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
    artist_id TEXT NOT NULL REFERENCES artists(id) ON DELETE CASCADE,
    role TEXT NOT NULL DEFAULT 'artist',
    position INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (album_id, artist_id, role)
);

CREATE TABLE IF NOT EXISTS tracks (
    id TEXT PRIMARY KEY,
    library_id TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    album_id TEXT REFERENCES albums(id) ON DELETE SET NULL,
    artist_id TEXT REFERENCES artists(id) ON DELETE SET NULL,
    artist_name TEXT NOT NULL,
    album_title TEXT NOT NULL,
    title TEXT NOT NULL,
    track_number INTEGER,
    disc_number INTEGER,
    year INTEGER,
    genre TEXT,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    cover_art_id TEXT REFERENCES artworks(id) ON DELETE SET NULL,
    musicbrainz_recording_id TEXT,
    origin_instance_id TEXT NOT NULL,
    remote_id TEXT,
    is_available INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_tracks_library ON tracks(library_id);
CREATE INDEX IF NOT EXISTS idx_tracks_album ON tracks(album_id);
CREATE INDEX IF NOT EXISTS idx_tracks_artist ON tracks(artist_id);
CREATE INDEX IF NOT EXISTS idx_tracks_genre ON tracks(genre COLLATE NOCASE);
CREATE UNIQUE INDEX IF NOT EXISTS idx_tracks_origin_remote
    ON tracks(origin_instance_id, remote_id)
    WHERE remote_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS track_artists (
    track_id TEXT NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    artist_id TEXT NOT NULL REFERENCES artists(id) ON DELETE CASCADE,
    role TEXT NOT NULL DEFAULT 'artist',
    position INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (track_id, artist_id, role)
);

CREATE TABLE IF NOT EXISTS track_overrides (
    track_id TEXT PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    title TEXT,
    artist_name TEXT,
    album_title TEXT,
    track_number INTEGER,
    disc_number INTEGER,
    year INTEGER,
    genre TEXT,
    updated_by TEXT REFERENCES users(id) ON DELETE SET NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS audio_sources (
    id TEXT PRIMARY KEY,
    track_id TEXT NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    library_id TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    source_kind TEXT NOT NULL CHECK (source_kind IN ('local', 'remote')),
    relative_path TEXT,
    file_size INTEGER NOT NULL DEFAULT 0,
    mtime_secs INTEGER NOT NULL DEFAULT 0,
    content_hash TEXT,
    codec TEXT NOT NULL DEFAULT 'unknown',
    container TEXT NOT NULL DEFAULT 'unknown',
    mime_type TEXT NOT NULL DEFAULT 'application/octet-stream',
    bitrate_kbps INTEGER,
    sample_rate INTEGER,
    channels INTEGER,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    peer_id TEXT,
    remote_track_id TEXT,
    source_version TEXT NOT NULL DEFAULT '1',
    is_primary INTEGER NOT NULL DEFAULT 1,
    is_available INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sources_track ON audio_sources(track_id);
CREATE INDEX IF NOT EXISTS idx_sources_library_path ON audio_sources(library_id, relative_path);
CREATE INDEX IF NOT EXISTS idx_sources_hash ON audio_sources(content_hash);
CREATE INDEX IF NOT EXISTS idx_sources_peer_remote ON audio_sources(peer_id, remote_track_id);

CREATE TABLE IF NOT EXISTS playlists (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    comment TEXT,
    is_public INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_playlists_user ON playlists(user_id);

CREATE TABLE IF NOT EXISTS playlist_tracks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    playlist_id TEXT NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    track_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    added_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_playlist_tracks_playlist ON playlist_tracks(playlist_id, position);
CREATE INDEX IF NOT EXISTS idx_playlist_tracks_track ON playlist_tracks(track_id);

CREATE TABLE IF NOT EXISTS favorites (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    item_type TEXT NOT NULL CHECK (item_type IN ('track', 'album', 'artist')),
    item_id TEXT NOT NULL,
    starred_at TEXT NOT NULL,
    PRIMARY KEY (user_id, item_type, item_id)
);
CREATE INDEX IF NOT EXISTS idx_favorites_user_type ON favorites(user_id, item_type);

CREATE TABLE IF NOT EXISTS play_history (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    track_id TEXT NOT NULL,
    source_id TEXT,
    client_name TEXT,
    played_duration_ms INTEGER,
    played_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_play_history_user_time ON play_history(user_id, played_at DESC);
CREATE INDEX IF NOT EXISTS idx_play_history_track ON play_history(track_id);

CREATE TABLE IF NOT EXISTS play_queues (
    user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    current_track_id TEXT,
    position_ms INTEGER NOT NULL DEFAULT 0,
    track_ids_json TEXT NOT NULL DEFAULT '[]',
    changed_by TEXT,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS scan_jobs (
    id TEXT PRIMARY KEY,
    library_id TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    status TEXT NOT NULL CHECK (status IN ('queued', 'running', 'completed', 'failed')),
    files_discovered INTEGER NOT NULL DEFAULT 0,
    files_scanned INTEGER NOT NULL DEFAULT 0,
    tracks_added INTEGER NOT NULL DEFAULT 0,
    tracks_updated INTEGER NOT NULL DEFAULT 0,
    tracks_missing INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    started_at TEXT NOT NULL,
    finished_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_scan_jobs_library ON scan_jobs(library_id, started_at DESC);

-- Full-text search indexes (unicode61 + trigram for CJK/Cyrillic/mixed substring matching)
CREATE VIRTUAL TABLE IF NOT EXISTS tracks_fts USING fts5(
    track_id UNINDEXED,
    library_id UNINDEXED,
    title,
    artist_name,
    album_title,
    genre,
    search_norm,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE VIRTUAL TABLE IF NOT EXISTS tracks_fts_trigram USING fts5(
    track_id UNINDEXED,
    library_id UNINDEXED,
    search_text,
    tokenize = 'trigram'
);
