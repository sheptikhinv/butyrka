use std::collections::{HashMap, HashSet};

use chrono::Utc;
use sqlx::SqlitePool;
use uuid::Uuid;

use butyrka_core::CoreError;
use butyrka_db::models::{AlbumRow, ArtistRow, ArtworkRow, AudioSourceRow, TrackRow};
use butyrka_db::search::{delete_library_fts, delete_track_fts, upsert_track_fts};

use crate::types::{
    CatalogCredit, CatalogRecord, ChangeGroup, ChangesResponse, DeleteRef, InboundGrantRow,
    SnapshotResponse, TrackSourceExport,
};

/// Record a catalog mutation in the monotonic per-library changelog for incremental peer sync.
pub async fn record_library_change(
    pool: &SqlitePool,
    library_id: &str,
    op: &str,
    entity_kind: &str,
    entity_id: &str,
    payload: Option<&CatalogRecord>,
) -> Result<i64, CoreError> {
    let now = Utc::now().to_rfc3339();
    let payload_json = match payload {
        Some(p) => Some(
            serde_json::to_string(p)
                .map_err(|e| CoreError::Internal(format!("changelog serialize error: {e}")))?,
        ),
        None => None,
    };
    let res = sqlx::query(
        "INSERT INTO library_changelog (library_id, op, entity_kind, entity_id, payload_json, created_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(library_id)
    .bind(op)
    .bind(entity_kind)
    .bind(entity_id)
    .bind(&payload_json)
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(res.last_insert_rowid())
}

pub async fn current_library_cursor(pool: &SqlitePool, library_id: &str) -> Result<i64, CoreError> {
    let cur: Option<i64> =
        sqlx::query_scalar("SELECT MAX(seq) FROM library_changelog WHERE library_id = ?")
            .bind(library_id)
            .fetch_one(pool)
            .await?;
    Ok(cur.unwrap_or(0))
}

/// Export a complete snapshot of a locally owned library (strictly excluding remote libraries/sources).
pub async fn build_library_snapshot(
    pool: &SqlitePool,
    library_id: &str,
    grant_id: &str,
) -> Result<SnapshotResponse, CoreError> {
    // Enforce non-transitivity: ONLY local ('external' | 'managed') libraries can ever be exported
    let lib_kind: Option<String> =
        sqlx::query_scalar("SELECT kind FROM libraries WHERE id = ?")
            .bind(library_id)
            .fetch_optional(pool)
            .await?;
    match lib_kind.as_deref() {
        Some("external" | "managed") => {}
        _ => {
            return Err(CoreError::Forbidden(
                "only locally owned libraries can be shared".into(),
            ));
        }
    }

    let cursor = current_library_cursor(pool, library_id).await?;
    let mut records = Vec::new();
    let mut seen_artists: HashSet<String> = HashSet::new();
    let mut seen_artworks: HashSet<String> = HashSet::new();

    // Albums in this library
    let albums = sqlx::query_as::<_, AlbumRow>(
        "SELECT * FROM albums WHERE library_id = ? AND is_available = 1 ORDER BY created_at ASC",
    )
    .bind(library_id)
    .fetch_all(pool)
    .await?;

    // Tracks in this library with local audio sources
    let tracks = sqlx::query_as::<_, TrackRow>(
        "SELECT t.* FROM tracks t
         WHERE t.library_id = ?
           AND EXISTS (
               SELECT 1 FROM audio_sources s
               WHERE s.track_id = t.id AND s.source_kind = 'local'
           )
         ORDER BY t.created_at ASC",
    )
    .bind(library_id)
    .fetch_all(pool)
    .await?;

    // Collect referenced artist & artwork IDs first so records resolve cleanly in order
    let mut artist_ids = Vec::new();
    let mut artwork_ids = Vec::new();
    let mut album_credit_map: HashMap<String, Vec<CatalogCredit>> = HashMap::new();
    let mut track_credit_map: HashMap<String, Vec<CatalogCredit>> = HashMap::new();

    for al in &albums {
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT aa.artist_id, ar.name, aa.role
             FROM album_artists aa
             JOIN artists ar ON ar.id = aa.artist_id
             WHERE aa.album_id = ?
             ORDER BY aa.position ASC",
        )
        .bind(&al.id)
        .fetch_all(pool)
        .await?;
        let mut credits = Vec::new();
        for (aid, name, role) in rows {
            if seen_artists.insert(aid.clone()) {
                artist_ids.push(aid.clone());
            }
            credits.push(CatalogCredit {
                artist_id: aid,
                name,
                role,
            });
        }
        if credits.is_empty()
            && let Some(ref aid) = al.album_artist_id
        {
            if seen_artists.insert(aid.clone()) {
                artist_ids.push(aid.clone());
            }
            credits.push(CatalogCredit {
                artist_id: aid.clone(),
                name: al.album_artist_name.clone(),
                role: "album_artist".into(),
            });
        }
        album_credit_map.insert(al.id.clone(), credits);

        if let Some(ref cov) = al.cover_art_id
            && seen_artworks.insert(cov.clone())
        {
            artwork_ids.push(cov.clone());
        }
    }
    for tr in &tracks {
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT ta.artist_id, ar.name, ta.role
             FROM track_artists ta
             JOIN artists ar ON ar.id = ta.artist_id
             WHERE ta.track_id = ?
             ORDER BY ta.position ASC",
        )
        .bind(&tr.id)
        .fetch_all(pool)
        .await?;
        let mut credits = Vec::new();
        for (aid, name, role) in rows {
            if seen_artists.insert(aid.clone()) {
                artist_ids.push(aid.clone());
            }
            credits.push(CatalogCredit {
                artist_id: aid,
                name,
                role,
            });
        }
        if credits.is_empty()
            && let Some(ref aid) = tr.artist_id
        {
            if seen_artists.insert(aid.clone()) {
                artist_ids.push(aid.clone());
            }
            credits.push(CatalogCredit {
                artist_id: aid.clone(),
                name: tr.artist_name.clone(),
                role: "artist".into(),
            });
        }
        track_credit_map.insert(tr.id.clone(), credits);

        if let Some(ref cov) = tr.cover_art_id
            && seen_artworks.insert(cov.clone())
        {
            artwork_ids.push(cov.clone());
        }
    }

    for aid in &artist_ids {
        if let Some(ar) = sqlx::query_as::<_, ArtistRow>("SELECT * FROM artists WHERE id = ?")
            .bind(aid)
            .fetch_optional(pool)
            .await?
        {
            records.push(CatalogRecord::Artist {
                id: ar.id,
                name: ar.name,
            });
        }
    }

    for cov_id in &artwork_ids {
        if let Some(art) = sqlx::query_as::<_, ArtworkRow>("SELECT * FROM artworks WHERE id = ?")
            .bind(cov_id)
            .fetch_optional(pool)
            .await?
        {
            records.push(CatalogRecord::Artwork {
                id: art.id,
                mime: art.mime_type,
            });
        }
    }

    for al in albums {
        let credits = album_credit_map.remove(&al.id).unwrap_or_default();
        records.push(CatalogRecord::Release {
            id: al.id,
            title: al.title,
            credits,
            year: al.year,
            genre: al.genre,
            artwork_id: al.cover_art_id,
            musicbrainz_release_id: al.musicbrainz_id,
        });
    }

    for tr in tracks {
        // Apply any curator overrides when exporting track metadata
        type OverrideRow = (
            Option<String>,
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<String>,
        );
        let ov: Option<OverrideRow> = sqlx::query_as(
            "SELECT title, artist_name, track_number, disc_number, genre FROM track_overrides WHERE track_id = ?",
        )
        .bind(&tr.id)
        .fetch_optional(pool)
        .await?;

        let (eff_title, eff_artist_override, eff_track, eff_disc, eff_genre) = match ov {
            Some((t, a, tn, dn, g)) => (
                t.unwrap_or(tr.title),
                a,
                tn.or(tr.track_number),
                dn.or(tr.disc_number),
                g.or(tr.genre),
            ),
            None => (tr.title, None, tr.track_number, tr.disc_number, tr.genre),
        };

        let Some(src) = sqlx::query_as::<_, AudioSourceRow>(
            "SELECT * FROM audio_sources WHERE track_id = ? AND source_kind = 'local' ORDER BY is_primary DESC LIMIT 1",
        )
        .bind(&tr.id)
        .fetch_optional(pool)
        .await?
        else {
            continue;
        };

        let mut credits = track_credit_map.remove(&tr.id).unwrap_or_default();
        if let Some(ref ov_artist) = eff_artist_override
            && credits.len() == 1
        {
            credits[0].name = ov_artist.clone();
        }

        records.push(CatalogRecord::Track {
            id: tr.id,
            title: eff_title,
            release_id: tr.album_id,
            disc: eff_disc,
            number: eff_track,
            credits,
            duration_ms: tr.duration_ms,
            genre: eff_genre,
            artwork_id: tr.cover_art_id,
            musicbrainz_recording_id: tr.musicbrainz_recording_id,
            available: tr.is_available && src.is_available,
            source: TrackSourceExport {
                version: src.source_version,
                codec: src.codec,
                mime: src.mime_type,
                bitrate_kbps: src.bitrate_kbps,
                size_bytes: src.file_size,
            },
        });
    }

    Ok(SnapshotResponse {
        library_id: library_id.to_string(),
        grant_id: grant_id.to_string(),
        cursor: cursor.to_string(),
        records,
    })
}

