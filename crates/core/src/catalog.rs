use std::path::PathBuf;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use uuid::Uuid;

use butyrka_db::models::{
    AlbumRow, ArtistRow, ArtworkRow, AudioSourceRow, GenreCount, LibraryRow, TrackView, UserRow,
};
use butyrka_db::search::{delete_library_fts, search_track_ids};

use crate::error::CoreError;
use crate::permissions::accessible_library_ids;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryWithCounts {
    #[serde(flatten)]
    pub library: LibraryRow,
    pub track_count: i64,
    pub album_count: i64,
    pub artist_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlbumWithCounts {
    #[serde(flatten)]
    pub album: AlbumRow,
    pub song_count: i64,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtistWithCounts {
    #[serde(flatten)]
    pub artist: ArtistRow,
    pub album_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResults {
    pub artists: Vec<ArtistWithCounts>,
    pub albums: Vec<AlbumWithCounts>,
    pub tracks: Vec<TrackView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PlayableSource {
    Local {
        track: TrackView,
        source: AudioSourceRow,
        full_path: PathBuf,
    },
    Remote {
        track: TrackView,
        source: AudioSourceRow,
        peer_id: String,
        remote_track_id: String,
    },
}

const TRACK_VIEW_SELECT: &str = "
    SELECT
        t.id,
        t.library_id,
        t.album_id,
        t.artist_id,
        COALESCE(ov.artist_name, t.artist_name) AS artist_name,
        COALESCE(ov.album_title, t.album_title) AS album_title,
        COALESCE(ov.title, t.title) AS title,
        COALESCE(ov.track_number, t.track_number) AS track_number,
        COALESCE(ov.disc_number, t.disc_number) AS disc_number,
        COALESCE(ov.year, t.year) AS year,
        COALESCE(ov.genre, t.genre) AS genre,
        t.duration_ms,
        t.cover_art_id,
        t.musicbrainz_recording_id,
        t.origin_instance_id,
        t.remote_id,
        t.is_available,
        t.created_at,
        s.id AS source_id,
        s.source_kind,
        s.file_size,
        s.codec,
        s.container,
        s.mime_type,
        s.bitrate_kbps,
        s.sample_rate,
        s.channels,
        s.relative_path
    FROM tracks t
    LEFT JOIN track_overrides ov ON ov.track_id = t.id
    LEFT JOIN audio_sources s ON s.track_id = t.id AND s.is_primary = 1
";

fn filter_allowed(allowed: Vec<String>, requested_lib: Option<&str>) -> Vec<String> {
    match requested_lib {
        Some(id) => allowed.into_iter().filter(|a| a == id).collect(),
        None => allowed,
    }
}

pub async fn create_library(
    pool: &SqlitePool,
    owner_instance_id: &str,
    name: &str,
    kind: &str,
    root_path: Option<&str>,
) -> Result<LibraryRow, CoreError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CoreError::InvalidInput("library name cannot be empty".into()));
    }
    if !matches!(kind, "external" | "managed") {
        return Err(CoreError::InvalidInput(
            "library kind must be 'external' or 'managed'".into(),
        ));
    }
    let root = root_path
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CoreError::InvalidInput("root_path is required".into()))?;

    let id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO libraries (id, name, kind, root_path, owner_instance_id, is_available, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, 1, ?, ?)",
    )
    .bind(&id)
    .bind(name)
    .bind(kind)
    .bind(root)
    .bind(owner_instance_id)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    get_library_by_id(pool, &id).await
}

pub async fn get_library_by_id(pool: &SqlitePool, id: &str) -> Result<LibraryRow, CoreError> {
    sqlx::query_as::<_, LibraryRow>("SELECT * FROM libraries WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::NotFound(format!("library '{id}' not found")))
}

pub async fn update_library(
    pool: &SqlitePool,
    id: &str,
    name: Option<&str>,
    root_path: Option<&str>,
) -> Result<LibraryRow, CoreError> {
    let existing = get_library_by_id(pool, id).await?;
    let next_name = name.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&existing.name);
    let next_root = root_path.or(existing.root_path.as_deref());
    let now = Utc::now().to_rfc3339();
    sqlx::query("UPDATE libraries SET name = ?, root_path = ?, updated_at = ? WHERE id = ?")
        .bind(next_name)
        .bind(next_root)
        .bind(&now)
        .bind(id)
        .execute(pool)
        .await?;
    get_library_by_id(pool, id).await
}

