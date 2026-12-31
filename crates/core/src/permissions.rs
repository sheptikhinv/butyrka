use chrono::Utc;
use sqlx::SqlitePool;

use butyrka_db::models::{LibraryAccessRow, UserRow};

use crate::error::CoreError;

/// Returns all library IDs that the given user is allowed to read/play.
pub async fn accessible_library_ids(
    pool: &SqlitePool,
    user: &UserRow,
) -> Result<Vec<String>, CoreError> {
    if user.is_admin() {
        let rows: Vec<String> = sqlx::query_scalar("SELECT id FROM libraries ORDER BY name ASC")
            .fetch_all(pool)
            .await?;
        return Ok(rows);
    }

    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT la.library_id
         FROM library_access la
         JOIN libraries l ON l.id = la.library_id
         WHERE la.user_id = ?
         ORDER BY l.name ASC",
    )
    .bind(&user.id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn can_access_library(
    pool: &SqlitePool,
    user: &UserRow,
    library_id: &str,
) -> Result<bool, CoreError> {
    if user.is_admin() {
        return Ok(true);
    }
    let exists: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM library_access WHERE library_id = ? AND user_id = ?",
    )
    .bind(library_id)
    .bind(&user.id)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
}

pub async fn can_curate_library(
    pool: &SqlitePool,
    user: &UserRow,
    library_id: &str,
) -> Result<bool, CoreError> {
    if user.is_admin() {
        return Ok(true);
    }
    if user.role != "curator" {
        return Ok(false);
    }
    let row: Option<(bool,)> = sqlx::query_as(
        "SELECT can_curate FROM library_access WHERE library_id = ? AND user_id = ?",
    )
    .bind(library_id)
    .bind(&user.id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| r.0).unwrap_or(false))
}

pub async fn can_delete_originals(
    pool: &SqlitePool,
    user: &UserRow,
    library_id: &str,
) -> Result<bool, CoreError> {
    if user.is_admin() {
        return Ok(true);
    }
    if user.role != "curator" {
        return Ok(false);
    }
    let row: Option<(bool,)> = sqlx::query_as(
        "SELECT can_delete_originals FROM library_access WHERE library_id = ? AND user_id = ?",
    )
    .bind(library_id)
    .bind(&user.id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| r.0).unwrap_or(false))
}

pub async fn grant_library_access(
    pool: &SqlitePool,
    library_id: &str,
    user_id: &str,
    can_curate: bool,
    can_delete_originals: bool,
) -> Result<(), CoreError> {
    let now = Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO library_access (library_id, user_id, can_curate, can_delete_originals, granted_at)
         VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(library_id, user_id) DO UPDATE SET
           can_curate = excluded.can_curate,
           can_delete_originals = excluded.can_delete_originals",
    )
    .bind(library_id)
    .bind(user_id)
    .bind(can_curate)
    .bind(can_delete_originals)
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn revoke_library_access(
    pool: &SqlitePool,
    library_id: &str,
    user_id: &str,
) -> Result<(), CoreError> {
    sqlx::query("DELETE FROM library_access WHERE library_id = ? AND user_id = ?")
        .bind(library_id)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn list_library_access_for_library(
    pool: &SqlitePool,
    library_id: &str,
) -> Result<Vec<LibraryAccessRow>, CoreError> {
    Ok(sqlx::query_as::<_, LibraryAccessRow>(
        "SELECT * FROM library_access WHERE library_id = ? ORDER BY granted_at ASC",
    )
    .bind(library_id)
    .fetch_all(pool)
    .await?)
}

pub async fn list_library_access_for_user(
    pool: &SqlitePool,
    user_id: &str,
) -> Result<Vec<LibraryAccessRow>, CoreError> {
    Ok(sqlx::query_as::<_, LibraryAccessRow>(
        "SELECT * FROM library_access WHERE user_id = ? ORDER BY granted_at ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?)
}
