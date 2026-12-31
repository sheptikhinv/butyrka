use std::path::PathBuf;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, Response, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use butyrka_core::auth::{
    authenticate_password, create_first_admin, create_session, create_user, delete_session,
    delete_user, list_users, update_user, user_count, validate_session,
};
use butyrka_core::catalog::{
    create_library, delete_library, get_album_for_user, get_artist_for_user, get_artwork_for_user,
    get_library_by_id, get_track_for_user, list_albums_for_user, list_artists_for_user,
    list_libraries_for_user, resolve_playable_source, search_for_user, update_library,
    PlayableSource,
};
use butyrka_core::permissions::{
    grant_library_access, list_library_access_for_library, list_library_access_for_user,
    revoke_library_access,
};
use butyrka_core::scanner::{list_scan_jobs, scan_library};
use butyrka_core::userdata::{
    create_playlist, delete_playlist, get_catalog_stats, get_playlist, list_playlists,
    list_recent_plays,
};
use butyrka_core::CoreError;
use butyrka_db::models::{UserRole, UserRow};
use butyrka_media::{
    ffmpeg_available, load_artwork_resized, open_range_stream, parse_range_header,
    spawn_transcode_stream, TranscodeRequest,
};

use crate::app::AppState;

pub fn admin_router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/setup/status", get(setup_status))
        .route("/api/v1/setup/admin", post(setup_admin))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/me", get(me))
        .route("/api/v1/dashboard", get(dashboard))
        .route("/api/v1/jobs", get(list_jobs))
        .route("/api/v1/libraries", get(list_libraries).post(post_library))
        .route("/api/v1/libraries/check-path", post(check_library_path))
        .route(
            "/api/v1/libraries/{id}",
            patch(patch_library).delete(remove_library),
        )
        .route("/api/v1/libraries/{id}/scan", post(trigger_scan))
        .route(
            "/api/v1/libraries/{id}/access",
            get(get_library_access).put(put_library_access),
        )
        .route("/api/v1/users", get(get_users).post(post_user))
        .route("/api/v1/users/{id}", patch(patch_user).delete(remove_user))
        .route("/api/v1/catalog/artists", get(catalog_artists))
        .route("/api/v1/catalog/artists/{id}", get(catalog_artist_detail))
        .route("/api/v1/catalog/albums", get(catalog_albums))
        .route("/api/v1/catalog/albums/{id}", get(catalog_album_detail))
        .route("/api/v1/catalog/tracks/{id}", get(catalog_track_detail))
        .route("/api/v1/catalog/search", get(catalog_search))
        .route("/api/v1/catalog/artwork/{id}", get(catalog_artwork))
        .route("/api/v1/catalog/stream/{id}", get(catalog_stream))
        .route(
            "/api/v1/playlists",
            get(get_playlists).post(post_playlist),
        )
        .route(
            "/api/v1/playlists/{id}",
            get(get_playlist_detail).delete(remove_playlist),
        )
        .route("/api/v1/history", get(get_history))
        .with_state(state)
}

#[derive(Debug)]
pub struct ApiError(pub CoreError);

impl From<CoreError> for ApiError {
    fn from(value: CoreError) -> Self {
        Self(value)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response<Body> {
        let (status, code, msg) = match &self.0 {
            CoreError::Unauthorized(m) => (StatusCode::UNAUTHORIZED, "unauthorized", m.clone()),
            CoreError::Forbidden(m) => (StatusCode::FORBIDDEN, "forbidden", m.clone()),
            CoreError::NotFound(m) => (StatusCode::NOT_FOUND, "not_found", m.clone()),
            CoreError::Conflict(m) => (StatusCode::CONFLICT, "conflict", m.clone()),
            CoreError::InvalidInput(m) => (StatusCode::BAD_REQUEST, "invalid_input", m.clone()),
            CoreError::Unavailable(m) => (StatusCode::SERVICE_UNAVAILABLE, "unavailable", m.clone()),
            other => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                other.to_string(),
            ),
        };
        (status, Json(json!({ "error": { "code": code, "message": msg } }))).into_response()
    }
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
    let user = require_user(state, headers).await?;
    if !user.is_admin() {
        return Err(ApiError(CoreError::Forbidden("admin role required".into())));
    }
    Ok(user)
}