pub async fn delete_library(pool: &SqlitePool, id: &str) -> Result<(), CoreError> {
    delete_library_fts(pool, id).await?;
    sqlx::query("DELETE FROM libraries WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn list_libraries_for_user(
    pool: &SqlitePool,
    user: &UserRow,
) -> Result<Vec<LibraryWithCounts>, CoreError> {
    let allowed = accessible_library_ids(pool, user).await?;
    if allowed.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = std::iter::repeat_n("?", allowed.len()).collect::<Vec<_>>().join(",");
    let sql = format!("SELECT * FROM libraries WHERE id IN ({placeholders}) ORDER BY name ASC");
    let mut q = sqlx::query_as::<_, LibraryRow>(&sql);
    for id in &allowed {
        q = q.bind(id);
    }
    let libs = q.fetch_all(pool).await?;

    let mut out = Vec::with_capacity(libs.len());
    for lib in libs {
        let (track_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM tracks WHERE library_id = ? AND is_available = 1")
                .bind(&lib.id)
                .fetch_one(pool)
                .await?;
        let (album_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM albums WHERE library_id = ? AND is_available = 1")
                .bind(&lib.id)
                .fetch_one(pool)
                .await?;
        let (artist_count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(DISTINCT artist_id) FROM (
                 SELECT artist_id FROM tracks WHERE library_id = ? AND is_available = 1 AND artist_id IS NOT NULL
                 UNION
                 SELECT ta.artist_id FROM track_artists ta
                 JOIN tracks t ON t.id = ta.track_id
                 WHERE t.library_id = ? AND t.is_available = 1
                 UNION
                 SELECT album_artist_id AS artist_id FROM albums WHERE library_id = ? AND is_available = 1 AND album_artist_id IS NOT NULL
                 UNION
                 SELECT aa.artist_id FROM album_artists aa
                 JOIN albums al ON al.id = aa.album_id
                 WHERE al.library_id = ? AND al.is_available = 1
             )",
        )
        .bind(&lib.id)
        .bind(&lib.id)
        .bind(&lib.id)
        .bind(&lib.id)
        .fetch_one(pool)
        .await?;
        out.push(LibraryWithCounts {
            library: lib,
            track_count,
            album_count,
            artist_count,
        });
    }
    Ok(out)
}

pub async fn get_track_for_user(
    pool: &SqlitePool,
    user: &UserRow,
    track_id: &str,
) -> Result<TrackView, CoreError> {
    let allowed = accessible_library_ids(pool, user).await?;
    if allowed.is_empty() {
        return Err(CoreError::Forbidden("no library access".into()));
    }
    let placeholders = std::iter::repeat_n("?", allowed.len()).collect::<Vec<_>>().join(",");
    let sql = format!(
        "{TRACK_VIEW_SELECT} WHERE t.id = ? AND t.library_id IN ({placeholders}) LIMIT 1"
    );
    let mut q = sqlx::query_as::<_, TrackView>(&sql).bind(track_id);
    for id in &allowed {
        q = q.bind(id);
    }
    q.fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::NotFound(format!("track '{track_id}' not found")))
}

pub async fn get_tracks_by_ids_for_user(
    pool: &SqlitePool,
    user: &UserRow,
    track_ids: &[String],
) -> Result<Vec<TrackView>, CoreError> {
    if track_ids.is_empty() {
        return Ok(Vec::new());
    }
    let allowed = accessible_library_ids(pool, user).await?;
    if allowed.is_empty() {
        return Ok(Vec::new());
    }

    let id_ph = std::iter::repeat_n("?", track_ids.len()).collect::<Vec<_>>().join(",");
    let lib_ph = std::iter::repeat_n("?", allowed.len()).collect::<Vec<_>>().join(",");
    let sql = format!(
        "{TRACK_VIEW_SELECT} WHERE t.id IN ({id_ph}) AND t.library_id IN ({lib_ph})"
    );
    let mut q = sqlx::query_as::<_, TrackView>(&sql);
    for tid in track_ids {
        q = q.bind(tid);
    }
    for lib in &allowed {
        q = q.bind(lib);
    }
    let rows = q.fetch_all(pool).await?;
    let map: std::collections::HashMap<String, TrackView> =
        rows.into_iter().map(|t| (t.id.clone(), t)).collect();
    // Preserve input ordering and repeated IDs
    let mut ordered = Vec::with_capacity(track_ids.len());
    for tid in track_ids {
        if let Some(t) = map.get(tid) {
            ordered.push(t.clone());
        }
    }
    Ok(ordered)
}

pub async fn get_album_for_user(
    pool: &SqlitePool,
    user: &UserRow,
    album_id: &str,
) -> Result<(AlbumWithCounts, Vec<TrackView>), CoreError> {
    let allowed = accessible_library_ids(pool, user).await?;
    if allowed.is_empty() {
        return Err(CoreError::Forbidden("no library access".into()));
    }
    let lib_ph = std::iter::repeat_n("?", allowed.len()).collect::<Vec<_>>().join(",");
    let sql = format!("SELECT * FROM albums WHERE id = ? AND library_id IN ({lib_ph})");
    let mut q = sqlx::query_as::<_, AlbumRow>(&sql).bind(album_id);
    for lib in &allowed {
        q = q.bind(lib);
    }
    let album = q
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::NotFound(format!("album '{album_id}' not found")))?;

    let tracks_sql = format!(
        "{TRACK_VIEW_SELECT}
         WHERE t.album_id = ? AND t.library_id IN ({lib_ph}) AND t.is_available = 1
         ORDER BY COALESCE(ov.disc_number, t.disc_number, 1) ASC,
                  COALESCE(ov.track_number, t.track_number, 9999) ASC,
                  COALESCE(ov.title, t.title) COLLATE NOCASE ASC"
    );
    let mut tq = sqlx::query_as::<_, TrackView>(&tracks_sql).bind(album_id);
    for lib in &allowed {
        tq = tq.bind(lib);
    }
    let tracks = tq.fetch_all(pool).await?;
    let song_count = tracks.len() as i64;
    let duration_ms: i64 = tracks.iter().map(|t| t.duration_ms).sum();

    Ok((
        AlbumWithCounts {
            album,
            song_count,
            duration_ms,
        },
        tracks,
    ))
}

#[allow(clippy::too_many_arguments)]
pub async fn list_albums_for_user(
    pool: &SqlitePool,
    user: &UserRow,
    list_type: &str,
    size: i64,
    offset: i64,
    from_year: Option<i64>,
    to_year: Option<i64>,
    genre: Option<&str>,
    library_id: Option<&str>,
) -> Result<Vec<AlbumWithCounts>, CoreError> {
    let allowed = filter_allowed(accessible_library_ids(pool, user).await?, library_id);
    if allowed.is_empty() {
        return Ok(Vec::new());
    }
    let size = size.clamp(1, 500);
    let offset = offset.max(0);
    let lib_ph = std::iter::repeat_n("?", allowed.len()).collect::<Vec<_>>().join(",");

    let mut extra_where = String::new();
    let mut extra_joins = String::new();
    let order_by = match list_type {
        "newest" => "a.created_at DESC",
        "recent" => {
            extra_joins.push_str(
                " LEFT JOIN (SELECT t.album_id, MAX(ph.played_at) AS last_played
                             FROM play_history ph JOIN tracks t ON t.id = ph.track_id
                             WHERE ph.user_id = ? GROUP BY t.album_id) rp ON rp.album_id = a.id ",
            );
            "rp.last_played DESC, a.created_at DESC"
        }
        "frequent" => {
            extra_joins.push_str(
                " LEFT JOIN (SELECT t.album_id, COUNT(*) AS play_cnt
                             FROM play_history ph JOIN tracks t ON t.id = ph.track_id
                             WHERE ph.user_id = ? GROUP BY t.album_id) fp ON fp.album_id = a.id ",
            );
            "COALESCE(fp.play_cnt, 0) DESC, a.title COLLATE NOCASE ASC"
        }
        "starred" => {
            extra_joins.push_str(
                " JOIN favorites fav ON fav.item_type = 'album' AND fav.item_id = a.id AND fav.user_id = ? ",
            );
            "fav.starred_at DESC"
        }
        "random" => "RANDOM()",
        "alphabeticalByArtist" => "a.album_artist_name COLLATE NOCASE ASC, a.sort_title ASC",
        "byYear" => {
            extra_where.push_str(" AND a.year IS NOT NULL AND a.year BETWEEN ? AND ? ");
            if from_year.unwrap_or(0) > to_year.unwrap_or(9999) {
                "a.year DESC, a.sort_title ASC"
            } else {
                "a.year ASC, a.sort_title ASC"
            }
        }
        "byGenre" => {
            extra_where.push_str(" AND a.genre = ? COLLATE NOCASE ");
            "a.sort_title ASC"
        }
        _ => "a.sort_title ASC",
    };

    let sql = format!(
        "SELECT a.* FROM albums a
         {extra_joins}
         WHERE a.library_id IN ({lib_ph}) AND a.is_available = 1
         {extra_where}
         ORDER BY {order_by}
         LIMIT ? OFFSET ?"
    );

    let mut q = sqlx::query_as::<_, AlbumRow>(&sql);
    if matches!(list_type, "recent" | "frequent" | "starred") {
        q = q.bind(&user.id);
    }
    for lib in &allowed {
        q = q.bind(lib);
    }
    if list_type == "byYear" {
        let a = from_year.unwrap_or(0);
        let b = to_year.unwrap_or(9999);
        q = q.bind(a.min(b)).bind(a.max(b));
    } else if list_type == "byGenre" {
        q = q.bind(genre.unwrap_or(""));
    }
    q = q.bind(size).bind(offset);

    let albums = q.fetch_all(pool).await?;
    hydrate_album_counts(pool, albums).await
}

