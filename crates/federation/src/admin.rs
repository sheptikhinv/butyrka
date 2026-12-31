use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use butyrka_core::auth::validate_session;
use butyrka_core::CoreError;
use butyrka_db::models::UserRow;

use crate::state::FederationContext;
use crate::types::InvitationRow;

pub fn federation_admin_router(state: FederationContext) -> Router {
    Router::new()
        .route("/api/v1/federation/status", get(get_status))
        .route("/api/v1/federation/peers", get(get_peers))
        .route(
            "/api/v1/federation/invitations",
            get(get_invitations).post(post_invitation),
        )
        .route(
            "/api/v1/federation/invitations/{id}",
            delete(cancel_invitation),
        )
        .route("/api/v1/federation/invitations/preview", post(preview_invitation))
        .route("/api/v1/federation/invitations/accept", post(accept_invitation))
        .route("/api/v1/federation/peers/{id}/ping", post(ping_peer))
        .route("/api/v1/federation/peers/{id}/sync", post(sync_peer))
        .route("/api/v1/federation/peers/{id}/grants", post(post_outbound_grant))
        .route(
            "/api/v1/federation/peers/{id}/grants/{grant_id}",
            delete(delete_outbound_grant),
        )
        .route("/api/v1/federation/peers/{id}", delete(delete_peer))
        .route("/api/v1/federation/cache", get(get_cache_stats))
        .route("/api/v1/federation/cache/config", put(put_cache_config))
        .route("/api/v1/federation/cache/clear", post(clear_cache))
        .with_state(state)
}

struct FedApiErr(CoreError);

impl From<CoreError> for FedApiErr {
    fn from(e: CoreError) -> Self {
        Self(e)
    }
}

impl IntoResponse for FedApiErr {
    fn into_response(self) -> axum::response::Response {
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

async fn require_admin(state: &FederationContext, headers: &HeaderMap) -> Result<UserRow, FedApiErr> {
    let token = extract_token(headers)
        .ok_or_else(|| FedApiErr(CoreError::Unauthorized("authentication required".into())))?;
    let user = validate_session(&state.core.db, &token).await?;
    if !user.is_admin() {
        return Err(FedApiErr(CoreError::Forbidden("admin role required".into())));
    }
    Ok(user)
}

async fn get_status(
    State(state): State<FederationContext>,
    headers: HeaderMap,
) -> Result<Json<Value>, FedApiErr> {
    let _admin = require_admin(&state, &headers).await?;
    let cache_stats = state
        .cache
        .stats(state.core.db.pool(), state.default_cache_max_bytes)
        .await
        .map_err(|e| FedApiErr(CoreError::Sqlx(e)))?;

    Ok(Json(json!({
        "instance_id": state.core.instance.instance_id,
        "server_name": state.current_server_name().await,
        "public_key": state.public_key_b64u()?,
        "fingerprint_sha256": state.fingerprint_sha256()?,
        "public_url": state.public_url,
        "allow_insecure_http": state.allow_insecure_http,
        "cache": cache_stats,
    })))
}

async fn get_peers(
    State(state): State<FederationContext>,
    headers: HeaderMap,
) -> Result<Json<Value>, FedApiErr> {
    let _admin = require_admin(&state, &headers).await?;
    let peers = state.list_peers().await?;
    let mut out = Vec::with_capacity(peers.len());
    for p in peers {
        let outbound = state.list_outbound_grants(&p.connection_id).await?;
        let inbound = state.list_inbound_grants(&p.connection_id).await?;
        // Resolve local library names for outbound grants
        let mut outbound_rich = Vec::with_capacity(outbound.len());
        for g in outbound {
            let name: String = sqlx::query_scalar("SELECT name FROM libraries WHERE id = ?")
                .bind(&g.library_id)
                .fetch_optional(state.core.db.pool())
                .await
                .ok()
                .flatten()
                .unwrap_or_else(|| "Deleted library".into());
            outbound_rich.push(json!({
                "grant_id": g.grant_id,
                "connection_id": g.connection_id,
                "library_id": g.library_id,
                "library_name": name,
                "cache_policy": g.cache_policy,
                "status": g.status,
                "created_at": g.created_at,
                "revoked_at": g.revoked_at,
            }));
        }
        out.push(json!({
            "peer": p,
            "outbound_grants": outbound_rich,
            "inbound_grants": inbound,
        }));
    }
    Ok(Json(json!({ "peers": out })))
}

async fn get_invitations(
    State(state): State<FederationContext>,
    headers: HeaderMap,
) -> Result<Json<Value>, FedApiErr> {
    let _admin = require_admin(&state, &headers).await?;
    let rows = sqlx::query_as::<_, InvitationRow>(
        "SELECT * FROM federation_invitations ORDER BY created_at DESC LIMIT 30",
    )
    .fetch_all(state.core.db.pool())
    .await
    .map_err(|e| FedApiErr(CoreError::Sqlx(e)))?;

    let items: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let offers: Value = serde_json::from_str(&r.offers_json).unwrap_or(json!([]));
            json!({
                "invite_id": r.invite_id,
                "offers": offers,
                "expires_at": r.expires_at,
                "status": r.status,
                "created_at": r.created_at,
            })
        })
        .collect();
    Ok(Json(json!({ "invitations": items })))
}