/// Build an incremental changes batch strictly after `since_cursor`.
/// Returns `Err(CoreError::Conflict("cursor_expired"))` if `since_cursor` is ahead of head or pruned.
pub async fn build_library_changes(
    pool: &SqlitePool,
    library_id: &str,
    grant_id: &str,
    since_cursor: i64,
    limit: i64,
) -> Result<ChangesResponse, CoreError> {
    let head = current_library_cursor(pool, library_id).await?;
    if since_cursor > head {
        return Err(CoreError::Conflict("cursor_expired".into()));
    }
    let min_retained: Option<i64> =
        sqlx::query_scalar("SELECT MIN(seq) FROM library_changelog WHERE library_id = ?")
            .bind(library_id)
            .fetch_one(pool)
            .await?;
    if let Some(min_seq) = min_retained
        && since_cursor > 0
        && since_cursor + 1 < min_seq
    {
        return Err(CoreError::Conflict("cursor_expired".into()));
    }

    let capped_limit = limit.clamp(1, 500);
    type Row = (i64, String, String, String, Option<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT seq, op, entity_kind, entity_id, payload_json
         FROM library_changelog
         WHERE library_id = ? AND seq > ?
         ORDER BY seq ASC
         LIMIT ?",
    )
    .bind(library_id)
    .bind(since_cursor)
    .bind(capped_limit + 1)
    .fetch_all(pool)
    .await?;

    let has_more = rows.len() as i64 > capped_limit;
    let take_rows = rows.into_iter().take(capped_limit as usize);

    let mut changes = Vec::new();
    let mut last_seq = since_cursor;
    for (seq, op, entity_kind, entity_id, payload_json) in take_rows {
        last_seq = seq;
        let mut upserts = Vec::new();
        let mut deletes = Vec::new();
        if op == "delete" {
            deletes.push(DeleteRef {
                kind: entity_kind,
                id: entity_id,
            });
        } else if let Some(ref raw) = payload_json
            && let Ok(rec) = serde_json::from_str::<CatalogRecord>(raw)
        {
            upserts.push(rec);
        }
        changes.push(ChangeGroup {
            cursor: seq.to_string(),
            upserts,
            deletes,
        });
    }

    Ok(ChangesResponse {
        library_id: library_id.to_string(),
        grant_id: grant_id.to_string(),
        changes,
        next_cursor: last_seq.to_string(),
        has_more,
    })
}