async fn hydrate_album_counts(
    pool: &SqlitePool,
    albums: Vec<AlbumRow>,
) -> Result<Vec<AlbumWithCounts>, CoreError> {
    let mut out = Vec::with_capacity(albums.len());
    for album in albums {
        let (song_count, duration_ms): (i64, i64) = sqlx::query_as(
            "SELECT COUNT(*), COALESCE(SUM(duration_ms), 0) FROM tracks WHERE album_id = ? AND is_available = 1",
        )
        .bind(&album.id)
        .fetch_one(pool)
        .await?;
        out.push(AlbumWithCounts {
            album,
            song_count,
            duration_ms,
        });
    }
    Ok(out)
}

async fn count_albums_for_artist(
    pool: &SqlitePool,
    artist_id: &str,
    allowed: &[String],
) -> Result<i64, CoreError> {
    let lib_ph = std::iter::repeat_n("?", allowed.len()).collect::<Vec<_>>().join(",");
    let cnt_sql = format!(
        "SELECT COUNT(DISTINCT al.id) FROM albums al
         WHERE al.library_id IN ({lib_ph}) AND al.is_available = 1
           AND (
               al.album_artist_id = ?
               OR EXISTS (SELECT 1 FROM album_artists aa WHERE aa.album_id = al.id AND aa.artist_id = ?)
               OR EXISTS (
                   SELECT 1 FROM tracks t
                   WHERE t.album_id = al.id AND t.is_available = 1
                     AND (
                         t.artist_id = ?
                         OR EXISTS (SELECT 1 FROM track_artists ta WHERE ta.track_id = t.id AND ta.artist_id = ?)
                     )
               )
           )"
    );
    let mut cq = sqlx::query_as::<_, (i64,)>(&cnt_sql);
    for lib in allowed {
        cq = cq.bind(lib);
    }
    let (album_count,) = cq
        .bind(artist_id)
        .bind(artist_id)
        .bind(artist_id)
        .bind(artist_id)
        .fetch_one(pool)
        .await?;
    Ok(album_count)
}

