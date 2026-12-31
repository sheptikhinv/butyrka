PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS federation_invitations (
    invite_id TEXT PRIMARY KEY,
    secret_sha256 TEXT NOT NULL,
    offers_json TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('pending', 'consumed', 'cancelled', 'expired')) DEFAULT 'pending',
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS federation_peers (
    connection_id TEXT PRIMARY KEY,
    peer_instance_id TEXT NOT NULL,
    peer_name TEXT NOT NULL,
    base_url TEXT NOT NULL,
    public_key_b64 TEXT NOT NULL,
    fingerprint_sha256 TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('active', 'revoked')) DEFAULT 'active',
    last_contact_at TEXT,
    last_latency_ms INTEGER,
    last_grant_revision INTEGER NOT NULL DEFAULT 0,
    outbound_grant_revision INTEGER NOT NULL DEFAULT 1,
    last_error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_federation_peers_active_instance
    ON federation_peers(peer_instance_id)
    WHERE status = 'active';

CREATE TABLE IF NOT EXISTS federation_outbound_grants (
    grant_id TEXT PRIMARY KEY,
    connection_id TEXT NOT NULL REFERENCES federation_peers(connection_id) ON DELETE CASCADE,
    library_id TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    cache_policy TEXT NOT NULL CHECK (cache_policy IN ('deny', 'bounded')) DEFAULT 'deny',
    status TEXT NOT NULL CHECK (status IN ('active', 'revoked')) DEFAULT 'active',
    created_at TEXT NOT NULL,
    revoked_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_fed_out_grants_conn ON federation_outbound_grants(connection_id, status);
CREATE INDEX IF NOT EXISTS idx_fed_out_grants_lib ON federation_outbound_grants(library_id, status);

CREATE TABLE IF NOT EXISTS federation_inbound_grants (
    grant_id TEXT PRIMARY KEY,
    connection_id TEXT NOT NULL REFERENCES federation_peers(connection_id) ON DELETE CASCADE,
    peer_instance_id TEXT NOT NULL,
    remote_library_id TEXT NOT NULL,
    local_library_id TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    library_name TEXT NOT NULL,
    cache_policy TEXT NOT NULL CHECK (cache_policy IN ('deny', 'bounded')) DEFAULT 'deny',
    status TEXT NOT NULL CHECK (status IN ('active', 'revoked')) DEFAULT 'active',
    sync_cursor INTEGER NOT NULL DEFAULT 0,
    last_synced_at TEXT,
    last_error TEXT,
    created_at TEXT NOT NULL,
    revoked_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_fed_in_grants_conn ON federation_inbound_grants(connection_id, status);
CREATE INDEX IF NOT EXISTS idx_fed_in_grants_local_lib ON federation_inbound_grants(local_library_id);

CREATE TABLE IF NOT EXISTS federation_replay_nonces (
    sender_instance_id TEXT NOT NULL,
    connection_id TEXT NOT NULL,
    nonce TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (sender_instance_id, connection_id, nonce)
);
CREATE INDEX IF NOT EXISTS idx_fed_replay_expires ON federation_replay_nonces(expires_at);

CREATE TABLE IF NOT EXISTS library_changelog (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    library_id TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    op TEXT NOT NULL CHECK (op IN ('upsert', 'delete')),
    entity_kind TEXT NOT NULL CHECK (entity_kind IN ('artist', 'artwork', 'release', 'track')),
    entity_id TEXT NOT NULL,
    payload_json TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_library_changelog_lib_seq ON library_changelog(library_id, seq);

CREATE TABLE IF NOT EXISTS federation_cache_entries (
    connection_id TEXT NOT NULL,
    grant_id TEXT NOT NULL,
    remote_track_id TEXT NOT NULL,
    source_version TEXT NOT NULL,
    local_library_id TEXT NOT NULL,
    file_path TEXT NOT NULL,
    total_size INTEGER NOT NULL,
    mime_type TEXT NOT NULL,
    intervals_json TEXT NOT NULL DEFAULT '[]',
    is_complete INTEGER NOT NULL DEFAULT 0,
    bytes_on_disk INTEGER NOT NULL DEFAULT 0,
    last_accessed_at TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (connection_id, grant_id, remote_track_id, source_version)
);
CREATE INDEX IF NOT EXISTS idx_fed_cache_grant ON federation_cache_entries(grant_id);
CREATE INDEX IF NOT EXISTS idx_fed_cache_lru ON federation_cache_entries(last_accessed_at ASC);

CREATE TABLE IF NOT EXISTS federation_runtime_config (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    cache_max_bytes INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL
);
