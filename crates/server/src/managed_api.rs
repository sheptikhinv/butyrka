use std::path::PathBuf;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::{header, HeaderMap, Response, StatusCode};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use butyrka_core::auth::validate_session;
use butyrka_core::catalog::{get_library_by_id, upsert_track_override};
use butyrka_core::managed::{
    apply_import_job, create_and_inspect_import_job, get_import_job_detail, get_import_job_row,
    get_or_default_managed_settings, list_import_jobs_for_libraries, render_path_template,
    run_metadata_worker_for_job, save_import_decision, split_mixed_import_job,
    upsert_managed_settings, SaveDecisionInput,
};
use butyrka_core::permissions::{can_curate_library, can_delete_originals};
use butyrka_core::CoreError;
use butyrka_db::models::UserRow;
use butyrka_media::{is_supported_audio_file, open_range_stream, parse_range_header};

use crate::admin_api::ApiError;
use crate::app::AppState;

pub fn managed_router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/managed/preview-template", post(preview_template))
        .route(
            "/api/v1/managed/libraries/{id}/settings",
            get(get_settings).put(put_settings),
        )
        .route(
            "/api/v1/managed/libraries/{id}/upload",
            post(upload_batch).layer(DefaultBodyLimit::max(512 * 1024 * 1024)),
        )
        .route("/api/v1/managed/libraries/{id}/scan-inbox", post(scan_inbox))
        .route("/api/v1/managed/jobs", get(list_jobs))
        .route("/api/v1/managed/jobs/{id}", get(get_job))
        .route("/api/v1/managed/jobs/{id}/match", post(match_job))
        .route("/api/v1/managed/jobs/{id}/split", post(split_job))
        .route("/api/v1/managed/jobs/{id}/decision", put(put_decision))
        .route("/api/v1/managed/jobs/{id}/apply", post(apply_job))
        .route("/api/v1/managed/jobs/{id}/skip", post(skip_job))
        .route("/api/v1/managed/jobs/{id}/originals", delete(delete_originals))
        .route("/api/v1/managed/items/{id}/stream", get(stream_item))
        .route("/api/v1/catalog/tracks/{id}/override", patch(patch_track_override))
        .with_state(state)
}

fn extract_token(headers: &HeaderMap) -> Option<String> {
    if let Some(auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        && let Some(bearer) = auth.strip_prefix("Bearer ")
    {
        let t = bearer.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
        for part in cookie_hdr.split(';') {
            if let Some((k, v)) = part.trim().split_once('=')
                && k.trim() == "butyrka_session"
            {
                let t = v.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }
    None
}

async fn require_user(state: &AppState, headers: &HeaderMap) -> Result<UserRow, ApiError> {
    let token = extract_token(headers)
        .ok_or_else(|| ApiError(CoreError::Unauthorized("authentication required".into())))?;
    Ok(validate_session(&state.core.db, &token).await?)
}

async fn require_admin(state: &AppState, headers: &HeaderMap) -> Result<UserRow, ApiError> {
    let u = require_user(state, headers).await?;
    if !u.is_admin() {
        return Err(ApiError(CoreError::Forbidden("admin role required".into())));
    }
    Ok(u)
}

async fn require_curator(
    state: &AppState,
    headers: &HeaderMap,
    library_id: &str,
) -> Result<UserRow, ApiError> {
    let u = require_user(state, headers).await?;
    if !can_curate_library(state.core.db.pool(), &u, library_id).await? {
        return Err(ApiError(CoreError::Forbidden(
            "curator permission required for this library".into(),
        )));
    }
    Ok(u)
}

async fn curatable_managed_library_ids(
    state: &AppState,
    user: &UserRow,
) -> Result<Vec<String>, ApiError> {
    let pool = state.core.db.pool();
    if user.is_admin() {
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT id FROM libraries WHERE kind = 'managed' ORDER BY name ASC")
                .fetch_all(pool)
                .await
                .map_err(|e| ApiError(CoreError::Sqlx(e)))?;
        return Ok(rows);
    }
    if user.role != "curator" {
        return Err(ApiError(CoreError::Forbidden(
            "curator or admin role required".into(),
        )));
    }
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT l.id FROM libraries l
         JOIN library_access la ON la.library_id = l.id
         WHERE l.kind = 'managed' AND la.user_id = ? AND la.can_curate = 1
         ORDER BY l.name ASC",
    )
    .bind(&user.id)
    .fetch_all(pool)
    .await
    .map_err(|e| ApiError(CoreError::Sqlx(e)))?;
    Ok(rows)
}

#[derive(Deserialize)]
struct PreviewTemplateReq {
    path_template: String,
    album_artist: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    year: Option<i64>,
    disc_number: Option<i64>,
    track_number: Option<i64>,
    title: Option<String>,
    ext: Option<String>,
}

async fn preview_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<PreviewTemplateReq>,
) -> Result<Json<Value>, ApiError> {
    let _user = require_user(&state, &headers).await?;
    let preview = render_path_template(
        &req.path_template,
        req.album_artist.as_deref().unwrap_or("Studio Ensemble"),
        req.artist.as_deref().unwrap_or("Studio Ensemble"),
        req.album.as_deref().unwrap_or("Pacific"),
        req.year.or(Some(1978)),
        req.disc_number.or(Some(1)),
        req.track_number.or(Some(2)),
        req.title.as_deref().unwrap_or("Night Train"),
        req.ext.as_deref().unwrap_or("flac"),
    );
    Ok(Json(json!({ "preview_path": preview })))
}

async fn get_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _user = require_curator(&state, &headers, &id).await?;
    let settings =
        get_or_default_managed_settings(state.core.db.pool(), &state.core.data_dir, &id).await?;
    Ok(Json(json!({ "settings": settings })))
}