pub async fn list_artists_for_user(
    pool: &SqlitePool,
    user: &UserRow,
    library_id: Option<&str>,
) -> Result<Vec<ArtistWithCounts>, CoreError> {
    let allowed = filter_allowed(accessible_library_ids(pool, user).await?, library_id);
    if allowed.is_empty() {
        return Ok(Vec::new());
    }
    let lib_ph = std::iter::repeat_n("?", allowed.len()).collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT ar.* FROM artists ar
         WHERE EXISTS (
             SELECT 1 FROM albums al
             WHERE al.library_id IN ({lib_ph}) AND al.is_available = 1
               AND (
                   al.album_artist_id = ar.id
                   OR EXISTS (SELECT 1 FROM album_artists aa WHERE aa.album_id = al.id AND aa.artist_id = ar.id)
               )
         )
         OR EXISTS (
             SELECT 1 FROM tracks t
             WHERE t.library_id IN ({lib_ph}) AND t.is_available = 1
               AND (
                   t.artist_id = ar.id
                   OR EXISTS (SELECT 1 FROM track_artists ta WHERE ta.track_id = t.id AND ta.artist_id = ar.id)
               )
         )
         ORDER BY ar.sort_name ASC"
    );
    let mut q = sqlx::query_as::<_, ArtistRow>(&sql);
    for lib in &allowed {
        q = q.bind(lib);
    }
    for lib in &allowed {
        q = q.bind(lib);
    }
    let artists = q.fetch_all(pool).await?;

    let mut out = Vec::with_capacity(artists.len());
    for artist in artists {
        let album_count = count_albums_for_artist(pool, &artist.id, &allowed).await?;
        out.push(ArtistWithCounts { artist, album_count });
    }
    Ok(out)
}

