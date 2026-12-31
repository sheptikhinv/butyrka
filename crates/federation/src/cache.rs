use std::io::SeekFrom;
use std::path::{Path, PathBuf};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use crate::crypto::sha256_hex;

/// Sorted, merged set of half-open byte intervals `[start, end)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct IntervalSet(pub Vec<(u64, u64)>);

impl IntervalSet {
    /// Insert half-open interval `[start, end)`, merging any overlapping or adjacent intervals.
    pub fn insert(&mut self, start: u64, end: u64) {
        if start >= end {
            return;
        }
        self.0.push((start, end));
        self.0.sort_unstable_by_key(|&(s, e)| (s, e));

        let mut merged: Vec<(u64, u64)> = Vec::with_capacity(self.0.len());
        for (s, e) in self.0.drain(..) {
            if s >= e {
                continue;
            }
            if let Some(last) = merged.last_mut()
                && s <= last.1
            {
                if e > last.1 {
                    last.1 = e;
                }
                continue;
            }
            merged.push((s, e));
        }
        self.0 = merged;
    }

    /// Return `true` iff every byte in `[start, end)` is covered by this interval set.
    pub fn covers(&self, start: u64, end: u64) -> bool {
        if start >= end {
            return true;
        }
        let mut cursor = start;
        for &(s, e) in &self.0 {
            if e <= cursor {
                continue;
            }
            if s > cursor {
                return false;
            }
            if e >= end {
                return true;
            }
            cursor = e;
        }
        false
    }

    /// Return `true` iff `total_size > 0` and the entire `[0, total_size)` range is covered.
    pub fn is_complete(&self, total_size: u64) -> bool {
        total_size > 0 && self.covers(0, total_size)
    }

    /// Total number of distinct bytes covered by this interval set.
    pub fn covered_bytes(&self) -> u64 {
        self.0.iter().map(|&(s, e)| e.saturating_sub(s)).sum()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheScopeStats {
    pub connection_id: String,
    pub grant_id: String,
    pub local_library_id: String,
    pub used_bytes: u64,
    pub complete_entries: u64,
    pub partial_entries: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheStats {
    pub max_bytes: u64,
    pub used_bytes: u64,
    pub complete_entries: u64,
    pub partial_entries: u64,
    pub grants: Vec<CacheScopeStats>,
}

#[derive(FromRow)]
struct CacheEntryLookupRow {
    file_path: String,
    total_size: i64,
    mime_type: String,
    intervals_json: String,
}

#[derive(FromRow)]
struct CacheEntryExistingRow {
    file_path: String,
    total_size: i64,
    intervals_json: String,
    bytes_on_disk: i64,
}

#[derive(FromRow)]
struct CacheEvictionCandidateRow {
    connection_id: String,
    grant_id: String,
    remote_track_id: String,
    source_version: String,
    file_path: String,
    bytes_on_disk: i64,
}

#[derive(FromRow)]
struct CacheRemovedRow {
    file_path: String,
    bytes_on_disk: i64,
}

#[derive(FromRow)]
struct CacheScopeStatsRow {
    connection_id: String,
    grant_id: String,
    local_library_id: String,
    used_bytes: i64,
    complete_entries: i64,
    partial_entries: i64,
}

fn now_timestamp_nanos() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true)
}

/// Optional bounded disk cache for federated audio streams, backed by SQLite metadata.
#[derive(Clone, Debug)]
pub struct FederationCache {
    pub cache_root: PathBuf,
}

impl FederationCache {
    /// Construct a cache rooted at `<cache_dir>/federation`.
    pub fn new(cache_dir: &Path) -> Self {
        Self {
            cache_root: cache_dir.join("federation"),
        }
    }

    fn entry_file_path(
        &self,
        connection_id: &str,
        grant_id: &str,
        remote_track_id: &str,
        source_version: &str,
    ) -> PathBuf {
        let key = format!("{connection_id}\0{grant_id}\0{remote_track_id}\0{source_version}");
        let digest = sha256_hex(key.as_bytes());
        self.cache_root
            .join(&digest[..2])
            .join(format!("{digest}.bin"))
    }