/// Apply a complete snapshot from a peer into the home catalog atomically.
/// Preserves stable local IDs via `(origin_instance_id, remote_id)` mappings!
pub async fn apply_snapshot(
    pool: &SqlitePool,
    grant: &InboundGrantRow,
    snapshot: &SnapshotResponse,
) -> Result<i64, CoreError> {
    let origin = &grant.peer_instance_id;
    let local_lib_id = &grant.local_library_id;
    let now = Utc::now().to_rfc3339();

    let mut artist_map: HashMap<String, (String, String)> = HashMap::new(); // remote_id -> (local_id, name)
    let mut artwork_map: HashMap<String, String> = HashMap::new(); // remote_id -> local_art_id
    let mut album_map: HashMap<String, (String, String)> = HashMap::new(); // remote_id -> (local_id, title)
    let mut seen_remote_track_ids: HashSet<String> = HashSet::new();

    // Pass 1: Artists & Artworks
    for rec in &snapshot.records {
        match rec {
            CatalogRecord::Artist { id, name } => {
                let local_id = upsert_remote_artist(pool, origin, id, name, &now).await?;
                artist_map.insert(id.clone(), (local_id, name.clone()));
            }
            CatalogRecord::Artwork { id, mime } => {
                let local_id = upsert_remote_artwork_stub(pool, origin, id, mime, &now).await?;
                artwork_map.insert(id.clone(), local_id);
            }
            _ => {}
        }
    }

    // Pass 2: Releases (Albums)
    for rec in &snapshot.records {
        if let CatalogRecord::Release {
            id,
            title,
            credits,
            year,
            genre,
            artwork_id,
            musicbrainz_release_id,
        } = rec
        {
            let mut resolved_credits: Vec<(String, String)> = Vec::new();
            for c in credits {
                let (lid, nm) = if let Some((lid, nm)) = artist_map.get(&c.artist_id) {
                    (lid.clone(), nm.clone())
                } else {
                    let lid = upsert_remote_artist(pool, origin, &c.artist_id, &c.name, &now).await?;
                    artist_map.insert(c.artist_id.clone(), (lid.clone(), c.name.clone()));
                    (lid, c.name.clone())
                };
                resolved_credits.push((lid, nm));
            }
            let local_artist_id = resolved_credits.first().map(|(lid, _)| lid.clone());
            let artist_name = if resolved_credits.is_empty() {
                "Unknown Artist".to_string()
            } else {
                resolved_credits
                    .iter()
                    .map(|(_, nm)| nm.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let local_art = artwork_id
                .as_ref()
                .and_then(|aid| artwork_map.get(aid))
                .cloned();
            let local_album_id = upsert_remote_album(
                pool,
                origin,
                local_lib_id,
                id,
                title,
                local_artist_id.as_deref(),
                &artist_name,
                *year,
                genre.as_deref(),
                local_art.as_deref(),
                musicbrainz_release_id.as_deref(),
                &now,
            )
            .await?;
            butyrka_core::scanner::sync_album_artists(pool, &local_album_id, &resolved_credits)
                .await?;
            album_map.insert(id.clone(), (local_album_id, title.clone()));
        }
    }

    // Pass 3: Tracks & remote audio sources
    for rec in &snapshot.records {
        if let CatalogRecord::Track {
            id,
            title,
            release_id,
            disc,
            number,
            credits,
            duration_ms,
            genre,
            artwork_id,
            musicbrainz_recording_id,
            available,
            source,
        } = rec
        {
            seen_remote_track_ids.insert(id.clone());
            let mut resolved_credits: Vec<(String, String)> = Vec::new();
            for c in credits {
                let (lid, nm) = if let Some((lid, nm)) = artist_map.get(&c.artist_id) {
                    (lid.clone(), nm.clone())
                } else {
                    let lid = upsert_remote_artist(pool, origin, &c.artist_id, &c.name, &now).await?;
                    artist_map.insert(c.artist_id.clone(), (lid.clone(), c.name.clone()));
                    (lid, c.name.clone())
                };
                resolved_credits.push((lid, nm));
            }
            let local_artist_id = resolved_credits.first().map(|(lid, _)| lid.clone());
            let artist_name = if resolved_credits.is_empty() {
                "Unknown Artist".to_string()
            } else {
                resolved_credits
                    .iter()
                    .map(|(_, nm)| nm.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let (local_album_id, album_title) = release_id
                .as_ref()
                .and_then(|rid| album_map.get(rid))
                .map(|(lid, t)| (Some(lid.clone()), t.clone()))
                .unwrap_or_else(|| (None, "Unknown Album".to_string()));
            let local_art = artwork_id
                .as_ref()
                .and_then(|aid| artwork_map.get(aid))
                .cloned();

            let local_track_id = upsert_remote_track(
                pool,
                grant,
                id,
                title,
                local_album_id.as_deref(),
                &album_title,
                local_artist_id.as_deref(),
                &artist_name,
                *disc,
                *number,
                *duration_ms,
                genre.as_deref(),
                local_art.as_deref(),
                musicbrainz_recording_id.as_deref(),
                *available,
                source,
                &now,
            )
            .await?;
            butyrka_core::scanner::sync_track_artists(pool, &local_track_id, &resolved_credits)
                .await?;
        }
    }

    // Tombstone remote tracks missing from the snapshot (preserving playlist & favorite references!)
    let existing_tracks: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT id, remote_id FROM tracks WHERE library_id = ? AND is_available = 1",
    )
    .bind(local_lib_id)
    .fetch_all(pool)
    .await?;

    for (local_tid, remote_id) in existing_tracks {
        if let Some(rid) = remote_id
            && !seen_remote_track_ids.contains(&rid)
        {
            sqlx::query("UPDATE tracks SET is_available = 0, updated_at = ? WHERE id = ?")
                .bind(&now)
                .bind(&local_tid)
                .execute(pool)
                .await?;
            sqlx::query("UPDATE audio_sources SET is_available = 0, updated_at = ? WHERE track_id = ?")
                .bind(&now)
                .bind(&local_tid)
                .execute(pool)
                .await?;
            delete_track_fts(pool, &local_tid).await?;
        }
    }

    let cursor_num = snapshot.cursor.parse::<i64>().unwrap_or(0);
    sqlx::query(
        "UPDATE federation_inbound_grants
         SET sync_cursor = ?, last_synced_at = ?, last_error = NULL
         WHERE grant_id = ?",
    )
    .bind(cursor_num)
    .bind(&now)
    .bind(&grant.grant_id)
    .execute(pool)
    .await?;

    sqlx::query("UPDATE libraries SET is_available = 1, last_scanned_at = ?, updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(&now)
        .bind(local_lib_id)
        .execute(pool)
        .await?;

    Ok(cursor_num)
}

/// Apply an incremental batch of changes from a peer.
pub async fn apply_changes(
    pool: &SqlitePool,
    grant: &InboundGrantRow,
    changes: &ChangesResponse,
) -> Result<i64, CoreError> {
    let origin = &grant.peer_instance_id;
    let local_lib_id = &grant.local_library_id;
    let now = Utc::now().to_rfc3339();

    for group in &changes.changes {
        for rec in &group.upserts {
            match rec {
                CatalogRecord::Artist { id, name } => {
                    upsert_remote_artist(pool, origin, id, name, &now).await?;
                }
                CatalogRecord::Artwork { id, mime } => {
                    upsert_remote_artwork_stub(pool, origin, id, mime, &now).await?;
                }
                CatalogRecord::Release {
                    id,
                    title,
                    credits,
                    year,
                    genre,
                    artwork_id,
                    musicbrainz_release_id,
                } => {
                    let mut resolved_credits: Vec<(String, String)> = Vec::new();
                    for c in credits {
                        let lid =
                            upsert_remote_artist(pool, origin, &c.artist_id, &c.name, &now).await?;
                        resolved_credits.push((lid, c.name.clone()));
                    }
                    let aid = resolved_credits.first().map(|(lid, _)| lid.clone());
                    let aname = if resolved_credits.is_empty() {
                        "Unknown Artist".to_string()
                    } else {
                        resolved_credits
                            .iter()
                            .map(|(_, nm)| nm.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    let art_id = match artwork_id {
                        Some(rid) => lookup_local_artwork_id(pool, origin, rid).await?,
                        None => None,
                    };
                    let local_album_id = upsert_remote_album(
                        pool,
                        origin,
                        local_lib_id,
                        id,
                        title,
                        aid.as_deref(),
                        &aname,
                        *year,
                        genre.as_deref(),
                        art_id.as_deref(),
                        musicbrainz_release_id.as_deref(),
                        &now,
                    )
                    .await?;
                    butyrka_core::scanner::sync_album_artists(
                        pool,
                        &local_album_id,
                        &resolved_credits,
                    )
                    .await?;
                }
                CatalogRecord::Track {
                    id,
                    title,
                    release_id,
                    disc,
                    number,
                    credits,
                    duration_ms,
                    genre,
                    artwork_id,
                    musicbrainz_recording_id,
                    available,
                    source,
                } => {
                    let mut resolved_credits: Vec<(String, String)> = Vec::new();
                    for c in credits {
                        let lid =
                            upsert_remote_artist(pool, origin, &c.artist_id, &c.name, &now).await?;
                        resolved_credits.push((lid, c.name.clone()));
                    }
                    let aid = resolved_credits.first().map(|(lid, _)| lid.clone());
                    let aname = if resolved_credits.is_empty() {
                        "Unknown Artist".to_string()
                    } else {
                        resolved_credits
                            .iter()
                            .map(|(_, nm)| nm.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    let (alb_id, alb_title) = match release_id {
                        Some(rid) => lookup_local_album(pool, origin, rid).await?,
                        None => (None, "Unknown Album".to_string()),
                    };
                    let art_id = match artwork_id {
                        Some(rid) => lookup_local_artwork_id(pool, origin, rid).await?,
                        None => None,
                    };
                    let local_track_id = upsert_remote_track(
                        pool,
                        grant,
                        id,
                        title,
                        alb_id.as_deref(),
                        &alb_title,
                        aid.as_deref(),
                        &aname,
                        *disc,
                        *number,
                        *duration_ms,
                        genre.as_deref(),
                        art_id.as_deref(),
                        musicbrainz_recording_id.as_deref(),
                        *available,
                        source,
                        &now,
                    )
                    .await?;
                    butyrka_core::scanner::sync_track_artists(
                        pool,
                        &local_track_id,
                        &resolved_credits,
                    )
                    .await?;
                }
            }
        }

        for del in &group.deletes {
            if del.kind == "track" {
                if let Some((local_tid,)) = sqlx::query_as::<_, (String,)>(
                    "SELECT id FROM tracks WHERE origin_instance_id = ? AND remote_id = ?",
                )
                .bind(origin)
                .bind(&del.id)
                .fetch_optional(pool)
                .await?
                {
                    sqlx::query("UPDATE tracks SET is_available = 0, updated_at = ? WHERE id = ?")
                        .bind(&now)
                        .bind(&local_tid)
                        .execute(pool)
                        .await?;
                    sqlx::query(
                        "UPDATE audio_sources SET is_available = 0, updated_at = ? WHERE track_id = ?",
                    )
                    .bind(&now)
                    .bind(&local_tid)
                    .execute(pool)
                    .await?;
                    delete_track_fts(pool, &local_tid).await?;
                }
            } else if del.kind == "release" {
                sqlx::query(
                    "UPDATE albums SET is_available = 0, updated_at = ? WHERE origin_instance_id = ? AND remote_id = ?",
                )
                .bind(&now)
                .bind(origin)
                .bind(&del.id)
                .execute(pool)
                .await?;
            }
        }
    }

    let next_cursor = changes.next_cursor.parse::<i64>().unwrap_or(grant.sync_cursor);
    sqlx::query(
        "UPDATE federation_inbound_grants
         SET sync_cursor = ?, last_synced_at = ?, last_error = NULL
         WHERE grant_id = ?",
    )
    .bind(next_cursor)
    .bind(&now)
    .bind(&grant.grant_id)
    .execute(pool)
    .await?;

    Ok(next_cursor)
}

/// Hide all catalog entries for a revoked inbound grant while preserving playlists & favorites.
pub async fn hide_revoked_inbound_library(
    pool: &SqlitePool,
    local_library_id: &str,
) -> Result<(), CoreError> {
    let now = Utc::now().to_rfc3339();
    sqlx::query("UPDATE libraries SET is_available = 0, updated_at = ? WHERE id = ?")
        .bind(&now)
        .bind(local_library_id)
        .execute(pool)
        .await?;
    sqlx::query("UPDATE albums SET is_available = 0, updated_at = ? WHERE library_id = ?")
        .bind(&now)
        .bind(local_library_id)
        .execute(pool)
        .await?;
    sqlx::query("UPDATE tracks SET is_available = 0, updated_at = ? WHERE library_id = ?")
        .bind(&now)
        .bind(local_library_id)
        .execute(pool)
        .await?;
    sqlx::query("UPDATE audio_sources SET is_available = 0, updated_at = ? WHERE library_id = ?")
        .bind(&now)
        .bind(local_library_id)
        .execute(pool)
        .await?;
    delete_library_fts(pool, local_library_id).await?;
    Ok(())
}

async fn upsert_remote_artist(
    pool: &SqlitePool,
    origin: &str,
    remote_id: &str,
    name: &str,
    now: &str,
) -> Result<String, CoreError> {
    if let Some((local_id,)) = sqlx::query_as::<_, (String,)>(
        "SELECT id FROM artists WHERE origin_instance_id = ? AND remote_id = ?",
    )
    .bind(origin)
    .bind(remote_id)
    .fetch_optional(pool)
    .await?
    {
        sqlx::query("UPDATE artists SET name = ?, sort_name = ?, updated_at = ? WHERE id = ?")
            .bind(name)
            .bind(name.to_lowercase())
            .bind(now)
            .bind(&local_id)
            .execute(pool)
            .await?;
        return Ok(local_id);
    }

    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO artists (id, name, sort_name, origin_instance_id, remote_id, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(name)
    .bind(name.to_lowercase())
    .bind(origin)
    .bind(remote_id)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(id)
}

async fn upsert_remote_artwork_stub(
    pool: &SqlitePool,
    origin: &str,
    remote_art_id: &str,
    mime: &str,
    now: &str,
) -> Result<String, CoreError> {
    if let Some((id,)) = sqlx::query_as::<_, (String,)>(
        "SELECT id FROM artworks WHERE origin_instance_id = ? AND remote_artwork_id = ?",
    )
    .bind(origin)
    .bind(remote_art_id)
    .fetch_optional(pool)
    .await?
    {
        return Ok(id);
    }

    let id = format!("rart-{}", Uuid::new_v4().simple());
    let synthetic_hash = format!("remote:{origin}:{remote_art_id}");
    let placeholder_path = format!("remote/{origin}/{remote_art_id}");
    sqlx::query(
        "INSERT OR IGNORE INTO artworks (id, content_hash, mime_type, file_path, origin_instance_id, remote_artwork_id, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&synthetic_hash)
    .bind(mime)
    .bind(&placeholder_path)
    .bind(origin)
    .bind(remote_art_id)
    .bind(now)
    .execute(pool)
    .await?;

    let (actual_id,) = sqlx::query_as::<_, (String,)>(
        "SELECT id FROM artworks WHERE origin_instance_id = ? AND remote_artwork_id = ?",
    )
    .bind(origin)
    .bind(remote_art_id)
    .fetch_one(pool)
    .await?;
    Ok(actual_id)
}

async fn lookup_local_artwork_id(
    pool: &SqlitePool,
    origin: &str,
    remote_art_id: &str,
) -> Result<Option<String>, CoreError> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM artworks WHERE origin_instance_id = ? AND remote_artwork_id = ?",
    )
    .bind(origin)
    .bind(remote_art_id)
    .fetch_optional(pool)
    .await?)
}

async fn lookup_local_album(
    pool: &SqlitePool,
    origin: &str,
    remote_id: &str,
) -> Result<(Option<String>, String), CoreError> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT id, title FROM albums WHERE origin_instance_id = ? AND remote_id = ?",
    )
    .bind(origin)
    .bind(remote_id)
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        Some((id, title)) => (Some(id), title),
        None => (None, "Unknown Album".to_string()),
    })
}

#[allow(clippy::too_many_arguments)]
async fn upsert_remote_album(
    pool: &SqlitePool,
    origin: &str,
    local_library_id: &str,
    remote_id: &str,
    title: &str,
    local_artist_id: Option<&str>,
    artist_name: &str,
    year: Option<i64>,
    genre: Option<&str>,
    cover_art_id: Option<&str>,
    mbid: Option<&str>,
    now: &str,
) -> Result<String, CoreError> {
    if let Some((local_id,)) = sqlx::query_as::<_, (String,)>(
        "SELECT id FROM albums WHERE origin_instance_id = ? AND remote_id = ?",
    )
    .bind(origin)
    .bind(remote_id)
    .fetch_optional(pool)
    .await?
    {
        sqlx::query(
            "UPDATE albums
             SET title = ?, sort_title = ?, album_artist_id = ?, album_artist_name = ?,
                 year = ?, genre = ?, cover_art_id = ?, musicbrainz_id = ?, is_available = 1, updated_at = ?
             WHERE id = ?",
        )
        .bind(title)
        .bind(title.to_lowercase())
        .bind(local_artist_id)
        .bind(artist_name)
        .bind(year)
        .bind(genre)
        .bind(cover_art_id)
        .bind(mbid)
        .bind(now)
        .bind(&local_id)
        .execute(pool)
        .await?;
        return Ok(local_id);
    }

    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO albums
         (id, library_id, title, sort_title, album_artist_id, album_artist_name, year, genre, cover_art_id, musicbrainz_id, origin_instance_id, remote_id, is_available, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    )
    .bind(&id)
    .bind(local_library_id)
    .bind(title)
    .bind(title.to_lowercase())
    .bind(local_artist_id)
    .bind(artist_name)
    .bind(year)
    .bind(genre)
    .bind(cover_art_id)
    .bind(mbid)
    .bind(origin)
    .bind(remote_id)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(id)
}

#[allow(clippy::too_many_arguments)]
async fn upsert_remote_track(
    pool: &SqlitePool,
    grant: &InboundGrantRow,
    remote_id: &str,
    title: &str,
    local_album_id: Option<&str>,
    album_title: &str,
    local_artist_id: Option<&str>,
    artist_name: &str,
    disc: Option<i64>,
    number: Option<i64>,
    duration_ms: i64,
    genre: Option<&str>,
    cover_art_id: Option<&str>,
    mbid: Option<&str>,
    available: bool,
    source: &TrackSourceExport,
    now: &str,
) -> Result<String, CoreError> {
    let origin = &grant.peer_instance_id;
    let local_library_id = &grant.local_library_id;

    let local_track_id = if let Some((existing_id,)) = sqlx::query_as::<_, (String,)>(
        "SELECT id FROM tracks WHERE origin_instance_id = ? AND remote_id = ?",
    )
    .bind(origin)
    .bind(remote_id)
    .fetch_optional(pool)
    .await?
    {
        sqlx::query(
            "UPDATE tracks
             SET album_id = ?, artist_id = ?, artist_name = ?, album_title = ?, title = ?,
                 track_number = ?, disc_number = ?, genre = ?, duration_ms = ?,
                 cover_art_id = ?, musicbrainz_recording_id = ?, is_available = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(local_album_id)
        .bind(local_artist_id)
        .bind(artist_name)
        .bind(album_title)
        .bind(title)
        .bind(number)
        .bind(disc)
        .bind(genre)
        .bind(duration_ms)
        .bind(cover_art_id)
        .bind(mbid)
        .bind(available)
        .bind(now)
        .bind(&existing_id)
        .execute(pool)
        .await?;
        existing_id
    } else {
        let id = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO tracks
             (id, library_id, album_id, artist_id, artist_name, album_title, title, track_number, disc_number, genre, duration_ms, cover_art_id, musicbrainz_recording_id, origin_instance_id, remote_id, is_available, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(local_library_id)
        .bind(local_album_id)
        .bind(local_artist_id)
        .bind(artist_name)
        .bind(album_title)
        .bind(title)
        .bind(number)
        .bind(disc)
        .bind(genre)
        .bind(duration_ms)
        .bind(cover_art_id)
        .bind(mbid)
        .bind(origin)
        .bind(remote_id)
        .bind(available)
        .bind(now)
        .bind(now)
        .execute(pool)
        .await?;
        id
    };

    // Upsert remote audio_source (peer_id holds connection_id so stream proxy can look up peer & grant!)
    if let Some((src_id,)) = sqlx::query_as::<_, (String,)>(
        "SELECT id FROM audio_sources WHERE track_id = ? AND source_kind = 'remote' LIMIT 1",
    )
    .bind(&local_track_id)
    .fetch_optional(pool)
    .await?
    {
        sqlx::query(
            "UPDATE audio_sources
             SET file_size = ?, codec = ?, container = ?, mime_type = ?, bitrate_kbps = ?,
                 duration_ms = ?, peer_id = ?, remote_track_id = ?, source_version = ?,
                 is_available = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(source.size_bytes)
        .bind(&source.codec)
        .bind(&source.codec)
        .bind(&source.mime)
        .bind(source.bitrate_kbps)
        .bind(duration_ms)
        .bind(&grant.connection_id)
        .bind(remote_id)
        .bind(&source.version)
        .bind(available)
        .bind(now)
        .bind(&src_id)
        .execute(pool)
        .await?;
    } else {
        let src_id = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO audio_sources
             (id, track_id, library_id, source_kind, file_size, mtime_secs, codec, container, mime_type, bitrate_kbps, duration_ms, peer_id, remote_track_id, source_version, is_primary, is_available, created_at, updated_at)
             VALUES (?, ?, ?, 'remote', ?, 0, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?)",
        )
        .bind(&src_id)
        .bind(&local_track_id)
        .bind(local_library_id)
        .bind(source.size_bytes)
        .bind(&source.codec)
        .bind(&source.codec)
        .bind(&source.mime)
        .bind(source.bitrate_kbps)
        .bind(duration_ms)
        .bind(&grant.connection_id)
        .bind(remote_id)
        .bind(&source.version)
        .bind(available)
        .bind(now)
        .bind(now)
        .execute(pool)
        .await?;
    }

    if available {
        upsert_track_fts(
            pool,
            &local_track_id,
            local_library_id,
            title,
            artist_name,
            album_title,
            genre,
        )
        .await?;
    } else {
        delete_track_fts(pool, &local_track_id).await?;
    }

    Ok(local_track_id)
}