pub async fn get_artist_for_user(
    pool: &SqlitePool,
    user: &UserRow,
    artist_id: &str,
) -> Result<(ArtistWithCounts, Vec<AlbumWithCounts>), CoreError> {
    let allowed = accessible_library_ids(pool, user).await?;
    if allowed.is_empty() {
        return Err(CoreError::Forbidden("no library access".into()));
    }
    let lib_ph = std::iter::repeat_n("?", allowed.len()).collect::<Vec<_>>().join(",");
    let artist = sqlx::query_as::<_, ArtistRow>("SELECT * FROM artists WHERE id = ?")
        .bind(artist_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::NotFound(format!("artist '{artist_id}' not found")))?;

    let alb_sql = format!(
        "SELECT al.* FROM albums al
         WHERE al.library_id IN ({lib_ph}) AND al.is_available = 1
           AND (
               al.album_artist_id = ?
               OR EXISTS (SELECT 1 FROM album_artists aa WHERE aa.album_id = al.id AND aa.artist_id = ?)
               OR EXISTS (
                   SELECT 1 FROM tracks t
                   WHERE t.album_id = al.id AND t.is_available = 1
                     AND (
                         t.artist_id = ?
                         OR EXISTS (SELECT 1 FROM track_artists ta WHERE ta.track_id = t.id AND ta.artist_id = ?)
                     )
               )
           )
         ORDER BY
           CASE
             WHEN al.album_artist_id = ?
               OR EXISTS (SELECT 1 FROM album_artists aa WHERE aa.album_id = al.id AND aa.artist_id = ?)
             THEN 0 ELSE 1
           END ASC,
           COALESCE(al.year, 9999) ASC,
           al.sort_title ASC"
    );
    let mut aq = sqlx::query_as::<_, AlbumRow>(&alb_sql);
    for lib in &allowed {
        aq = aq.bind(lib);
    }
    let albums = hydrate_album_counts(
        pool,
        aq.bind(artist_id)
            .bind(artist_id)
            .bind(artist_id)
            .bind(artist_id)
            .bind(artist_id)
            .bind(artist_id)
            .fetch_all(pool)
            .await?,
    )
    .await?;

    // Check if artist is visible in at least one accessible album or track
    if albums.is_empty() {
        let tr_sql = format!(
            "SELECT 1 FROM tracks t
             WHERE t.library_id IN ({lib_ph}) AND t.is_available = 1
               AND (
                   t.artist_id = ?
                   OR EXISTS (SELECT 1 FROM track_artists ta WHERE ta.track_id = t.id AND ta.artist_id = ?)
               )
             LIMIT 1"
        );
        let mut tq = sqlx::query_as::<_, (i64,)>(&tr_sql);
        for lib in &allowed {
            tq = tq.bind(lib);
        }
        if tq.bind(artist_id).bind(artist_id).fetch_optional(pool).await?.is_none() {
            return Err(CoreError::NotFound(format!("artist '{artist_id}' not found")));
        }
    }

    let album_count = albums.len() as i64;
    Ok((ArtistWithCounts { artist, album_count }, albums))
}

pub async fn list_genres_for_user(
    pool: &SqlitePool,
    user: &UserRow,
) -> Result<Vec<GenreCount>, CoreError> {
    let allowed = accessible_library_ids(pool, user).await?;
    if allowed.is_empty() {
        return Ok(Vec::new());
    }
    let lib_ph = std::iter::repeat_n("?", allowed.len()).collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT
            COALESCE(ov.genre, t.genre) AS name,
            COUNT(*) AS song_count,
            COUNT(DISTINCT t.album_id) AS album_count
         FROM tracks t
         LEFT JOIN track_overrides ov ON ov.track_id = t.id
         WHERE t.library_id IN ({lib_ph})
           AND t.is_available = 1
           AND COALESCE(ov.genre, t.genre) IS NOT NULL
           AND TRIM(COALESCE(ov.genre, t.genre)) != ''
         GROUP BY LOWER(COALESCE(ov.genre, t.genre))
         ORDER BY song_count DESC, name COLLATE NOCASE ASC"
    );
    let mut q = sqlx::query_as::<_, GenreCount>(&sql);
    for lib in &allowed {
        q = q.bind(lib);
    }
    Ok(q.fetch_all(pool).await?)
}

pub async fn get_random_songs_for_user(
    pool: &SqlitePool,
    user: &UserRow,
    size: i64,
    genre: Option<&str>,
    from_year: Option<i64>,
    to_year: Option<i64>,
    library_id: Option<&str>,
) -> Result<Vec<TrackView>, CoreError> {
    let allowed = filter_allowed(accessible_library_ids(pool, user).await?, library_id);
    if allowed.is_empty() {
        return Ok(Vec::new());
    }
    let size = size.clamp(1, 500);
    let lib_ph = std::iter::repeat_n("?", allowed.len()).collect::<Vec<_>>().join(",");

    let mut extra = String::new();
    if genre.is_some() {
        extra.push_str(" AND COALESCE(ov.genre, t.genre) = ? COLLATE NOCASE");
    }
    if from_year.is_some() {
        extra.push_str(" AND COALESCE(ov.year, t.year) >= ?");
    }
    if to_year.is_some() {
        extra.push_str(" AND COALESCE(ov.year, t.year) <= ?");
    }

    let sql = format!(
        "{TRACK_VIEW_SELECT}
         WHERE t.library_id IN ({lib_ph}) AND t.is_available = 1 {extra}
         ORDER BY RANDOM()
         LIMIT ?"
    );
    let mut q = sqlx::query_as::<_, TrackView>(&sql);
    for lib in &allowed {
        q = q.bind(lib);
    }
    if let Some(g) = genre {
        q = q.bind(g);
    }
    if let Some(fy) = from_year {
        q = q.bind(fy);
    }
    if let Some(ty) = to_year {
        q = q.bind(ty);
    }
    q = q.bind(size);
    Ok(q.fetch_all(pool).await?)
}