async fn current_server_name(state: &AppState) -> String {
    sqlx::query_scalar::<_, String>("SELECT server_name FROM instance_settings WHERE id = 1")
        .fetch_optional(state.core.db.pool())
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| state.core.instance.server_name.clone())
}

async fn health(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let count = user_count(&state.core.db).await?;
    let server_name = current_server_name(&state).await;
    Ok(Json(json!({
        "status": "ok",
        "version": state.server_version,
        "server_name": server_name,
        "instance_id": state.core.instance.instance_id,
        "needs_setup": count == 0,
        "ffmpeg_available": ffmpeg_available(),
    })))
}

async fn setup_status(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let count = user_count(&state.core.db).await?;
    let server_name = current_server_name(&state).await;
    Ok(Json(json!({
        "needs_setup": count == 0,
        "server_name": server_name,
        "instance_id": state.core.instance.instance_id,
        "version": state.server_version,
    })))
}

#[derive(Deserialize)]
struct SetupAdminRequest {
    server_name: Option<String>,
    username: String,
    password: String,
    display_name: Option<String>,
}

async fn setup_admin(
    State(state): State<AppState>,
    Json(req): Json<SetupAdminRequest>,
) -> Result<Response<Body>, ApiError> {
    let user = create_first_admin(
        &state.core.db,
        &state.core.instance.secret_key_hex,
        &req.username,
        &req.password,
        req.display_name.as_deref(),
        req.server_name.as_deref(),
    )
    .await?;
    let token = create_session(&state.core.db, &user.id).await?;
    let server_name = current_server_name(&state).await;
    let body = serde_json::to_string(&json!({
        "token": token,
        "user": user,
        "server_name": server_name,
    }))
    .unwrap();
    Ok(Response::builder()
        .status(StatusCode::CREATED)
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            header::SET_COOKIE,
            format!("butyrka_session={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000"),
        )
        .body(Body::from(body))
        .unwrap())
}

#[derive(Deserialize)]
struct LoginRequest {
    username: String,
    password: String,
}

async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> Result<Response<Body>, ApiError> {
    let user = authenticate_password(&state.core.db, &req.username, &req.password).await?;
    let token = create_session(&state.core.db, &user.id).await?;
    let server_name = current_server_name(&state).await;
    let body = serde_json::to_string(&json!({
        "token": token,
        "user": user,
        "server_name": server_name,
    }))
    .unwrap();
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            header::SET_COOKIE,
            format!("butyrka_session={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000"),
        )
        .body(Body::from(body))
        .unwrap())
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<Response<Body>, ApiError> {
    if let Some(token) = extract_token(&headers) {
        let _ = delete_session(&state.core.db, &token).await;
    }
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            header::SET_COOKIE,
            "butyrka_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0",
        )
        .body(Body::from(r#"{"ok":true}"#))
        .unwrap())
}

async fn me(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let libs = list_libraries_for_user(state.core.db.pool(), &user).await?;
    let server_name = current_server_name(&state).await;
    Ok(Json(json!({
        "user": user,
        "server_name": server_name,
        "instance_id": state.core.instance.instance_id,
        "version": state.server_version,
        "library_count": libs.len(),
    })))
}

