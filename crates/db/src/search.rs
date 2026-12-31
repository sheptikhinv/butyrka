use sqlx::SqlitePool;
use unicode_normalization::UnicodeNormalization;

use crate::error::DbError;

/// Normalize text for multilingual search (NFKC + lowercase + basic Cyrillic/Latin transliteration aid).
pub fn normalize_for_search(input: &str) -> String {
    let nfkc: String = input.nfkc().collect();
    let lower = nfkc.to_lowercase();
    let mut extras = Vec::new();
    let translit = transliterate_cyrillic(&lower);
    if translit != lower {
        extras.push(translit);
    }
    if extras.is_empty() {
        lower
    } else {
        format!("{lower} {}", extras.join(" "))
    }
}

/// Simple deterministic Cyrillic-to-Latin transliteration so queries in Latin can match Cyrillic titles too.
pub fn transliterate_cyrillic(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            'а' => out.push('a'),
            'б' => out.push('b'),
            'в' => out.push('v'),
            'г' => out.push('g'),
            'д' => out.push('d'),
            'е' => out.push('e'),
            'ё' => out.push_str("yo"),
            'ж' => out.push_str("zh"),
            'з' => out.push('z'),
            'и' => out.push('i'),
            'й' => out.push('y'),
            'к' => out.push('k'),
            'л' => out.push('l'),
            'м' => out.push('m'),
            'н' => out.push('n'),
            'о' => out.push('o'),
            'п' => out.push('p'),
            'р' => out.push('r'),
            'с' => out.push('s'),
            'т' => out.push('t'),
            'у' => out.push('u'),
            'ф' => out.push('f'),
            'х' => out.push_str("kh"),
            'ц' => out.push_str("ts"),
            'ч' => out.push_str("ch"),
            'ш' => out.push_str("sh"),
            'щ' => out.push_str("shch"),
            'ъ' | 'ь' => {}
            'ы' => out.push('y'),
            'э' => out.push('e'),
            'ю' => out.push_str("yu"),
            'я' => out.push_str("ya"),
            other => out.push(other),
        }
    }
    out
}

/// Returns true if the string contains CJK/Hiragana/Katakana characters.
pub fn contains_cjk(input: &str) -> bool {
    input.chars().any(|c| {
        matches!(
            c as u32,
            0x3040..=0x309F // Hiragana
            | 0x30A0..=0x30FF // Katakana
            | 0x3400..=0x4DBF // CJK Ext A
            | 0x4E00..=0x9FFF // CJK Unified
            | 0xF900..=0xFAFF // CJK Compatibility
            | 0xFF66..=0xFF9F // Halfwidth Katakana
        )
    })
}

/// Upsert a track into both FTS5 indexes (unicode61 + trigram).
pub async fn upsert_track_fts(
    pool: &SqlitePool,
    track_id: &str,
    library_id: &str,
    title: &str,
    artist_name: &str,
    album_title: &str,
    genre: Option<&str>,
) -> Result<(), DbError> {
    let genre_str = genre.unwrap_or("");
    let combined = format!("{title} {artist_name} {album_title} {genre_str}");
    let search_norm = normalize_for_search(&combined);
    let trigram_text = format!("{} {}", combined.nfkc().collect::<String>().to_lowercase(), search_norm);

    sqlx::query("DELETE FROM tracks_fts WHERE track_id = ?")
        .bind(track_id)
        .execute(pool)
        .await?;
    sqlx::query(
        "INSERT INTO tracks_fts (track_id, library_id, title, artist_name, album_title, genre, search_norm)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(track_id)
    .bind(library_id)
    .bind(title)
    .bind(artist_name)
    .bind(album_title)
    .bind(genre_str)
    .bind(&search_norm)
    .execute(pool)
    .await?;

    sqlx::query("DELETE FROM tracks_fts_trigram WHERE track_id = ?")
        .bind(track_id)
        .execute(pool)
        .await?;
    sqlx::query(
        "INSERT INTO tracks_fts_trigram (track_id, library_id, search_text) VALUES (?, ?, ?)",
    )
    .bind(track_id)
    .bind(library_id)
    .bind(&trigram_text)
    .execute(pool)
    .await?;

    Ok(())
}

pub async fn delete_track_fts(pool: &SqlitePool, track_id: &str) -> Result<(), DbError> {
    sqlx::query("DELETE FROM tracks_fts WHERE track_id = ?")
        .bind(track_id)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM tracks_fts_trigram WHERE track_id = ?")
        .bind(track_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete_library_fts(pool: &SqlitePool, library_id: &str) -> Result<(), DbError> {
    sqlx::query("DELETE FROM tracks_fts WHERE library_id = ?")
        .bind(library_id)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM tracks_fts_trigram WHERE library_id = ?")
        .bind(library_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Build an FTS5 unicode61 prefix query from raw user input.
pub fn build_fts_query(raw: &str) -> Option<String> {
    let normalized: String = raw.nfkc().collect();
    let tokens: Vec<String> = normalized
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{}\"*", t.replace('"', "")))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" AND "))
    }
}

