use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerIdentity {
    pub instance_id: String,
    pub name: String,
    pub base_url: String,
    pub public_key: String, // unpadded base64url of 32 bytes
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrantOffer {
    pub grant_id: String,
    pub library_id: String,
    pub name: String,
    pub cache: String, // "deny" | "bounded"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvitePayload {
    pub invite_id: String,
    pub issuer: PeerIdentity,
    pub expires_at: i64,
    pub offers: Vec<GrantOffer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecodedInvite {
    pub payload: InvitePayload,
    pub secret_b64u: String,
    pub fingerprint_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcceptInviteBody {
    pub invite_id: String,
    pub secret: String,
    pub peer: PeerIdentity,
    #[serde(default)]
    pub reciprocal: Vec<GrantOffer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PingLibraryGrant {
    pub grant_id: String,
    pub library_id: String,
    pub name: String,
    pub cache: String,
    pub cursor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PingResponse {
    pub instance_id: String,
    pub connection_id: String,
    pub name: String,
    pub grant_revision: String,
    pub libraries: Vec<PingLibraryGrant>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogCredit {
    pub artist_id: String,
    pub name: String,
    pub role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackSourceExport {
    pub version: String,
    pub codec: String,
    pub mime: String,
    pub bitrate_kbps: Option<i64>,
    pub size_bytes: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum CatalogRecord {
    Artist {
        id: String,
        name: String,
    },
    Artwork {
        id: String,
        mime: String,
    },
    Release {
        id: String,
        title: String,
        credits: Vec<CatalogCredit>,
        year: Option<i64>,
        genre: Option<String>,
        artwork_id: Option<String>,
        musicbrainz_release_id: Option<String>,
    },
    Track {
        id: String,
        title: String,
        release_id: Option<String>,
        disc: Option<i64>,
        number: Option<i64>,
        credits: Vec<CatalogCredit>,
        duration_ms: i64,
        genre: Option<String>,
        artwork_id: Option<String>,
        musicbrainz_recording_id: Option<String>,
        available: bool,
        source: TrackSourceExport,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotResponse {
    pub library_id: String,
    pub grant_id: String,
    pub cursor: String,
    pub records: Vec<CatalogRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteRef {
    pub kind: String,
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeGroup {
    pub cursor: String,
    pub upserts: Vec<CatalogRecord>,
    pub deletes: Vec<DeleteRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangesResponse {
    pub library_id: String,
    pub grant_id: String,
    pub changes: Vec<ChangeGroup>,
    pub next_cursor: String,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrantCheckItem {
    pub library_id: String,
    pub grant_id: String,
    pub track_id: String,
    pub source_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrantCheckRequest {
    pub checks: Vec<GrantCheckItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrantCheckResult {
    pub status: String, // "allowed" | "denied" | "stale" | "unavailable"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrantCheckResponse {
    pub results: Vec<GrantCheckResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevokeRequest {
    pub scope: String, // "grants" | "connection"
    pub grant_revision: Option<String>,
    #[serde(default)]
    pub grant_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct PeerRow {
    pub connection_id: String,
    pub peer_instance_id: String,
    pub peer_name: String,
    pub base_url: String,
    pub public_key_b64: String,
    pub fingerprint_sha256: String,
    pub status: String,
    pub last_contact_at: Option<String>,
    pub last_latency_ms: Option<i64>,
    pub last_grant_revision: i64,
    pub outbound_grant_revision: i64,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct OutboundGrantRow {
    pub grant_id: String,
    pub connection_id: String,
    pub library_id: String,
    pub cache_policy: String,
    pub status: String,
    pub created_at: String,
    pub revoked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct InboundGrantRow {
    pub grant_id: String,
    pub connection_id: String,
    pub peer_instance_id: String,
    pub remote_library_id: String,
    pub local_library_id: String,
    pub library_name: String,
    pub cache_policy: String,
    pub status: String,
    pub sync_cursor: i64,
    pub last_synced_at: Option<String>,
    pub last_error: Option<String>,
    pub created_at: String,
    pub revoked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct InvitationRow {
    pub invite_id: String,
    #[serde(skip_serializing)]
    pub secret_sha256: String,
    pub offers_json: String,
    pub expires_at: i64,
    pub status: String,
    pub created_at: String,
}