async fn dashboard(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let stats = get_catalog_stats(state.core.db.pool(), &user).await?;
    let mut libs = list_libraries_for_user(state.core.db.pool(), &user).await?;
    if !user.is_admin() {
        for l in &mut libs {
            l.library.root_path = None;
        }
    }
    let jobs = if user.is_admin() {
        list_scan_jobs(state.core.db.pool(), None, 15).await?
    } else {
        Vec::new()
    };
    let active_jobs: Vec<_> = jobs.iter().filter(|j| j.status == "running" || j.status == "queued").cloned().collect();
    let server_name = current_server_name(&state).await;

    let data_dir = state.core.data_dir.clone();
    let storage = tokio::task::spawn_blocking(move || compute_data_dir_usage(&data_dir))
        .await
        .unwrap_or_default();

    Ok(Json(json!({
        "server_name": server_name,
        "version": state.server_version,
        "instance_id": state.core.instance.instance_id,
        "ffmpeg_available": ffmpeg_available(),
        "stats": stats,
        "libraries": libs,
        "active_jobs": active_jobs,
        "recent_jobs": jobs,
        "storage": storage,
    })))
}

#[derive(Default, Serialize)]
struct DataDirUsage {
    db_bytes: u64,
    artwork_bytes: u64,
    cache_bytes: u64,
    total_data_bytes: u64,
}

fn dir_size(path: &std::path::Path) -> u64 {
    if !path.exists() {
        return 0;
    }
    walkdir::WalkDir::new(path)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

fn compute_data_dir_usage(data_dir: &std::path::Path) -> DataDirUsage {
    let db_bytes = ["butyrka.db", "butyrka.db-wal", "butyrka.db-shm"]
        .iter()
        .filter_map(|name| std::fs::metadata(data_dir.join(name)).ok())
        .map(|m| m.len())
        .sum();
    let artwork_bytes = dir_size(&data_dir.join("artwork"));
    let cache_bytes = dir_size(&data_dir.join("cache"));
    DataDirUsage {
        db_bytes,
        artwork_bytes,
        cache_bytes,
        total_data_bytes: db_bytes + artwork_bytes + cache_bytes,
    }
}

#[derive(Deserialize)]
struct JobsQuery {
    library_id: Option<String>,
    limit: Option<i64>,
}

async fn list_jobs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<JobsQuery>,
) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let jobs = if user.is_admin() {
        list_scan_jobs(state.core.db.pool(), q.library_id.as_deref(), q.limit.unwrap_or(25)).await?
    } else {
        Vec::new()
    };
    Ok(Json(json!({ "jobs": jobs })))
}

async fn list_libraries(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let mut libs = list_libraries_for_user(state.core.db.pool(), &user).await?;
    if !user.is_admin() {
        for l in &mut libs {
            l.library.root_path = None;
        }
    }
    Ok(Json(json!({ "libraries": libs })))
}

#[derive(Deserialize)]
struct CheckPathRequest {
    path: String,
}

async fn check_library_path(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CheckPathRequest>,
) -> Result<Json<Value>, ApiError> {
    let _admin = require_admin(&state, &headers).await?;
    let raw = req.path.trim().to_string();
    if raw.is_empty() {
        return Err(ApiError(CoreError::InvalidInput("path cannot be empty".into())));
    }
    let pb = PathBuf::from(&raw);
    let (exists, is_dir, readable, canonical) = tokio::task::spawn_blocking(move || {
        let exists = pb.exists();
        let is_dir = pb.is_dir();
        let readable = is_dir && std::fs::read_dir(&pb).is_ok();
        let canonical = std::fs::canonicalize(&pb)
            .ok()
            .map(|p| p.to_string_lossy().into_owned());
        (exists, is_dir, readable, canonical)
    })
    .await
    .unwrap_or((false, false, false, None));

    // Check overlap with existing local libraries
    let existing: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT id, name, root_path FROM libraries WHERE root_path IS NOT NULL")
            .fetch_all(state.core.db.pool())
            .await
            .map_err(|e| ApiError(CoreError::Sqlx(e)))?;

    let mut overlaps = Vec::new();
    if let Some(ref canon) = canonical {
        let p = PathBuf::from(canon);
        for (id, name, rp) in existing {
            if let Some(r) = rp {
                let other = std::fs::canonicalize(&r).unwrap_or_else(|_| PathBuf::from(&r));
                if p == other || p.starts_with(&other) || other.starts_with(&p) {
                    overlaps.push(json!({ "id": id, "name": name, "root_path": r }));
                }
            }
        }
    }

    Ok(Json(json!({
        "exists": exists,
        "is_dir": is_dir,
        "readable": readable,
        "canonical_path": canonical,
        "overlaps": overlaps,
    })))
}