    /// Return the configured maximum cache size in bytes, falling back to `default_max`.
    pub async fn get_max_bytes(
        &self,
        pool: &SqlitePool,
        default_max: u64,
    ) -> Result<u64, sqlx::Error> {
        let row: Option<(i64,)> =
            sqlx::query_as("SELECT cache_max_bytes FROM federation_runtime_config WHERE id = 1")
                .fetch_optional(pool)
                .await?;
        Ok(match row {
            Some((val,)) => val.max(0) as u64,
            None => default_max,
        })
    }

    /// Persist a new cache size budget in bytes. Setting `max_bytes == 0` clears all
    /// cached entries and backing files immediately.
    pub async fn set_max_bytes(
        &self,
        pool: &SqlitePool,
        max_bytes: u64,
    ) -> Result<(), sqlx::Error> {
        let stored = max_bytes.min(i64::MAX as u64) as i64;
        let now = now_timestamp_nanos();
        sqlx::query(
            "INSERT INTO federation_runtime_config (id, cache_max_bytes, updated_at)
             VALUES (1, ?, ?)
             ON CONFLICT(id) DO UPDATE
             SET cache_max_bytes = excluded.cache_max_bytes,
                 updated_at = excluded.updated_at",
        )
        .bind(stored)
        .bind(&now)
        .execute(pool)
        .await?;

        if max_bytes == 0 {
            self.clear_all(pool).await?;
        }
        Ok(())
    }

    /// Look up a cached byte span `[start, end_exclusive)`.
    ///
    /// Returns `Some((file_path, total_size, mime_type))` only when the metadata entry
    /// exists, the backing file exists on disk with sufficient length, and the durable
    /// `IntervalSet` covers the entire requested span. Touches `last_accessed_at` on hit.
    #[allow(clippy::too_many_arguments)]
    pub async fn lookup_range(
        &self,
        pool: &SqlitePool,
        connection_id: &str,
        grant_id: &str,
        remote_track_id: &str,
        source_version: &str,
        start: u64,
        end_exclusive: u64,
    ) -> Result<Option<(PathBuf, u64, String)>, sqlx::Error> {
        if start >= end_exclusive {
            return Ok(None);
        }

        let Some(row) = sqlx::query_as::<_, CacheEntryLookupRow>(
            "SELECT file_path, total_size, mime_type, intervals_json
             FROM federation_cache_entries
             WHERE connection_id = ? AND grant_id = ? AND remote_track_id = ? AND source_version = ?",
        )
        .bind(connection_id)
        .bind(grant_id)
        .bind(remote_track_id)
        .bind(source_version)
        .fetch_optional(pool)
        .await?
        else {
            return Ok(None);
        };

        if row.total_size <= 0 {
            return Ok(None);
        }
        let total_size = row.total_size as u64;
        if end_exclusive > total_size {
            return Ok(None);
        }

        let intervals: IntervalSet = serde_json::from_str(&row.intervals_json).unwrap_or_default();
        if !intervals.covers(start, end_exclusive) {
            return Ok(None);
        }

        let path = PathBuf::from(&row.file_path);
        let Ok(meta) = tokio::fs::metadata(&path).await else {
            return Ok(None);
        };
        if !meta.is_file() || meta.len() < end_exclusive {
            return Ok(None);
        }

        let now = now_timestamp_nanos();
        sqlx::query(
            "UPDATE federation_cache_entries
             SET last_accessed_at = ?
             WHERE connection_id = ? AND grant_id = ? AND remote_track_id = ? AND source_version = ?",
        )
        .bind(&now)
        .bind(connection_id)
        .bind(grant_id)
        .bind(remote_track_id)
        .bind(source_version)
        .execute(pool)
        .await?;

        Ok(Some((path, total_size, row.mime_type)))
    }