fn deserialize_double_option<'de, D, T>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Some(Option::deserialize(de)?))
}

#[derive(Deserialize)]
struct PutSettingsReq {
    inbox_path: Option<String>,
    path_template: Option<String>,
    write_tags: Option<bool>,
    enable_metadata_worker: Option<bool>,
    enable_chroma: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    auto_accept_max_distance: Option<Option<f64>>,
}

async fn put_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<PutSettingsReq>,
) -> Result<Json<Value>, ApiError> {
    let _admin = require_admin(&state, &headers).await?;
    let settings = upsert_managed_settings(
        state.core.db.pool(),
        &state.core.data_dir,
        &id,
        req.inbox_path.as_deref(),
        req.path_template.as_deref(),
        req.write_tags,
        req.enable_metadata_worker,
        req.enable_chroma,
        req.auto_accept_max_distance,
    )
    .await?;
    Ok(Json(json!({ "settings": settings })))
}

async fn upload_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(library_id): Path<String>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let user = require_curator(&state, &headers, &library_id).await?;
    let lib = get_library_by_id(state.core.db.pool(), &library_id).await?;
    if lib.kind != "managed" {
        return Err(ApiError(CoreError::InvalidInput(
            "uploads are only allowed on managed libraries".into(),
        )));
    }

    let settings =
        get_or_default_managed_settings(state.core.db.pool(), &state.core.data_dir, &library_id)
            .await?;
    let inbox_root = PathBuf::from(
        settings
            .inbox_path
            .unwrap_or_else(|| state.core.data_dir.join("inbox").join(&library_id).to_string_lossy().into_owned()),
    );
    let batch_dir = inbox_root.join(format!("upload-{}", Uuid::new_v4().simple()));
    tokio::fs::create_dir_all(&batch_dir)
        .await
        .map_err(|e| ApiError(CoreError::Internal(format!("create inbox batch dir: {e}"))))?;

    let mut group_name: Option<String> = None;
    let mut saved_count = 0usize;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError(CoreError::InvalidInput(format!("multipart error: {e}"))))?
    {
        let field_name = field.name().unwrap_or("").to_string();
        if field_name == "group_name" {
            let txt = field.text().await.unwrap_or_default();
            let trimmed = txt.trim();
            if !trimmed.is_empty() {
                group_name = Some(trimmed.to_string());
            }
            continue;
        }

        let Some(raw_filename) = field.file_name().map(str::to_string) else {
            continue;
        };
        // Sanitize relative path from upload preserving nested folder names safely
        let safe_rel: PathBuf = PathBuf::from(&raw_filename)
            .components()
            .filter_map(|c| match c {
                std::path::Component::Normal(p) => Some(p.to_os_string()),
                _ => None,
            })
            .collect();
        if safe_rel.as_os_str().is_empty() {
            continue;
        }

        let data = field
            .bytes()
            .await
            .map_err(|e| ApiError(CoreError::InvalidInput(format!("read upload field: {e}"))))?;
        let dest = batch_dir.join(&safe_rel);
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| ApiError(CoreError::Internal(e.to_string())))?;
        }
        tokio::fs::write(&dest, &data)
            .await
            .map_err(|e| ApiError(CoreError::Internal(e.to_string())))?;
        if is_supported_audio_file(&dest) {
            saved_count += 1;
        }
    }

    if saved_count == 0 {
        let _ = tokio::fs::remove_dir_all(&batch_dir).await;
        return Err(ApiError(CoreError::InvalidInput(
            "upload contained no supported audio files".into(),
        )));
    }

    let detail = create_and_inspect_import_job(
        &state.core,
        &library_id,
        Some(&user.id),
        group_name.as_deref(),
        &batch_dir,
    )
    .await?;

    Ok((StatusCode::CREATED, Json(json!({ "job": detail }))))
}