#[derive(Deserialize)]
struct CreateLibraryRequest {
    name: String,
    #[serde(default = "default_kind")]
    kind: String,
    root_path: String,
    #[serde(default)]
    scan_now: bool,
}

fn default_kind() -> String {
    "external".into()
}

async fn post_library(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateLibraryRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let _admin = require_admin(&state, &headers).await?;
    let lib = create_library(
        state.core.db.pool(),
        &state.core.instance.instance_id,
        &req.name,
        &req.kind,
        Some(&req.root_path),
    )
    .await?;

    if req.scan_now {
        let core = state.core.clone();
        let lib_id = lib.id.clone();
        tokio::spawn(async move {
            let _ = scan_library(&core, &lib_id).await;
        });
    }

    Ok((StatusCode::CREATED, Json(json!({ "library": lib }))))
}

#[derive(Deserialize)]
struct UpdateLibraryRequest {
    name: Option<String>,
    root_path: Option<String>,
}

async fn patch_library(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UpdateLibraryRequest>,
) -> Result<Json<Value>, ApiError> {
    let _admin = require_admin(&state, &headers).await?;
    let lib = update_library(
        state.core.db.pool(),
        &id,
        req.name.as_deref(),
        req.root_path.as_deref(),
    )
    .await?;
    Ok(Json(json!({ "library": lib })))
}

async fn remove_library(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let _admin = require_admin(&state, &headers).await?;
    delete_library(state.core.db.pool(), &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct ScanQuery {
    #[serde(default)]
    sync: bool,
}

async fn trigger_scan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<ScanQuery>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let _admin = require_admin(&state, &headers).await?;
    let _ = get_library_by_id(state.core.db.pool(), &id).await?;

    if q.sync {
        let job = scan_library(&state.core, &id).await?;
        return Ok((StatusCode::OK, Json(json!({ "job": job }))));
    }

    let core = state.core.clone();
    let lib_id = id.clone();
    tokio::spawn(async move {
        let _ = scan_library(&core, &lib_id).await;
    });
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "status": "queued", "library_id": id })),
    ))
}

async fn get_library_access(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let _admin = require_admin(&state, &headers).await?;
    let grants = list_library_access_for_library(state.core.db.pool(), &id).await?;
    Ok(Json(json!({ "grants": grants })))
}

#[derive(Deserialize)]
struct PutLibraryAccessRequest {
    grants: Vec<LibraryGrantInput>,
}

#[derive(Deserialize)]
struct LibraryGrantInput {
    user_id: String,
    #[serde(default)]
    can_curate: bool,
    #[serde(default)]
    can_delete_originals: bool,
}

async fn put_library_access(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<PutLibraryAccessRequest>,
) -> Result<Json<Value>, ApiError> {
    let _admin = require_admin(&state, &headers).await?;
    let _ = get_library_by_id(state.core.db.pool(), &id).await?;
    let existing = list_library_access_for_library(state.core.db.pool(), &id).await?;
    let desired_ids: std::collections::HashSet<&str> =
        req.grants.iter().map(|g| g.user_id.as_str()).collect();

    for ex in &existing {
        if !desired_ids.contains(ex.user_id.as_str()) {
            revoke_library_access(state.core.db.pool(), &id, &ex.user_id).await?;
        }
    }
    for g in &req.grants {
        grant_library_access(
            state.core.db.pool(),
            &id,
            &g.user_id,
            g.can_curate,
            g.can_delete_originals,
        )
        .await?;
    }
    let updated = list_library_access_for_library(state.core.db.pool(), &id).await?;
    Ok(Json(json!({ "grants": updated })))
}