pub async fn get_songs_by_genre_for_user(
    pool: &SqlitePool,
    user: &UserRow,
    genre: &str,
    count: i64,
    offset: i64,
    library_id: Option<&str>,
) -> Result<Vec<TrackView>, CoreError> {
    let allowed = filter_allowed(accessible_library_ids(pool, user).await?, library_id);
    if allowed.is_empty() {
        return Ok(Vec::new());
    }
    let lib_ph = std::iter::repeat_n("?", allowed.len()).collect::<Vec<_>>().join(",");
    let sql = format!(
        "{TRACK_VIEW_SELECT}
         WHERE t.library_id IN ({lib_ph})
           AND t.is_available = 1
           AND COALESCE(ov.genre, t.genre) = ? COLLATE NOCASE
         ORDER BY COALESCE(ov.artist_name, t.artist_name) COLLATE NOCASE ASC,
                  COALESCE(ov.album_title, t.album_title) COLLATE NOCASE ASC,
                  COALESCE(ov.track_number, t.track_number, 9999) ASC
         LIMIT ? OFFSET ?"
    );
    let mut q = sqlx::query_as::<_, TrackView>(&sql);
    for lib in &allowed {
        q = q.bind(lib);
    }
    q = q.bind(genre).bind(count.clamp(1, 500)).bind(offset.max(0));
    Ok(q.fetch_all(pool).await?)
}

#[allow(clippy::too_many_arguments)]
pub async fn search_for_user(
    pool: &SqlitePool,
    user: &UserRow,
    query: &str,
    artist_count: i64,
    artist_offset: i64,
    album_count: i64,
    album_offset: i64,
    song_count: i64,
    song_offset: i64,
    library_id: Option<&str>,
) -> Result<SearchResults, CoreError> {
    let allowed = filter_allowed(accessible_library_ids(pool, user).await?, library_id);
    if allowed.is_empty() {
        return Ok(SearchResults {
            artists: Vec::new(),
            albums: Vec::new(),
            tracks: Vec::new(),
        });
    }

    let song_ids = if song_count > 0 {
        search_track_ids(pool, query, &allowed, song_count.clamp(1, 500), song_offset.max(0))
            .await?
    } else {
        Vec::new()
    };
    let tracks = get_tracks_by_ids_for_user(pool, user, &song_ids).await?;

    let trimmed = query.trim().trim_matches('"');
    let lib_ph = std::iter::repeat_n("?", allowed.len()).collect::<Vec<_>>().join(",");
    let like_pat = format!("%{}%", trimmed.to_lowercase());

    // Albums matching query (permission-filtered BEFORE pagination)
    let albums = if album_count > 0 {
        let rows = if trimmed.is_empty() {
            let sql = format!(
                "SELECT * FROM albums WHERE library_id IN ({lib_ph}) AND is_available = 1
                 ORDER BY created_at DESC LIMIT ? OFFSET ?"
            );
            let mut q = sqlx::query_as::<_, AlbumRow>(&sql);
            for lib in &allowed {
                q = q.bind(lib);
            }
            q.bind(album_count.clamp(1, 500))
                .bind(album_offset.max(0))
                .fetch_all(pool)
                .await?
        } else {
            let sql = format!(
                "SELECT DISTINCT a.* FROM albums a
                 LEFT JOIN tracks t ON t.album_id = a.id
                 WHERE a.library_id IN ({lib_ph}) AND a.is_available = 1
                   AND (
                       LOWER(a.title) LIKE ?
                       OR LOWER(a.album_artist_name) LIKE ?
                       OR t.id IN (SELECT track_id FROM tracks_fts WHERE library_id IN ({lib_ph}) AND tracks_fts MATCH ?)
                   )
                 ORDER BY a.sort_title ASC
                 LIMIT ? OFFSET ?"
            );
            let fts_term = butyrka_db::search::build_fts_query(trimmed)
                .unwrap_or_else(|| format!("\"{}\"", trimmed.replace('"', "")));
            let mut q = sqlx::query_as::<_, AlbumRow>(&sql);
            for lib in &allowed {
                q = q.bind(lib);
            }
            q = q.bind(&like_pat).bind(&like_pat);
            for lib in &allowed {
                q = q.bind(lib);
            }
            q.bind(&fts_term)
                .bind(album_count.clamp(1, 500))
                .bind(album_offset.max(0))
                .fetch_all(pool)
                .await
                .unwrap_or_default()
        };
        hydrate_album_counts(pool, rows).await?
    } else {
        Vec::new()
    };

    // Artists matching query (permission-filtered BEFORE pagination)
    let artists = if artist_count > 0 {
        let rows = if trimmed.is_empty() {
            let sql = format!(
                "SELECT ar.* FROM artists ar
                 WHERE EXISTS (
                     SELECT 1 FROM albums al
                     WHERE al.library_id IN ({lib_ph}) AND al.is_available = 1
                       AND (
                           al.album_artist_id = ar.id
                           OR EXISTS (SELECT 1 FROM album_artists aa WHERE aa.album_id = al.id AND aa.artist_id = ar.id)
                       )
                 )
                 OR EXISTS (
                     SELECT 1 FROM tracks t
                     WHERE t.library_id IN ({lib_ph}) AND t.is_available = 1
                       AND (
                           t.artist_id = ar.id
                           OR EXISTS (SELECT 1 FROM track_artists ta WHERE ta.track_id = t.id AND ta.artist_id = ar.id)
                       )
                 )
                 ORDER BY ar.sort_name ASC LIMIT ? OFFSET ?"
            );
            let mut q = sqlx::query_as::<_, ArtistRow>(&sql);
            for lib in &allowed {
                q = q.bind(lib);
            }
            for lib in &allowed {
                q = q.bind(lib);
            }
            q.bind(artist_count.clamp(1, 500))
                .bind(artist_offset.max(0))
                .fetch_all(pool)
                .await?
        } else {
            let sql = format!(
                "SELECT DISTINCT ar.* FROM artists ar
                 WHERE (
                     EXISTS (
                         SELECT 1 FROM albums al
                         WHERE al.library_id IN ({lib_ph}) AND al.is_available = 1
                           AND (
                               al.album_artist_id = ar.id
                               OR EXISTS (SELECT 1 FROM album_artists aa WHERE aa.album_id = al.id AND aa.artist_id = ar.id)
                           )
                     )
                     OR EXISTS (
                         SELECT 1 FROM tracks t
                         WHERE t.library_id IN ({lib_ph}) AND t.is_available = 1
                           AND (
                               t.artist_id = ar.id
                               OR EXISTS (SELECT 1 FROM track_artists ta WHERE ta.track_id = t.id AND ta.artist_id = ar.id)
                           )
                     )
                 )
                 AND (LOWER(ar.name) LIKE ? OR LOWER(ar.sort_name) LIKE ?)
                 ORDER BY ar.sort_name ASC
                 LIMIT ? OFFSET ?"
            );
            let mut q = sqlx::query_as::<_, ArtistRow>(&sql);
            for lib in &allowed {
                q = q.bind(lib);
            }
            for lib in &allowed {
                q = q.bind(lib);
            }
            q.bind(&like_pat)
                .bind(&like_pat)
                .bind(artist_count.clamp(1, 500))
                .bind(artist_offset.max(0))
                .fetch_all(pool)
                .await?
        };

        let mut out = Vec::with_capacity(rows.len());
        for ar in rows {
            let album_count = count_albums_for_artist(pool, &ar.id, &allowed).await?;
            out.push(ArtistWithCounts {
                artist: ar,
                album_count,
            });
        }
        out
    } else {
        Vec::new()
    };

    Ok(SearchResults {
        artists,
        albums,
        tracks,
    })
}