async fn scan_inbox(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(library_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = require_curator(&state, &headers, &library_id).await?;
    let settings =
        get_or_default_managed_settings(state.core.db.pool(), &state.core.data_dir, &library_id)
            .await?;
    let inbox_root = PathBuf::from(
        settings
            .inbox_path
            .unwrap_or_else(|| state.core.data_dir.join("inbox").join(&library_id).to_string_lossy().into_owned()),
    );

    if !inbox_root.is_dir() {
        return Ok(Json(json!({ "created_jobs": [] })));
    }

    // Find immediate subdirectories (or root audio files) not already tracked by an active import job
    let existing_dirs: Vec<String> = sqlx::query_scalar(
        "SELECT source_dir FROM import_jobs WHERE library_id = ?",
    )
    .bind(&library_id)
    .fetch_all(state.core.db.pool())
    .await
    .map_err(|e| ApiError(CoreError::Sqlx(e)))?;
    let seen: std::collections::HashSet<String> = existing_dirs.into_iter().collect();

    let subdirs: Vec<PathBuf> = tokio::task::spawn_blocking({
        let inbox = inbox_root.clone();
        move || {
            let mut dirs = Vec::new();
            let mut root_has_audio = false;
            if let Ok(rd) = std::fs::read_dir(&inbox) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if p.is_dir() {
                        dirs.push(p);
                    } else if p.is_file() && is_supported_audio_file(&p) {
                        root_has_audio = true;
                    }
                }
            }
            if root_has_audio {
                dirs.push(inbox);
            }
            dirs.sort();
            dirs
        }
    })
    .await
    .unwrap_or_default();

    let mut created = Vec::new();
    for dir in subdirs {
        let dir_str = dir.to_string_lossy().into_owned();
        if seen.contains(&dir_str) {
            continue;
        }
        if let Ok(job) =
            create_and_inspect_import_job(&state.core, &library_id, Some(&user.id), None, &dir)
                .await
        {
            created.push(job);
        }
    }

    Ok(Json(json!({ "created_jobs": created })))
}

#[derive(Deserialize)]
struct ListJobsQuery {
    library_id: Option<String>,
    status: Option<String>,
}

async fn list_jobs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ListJobsQuery>,
) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let mut allowed = curatable_managed_library_ids(&state, &user).await?;
    if let Some(ref lid) = q.library_id {
        allowed.retain(|id| id == lid);
    }
    let jobs =
        list_import_jobs_for_libraries(state.core.db.pool(), &allowed, q.status.as_deref()).await?;
    Ok(Json(json!({ "jobs": jobs })))
}

async fn get_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let job = get_import_job_row(state.core.db.pool(), &id).await?;
    let _curator = require_curator(&state, &headers, &job.library_id).await?;
    let detail = get_import_job_detail(&state.core, &id).await?;
    Ok(Json(json!({ "job": detail })))
}

async fn match_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let job = get_import_job_row(state.core.db.pool(), &id).await?;
    let _curator = require_curator(&state, &headers, &job.library_id).await?;
    let _ = run_metadata_worker_for_job(&state.core, &id).await?;
    let detail = get_import_job_detail(&state.core, &id).await?;
    Ok(Json(json!({ "job": detail })))
}

async fn split_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let job = get_import_job_row(state.core.db.pool(), &id).await?;
    let _curator = require_curator(&state, &headers, &job.library_id).await?;
    let jobs = split_mixed_import_job(&state.core, &id).await?;
    Ok(Json(json!({ "jobs": jobs })))
}

async fn put_decision(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<SaveDecisionInput>,
) -> Result<Json<Value>, ApiError> {
    let job = get_import_job_row(state.core.db.pool(), &id).await?;
    let _curator = require_curator(&state, &headers, &job.library_id).await?;
    let detail = save_import_decision(&state.core, &id, req).await?;
    Ok(Json(json!({ "job": detail })))
}