async fn get_users(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let _admin = require_admin(&state, &headers).await?;
    let users = list_users(&state.core.db).await?;
    let mut out = Vec::with_capacity(users.len());
    for u in users {
        let grants = list_library_access_for_user(state.core.db.pool(), &u.id).await?;
        out.push(json!({
            "user": u,
            "grants": grants,
        }));
    }
    Ok(Json(json!({ "users": out })))
}

#[derive(Deserialize)]
struct CreateUserRequest {
    username: String,
    password: String,
    display_name: Option<String>,
    email: Option<String>,
    #[serde(default = "default_listener")]
    role: String,
    #[serde(default)]
    library_ids: Vec<String>,
}

fn default_listener() -> String {
    "listener".into()
}

async fn post_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateUserRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let _admin = require_admin(&state, &headers).await?;
    let role = UserRole::from_db(&req.role);
    let user = create_user(
        &state.core.db,
        &state.core.instance.secret_key_hex,
        &req.username,
        &req.password,
        req.display_name.as_deref(),
        req.email.as_deref(),
        role,
    )
    .await?;

    let is_curator = role == UserRole::Curator;
    for lib_id in &req.library_ids {
        let _ = grant_library_access(state.core.db.pool(), lib_id, &user.id, is_curator, false).await;
    }

    let grants = list_library_access_for_user(state.core.db.pool(), &user.id).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "user": user, "grants": grants })),
    ))
}

#[derive(Deserialize)]
struct UpdateUserRequest {
    display_name: Option<String>,
    email: Option<String>,
    role: Option<String>,
    is_active: Option<bool>,
    password: Option<String>,
    library_ids: Option<Vec<String>>,
}

async fn patch_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UpdateUserRequest>,
) -> Result<Json<Value>, ApiError> {
    let _admin = require_admin(&state, &headers).await?;

    // Guard against demoting/disabling the last active admin
    if req.is_active == Some(false)
        || req.role.as_deref().map(|r| r != "admin").unwrap_or(false)
    {
        let existing = butyrka_core::auth::get_user_by_id(&state.core.db, &id).await?;
        if existing.is_admin() {
            let (cnt,): (i64,) =
                sqlx::query_as("SELECT COUNT(*) FROM users WHERE role = 'admin' AND is_active = 1")
                    .fetch_one(state.core.db.pool())
                    .await
                    .map_err(|e| ApiError(CoreError::Sqlx(e)))?;
            if cnt <= 1 {
                return Err(ApiError(CoreError::Conflict(
                    "cannot disable or demote the last active admin".into(),
                )));
            }
        }
    }

    let role = req.role.as_deref().map(UserRole::from_db);
    let user = update_user(
        &state.core.db,
        &state.core.instance.secret_key_hex,
        &id,
        req.display_name.as_deref().map(Some),
        req.email.as_deref().map(Some),
        role,
        req.is_active,
        req.password.as_deref(),
    )
    .await?;

    if req.is_active == Some(false) {
        sqlx::query("DELETE FROM sessions WHERE user_id = ?")
            .bind(&id)
            .execute(state.core.db.pool())
            .await
            .map_err(|e| ApiError(CoreError::Sqlx(e)))?;
    }

    if let Some(lib_ids) = req.library_ids {
        let existing = list_library_access_for_user(state.core.db.pool(), &id).await?;
        let desired: std::collections::HashSet<&str> = lib_ids.iter().map(String::as_str).collect();
        for ex in &existing {
            if !desired.contains(ex.library_id.as_str()) {
                revoke_library_access(state.core.db.pool(), &ex.library_id, &id).await?;
            }
        }
        let is_curator = user.role == "curator";
        for lid in &lib_ids {
            grant_library_access(state.core.db.pool(), lid, &id, is_curator, false).await?;
        }
    }

    let grants = list_library_access_for_user(state.core.db.pool(), &id).await?;
    Ok(Json(json!({ "user": user, "grants": grants })))
}