    /// Write a validated byte range `[start, start + data.len())` into the bounded cache.
    ///
    /// - Returns `Ok(())` without retaining if `max_bytes == 0`, `data` is empty,
    ///   `total_size == 0`, or `total_size > max_bytes`.
    /// - Evicts least recently used entries until the new usage fits within `max_bytes`,
    ///   skipping retention if space cannot be made.
    /// - Writes, flushes, and syncs bytes to disk before committing updated coverage to SQLite.
    #[allow(clippy::too_many_arguments)]
    pub async fn write_range(
        &self,
        pool: &SqlitePool,
        max_bytes: u64,
        connection_id: &str,
        grant_id: &str,
        local_library_id: &str,
        remote_track_id: &str,
        source_version: &str,
        total_size: u64,
        mime_type: &str,
        start: u64,
        data: &[u8],
    ) -> Result<(), String> {
        if max_bytes == 0 || data.is_empty() || total_size == 0 || total_size > max_bytes {
            return Ok(());
        }

        let end = start
            .checked_add(data.len() as u64)
            .ok_or_else(|| "byte range overflow".to_string())?;
        if end > total_size {
            return Err("byte range exceeds total_size".into());
        }

        let existing = sqlx::query_as::<_, CacheEntryExistingRow>(
            "SELECT file_path, total_size, intervals_json, bytes_on_disk
             FROM federation_cache_entries
             WHERE connection_id = ? AND grant_id = ? AND remote_track_id = ? AND source_version = ?",
        )
        .bind(connection_id)
        .bind(grant_id)
        .bind(remote_track_id)
        .bind(source_version)
        .fetch_optional(pool)
        .await
        .map_err(|e| format!("failed to query cache entry: {e}"))?;

        let mut stale_missing_file = false;
        let (file_path, mut planned_intervals) = match &existing {
            Some(row) => {
                if row.total_size as u64 != total_size {
                    return Err("total_size mismatch for cached source version".into());
                }
                let path = PathBuf::from(&row.file_path);
                let file_present = tokio::fs::metadata(&path)
                    .await
                    .map(|m| m.is_file())
                    .unwrap_or(false);
                if file_present {
                    let iv = serde_json::from_str(&row.intervals_json).unwrap_or_default();
                    (path, iv)
                } else {
                    stale_missing_file = true;
                    (path, IntervalSet::default())
                }
            }
            None => (
                self.entry_file_path(connection_id, grant_id, remote_track_id, source_version),
                IntervalSet::default(),
            ),
        };

        let already_covered = planned_intervals.covers(start, end);
        planned_intervals.insert(start, end);
        let projected_entry_bytes = planned_intervals.covered_bytes();

        if already_covered && existing.is_some() && !stale_missing_file {
            let now = now_timestamp_nanos();
            sqlx::query(
                "UPDATE federation_cache_entries
                 SET last_accessed_at = ?
                 WHERE connection_id = ? AND grant_id = ? AND remote_track_id = ? AND source_version = ?",
            )
            .bind(&now)
            .bind(connection_id)
            .bind(grant_id)
            .bind(remote_track_id)
            .bind(source_version)
            .execute(pool)
            .await
            .map_err(|e| format!("failed to update cache access time: {e}"))?;
            return Ok(());
        }

        // Evict LRU entries (excluding the target entry) until projected usage fits within max_bytes.
        let mut evicted_paths = Vec::new();
        {
            let mut tx = pool
                .begin()
                .await
                .map_err(|e| format!("failed to begin eviction transaction: {e}"))?;

            if stale_missing_file {
                sqlx::query(
                    "DELETE FROM federation_cache_entries
                     WHERE connection_id = ? AND grant_id = ? AND remote_track_id = ? AND source_version = ?",
                )
                .bind(connection_id)
                .bind(grant_id)
                .bind(remote_track_id)
                .bind(source_version)
                .execute(&mut *tx)
                .await
                .map_err(|e| format!("failed to delete stale cache entry: {e}"))?;
            }

            let (total_used_i64,): (i64,) = sqlx::query_as(
                "SELECT COALESCE(SUM(bytes_on_disk), 0) FROM federation_cache_entries",
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| format!("failed to compute cache usage: {e}"))?;
            let existing_entry_bytes = if stale_missing_file {
                0
            } else {
                existing
                    .as_ref()
                    .map(|r| r.bytes_on_disk.max(0) as u64)
                    .unwrap_or(0)
            };
            let mut other_used = (total_used_i64.max(0) as u64).saturating_sub(existing_entry_bytes);

            if other_used.saturating_add(projected_entry_bytes) > max_bytes {
                let candidates = sqlx::query_as::<_, CacheEvictionCandidateRow>(
                    "SELECT connection_id, grant_id, remote_track_id, source_version, file_path, bytes_on_disk
                     FROM federation_cache_entries
                     WHERE NOT (connection_id = ? AND grant_id = ? AND remote_track_id = ? AND source_version = ?)
                     ORDER BY last_accessed_at ASC, created_at ASC",
                )
                .bind(connection_id)
                .bind(grant_id)
                .bind(remote_track_id)
                .bind(source_version)
                .fetch_all(&mut *tx)
                .await
                .map_err(|e| format!("failed to query LRU cache entries: {e}"))?;

                for cand in candidates {
                    if other_used.saturating_add(projected_entry_bytes) <= max_bytes {
                        break;
                    }
                    sqlx::query(
                        "DELETE FROM federation_cache_entries
                         WHERE connection_id = ? AND grant_id = ? AND remote_track_id = ? AND source_version = ?",
                    )
                    .bind(&cand.connection_id)
                    .bind(&cand.grant_id)
                    .bind(&cand.remote_track_id)
                    .bind(&cand.source_version)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| format!("failed to delete evicted cache entry: {e}"))?;

                    other_used = other_used.saturating_sub(cand.bytes_on_disk.max(0) as u64);
                    evicted_paths.push(PathBuf::from(cand.file_path));
                }
            }

            if other_used.saturating_add(projected_entry_bytes) > max_bytes {
                tx.rollback()
                    .await
                    .map_err(|e| format!("failed to rollback eviction transaction: {e}"))?;
                return Ok(());
            }

            tx.commit()
                .await
                .map_err(|e| format!("failed to commit eviction transaction: {e}"))?;
        }