pub async fn resolve_playable_source(
    pool: &SqlitePool,
    user: &UserRow,
    track_id: &str,
) -> Result<PlayableSource, CoreError> {
    let track = get_track_for_user(pool, user, track_id).await?;
    if !track.is_available {
        return Err(CoreError::Unavailable(format!(
            "track '{track_id}' is currently unavailable"
        )));
    }

    let source = sqlx::query_as::<_, AudioSourceRow>(
        "SELECT * FROM audio_sources
         WHERE track_id = ? AND is_available = 1
         ORDER BY is_primary DESC, created_at ASC
         LIMIT 1",
    )
    .bind(track_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| CoreError::Unavailable(format!("no playable source for track '{track_id}'")))?;

    if source.source_kind == "remote" {
        let peer_id = source
            .peer_id
            .clone()
            .ok_or_else(|| CoreError::Unavailable("remote source missing peer_id".into()))?;
        let remote_track_id = source
            .remote_track_id
            .clone()
            .ok_or_else(|| CoreError::Unavailable("remote source missing remote_track_id".into()))?;
        return Ok(PlayableSource::Remote {
            track,
            source,
            peer_id,
            remote_track_id,
        });
    }

    let library = get_library_by_id(pool, &source.library_id).await?;
    let root = library
        .root_path
        .ok_or_else(|| CoreError::Unavailable("library root_path missing".into()))?;
    let rel = source
        .relative_path
        .clone()
        .ok_or_else(|| CoreError::Unavailable("local source missing relative_path".into()))?;
    let full_path = PathBuf::from(root).join(&rel);
    if !full_path.is_file() {
        return Err(CoreError::Unavailable(format!(
            "audio file missing on disk: {}",
            full_path.display()
        )));
    }

    Ok(PlayableSource::Local {
        track,
        source,
        full_path,
    })
}