async fn remove_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let _admin = require_admin(&state, &headers).await?;
    delete_user(&state.core.db, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct LibraryFilterQuery {
    library_id: Option<String>,
}

async fn catalog_artists(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<LibraryFilterQuery>,
) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let artists = list_artists_for_user(state.core.db.pool(), &user, q.library_id.as_deref()).await?;
    Ok(Json(json!({ "artists": artists })))
}

async fn catalog_artist_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let (artist, albums) = get_artist_for_user(state.core.db.pool(), &user, &id).await?;
    Ok(Json(json!({ "artist": artist, "albums": albums })))
}

#[derive(Deserialize)]
struct AlbumsQuery {
    #[serde(rename = "type")]
    list_type: Option<String>,
    size: Option<i64>,
    offset: Option<i64>,
    library_id: Option<String>,
}

async fn catalog_albums(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<AlbumsQuery>,
) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let albums = list_albums_for_user(
        state.core.db.pool(),
        &user,
        q.list_type.as_deref().unwrap_or("newest"),
        q.size.unwrap_or(40),
        q.offset.unwrap_or(0),
        None,
        None,
        None,
        q.library_id.as_deref(),
    )
    .await?;
    Ok(Json(json!({ "albums": albums })))
}

async fn catalog_album_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let (album, tracks) = get_album_for_user(state.core.db.pool(), &user, &id).await?;
    Ok(Json(json!({ "album": album, "tracks": tracks })))
}

async fn catalog_track_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let track = get_track_for_user(state.core.db.pool(), &user, &id).await?;
    Ok(Json(json!({ "track": track })))
}

#[derive(Deserialize)]
struct SearchQuery {
    q: Option<String>,
    library_id: Option<String>,
    artist_limit: Option<i64>,
    artist_offset: Option<i64>,
    album_limit: Option<i64>,
    album_offset: Option<i64>,
    track_limit: Option<i64>,
    track_offset: Option<i64>,
}

async fn catalog_search(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<SearchQuery>,
) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let res = search_for_user(
        state.core.db.pool(),
        &user,
        q.q.as_deref().unwrap_or(""),
        q.artist_limit.unwrap_or(20),
        q.artist_offset.unwrap_or(0),
        q.album_limit.unwrap_or(20),
        q.album_offset.unwrap_or(0),
        q.track_limit.unwrap_or(30),
        q.track_offset.unwrap_or(0),
        q.library_id.as_deref(),
    )
    .await?;
    Ok(Json(json!(res)))
}

#[derive(Deserialize)]
struct ArtworkQuery {
    size: Option<u32>,
}

async fn catalog_artwork(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<ArtworkQuery>,
) -> Result<Response<Body>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let art = get_artwork_for_user(state.core.db.pool(), &user, &id).await?;
    let full_path = state.core.artwork_dir.join(&art.file_path);
    if !full_path.is_file() {
        if let (Some(origin_id), Some(remote_id)) =
            (art.origin_instance_id.clone(), art.remote_artwork_id.clone())
        {
            let (bytes, mime) = state
                .remote_hook
                .fetch_remote_artwork(origin_id, remote_id, q.size)
                .await?;
            return Ok(Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, mime)
                .body(Body::from(bytes))
                .unwrap());
        }
        return Err(ApiError(CoreError::NotFound("artwork file missing".into())));
    }
    let artwork_dir = state.core.artwork_dir.clone();
    let rel = art.file_path.clone();
    let size = q.size;
    let (bytes, mime) = tokio::task::spawn_blocking(move || load_artwork_resized(&artwork_dir, &rel, size))
        .await
        .map_err(|e| ApiError(CoreError::Internal(e.to_string())))?
        .map_err(|e| ApiError(CoreError::Media(e)))?;

    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "public, max-age=604800")
        .body(Body::from(bytes))
        .unwrap())
}