async fn apply_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let job = get_import_job_row(state.core.db.pool(), &id).await?;
    let _curator = require_curator(&state, &headers, &job.library_id).await?;
    let detail = apply_import_job(&state.core, &id, None).await?;
    Ok(Json(json!({ "job": detail })))
}

async fn skip_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let job = get_import_job_row(state.core.db.pool(), &id).await?;
    let _curator = require_curator(&state, &headers, &job.library_id).await?;
    let detail = save_import_decision(
        &state.core,
        &id,
        SaveDecisionInput {
            expected_revision: None,
            decision_mode: "skip".into(),
            selected_candidate_id: None,
            manual_draft: None,
            items: Vec::new(),
        },
    )
    .await?;
    Ok(Json(json!({ "job": detail })))
}

async fn delete_originals(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let job = get_import_job_row(state.core.db.pool(), &id).await?;
    if !can_delete_originals(state.core.db.pool(), &user, &job.library_id).await? {
        return Err(ApiError(CoreError::Forbidden(
            "delete_originals permission is required".into(),
        )));
    }
    let src_dir = PathBuf::from(&job.source_dir);
    let mut removed = 0usize;
    let items = butyrka_core::managed::list_import_items(state.core.db.pool(), &id).await?;
    for it in items {
        let p = PathBuf::from(&it.source_path);
        if p.is_file() && tokio::fs::remove_file(&p).await.is_ok() {
            removed += 1;
        }
    }
    if src_dir.is_dir() {
        let _ = tokio::fs::remove_dir(&src_dir).await;
    }
    Ok(Json(json!({ "removed_files": removed })))
}

async fn stream_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(item_id): Path<String>,
) -> Result<Response<Body>, ApiError> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT j.library_id, i.source_path
         FROM import_items i
         JOIN import_jobs j ON j.id = i.job_id
         WHERE i.id = ?",
    )
    .bind(&item_id)
    .fetch_optional(state.core.db.pool())
    .await
    .map_err(|e| ApiError(CoreError::Sqlx(e)))?;

    let Some((library_id, source_path)) = row else {
        return Err(ApiError(CoreError::NotFound("import item not found".into())));
    };
    let _curator = require_curator(&state, &headers, &library_id).await?;

    let full_path = PathBuf::from(&source_path);
    let meta = tokio::fs::metadata(&full_path)
        .await
        .map_err(|e| ApiError(CoreError::Unavailable(e.to_string())))?;
    let total = meta.len();
    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());
    let parsed_range = match range_hdr {
        Some(h) => parse_range_header(h, total).ok().flatten(),
        None => None,
    };
    let (len, stream) = open_range_stream(&full_path, parsed_range)
        .await
        .map_err(|e| ApiError(CoreError::Media(e)))?;
    let mime = full_path
        .extension()
        .and_then(|e| e.to_str())
        .map(butyrka_media::mime_type_for_extension)
        .unwrap_or("application/octet-stream");

    let mut resp = Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, len.to_string());
    if let Some(r) = parsed_range {
        resp = resp
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, r.content_range_header());
    } else {
        resp = resp.status(StatusCode::OK);
    }
    Ok(resp.body(Body::from_stream(stream)).unwrap())
}

#[derive(Deserialize)]
struct TrackOverrideReq {
    title: Option<String>,
    artist_name: Option<String>,
    album_title: Option<String>,
    track_number: Option<i64>,
    disc_number: Option<i64>,
    year: Option<i64>,
    genre: Option<String>,
}

async fn patch_track_override(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(track_id): Path<String>,
    Json(req): Json<TrackOverrideReq>,
) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let lib_id: Option<String> = sqlx::query_scalar("SELECT library_id FROM tracks WHERE id = ?")
        .bind(&track_id)
        .fetch_optional(state.core.db.pool())
        .await
        .map_err(|e| ApiError(CoreError::Sqlx(e)))?;
    let Some(library_id) = lib_id else {
        return Err(ApiError(CoreError::NotFound("track not found".into())));
    };
    if !can_curate_library(state.core.db.pool(), &user, &library_id).await? {
        return Err(ApiError(CoreError::Forbidden(
            "curator or admin permission required to override metadata".into(),
        )));
    }

    upsert_track_override(
        state.core.db.pool(),
        &track_id,
        &user.id,
        req.title.as_deref(),
        req.artist_name.as_deref(),
        req.album_title.as_deref(),
        req.track_number,
        req.disc_number,
        req.year,
        req.genre.as_deref(),
    )
    .await?;

    let updated = butyrka_core::catalog::get_track_for_user(state.core.db.pool(), &user, &track_id).await?;
    Ok(Json(json!({ "track": updated })))
}