#[derive(Deserialize)]
struct OfferInput {
    library_id: String,
    #[serde(default = "default_deny")]
    cache: String,
}

fn default_deny() -> String {
    "deny".into()
}

#[derive(Deserialize)]
struct CreateInviteRequest {
    base_url: Option<String>,
    offers: Vec<OfferInput>,
    #[serde(default = "default_ttl")]
    ttl_secs: i64,
}

fn default_ttl() -> i64 {
    900
}

async fn post_invitation(
    State(state): State<FederationContext>,
    headers: HeaderMap,
    Json(req): Json<CreateInviteRequest>,
) -> Result<(StatusCode, Json<Value>), FedApiErr> {
    let _admin = require_admin(&state, &headers).await?;
    let base_url = req
        .base_url
        .or_else(|| state.public_url.clone())
        .ok_or_else(|| {
            FedApiErr(CoreError::InvalidInput(
                "base_url is required (or configure public_url on server)".into(),
            ))
        })?;
    let offers = req
        .offers
        .into_iter()
        .map(|o| (o.library_id, o.cache))
        .collect();
    let (token, payload) = state
        .create_invitation(&base_url, offers, req.ttl_secs)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "token": token, "invitation": payload })),
    ))
}

async fn cancel_invitation(
    State(state): State<FederationContext>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, FedApiErr> {
    let _admin = require_admin(&state, &headers).await?;
    sqlx::query("UPDATE federation_invitations SET status = 'cancelled' WHERE invite_id = ? AND status = 'pending'")
        .bind(&id)
        .execute(state.core.db.pool())
        .await
        .map_err(|e| FedApiErr(CoreError::Sqlx(e)))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct PreviewInviteRequest {
    token: String,
}

async fn preview_invitation(
    State(state): State<FederationContext>,
    headers: HeaderMap,
    Json(req): Json<PreviewInviteRequest>,
) -> Result<Json<Value>, FedApiErr> {
    let _admin = require_admin(&state, &headers).await?;
    let decoded = state.preview_invitation(&req.token)?;
    Ok(Json(json!({
        "invite_id": decoded.payload.invite_id,
        "issuer": decoded.payload.issuer,
        "fingerprint_sha256": decoded.fingerprint_sha256,
        "expires_at": decoded.payload.expires_at,
        "offers": decoded.payload.offers,
    })))
}

#[derive(Deserialize)]
struct AcceptInviteAdminRequest {
    token: String,
    base_url: Option<String>,
    #[serde(default)]
    reciprocal: Vec<OfferInput>,
}

async fn accept_invitation(
    State(state): State<FederationContext>,
    headers: HeaderMap,
    Json(req): Json<AcceptInviteAdminRequest>,
) -> Result<(StatusCode, Json<Value>), FedApiErr> {
    let _admin = require_admin(&state, &headers).await?;
    let my_url = req
        .base_url
        .or_else(|| state.public_url.clone())
        .ok_or_else(|| {
            FedApiErr(CoreError::InvalidInput(
                "base_url is required for this server".into(),
            ))
        })?;
    let reciprocal = req
        .reciprocal
        .into_iter()
        .map(|o| (o.library_id, o.cache))
        .collect();
    let peer = state
        .accept_invitation(&req.token, &my_url, reciprocal)
        .await?;
    Ok((StatusCode::CREATED, Json(json!({ "peer": peer }))))
}

async fn ping_peer(
    State(state): State<FederationContext>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, FedApiErr> {
    let _admin = require_admin(&state, &headers).await?;
    let ping = state.ping_peer(&id).await?;
    Ok(Json(json!({ "ping": ping })))
}

async fn sync_peer(
    State(state): State<FederationContext>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, FedApiErr> {
    let _admin = require_admin(&state, &headers).await?;
    let synced = state.sync_peer(&id).await?;
    Ok(Json(json!({ "synced_libraries": synced })))
}

async fn post_outbound_grant(
    State(state): State<FederationContext>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<OfferInput>,
) -> Result<(StatusCode, Json<Value>), FedApiErr> {
    let _admin = require_admin(&state, &headers).await?;
    let grant = state
        .add_outbound_grant(&id, &req.library_id, &req.cache)
        .await?;
    Ok((StatusCode::CREATED, Json(json!({ "grant": grant }))))
}

async fn delete_outbound_grant(
    State(state): State<FederationContext>,
    headers: HeaderMap,
    Path((id, grant_id)): Path<(String, String)>,
) -> Result<Json<Value>, FedApiErr> {
    let _admin = require_admin(&state, &headers).await?;
    let notified = state.revoke_outbound_grant(&id, &grant_id).await?;
    Ok(Json(json!({ "revoked": true, "peer_notified": notified })))
}

async fn delete_peer(
    State(state): State<FederationContext>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, FedApiErr> {
    let _admin = require_admin(&state, &headers).await?;
    let notified = state.disconnect_peer(&id).await?;
    Ok(Json(json!({ "disconnected": true, "peer_notified": notified })))
}

async fn get_cache_stats(
    State(state): State<FederationContext>,
    headers: HeaderMap,
) -> Result<Json<Value>, FedApiErr> {
    let _admin = require_admin(&state, &headers).await?;
    let stats = state
        .cache
        .stats(state.core.db.pool(), state.default_cache_max_bytes)
        .await
        .map_err(|e| FedApiErr(CoreError::Sqlx(e)))?;
    Ok(Json(json!(stats)))
}

#[derive(Deserialize)]
struct CacheConfigRequest {
    max_bytes: u64,
}

async fn put_cache_config(
    State(state): State<FederationContext>,
    headers: HeaderMap,
    Json(req): Json<CacheConfigRequest>,
) -> Result<Json<Value>, FedApiErr> {
    let _admin = require_admin(&state, &headers).await?;
    state
        .cache
        .set_max_bytes(state.core.db.pool(), req.max_bytes)
        .await
        .map_err(|e| FedApiErr(CoreError::Sqlx(e)))?;
    let stats = state
        .cache
        .stats(state.core.db.pool(), state.default_cache_max_bytes)
        .await
        .map_err(|e| FedApiErr(CoreError::Sqlx(e)))?;
    Ok(Json(json!(stats)))
}

#[derive(Deserialize)]
struct ClearCacheRequest {
    connection_id: Option<String>,
    grant_id: Option<String>,
}

async fn clear_cache(
    State(state): State<FederationContext>,
    headers: HeaderMap,
    Json(req): Json<ClearCacheRequest>,
) -> Result<Json<Value>, FedApiErr> {
    let _admin = require_admin(&state, &headers).await?;
    let pool = state.core.db.pool();
    let reclaimed = if let Some(ref gid) = req.grant_id {
        state
            .cache
            .invalidate_grant(pool, gid)
            .await
            .map_err(|e| FedApiErr(CoreError::Sqlx(e)))?
    } else if let Some(ref cid) = req.connection_id {
        state
            .cache
            .invalidate_connection(pool, cid)
            .await
            .map_err(|e| FedApiErr(CoreError::Sqlx(e)))?
    } else {
        state
            .cache
            .clear_all(pool)
            .await
            .map_err(|e| FedApiErr(CoreError::Sqlx(e)))?
    };
    Ok(Json(json!({ "reclaimed_bytes": reclaimed })))
}