pub async fn get_artwork_for_user(
    pool: &SqlitePool,
    user: &UserRow,
    cover_id: &str,
) -> Result<ArtworkRow, CoreError> {
    let allowed = accessible_library_ids(pool, user).await?;
    if allowed.is_empty() {
        return Err(CoreError::Forbidden("no library access".into()));
    }

    // Subsonic clients may pass artwork ID directly, or album/track ID prefixed with al-/tr- or raw ID
    let clean_id = cover_id
        .strip_prefix("al-")
        .or_else(|| cover_id.strip_prefix("tr-"))
        .or_else(|| cover_id.strip_prefix("ar-"))
        .unwrap_or(cover_id);

    let lib_ph = std::iter::repeat_n("?", allowed.len()).collect::<Vec<_>>().join(",");

    // Direct artwork ID lookup (verify visibility via accessible tracks or albums or admin)
    if let Some(art) = sqlx::query_as::<_, ArtworkRow>("SELECT * FROM artworks WHERE id = ?")
        .bind(clean_id)
        .fetch_optional(pool)
        .await?
    {
        if user.is_admin() {
            return Ok(art);
        }
        let check_sql = format!(
            "SELECT 1 FROM tracks WHERE cover_art_id = ? AND library_id IN ({lib_ph})
             UNION
             SELECT 1 FROM albums WHERE cover_art_id = ? AND library_id IN ({lib_ph})
             LIMIT 1"
        );
        let mut cq = sqlx::query_as::<_, (i64,)>(&check_sql).bind(&art.id);
        for lib in &allowed {
            cq = cq.bind(lib);
        }
        cq = cq.bind(&art.id);
        for lib in &allowed {
            cq = cq.bind(lib);
        }
        if cq.fetch_optional(pool).await?.is_some() {
            return Ok(art);
        }
        return Err(CoreError::Forbidden("artwork not accessible".into()));
    }

    // Resolve via album ID
    let alb_sql = format!(
        "SELECT art.* FROM albums a
         JOIN artworks art ON art.id = a.cover_art_id
         WHERE a.id = ? AND a.library_id IN ({lib_ph}) LIMIT 1"
    );
    let mut aq = sqlx::query_as::<_, ArtworkRow>(&alb_sql).bind(clean_id);
    for lib in &allowed {
        aq = aq.bind(lib);
    }
    if let Some(art) = aq.fetch_optional(pool).await? {
        return Ok(art);
    }

    // Resolve via track ID
    let tr_sql = format!(
        "SELECT art.* FROM tracks t
         JOIN artworks art ON art.id = t.cover_art_id
         WHERE t.id = ? AND t.library_id IN ({lib_ph}) LIMIT 1"
    );
    let mut tq = sqlx::query_as::<_, ArtworkRow>(&tr_sql).bind(clean_id);
    for lib in &allowed {
        tq = tq.bind(lib);
    }
    if let Some(art) = tq.fetch_optional(pool).await? {
        return Ok(art);
    }

    Err(CoreError::NotFound(format!("artwork '{cover_id}' not found")))
}

/// Update curator metadata overrides for a track (kept separate from scanned tags).
#[allow(clippy::too_many_arguments)]
pub async fn upsert_track_override(
    pool: &SqlitePool,
    track_id: &str,
    user_id: &str,
    title: Option<&str>,
    artist_name: Option<&str>,
    album_title: Option<&str>,
    track_number: Option<i64>,
    disc_number: Option<i64>,
    year: Option<i64>,
    genre: Option<&str>,
) -> Result<(), CoreError> {
    let now = Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO track_overrides (track_id, title, artist_name, album_title, track_number, disc_number, year, genre, updated_by, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(track_id) DO UPDATE SET
           title = COALESCE(excluded.title, track_overrides.title),
           artist_name = COALESCE(excluded.artist_name, track_overrides.artist_name),
           album_title = COALESCE(excluded.album_title, track_overrides.album_title),
           track_number = COALESCE(excluded.track_number, track_overrides.track_number),
           disc_number = COALESCE(excluded.disc_number, track_overrides.disc_number),
           year = COALESCE(excluded.year, track_overrides.year),
           genre = COALESCE(excluded.genre, track_overrides.genre),
           updated_by = excluded.updated_by,
           updated_at = excluded.updated_at",
    )
    .bind(track_id)
    .bind(title)
    .bind(artist_name)
    .bind(album_title)
    .bind(track_number)
    .bind(disc_number)
    .bind(year)
    .bind(genre)
    .bind(user_id)
    .bind(&now)
    .execute(pool)
    .await?;

    // Refresh FTS with overridden values
    let row: (String, String, String, String, Option<String>) = sqlx::query_as(
        "SELECT
           t.library_id,
           COALESCE(ov.title, t.title),
           COALESCE(ov.artist_name, t.artist_name),
           COALESCE(ov.album_title, t.album_title),
           COALESCE(ov.genre, t.genre)
         FROM tracks t
         LEFT JOIN track_overrides ov ON ov.track_id = t.id
         WHERE t.id = ?",
    )
    .bind(track_id)
    .fetch_one(pool)
    .await?;

    butyrka_db::search::upsert_track_fts(
        pool,
        track_id,
        &row.0,
        &row.1,
        &row.2,
        &row.3,
        row.4.as_deref(),
    )
    .await?;

    Ok(())
}
