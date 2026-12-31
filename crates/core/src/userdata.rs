use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use uuid::Uuid;

use butyrka_db::models::{PlayHistoryRow, PlaylistRow, TrackView, UserRow};

use crate::catalog::{
    get_artist_for_user, get_tracks_by_ids_for_user, list_albums_for_user, AlbumWithCounts,
    ArtistWithCounts,
};
use crate::error::CoreError;
use crate::permissions::accessible_library_ids;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistSummary {
    #[serde(flatten)]
    pub playlist: PlaylistRow,
    pub owner_username: String,
    pub song_count: i64,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistDetail {
    pub summary: PlaylistSummary,
    pub tracks: Vec<TrackView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StarredItems {
    pub artists: Vec<ArtistWithCounts>,
    pub albums: Vec<AlbumWithCounts>,
    pub tracks: Vec<TrackView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayQueueState {
    pub current_track_id: Option<String>,
    pub position_ms: i64,
    pub tracks: Vec<TrackView>,
    pub changed_by: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogStats {
    pub library_count: i64,
    pub artist_count: i64,
    pub album_count: i64,
    pub track_count: i64,
    pub playlist_count: i64,
    pub play_count: i64,
    pub total_duration_ms: i64,
    pub total_size_bytes: i64,
}

pub async fn list_playlists(
    pool: &SqlitePool,
    user: &UserRow,
) -> Result<Vec<PlaylistSummary>, CoreError> {
    let rows = sqlx::query_as::<_, PlaylistRow>(
        "SELECT * FROM playlists WHERE user_id = ? OR is_public = 1 ORDER BY updated_at DESC",
    )
    .bind(&user.id)
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for pl in rows {
        out.push(summarize_playlist(pool, pl).await?);
    }
    Ok(out)
}

async fn summarize_playlist(
    pool: &SqlitePool,
    playlist: PlaylistRow,
) -> Result<PlaylistSummary, CoreError> {
    let owner_username: String =
        sqlx::query_scalar("SELECT username FROM users WHERE id = ?")
            .bind(&playlist.user_id)
            .fetch_optional(pool)
            .await?
            .unwrap_or_else(|| "unknown".into());
    let (song_count, duration_ms): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(pt.id), COALESCE(SUM(t.duration_ms), 0)
         FROM playlist_tracks pt
         LEFT JOIN tracks t ON t.id = pt.track_id
         WHERE pt.playlist_id = ?",
    )
    .bind(&playlist.id)
    .fetch_one(pool)
    .await?;

    Ok(PlaylistSummary {
        playlist,
        owner_username,
        song_count,
        duration_ms,
    })
}

pub async fn get_playlist(
    pool: &SqlitePool,
    user: &UserRow,
    playlist_id: &str,
) -> Result<PlaylistDetail, CoreError> {
    let playlist = sqlx::query_as::<_, PlaylistRow>(
        "SELECT * FROM playlists WHERE id = ? AND (user_id = ? OR is_public = 1)",
    )
    .bind(playlist_id)
    .bind(&user.id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| CoreError::NotFound(format!("playlist '{playlist_id}' not found")))?;

    let track_ids: Vec<String> = sqlx::query_scalar(
        "SELECT track_id FROM playlist_tracks WHERE playlist_id = ? ORDER BY position ASC, id ASC",
    )
    .bind(playlist_id)
    .fetch_all(pool)
    .await?;

    // Preserves order and repeated entries, while filtering to user's permitted libraries
    let tracks = get_tracks_by_ids_for_user(pool, user, &track_ids).await?;
    let summary = summarize_playlist(pool, playlist).await?;
    Ok(PlaylistDetail { summary, tracks })
}

pub async fn create_playlist(
    pool: &SqlitePool,
    user: &UserRow,
    name: &str,
    comment: Option<&str>,
    is_public: bool,
    song_ids: &[String],
) -> Result<PlaylistDetail, CoreError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CoreError::InvalidInput("playlist name cannot be empty".into()));
    }
    let id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO playlists (id, user_id, name, comment, is_public, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(name)
    .bind(comment)
    .bind(is_public)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    for (pos, tid) in song_ids.iter().enumerate() {
        sqlx::query(
            "INSERT INTO playlist_tracks (playlist_id, track_id, position, added_at) VALUES (?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(tid)
        .bind(pos as i64)
        .bind(&now)
        .execute(pool)
        .await?;
    }

    get_playlist(pool, user, &id).await
}

pub async fn replace_playlist_songs(
    pool: &SqlitePool,
    user: &UserRow,
    playlist_id: &str,
    name: Option<&str>,
    song_ids: &[String],
) -> Result<PlaylistDetail, CoreError> {
    let pl = sqlx::query_as::<_, PlaylistRow>("SELECT * FROM playlists WHERE id = ?")
        .bind(playlist_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::NotFound(format!("playlist '{playlist_id}' not found")))?;
    if pl.user_id != user.id && !user.is_admin() {
        return Err(CoreError::Forbidden("cannot modify another user's playlist".into()));
    }

    let now = Utc::now().to_rfc3339();
    if let Some(new_name) = name.map(str::trim).filter(|s| !s.is_empty()) {
        sqlx::query("UPDATE playlists SET name = ?, updated_at = ? WHERE id = ?")
            .bind(new_name)
            .bind(&now)
            .bind(playlist_id)
            .execute(pool)
            .await?;
    } else {
        sqlx::query("UPDATE playlists SET updated_at = ? WHERE id = ?")
            .bind(&now)
            .bind(playlist_id)
            .execute(pool)
            .await?;
    }

    sqlx::query("DELETE FROM playlist_tracks WHERE playlist_id = ?")
        .bind(playlist_id)
        .execute(pool)
        .await?;

    for (pos, tid) in song_ids.iter().enumerate() {
        sqlx::query(
            "INSERT INTO playlist_tracks (playlist_id, track_id, position, added_at) VALUES (?, ?, ?, ?)",
        )
        .bind(playlist_id)
        .bind(tid)
        .bind(pos as i64)
        .bind(&now)
        .execute(pool)
        .await?;
    }

    get_playlist(pool, user, playlist_id).await
}

#[allow(clippy::too_many_arguments)]
pub async fn update_playlist(
    pool: &SqlitePool,
    user: &UserRow,
    playlist_id: &str,
    name: Option<&str>,
    comment: Option<&str>,
    is_public: Option<bool>,
    songs_to_add: &[String],
    indexes_to_remove: &[usize],
) -> Result<PlaylistDetail, CoreError> {
    let pl = sqlx::query_as::<_, PlaylistRow>("SELECT * FROM playlists WHERE id = ?")
        .bind(playlist_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::NotFound(format!("playlist '{playlist_id}' not found")))?;
    if pl.user_id != user.id && !user.is_admin() {
        return Err(CoreError::Forbidden("cannot modify another user's playlist".into()));
    }

    let now = Utc::now().to_rfc3339();
    sqlx::query(
        "UPDATE playlists
         SET name = COALESCE(?, name),
             comment = COALESCE(?, comment),
             is_public = COALESCE(?, is_public),
             updated_at = ?
         WHERE id = ?",
    )
    .bind(name.map(str::trim).filter(|s| !s.is_empty()))
    .bind(comment)
    .bind(is_public)
    .bind(&now)
    .bind(playlist_id)
    .execute(pool)
    .await?;

    if !indexes_to_remove.is_empty() || !songs_to_add.is_empty() {
        let mut current: Vec<String> = sqlx::query_scalar(
            "SELECT track_id FROM playlist_tracks WHERE playlist_id = ? ORDER BY position ASC, id ASC",
        )
        .bind(playlist_id)
        .fetch_all(pool)
        .await?;

        let remove_set: std::collections::HashSet<usize> =
            indexes_to_remove.iter().copied().collect();
        current = current
            .into_iter()
            .enumerate()
            .filter(|(idx, _)| !remove_set.contains(idx))
            .map(|(_, tid)| tid)
            .collect();
        current.extend(songs_to_add.iter().cloned());

        sqlx::query("DELETE FROM playlist_tracks WHERE playlist_id = ?")
            .bind(playlist_id)
            .execute(pool)
            .await?;
        for (pos, tid) in current.iter().enumerate() {
            sqlx::query(
                "INSERT INTO playlist_tracks (playlist_id, track_id, position, added_at) VALUES (?, ?, ?, ?)",
            )
            .bind(playlist_id)
            .bind(tid)
            .bind(pos as i64)
            .bind(&now)
            .execute(pool)
            .await?;
        }
    }

    get_playlist(pool, user, playlist_id).await
}

pub async fn delete_playlist(
    pool: &SqlitePool,
    user: &UserRow,
    playlist_id: &str,
) -> Result<(), CoreError> {
    let pl = sqlx::query_as::<_, PlaylistRow>("SELECT * FROM playlists WHERE id = ?")
        .bind(playlist_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::NotFound(format!("playlist '{playlist_id}' not found")))?;
    if pl.user_id != user.id && !user.is_admin() {
        return Err(CoreError::Forbidden("cannot delete another user's playlist".into()));
    }
    sqlx::query("DELETE FROM playlists WHERE id = ?")
        .bind(playlist_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn star_items(
    pool: &SqlitePool,
    user: &UserRow,
    track_ids: &[String],
    album_ids: &[String],
    artist_ids: &[String],
) -> Result<(), CoreError> {
    let now = Utc::now().to_rfc3339();
    for id in track_ids {
        sqlx::query(
            "INSERT OR IGNORE INTO favorites (user_id, item_type, item_id, starred_at) VALUES (?, 'track', ?, ?)",
        )
        .bind(&user.id)
        .bind(id)
        .bind(&now)
        .execute(pool)
        .await?;
    }
    for id in album_ids {
        sqlx::query(
            "INSERT OR IGNORE INTO favorites (user_id, item_type, item_id, starred_at) VALUES (?, 'album', ?, ?)",
        )
        .bind(&user.id)
        .bind(id)
        .bind(&now)
        .execute(pool)
        .await?;
    }
    for id in artist_ids {
        sqlx::query(
            "INSERT OR IGNORE INTO favorites (user_id, item_type, item_id, starred_at) VALUES (?, 'artist', ?, ?)",
        )
        .bind(&user.id)
        .bind(id)
        .bind(&now)
        .execute(pool)
        .await?;
    }
    Ok(())
}

pub async fn unstar_items(
    pool: &SqlitePool,
    user: &UserRow,
    track_ids: &[String],
    album_ids: &[String],
    artist_ids: &[String],
) -> Result<(), CoreError> {
    for id in track_ids {
        sqlx::query("DELETE FROM favorites WHERE user_id = ? AND item_type = 'track' AND item_id = ?")
            .bind(&user.id)
            .bind(id)
            .execute(pool)
            .await?;
    }
    for id in album_ids {
        sqlx::query("DELETE FROM favorites WHERE user_id = ? AND item_type = 'album' AND item_id = ?")
            .bind(&user.id)
            .bind(id)
            .execute(pool)
            .await?;
    }
    for id in artist_ids {
        sqlx::query("DELETE FROM favorites WHERE user_id = ? AND item_type = 'artist' AND item_id = ?")
            .bind(&user.id)
            .bind(id)
            .execute(pool)
            .await?;
    }
    Ok(())
}

pub async fn get_starred_items(
    pool: &SqlitePool,
    user: &UserRow,
    library_id: Option<&str>,
) -> Result<StarredItems, CoreError> {
    let track_ids: Vec<String> = sqlx::query_scalar(
        "SELECT item_id FROM favorites WHERE user_id = ? AND item_type = 'track' ORDER BY starred_at DESC",
    )
    .bind(&user.id)
    .fetch_all(pool)
    .await?;
    let mut tracks = get_tracks_by_ids_for_user(pool, user, &track_ids).await?;
    if let Some(lid) = library_id {
        tracks.retain(|t| t.library_id == lid);
    }

    let albums = list_albums_for_user(pool, user, "starred", 500, 0, None, None, None, library_id).await?;

    let artist_ids: Vec<String> = sqlx::query_scalar(
        "SELECT item_id FROM favorites WHERE user_id = ? AND item_type = 'artist' ORDER BY starred_at DESC",
    )
    .bind(&user.id)
    .fetch_all(pool)
    .await?;
    let mut artists = Vec::new();
    for aid in artist_ids {
        if let Ok((ar, _)) = get_artist_for_user(pool, user, &aid).await {
            artists.push(ar);
        }
    }

    Ok(StarredItems {
        artists,
        albums,
        tracks,
    })
}

pub async fn record_play(
    pool: &SqlitePool,
    user: &UserRow,
    track_id: &str,
    client_name: Option<&str>,
    played_duration_ms: Option<i64>,
    played_at: Option<&str>,
) -> Result<PlayHistoryRow, CoreError> {
    // Verify access to the track
    let allowed = accessible_library_ids(pool, user).await?;
    if allowed.is_empty() {
        return Err(CoreError::Forbidden("no library access".into()));
    }
    let track_lib: Option<String> =
        sqlx::query_scalar("SELECT library_id FROM tracks WHERE id = ?")
            .bind(track_id)
            .fetch_optional(pool)
            .await?;
    let Some(lib_id) = track_lib else {
        return Err(CoreError::NotFound(format!("track '{track_id}' not found")));
    };
    if !allowed.iter().any(|l| l == &lib_id) {
        return Err(CoreError::Forbidden("track not accessible".into()));
    }

    let source_id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM audio_sources WHERE track_id = ? ORDER BY is_primary DESC LIMIT 1",
    )
    .bind(track_id)
    .fetch_optional(pool)
    .await?;

    let id = Uuid::new_v4().to_string();
    let ts = played_at
        .map(str::to_string)
        .unwrap_or_else(|| Utc::now().to_rfc3339());

    sqlx::query(
        "INSERT INTO play_history (id, user_id, track_id, source_id, client_name, played_duration_ms, played_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(track_id)
    .bind(&source_id)
    .bind(client_name)
    .bind(played_duration_ms)
    .bind(&ts)
    .execute(pool)
    .await?;

    Ok(PlayHistoryRow {
        id,
        user_id: user.id.clone(),
        track_id: track_id.to_string(),
        source_id,
        client_name: client_name.map(str::to_string),
        played_duration_ms,
        played_at: ts,
    })
}

pub async fn list_recent_plays(
    pool: &SqlitePool,
    user: &UserRow,
    limit: i64,
) -> Result<Vec<PlayHistoryRow>, CoreError> {
    Ok(sqlx::query_as::<_, PlayHistoryRow>(
        "SELECT * FROM play_history WHERE user_id = ? ORDER BY played_at DESC LIMIT ?",
    )
    .bind(&user.id)
    .bind(limit.clamp(1, 200))
    .fetch_all(pool)
    .await?)
}

pub async fn save_play_queue(
    pool: &SqlitePool,
    user: &UserRow,
    track_ids: &[String],
    current_track_id: Option<&str>,
    position_ms: i64,
    changed_by: Option<&str>,
) -> Result<(), CoreError> {
    let now = Utc::now().to_rfc3339();
    let json = serde_json::to_string(track_ids)
        .map_err(|e| CoreError::Internal(format!("serialize queue error: {e}")))?;
    sqlx::query(
        "INSERT INTO play_queues (user_id, current_track_id, position_ms, track_ids_json, changed_by, updated_at)
         VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT(user_id) DO UPDATE SET
           current_track_id = excluded.current_track_id,
           position_ms = excluded.position_ms,
           track_ids_json = excluded.track_ids_json,
           changed_by = excluded.changed_by,
           updated_at = excluded.updated_at",
    )
    .bind(&user.id)
    .bind(current_track_id)
    .bind(position_ms)
    .bind(&json)
    .bind(changed_by)
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn get_play_queue(
    pool: &SqlitePool,
    user: &UserRow,
) -> Result<Option<PlayQueueState>, CoreError> {
    type PlayQueueRow = (Option<String>, i64, String, Option<String>, String);
    let row: Option<PlayQueueRow> = sqlx::query_as(
        "SELECT current_track_id, position_ms, track_ids_json, changed_by, updated_at
         FROM play_queues WHERE user_id = ?",
    )
    .bind(&user.id)
    .fetch_optional(pool)
    .await?;

    let Some((current_track_id, position_ms, track_ids_json, changed_by, updated_at)) = row else {
        return Ok(None);
    };
    let track_ids: Vec<String> = serde_json::from_str(&track_ids_json).unwrap_or_default();
    let tracks = get_tracks_by_ids_for_user(pool, user, &track_ids).await?;
    Ok(Some(PlayQueueState {
        current_track_id,
        position_ms,
        tracks,
        changed_by,
        updated_at,
    }))
}

pub async fn get_catalog_stats(
    pool: &SqlitePool,
    user: &UserRow,
) -> Result<CatalogStats, CoreError> {
    let allowed = accessible_library_ids(pool, user).await?;
    if allowed.is_empty() {
        return Ok(CatalogStats {
            library_count: 0,
            artist_count: 0,
            album_count: 0,
            track_count: 0,
            playlist_count: 0,
            play_count: 0,
            total_duration_ms: 0,
            total_size_bytes: 0,
        });
    }
    let lib_ph = std::iter::repeat_n("?", allowed.len()).collect::<Vec<_>>().join(",");

    let (track_count, total_duration_ms): (i64, i64) = {
        let sql = format!(
            "SELECT COUNT(*), COALESCE(SUM(duration_ms), 0) FROM tracks WHERE library_id IN ({lib_ph}) AND is_available = 1"
        );
        let mut q = sqlx::query_as(&sql);
        for lib in &allowed {
            q = q.bind(lib);
        }
        q.fetch_one(pool).await?
    };

    let (album_count,): (i64,) = {
        let sql = format!(
            "SELECT COUNT(*) FROM albums WHERE library_id IN ({lib_ph}) AND is_available = 1"
        );
        let mut q = sqlx::query_as(&sql);
        for lib in &allowed {
            q = q.bind(lib);
        }
        q.fetch_one(pool).await?
    };

    let (artist_count,): (i64,) = {
        let sql = format!(
            "SELECT COUNT(DISTINCT artist_id) FROM (
                 SELECT artist_id FROM tracks WHERE library_id IN ({lib_ph}) AND is_available = 1 AND artist_id IS NOT NULL
                 UNION
                 SELECT ta.artist_id FROM track_artists ta
                 JOIN tracks t ON t.id = ta.track_id
                 WHERE t.library_id IN ({lib_ph}) AND t.is_available = 1
                 UNION
                 SELECT album_artist_id AS artist_id FROM albums WHERE library_id IN ({lib_ph}) AND is_available = 1 AND album_artist_id IS NOT NULL
                 UNION
                 SELECT aa.artist_id FROM album_artists aa
                 JOIN albums al ON al.id = aa.album_id
                 WHERE al.library_id IN ({lib_ph}) AND al.is_available = 1
             )"
        );
        let mut q = sqlx::query_as(&sql);
        for _ in 0..4 {
            for lib in &allowed {
                q = q.bind(lib);
            }
        }
        q.fetch_one(pool).await?
    };

    let (total_size_bytes,): (i64,) = {
        let sql = format!(
            "SELECT COALESCE(SUM(file_size), 0) FROM audio_sources WHERE library_id IN ({lib_ph}) AND is_available = 1"
        );
        let mut q = sqlx::query_as(&sql);
        for lib in &allowed {
            q = q.bind(lib);
        }
        q.fetch_one(pool).await?
    };

    let (playlist_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM playlists WHERE user_id = ? OR is_public = 1")
            .bind(&user.id)
            .fetch_one(pool)
            .await?;

    let (play_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM play_history WHERE user_id = ?")
            .bind(&user.id)
            .fetch_one(pool)
            .await?;

    Ok(CatalogStats {
        library_count: allowed.len() as i64,
        artist_count,
        album_count,
        track_count,
        playlist_count,
        play_count,
        total_duration_ms,
        total_size_bytes,
    })
}