/// Build a safe FTS5 trigram query when input has at least 3 characters.
pub fn build_trigram_query(raw: &str) -> Option<String> {
    let normalized: String = raw.nfkc().collect::<String>().trim().to_lowercase();
    if normalized.chars().count() < 3 {
        return None;
    }
    let escaped = normalized.replace('"', "");
    if escaped.chars().count() < 3 {
        return None;
    }
    Some(format!("\"{escaped}\""))
}

/// Search track IDs restricted to `allowed_library_ids` BEFORE pagination.
/// Handles Latin, Cyrillic, Japanese (CJK/Hiragana/Katakana), mixed scripts and NFKC normalization.
pub async fn search_track_ids(
    pool: &SqlitePool,
    query: &str,
    allowed_library_ids: &[String],
    limit: i64,
    offset: i64,
) -> Result<Vec<String>, DbError> {
    if allowed_library_ids.is_empty() {
        return Ok(Vec::new());
    }

    let trimmed = query.trim();
    let placeholders = std::iter::repeat_n("?", allowed_library_ids.len())
        .collect::<Vec<_>>()
        .join(",");

    if trimmed.is_empty() || trimmed == "\"\"" {
        let sql = format!(
            "SELECT t.id FROM tracks t
             WHERE t.library_id IN ({placeholders}) AND t.is_available = 1
             ORDER BY t.created_at DESC
             LIMIT ? OFFSET ?"
        );
        let mut q = sqlx::query_scalar::<_, String>(&sql);
        for lib in allowed_library_ids {
            q = q.bind(lib);
        }
        q = q.bind(limit).bind(offset);
        return Ok(q.fetch_all(pool).await?);
    }

    let nfkc: String = trimmed.nfkc().collect::<String>().to_lowercase();

    // 1. Try trigram for CJK queries >= 3 chars
    if contains_cjk(&nfkc) {
        if let Some(tri) = build_trigram_query(&nfkc) {
            let sql = format!(
                "SELECT f.track_id
                 FROM tracks_fts_trigram f
                 JOIN tracks t ON t.id = f.track_id
                 WHERE f.library_id IN ({placeholders})
                   AND t.is_available = 1
                   AND tracks_fts_trigram MATCH ?
                 ORDER BY bm25(tracks_fts_trigram)
                 LIMIT ? OFFSET ?"
            );
            let mut q = sqlx::query_scalar::<_, String>(&sql);
            for lib in allowed_library_ids {
                q = q.bind(lib);
            }
            q = q.bind(&tri).bind(limit).bind(offset);
            let rows = q.fetch_all(pool).await?;
            if !rows.is_empty() {
                return Ok(rows);
            }
        }
        // Short CJK (1-2 chars) or fallback substring match bounded to accessible libraries
        let like_pattern = format!("%{nfkc}%");
        let sql = format!(
            "SELECT t.id
             FROM tracks t
             LEFT JOIN track_overrides ov ON ov.track_id = t.id
             WHERE t.library_id IN ({placeholders})
               AND t.is_available = 1
               AND (
                   LOWER(COALESCE(ov.title, t.title)) LIKE ?
                   OR LOWER(COALESCE(ov.artist_name, t.artist_name)) LIKE ?
                   OR LOWER(COALESCE(ov.album_title, t.album_title)) LIKE ?
                   OR LOWER(COALESCE(ov.genre, t.genre, '')) LIKE ?
               )
             ORDER BY t.title COLLATE NOCASE
             LIMIT ? OFFSET ?"
        );
        let mut q = sqlx::query_scalar::<_, String>(&sql);
        for lib in allowed_library_ids {
            q = q.bind(lib);
        }
        q = q
            .bind(&like_pattern)
            .bind(&like_pattern)
            .bind(&like_pattern)
            .bind(&like_pattern)
            .bind(limit)
            .bind(offset);
        return Ok(q.fetch_all(pool).await?);
    }

    // 2. Standard unicode61 FTS5 query (Latin, Cyrillic, mixed, transliteration)
    if let Some(fts_q) = build_fts_query(&nfkc) {
        let sql = format!(
            "SELECT f.track_id
             FROM tracks_fts f
             JOIN tracks t ON t.id = f.track_id
             WHERE f.library_id IN ({placeholders})
               AND t.is_available = 1
               AND tracks_fts MATCH ?
             ORDER BY bm25(tracks_fts, 0.0, 0.0, 4.0, 3.0, 2.0, 1.0, 1.0)
             LIMIT ? OFFSET ?"
        );
        let mut q = sqlx::query_scalar::<_, String>(&sql);
        for lib in allowed_library_ids {
            q = q.bind(lib);
        }
        q = q.bind(&fts_q).bind(limit).bind(offset);
        let rows = q.fetch_all(pool).await?;
        if !rows.is_empty() {
            return Ok(rows);
        }
    }

    // 3. Fallback trigram substring match for partial mid-word queries
    if let Some(tri) = build_trigram_query(&nfkc) {
        let sql = format!(
            "SELECT f.track_id
             FROM tracks_fts_trigram f
             JOIN tracks t ON t.id = f.track_id
             WHERE f.library_id IN ({placeholders})
               AND t.is_available = 1
               AND tracks_fts_trigram MATCH ?
             ORDER BY bm25(tracks_fts_trigram)
             LIMIT ? OFFSET ?"
        );
        let mut q = sqlx::query_scalar::<_, String>(&sql);
        for lib in allowed_library_ids {
            q = q.bind(lib);
        }
        q = q.bind(&tri).bind(limit).bind(offset);
        return Ok(q.fetch_all(pool).await?);
    }

    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pool::Database;

    #[tokio::test]
    async fn multilingual_fts_respects_library_permissions() {
        let db = Database::connect_in_memory().await.unwrap();
        db.run_migrations().await.unwrap();
        let pool = db.pool();

        sqlx::query(
            "INSERT INTO libraries (id, name, kind, root_path, owner_instance_id, created_at, updated_at)
             VALUES ('lib-ru', 'Russian Rap', 'external', '/music/ru', 'inst-1', '2026-01-01', '2026-01-01'),
                    ('lib-jp', 'Japanese', 'external', '/music/jp', 'inst-1', '2026-01-01', '2026-01-01')",
        )
        .execute(pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO tracks (id, library_id, artist_name, album_title, title, duration_ms, origin_instance_id, created_at, updated_at)
             VALUES ('t1', 'lib-ru', 'Скриптонит', 'Дом с нормальными явлениями', 'Притон', 210000, 'inst-1', '2026-01-01', '2026-01-01'),
                    ('t2', 'lib-jp', '宇多田ヒカル', 'First Love', '東京の夜', 240000, 'inst-1', '2026-01-01', '2026-01-01')",
        )
        .execute(pool)
        .await
        .unwrap();

        upsert_track_fts(pool, "t1", "lib-ru", "Притон", "Скриптонит", "Дом с нормальными явлениями", Some("Hip-Hop"))
            .await
            .unwrap();
        upsert_track_fts(pool, "t2", "lib-jp", "東京の夜", "宇多田ヒカル", "First Love", Some("J-Pop"))
            .await
            .unwrap();

        // Cyrillic exact & prefix
        let res = search_track_ids(pool, "Скриптонит", &["lib-ru".into()], 10, 0)
            .await
            .unwrap();
        assert_eq!(res, vec!["t1"]);

        // Transliterated Latin query matching Cyrillic!
        let res_tr = search_track_ids(pool, "skriptonit", &["lib-ru".into()], 10, 0)
            .await
            .unwrap();
        assert_eq!(res_tr, vec!["t1"]);

        // Permission enforcement: lib-jp user cannot see lib-ru track
        let res_denied = search_track_ids(pool, "Притон", &["lib-jp".into()], 10, 0)
            .await
            .unwrap();
        assert!(res_denied.is_empty());

        // Japanese 2-char and 4-char CJK queries
        let res_jp2 = search_track_ids(pool, "東京", &["lib-jp".into()], 10, 0)
            .await
            .unwrap();
        assert_eq!(res_jp2, vec!["t2"]);

        let res_jp4 = search_track_ids(pool, "宇多田ヒカル", &["lib-jp".into()], 10, 0)
            .await
            .unwrap();
        assert_eq!(res_jp4, vec!["t2"]);
    }
}