#[derive(Deserialize)]
struct StreamQuery {
    format: Option<String>,
    max_bitrate: Option<u32>,
    time_offset: Option<u32>,
}

async fn catalog_stream(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<StreamQuery>,
) -> Result<Response<Body>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let playable = resolve_playable_source(state.core.db.pool(), &user, &id).await?;
    let range_header = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    match playable {
        PlayableSource::Remote {
            track,
            source,
            peer_id,
            remote_track_id,
        } => Ok(state
            .remote_hook
            .stream_remote(
                user,
                track,
                source,
                peer_id,
                remote_track_id,
                range_header,
                q.format,
                q.max_bitrate,
                q.time_offset,
            )
            .await?),
        PlayableSource::Local {
            source, full_path, ..
        } => {
            let needs_transcode =
                q.format.is_some() || q.max_bitrate.is_some() || q.time_offset.is_some();
            if needs_transcode {
                let (mime, stream) = spawn_transcode_stream(
                    &state.core.transcode_limiter,
                    TranscodeRequest {
                        input_path: full_path,
                        format: q.format.unwrap_or_else(|| "mp3".into()),
                        max_bitrate_kbps: q.max_bitrate,
                        time_offset_secs: q.time_offset,
                    },
                )
                .await
                .map_err(|e| ApiError(CoreError::Media(e)))?;
                return Ok(Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, mime)
                    .header(header::ACCEPT_RANGES, "none")
                    .header(header::CACHE_CONTROL, "no-store")
                    .body(Body::from_stream(stream))
                    .unwrap());
            }

            let meta = tokio::fs::metadata(&full_path)
                .await
                .map_err(|e| ApiError(CoreError::Unavailable(e.to_string())))?;
            let total = meta.len();
            let parsed_range = match range_header.as_deref() {
                Some(h) => match parse_range_header(h, total) {
                    Ok(r) => r,
                    Err(_) => {
                        return Ok(Response::builder()
                            .status(StatusCode::RANGE_NOT_SATISFIABLE)
                            .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                            .body(Body::empty())
                            .unwrap());
                    }
                },
                None => None,
            };
            let (len, stream) = open_range_stream(&full_path, parsed_range)
                .await
                .map_err(|e| ApiError(CoreError::Media(e)))?;
            let mut resp = Response::builder()
                .header(header::CONTENT_TYPE, &source.mime_type)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_LENGTH, len.to_string());
            if let Some(r) = parsed_range {
                resp = resp
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(
                        header::CONTENT_RANGE,
                        format!("bytes {}-{}/{}", r.start, r.end, r.total),
                    );
            } else {
                resp = resp.status(StatusCode::OK);
            }
            Ok(resp.body(Body::from_stream(stream)).unwrap())
        }
    }
}

async fn get_playlists(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let playlists = list_playlists(state.core.db.pool(), &user).await?;
    Ok(Json(json!({ "playlists": playlists })))
}

#[derive(Deserialize)]
struct CreatePlaylistReq {
    name: String,
    comment: Option<String>,
    #[serde(default)]
    is_public: bool,
    #[serde(default)]
    track_ids: Vec<String>,
}

async fn post_playlist(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreatePlaylistReq>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let user = require_user(&state, &headers).await?;
    let detail = create_playlist(
        state.core.db.pool(),
        &user,
        &req.name,
        req.comment.as_deref(),
        req.is_public,
        &req.track_ids,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(json!(detail))))
}

async fn get_playlist_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let detail = get_playlist(state.core.db.pool(), &user, &id).await?;
    Ok(Json(json!(detail)))
}

async fn remove_playlist(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let user = require_user(&state, &headers).await?;
    delete_playlist(state.core.db.pool(), &user, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_history(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let plays = list_recent_plays(state.core.db.pool(), &user, 50).await?;
    Ok(Json(json!({ "plays": plays })))
}
