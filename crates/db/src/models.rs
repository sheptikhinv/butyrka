use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct InstanceSettings {
    pub id: i64,
    pub instance_id: String,
    pub server_name: String,
    pub secret_key_hex: String,
    pub signing_private_key_b64: String,
    pub signing_public_key_b64: String,
    pub registration_open: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserRole {
    Admin,
    Curator,
    Listener,
}

impl UserRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            UserRole::Admin => "admin",
            UserRole::Curator => "curator",
            UserRole::Listener => "listener",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "admin" => UserRole::Admin,
            "curator" => UserRole::Curator,
            _ => UserRole::Listener,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct UserRow {
    pub id: String,
    pub username: String,
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub role: String,
    #[serde(skip_serializing)]
    pub password_hash: String,
    #[serde(skip_serializing)]
    pub subsonic_secret_enc: String,
    pub is_active: bool,
    pub created_at: String,
    pub updated_at: String,
}

impl UserRow {
    pub fn parsed_role(&self) -> UserRole {
        UserRole::from_db(&self.role)
    }

    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct LibraryRow {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub root_path: Option<String>,
    pub owner_instance_id: String,
    pub remote_library_id: Option<String>,
    pub is_available: bool,
    pub last_scanned_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct LibraryAccessRow {
    pub library_id: String,
    pub user_id: String,
    pub can_curate: bool,
    pub can_delete_originals: bool,
    pub granted_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ArtworkRow {
    pub id: String,
    pub content_hash: String,
    pub mime_type: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub file_path: String,
    pub origin_instance_id: Option<String>,
    pub remote_artwork_id: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ArtistRow {
    pub id: String,
    pub name: String,
    pub sort_name: String,
    pub musicbrainz_id: Option<String>,
    pub cover_art_id: Option<String>,
    pub origin_instance_id: String,
    pub remote_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct AlbumRow {
    pub id: String,
    pub library_id: String,
    pub title: String,
    pub sort_title: String,
    pub album_artist_id: Option<String>,
    pub album_artist_name: String,
    pub year: Option<i64>,
    pub genre: Option<String>,
    pub cover_art_id: Option<String>,
    pub musicbrainz_id: Option<String>,
    pub origin_instance_id: String,
    pub remote_id: Option<String>,
    pub is_available: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct TrackRow {
    pub id: String,
    pub library_id: String,
    pub album_id: Option<String>,
    pub artist_id: Option<String>,
    pub artist_name: String,
    pub album_title: String,
    pub title: String,
    pub track_number: Option<i64>,
    pub disc_number: Option<i64>,
    pub year: Option<i64>,
    pub genre: Option<String>,
    pub duration_ms: i64,
    pub cover_art_id: Option<String>,
    pub musicbrainz_recording_id: Option<String>,
    pub origin_instance_id: String,
    pub remote_id: Option<String>,
    pub is_available: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Resolved track view combining scanned metadata with curator overrides and primary audio source.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct TrackView {
    pub id: String,
    pub library_id: String,
    pub album_id: Option<String>,
    pub artist_id: Option<String>,
    pub artist_name: String,
    pub album_title: String,
    pub title: String,
    pub track_number: Option<i64>,
    pub disc_number: Option<i64>,
    pub year: Option<i64>,
    pub genre: Option<String>,
    pub duration_ms: i64,
    pub cover_art_id: Option<String>,
    pub musicbrainz_recording_id: Option<String>,
    pub origin_instance_id: String,
    pub remote_id: Option<String>,
    pub is_available: bool,
    pub created_at: String,
    pub source_id: Option<String>,
    pub source_kind: Option<String>,
    pub file_size: Option<i64>,
    pub codec: Option<String>,
    pub container: Option<String>,
    pub mime_type: Option<String>,
    pub bitrate_kbps: Option<i64>,
    pub sample_rate: Option<i64>,
    pub channels: Option<i64>,
    pub relative_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct AudioSourceRow {
    pub id: String,
    pub track_id: String,
    pub library_id: String,
    pub source_kind: String,
    pub relative_path: Option<String>,
    pub file_size: i64,
    pub mtime_secs: i64,
    pub content_hash: Option<String>,
    pub codec: String,
    pub container: String,
    pub mime_type: String,
    pub bitrate_kbps: Option<i64>,
    pub sample_rate: Option<i64>,
    pub channels: Option<i64>,
    pub duration_ms: i64,
    pub peer_id: Option<String>,
    pub remote_track_id: Option<String>,
    pub source_version: String,
    pub is_primary: bool,
    pub is_available: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct PlaylistRow {
    pub id: String,
    pub user_id: String,
    pub name: String,
    pub comment: Option<String>,
    pub is_public: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ScanJobRow {
    pub id: String,
    pub library_id: String,
    pub status: String,
    pub files_discovered: i64,
    pub files_scanned: i64,
    pub tracks_added: i64,
    pub tracks_updated: i64,
    pub tracks_missing: i64,
    pub error: Option<String>,
    pub started_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct PlayHistoryRow {
    pub id: String,
    pub user_id: String,
    pub track_id: String,
    pub source_id: Option<String>,
    pub client_name: Option<String>,
    pub played_duration_ms: Option<i64>,
    pub played_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct GenreCount {
    pub name: String,
    pub song_count: i64,
    pub album_count: i64,
}