        for path in evicted_paths {
            let _ = tokio::fs::remove_file(&path).await;
        }

        // Write and flush/sync bytes to disk BEFORE recording coverage in SQLite.
        if let Some(parent) = file_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("failed to create cache directory: {e}"))?;
        }

        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&file_path)
            .await
            .map_err(|e| format!("failed to open cache file: {e}"))?;

        file.seek(SeekFrom::Start(start))
            .await
            .map_err(|e| format!("failed to seek cache file: {e}"))?;
        file.write_all(data)
            .await
            .map_err(|e| format!("failed to write cache file: {e}"))?;
        file.flush()
            .await
            .map_err(|e| format!("failed to flush cache file: {e}"))?;
        file.sync_all()
            .await
            .map_err(|e| format!("failed to sync cache file: {e}"))?;

        // Commit merged coverage metadata transactionally.
        let mut tx = pool
            .begin()
            .await
            .map_err(|e| format!("failed to begin cache metadata transaction: {e}"))?;

        let current_row: Option<(String, i64)> = sqlx::query_as(
            "SELECT intervals_json, total_size
             FROM federation_cache_entries
             WHERE connection_id = ? AND grant_id = ? AND remote_track_id = ? AND source_version = ?",
        )
        .bind(connection_id)
        .bind(grant_id)
        .bind(remote_track_id)
        .bind(source_version)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| format!("failed to reload cache entry: {e}"))?;

        let mut intervals = match current_row {
            Some((json, cur_total)) => {
                if cur_total as u64 != total_size {
                    return Err("total_size mismatch while committing cache entry".into());
                }
                serde_json::from_str(&json).unwrap_or_default()
            }
            None => IntervalSet::default(),
        };
        intervals.insert(start, end);

        let is_complete = if intervals.is_complete(total_size) {
            1i64
        } else {
            0i64
        };
        let bytes_on_disk = intervals.covered_bytes().min(i64::MAX as u64) as i64;
        let intervals_json = serde_json::to_string(&intervals)
            .map_err(|e| format!("failed to serialize intervals: {e}"))?;
        let now = now_timestamp_nanos();
        let file_path_str = file_path.to_string_lossy().to_string();

        sqlx::query(
            "INSERT INTO federation_cache_entries (
                 connection_id, grant_id, remote_track_id, source_version,
                 local_library_id, file_path, total_size, mime_type,
                 intervals_json, is_complete, bytes_on_disk, last_accessed_at, created_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(connection_id, grant_id, remote_track_id, source_version) DO UPDATE SET
                 local_library_id = excluded.local_library_id,
                 file_path = excluded.file_path,
                 total_size = excluded.total_size,
                 mime_type = excluded.mime_type,
                 intervals_json = excluded.intervals_json,
                 is_complete = excluded.is_complete,
                 bytes_on_disk = excluded.bytes_on_disk,
                 last_accessed_at = excluded.last_accessed_at",
        )
        .bind(connection_id)
        .bind(grant_id)
        .bind(remote_track_id)
        .bind(source_version)
        .bind(local_library_id)
        .bind(&file_path_str)
        .bind(total_size.min(i64::MAX as u64) as i64)
        .bind(mime_type)
        .bind(&intervals_json)
        .bind(is_complete)
        .bind(bytes_on_disk)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .map_err(|e| format!("failed to upsert cache entry: {e}"))?;

        tx.commit()
            .await
            .map_err(|e| format!("failed to commit cache entry: {e}"))?;

        Ok(())
    }

    async fn remove_files(rows: &[CacheRemovedRow]) -> u64 {
        let mut reclaimed = 0u64;
        for row in rows {
            reclaimed = reclaimed.saturating_add(row.bytes_on_disk.max(0) as u64);
            let _ = tokio::fs::remove_file(&row.file_path).await;
        }
        reclaimed
    }

    /// Transactionally retire all cache entries for a grant and delete their backing files.
    pub async fn invalidate_grant(
        &self,
        pool: &SqlitePool,
        grant_id: &str,
    ) -> Result<u64, sqlx::Error> {
        let mut tx = pool.begin().await?;
        let rows = sqlx::query_as::<_, CacheRemovedRow>(
            "SELECT file_path, bytes_on_disk FROM federation_cache_entries WHERE grant_id = ?",
        )
        .bind(grant_id)
        .fetch_all(&mut *tx)
        .await?;

        sqlx::query("DELETE FROM federation_cache_entries WHERE grant_id = ?")
            .bind(grant_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;

        Ok(Self::remove_files(&rows).await)
    }

    /// Transactionally retire all cache entries for a connection and delete their backing files.
    pub async fn invalidate_connection(
        &self,
        pool: &SqlitePool,
        connection_id: &str,
    ) -> Result<u64, sqlx::Error> {
        let mut tx = pool.begin().await?;
        let rows = sqlx::query_as::<_, CacheRemovedRow>(
            "SELECT file_path, bytes_on_disk FROM federation_cache_entries WHERE connection_id = ?",
        )
        .bind(connection_id)
        .fetch_all(&mut *tx)
        .await?;

        sqlx::query("DELETE FROM federation_cache_entries WHERE connection_id = ?")
            .bind(connection_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;

        Ok(Self::remove_files(&rows).await)
    }

    /// Transactionally retire all cached versions of a specific remote track on a connection.
    pub async fn invalidate_track(
        &self,
        pool: &SqlitePool,
        connection_id: &str,
        remote_track_id: &str,
    ) -> Result<u64, sqlx::Error> {
        let mut tx = pool.begin().await?;
        let rows = sqlx::query_as::<_, CacheRemovedRow>(
            "SELECT file_path, bytes_on_disk
             FROM federation_cache_entries
             WHERE connection_id = ? AND remote_track_id = ?",
        )
        .bind(connection_id)
        .bind(remote_track_id)
        .fetch_all(&mut *tx)
        .await?;

        sqlx::query(
            "DELETE FROM federation_cache_entries WHERE connection_id = ? AND remote_track_id = ?",
        )
        .bind(connection_id)
        .bind(remote_track_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        Ok(Self::remove_files(&rows).await)
    }

    /// Transactionally retire all cache entries and remove all backing files.
    pub async fn clear_all(&self, pool: &SqlitePool) -> Result<u64, sqlx::Error> {
        let mut tx = pool.begin().await?;
        let rows = sqlx::query_as::<_, CacheRemovedRow>(
            "SELECT file_path, bytes_on_disk FROM federation_cache_entries",
        )
        .fetch_all(&mut *tx)
        .await?;

        sqlx::query("DELETE FROM federation_cache_entries")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;

        let reclaimed = Self::remove_files(&rows).await;
        if self.cache_root.exists() {
            let _ = tokio::fs::remove_dir_all(&self.cache_root).await;
        }
        Ok(reclaimed)
    }

    /// Return aggregate and per-grant cache usage statistics.
    pub async fn stats(
        &self,
        pool: &SqlitePool,
        default_max: u64,
    ) -> Result<CacheStats, sqlx::Error> {
        let max_bytes = self.get_max_bytes(pool, default_max).await?;
        let rows = sqlx::query_as::<_, CacheScopeStatsRow>(
            "SELECT
                 connection_id,
                 grant_id,
                 local_library_id,
                 COALESCE(SUM(bytes_on_disk), 0) AS used_bytes,
                 COALESCE(SUM(CASE WHEN is_complete != 0 THEN 1 ELSE 0 END), 0) AS complete_entries,
                 COALESCE(SUM(CASE WHEN is_complete = 0 THEN 1 ELSE 0 END), 0) AS partial_entries
             FROM federation_cache_entries
             GROUP BY connection_id, grant_id, local_library_id
             ORDER BY used_bytes DESC, grant_id ASC",
        )
        .fetch_all(pool)
        .await?;

        let mut used_bytes = 0u64;
        let mut complete_entries = 0u64;
        let mut partial_entries = 0u64;
        let mut grants = Vec::with_capacity(rows.len());

        for row in rows {
            let scope_used = row.used_bytes.max(0) as u64;
            let scope_complete = row.complete_entries.max(0) as u64;
            let scope_partial = row.partial_entries.max(0) as u64;

            used_bytes = used_bytes.saturating_add(scope_used);
            complete_entries = complete_entries.saturating_add(scope_complete);
            partial_entries = partial_entries.saturating_add(scope_partial);

            grants.push(CacheScopeStats {
                connection_id: row.connection_id,
                grant_id: row.grant_id,
                local_library_id: row.local_library_id,
                used_bytes: scope_used,
                complete_entries: scope_complete,
                partial_entries: scope_partial,
            });
        }

        Ok(CacheStats {
            max_bytes,
            used_bytes,
            complete_entries,
            partial_entries,
            grants,
        })
    }
}

#[cfg(test)]
#[allow(clippy::useless_vec)]
mod tests {
    use super::*;
    use butyrka_db::Database;
    use uuid::Uuid;

    struct TempCacheDir(PathBuf);

    impl TempCacheDir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("butyrka-fed-cache-test-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn cache(&self) -> FederationCache {
            FederationCache::new(&self.0)
        }
    }

    impl Drop for TempCacheDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    async fn setup_db() -> Database {
        let db = Database::connect_in_memory().await.unwrap();
        db.run_migrations().await.unwrap();
        db
    }

    #[test]
    fn interval_set_merging_gaps_and_completeness() {
        let mut set = IntervalSet::default();
        assert!(!set.is_complete(0));
        assert!(!set.is_complete(100));
        assert_eq!(set.covered_bytes(), 0);

        // Degenerate interval ignored
        set.insert(10, 10);
        set.insert(20, 10);
        assert!(set.0.is_empty());

        // Insert out-of-order with a gap
        set.insert(60, 100);
        set.insert(0, 40);
        assert_eq!(set.0, vec![(0, 40), (60, 100)]);
        assert_eq!(set.covered_bytes(), 80);
        assert!(set.covers(0, 40));
        assert!(set.covers(10, 30));
        assert!(set.covers(60, 100));
        assert!(!set.covers(30, 70));
        assert!(!set.covers(0, 100));
        assert!(!set.is_complete(100));

        // Adjacent merge on left
        set.insert(40, 50);
        assert_eq!(set.0, vec![(0, 50), (60, 100)]);
        assert_eq!(set.covered_bytes(), 90);
        assert!(!set.is_complete(100));

        // Overlapping bridge fills the gap
        set.insert(45, 65);
        assert_eq!(set.0, vec![(0, 100)]);
        assert_eq!(set.covered_bytes(), 100);
        assert!(set.covers(0, 100));
        assert!(set.is_complete(100));
        assert!(!set.is_complete(101));
    }

    #[tokio::test]
    async fn partial_write_gap_rejection_and_completion() {
        let db = setup_db().await;
        let pool = db.pool();
        let tmp = TempCacheDir::new();
        let cache = tmp.cache();

        // Write [0, 50) and [60, 100) with a gap at [50, 60)
        cache
            .write_range(
                pool,
                1024,
                "conn-1",
                "grant-1",
                "lib-1",
                "track-1",
                "v1",
                100,
                "audio/flac",
                0,
                &vec![b'a'; 50],
            )
            .await
            .unwrap();
        cache
            .write_range(
                pool,
                1024,
                "conn-1",
                "grant-1",
                "lib-1",
                "track-1",
                "v1",
                100,
                "audio/flac",
                60,
                &vec![b'c'; 40],
            )
            .await
            .unwrap();

        // Covered spans succeed; spanning the gap misses
        assert!(cache
            .lookup_range(pool, "conn-1", "grant-1", "track-1", "v1", 0, 50)
            .await
            .unwrap()
            .is_some());
        assert!(cache
            .lookup_range(pool, "conn-1", "grant-1", "track-1", "v1", 60, 100)
            .await
            .unwrap()
            .is_some());
        assert!(cache
            .lookup_range(pool, "conn-1", "grant-1", "track-1", "v1", 40, 70)
            .await
            .unwrap()
            .is_none());

        let stats = cache.stats(pool, 1024).await.unwrap();
        assert_eq!(stats.used_bytes, 90);
        assert_eq!(stats.complete_entries, 0);
        assert_eq!(stats.partial_entries, 1);

        // Fill the gap [50, 60)
        cache
            .write_range(
                pool,
                1024,
                "conn-1",
                "grant-1",
                "lib-1",
                "track-1",
                "v1",
                100,
                "audio/flac",
                50,
                &vec![b'b'; 10],
            )
            .await
            .unwrap();

        let (path, total, mime) = cache
            .lookup_range(pool, "conn-1", "grant-1", "track-1", "v1", 0, 100)
            .await
            .unwrap()
            .expect("full range should now hit");
        assert_eq!(total, 100);
        assert_eq!(mime, "audio/flac");

        let bytes = tokio::fs::read(&path).await.unwrap();
        assert_eq!(&bytes[0..50], &vec![b'a'; 50][..]);
        assert_eq!(&bytes[50..60], &vec![b'b'; 10][..]);
        assert_eq!(&bytes[60..100], &vec![b'c'; 40][..]);

        let stats = cache.stats(pool, 1024).await.unwrap();
        assert_eq!(stats.used_bytes, 100);
        assert_eq!(stats.complete_entries, 1);
        assert_eq!(stats.partial_entries, 0);
    }

    #[tokio::test]
    async fn lru_eviction_respects_budget_and_access_order() {
        let db = setup_db().await;
        let pool = db.pool();
        let tmp = TempCacheDir::new();
        let cache = tmp.cache();

        let budget = 100u64;

        // Write track-1 (40 bytes) then track-2 (40 bytes) -> total 80 <= 100
        cache
            .write_range(
                pool,
                budget,
                "conn-1",
                "grant-1",
                "lib-1",
                "track-1",
                "v1",
                40,
                "audio/mpeg",
                0,
                &vec![1u8; 40],
            )
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        cache
            .write_range(
                pool,
                budget,
                "conn-1",
                "grant-1",
                "lib-1",
                "track-2",
                "v1",
                40,
                "audio/mpeg",
                0,
                &vec![2u8; 40],
            )
            .await
            .unwrap();

        // Touch track-1 so track-2 becomes the least recently used entry
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        let (path1, _, _) = cache
            .lookup_range(pool, "conn-1", "grant-1", "track-1", "v1", 0, 40)
            .await
            .unwrap()
            .unwrap();

        // Write track-3 (50 bytes): 80 + 50 > 100, so track-2 must be evicted; 40 + 50 = 90 <= 100
        cache
            .write_range(
                pool,
                budget,
                "conn-1",
                "grant-1",
                "lib-1",
                "track-3",
                "v1",
                50,
                "audio/mpeg",
                0,
                &vec![3u8; 50],
            )
            .await
            .unwrap();

        assert!(path1.exists());
        assert!(cache
            .lookup_range(pool, "conn-1", "grant-1", "track-1", "v1", 0, 40)
            .await
            .unwrap()
            .is_some());
        assert!(cache
            .lookup_range(pool, "conn-1", "grant-1", "track-2", "v1", 0, 40)
            .await
            .unwrap()
            .is_none());
        assert!(cache
            .lookup_range(pool, "conn-1", "grant-1", "track-3", "v1", 0, 50)
            .await
            .unwrap()
            .is_some());

        let stats = cache.stats(pool, budget).await.unwrap();
        assert_eq!(stats.used_bytes, 90);
        assert_eq!(stats.complete_entries, 2);
    }

    #[tokio::test]
    async fn zero_budget_disables_caching_and_clears_existing_entries() {
        let db = setup_db().await;
        let pool = db.pool();
        let tmp = TempCacheDir::new();
        let cache = tmp.cache();

        // Default zero budget skips writes
        cache
            .write_range(
                pool,
                0,
                "conn-1",
                "grant-1",
                "lib-1",
                "track-1",
                "v1",
                50,
                "audio/flac",
                0,
                &vec![0u8; 50],
            )
            .await
            .unwrap();
        assert!(cache
            .lookup_range(pool, "conn-1", "grant-1", "track-1", "v1", 0, 50)
            .await
            .unwrap()
            .is_none());

        // Enable budget and cache a file
        cache.set_max_bytes(pool, 1024).await.unwrap();
        assert_eq!(cache.get_max_bytes(pool, 0).await.unwrap(), 1024);

        cache
            .write_range(
                pool,
                1024,
                "conn-1",
                "grant-1",
                "lib-1",
                "track-1",
                "v1",
                50,
                "audio/flac",
                0,
                &vec![9u8; 50],
            )
            .await
            .unwrap();
        let (path, _, _) = cache
            .lookup_range(pool, "conn-1", "grant-1", "track-1", "v1", 0, 50)
            .await
            .unwrap()
            .unwrap();
        assert!(path.exists());

        // Setting budget back to 0 clears entries and backing files immediately
        cache.set_max_bytes(pool, 0).await.unwrap();
        assert_eq!(cache.get_max_bytes(pool, 999).await.unwrap(), 0);
        assert!(!path.exists());
        let stats = cache.stats(pool, 999).await.unwrap();
        assert_eq!(stats.max_bytes, 0);
        assert_eq!(stats.used_bytes, 0);
        assert_eq!(stats.complete_entries, 0);
    }

    #[tokio::test]
    async fn invalidation_by_track_grant_and_connection() {
        let db = setup_db().await;
        let pool = db.pool();
        let tmp = TempCacheDir::new();
        let cache = tmp.cache();

        cache
            .write_range(
                pool,
                4096,
                "conn-1",
                "grant-a",
                "lib-a",
                "track-1",
                "v1",
                30,
                "audio/flac",
                0,
                &vec![1u8; 30],
            )
            .await
            .unwrap();
        cache
            .write_range(
                pool,
                4096,
                "conn-1",
                "grant-a",
                "lib-a",
                "track-2",
                "v1",
                40,
                "audio/flac",
                0,
                &vec![2u8; 40],
            )
            .await
            .unwrap();
        cache
            .write_range(
                pool,
                4096,
                "conn-1",
                "grant-b",
                "lib-b",
                "track-3",
                "v1",
                50,
                "audio/flac",
                0,
                &vec![3u8; 50],
            )
            .await
            .unwrap();
        cache
            .write_range(
                pool,
                4096,
                "conn-2",
                "grant-c",
                "lib-c",
                "track-4",
                "v1",
                60,
                "audio/flac",
                0,
                &vec![4u8; 60],
            )
            .await
            .unwrap();

        let (p1, _, _) = cache
            .lookup_range(pool, "conn-1", "grant-a", "track-1", "v1", 0, 30)
            .await
            .unwrap()
            .unwrap();
        let (p2, _, _) = cache
            .lookup_range(pool, "conn-1", "grant-a", "track-2", "v1", 0, 40)
            .await
            .unwrap()
            .unwrap();
        let (p3, _, _) = cache
            .lookup_range(pool, "conn-1", "grant-b", "track-3", "v1", 0, 50)
            .await
            .unwrap()
            .unwrap();
        let (p4, _, _) = cache
            .lookup_range(pool, "conn-2", "grant-c", "track-4", "v1", 0, 60)
            .await
            .unwrap()
            .unwrap();

        // Invalidate single track
        let reclaimed = cache.invalidate_track(pool, "conn-1", "track-1").await.unwrap();
        assert_eq!(reclaimed, 30);
        assert!(!p1.exists());
        assert!(p2.exists());

        // Invalidate grant-a (only track-2 remains in grant-a)
        let reclaimed = cache.invalidate_grant(pool, "grant-a").await.unwrap();
        assert_eq!(reclaimed, 40);
        assert!(!p2.exists());
        assert!(p3.exists());

        // Invalidate conn-1 (removes grant-b's track-3, leaves conn-2 intact)
        let reclaimed = cache.invalidate_connection(pool, "conn-1").await.unwrap();
        assert_eq!(reclaimed, 50);
        assert!(!p3.exists());
        assert!(p4.exists());

        let stats = cache.stats(pool, 4096).await.unwrap();
        assert_eq!(stats.used_bytes, 60);
        assert_eq!(stats.grants.len(), 1);
        assert_eq!(stats.grants[0].grant_id, "grant-c");
    }
}
