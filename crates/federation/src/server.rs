use std::path::PathBuf;

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, Method, Response, StatusCode, Uri};
use axum::routing::{get, post};
use axum::Router;
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;

use butyrka_core::CoreError;
use butyrka_db::models::{ArtworkRow, AudioSourceRow, LibraryRow};
use butyrka_media::{open_range_stream, parse_range_header};

use crate::crypto::{
    check_and_record_nonce, constant_time_eq, fingerprint_from_verifying_key, sha256_hex,
    sign_response, validate_peer_base_url, verify_request_signature, verifying_key_from_b64u,
    NonceError,
};
use crate::state::FederationContext;
use crate::sync::{
    build_library_changes, build_library_snapshot, current_library_cursor,
    hide_revoked_inbound_library,
};
use crate::types::{
    AcceptInviteBody, GrantCheckRequest, GrantCheckResponse, GrantCheckResult, GrantOffer,
    InvitationRow, OutboundGrantRow, PeerRow, PingLibraryGrant, PingResponse, RevokeRequest,
};

pub fn federation_wire_router(state: FederationContext) -> Router {
    Router::new()
        .route("/api/federation/v1/invites/accept", post(handle_accept_invite))
        .route("/api/federation/v1/ping", get(handle_ping))
        .route("/api/federation/v1/libraries/{id}/snapshot", get(handle_snapshot))
        .route("/api/federation/v1/libraries/{id}/changes", get(handle_changes))
        .route("/api/federation/v1/artwork/{id}", get(handle_artwork))
        .route("/api/federation/v1/tracks/{id}/stream", get(handle_stream))
        .route("/api/federation/v1/grants/check", post(handle_grants_check))
        .route("/api/federation/v1/peers/revoke", post(handle_revoke))
        .with_state(state)
}

fn fed_error(status: StatusCode, code: &str) -> Response<Body> {
    let body = serde_json::to_string(&json!({ "error": { "code": code } })).unwrap();
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(body))
        .unwrap()
}

struct SignedHeaders {
    sender_id: String,
    connection_id: String,
    timestamp: i64,
    nonce: String,
    signature: String,
    range: Option<String>,
}

fn extract_signed_headers(headers: &HeaderMap, allow_range: bool) -> Result<SignedHeaders, Response<Body>> {
    let get_single = |name: &str| -> Result<String, Response<Body>> {
        let mut iter = headers.get_all(name).iter();
        let first = iter
            .next()
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| fed_error(StatusCode::UNAUTHORIZED, "invalid_signature"))?;
        if iter.next().is_some() {
            return Err(fed_error(StatusCode::BAD_REQUEST, "invalid_request"));
        }
        Ok(first.to_string())
    };

    let sender_id = get_single("X-Butyrka-Instance-Id")?;
    let connection_id = get_single("X-Butyrka-Connection-Id")?;
    let ts_raw = get_single("X-Butyrka-Timestamp")?;
    let timestamp = ts_raw
        .parse::<i64>()
        .map_err(|_| fed_error(StatusCode::UNAUTHORIZED, "clock_skew"))?;
    let nonce = get_single("X-Butyrka-Nonce")?;
    let signature = get_single("X-Butyrka-Signature")?;

    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    if range.is_some() && !allow_range {
        return Err(fed_error(StatusCode::BAD_REQUEST, "invalid_range"));
    }

    Ok(SignedHeaders {
        sender_id,
        connection_id,
        timestamp,
        nonce,
        signature,
        range,
    })
}

async fn authenticate_peer_request(
    state: &FederationContext,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: &[u8],
    allow_range: bool,
    allow_revoked: bool,
) -> Result<(PeerRow, SignedHeaders), Response<Body>> {
    let sh = extract_signed_headers(headers, allow_range)?;
    let pool = state.core.db.pool();

    let peer = sqlx::query_as::<_, PeerRow>(
        "SELECT * FROM federation_peers WHERE connection_id = ? AND peer_instance_id = ?",
    )
    .bind(&sh.connection_id)
    .bind(&sh.sender_id)
    .fetch_optional(pool)
    .await
    .map_err(|_| fed_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?
    .ok_or_else(|| fed_error(StatusCode::UNAUTHORIZED, "invalid_signature"))?;

    let vk = verifying_key_from_b64u(&peer.public_key_b64)
        .map_err(|_| fed_error(StatusCode::UNAUTHORIZED, "invalid_signature"))?;
    let path_and_query = uri
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or(uri.path());
    let body_hash = sha256_hex(body);

    if !verify_request_signature(
        &vk,
        &sh.sender_id,
        &state.core.instance.instance_id,
        &sh.connection_id,
        method.as_str(),
        path_and_query,
        sh.timestamp,
        &sh.nonce,
        sh.range.as_deref(),
        &body_hash,
        &sh.signature,
    ) {
        return Err(fed_error(StatusCode::UNAUTHORIZED, "invalid_signature"));
    }

    let now_ts = Utc::now().timestamp();
    if let Err(ne) = check_and_record_nonce(
        pool,
        &sh.sender_id,
        &sh.connection_id,
        &sh.nonce,
        sh.timestamp,
        now_ts,
    )
    .await
    {
        return Err(match ne {
            NonceError::ClockSkew => fed_error(StatusCode::UNAUTHORIZED, "clock_skew"),
            NonceError::Replay => fed_error(StatusCode::UNAUTHORIZED, "replay"),
            NonceError::Db(_) => fed_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        });
    }

    if !allow_revoked && peer.status != "active" {
        return Err(fed_error(StatusCode::FORBIDDEN, "connection_revoked"));
    }

    Ok((peer, sh))
}

async fn build_signed_ping_response(
    state: &FederationContext,
    peer: &PeerRow,
    request_nonce: &str,
) -> Result<Response<Body>, Response<Body>> {
    let pool = state.core.db.pool();
    let grants = sqlx::query_as::<_, OutboundGrantRow>(
        "SELECT * FROM federation_outbound_grants WHERE connection_id = ? AND status = 'active' ORDER BY created_at ASC",
    )
    .bind(&peer.connection_id)
    .fetch_all(pool)
    .await
    .map_err(|_| fed_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;

    let mut libs = Vec::new();
    for g in grants {
        let lib_row: Option<(String, String)> =
            sqlx::query_as("SELECT name, kind FROM libraries WHERE id = ?")
                .bind(&g.library_id)
                .fetch_optional(pool)
                .await
                .map_err(|_| fed_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        if let Some((name, kind)) = lib_row
            && kind != "remote"
        {
            let cursor = current_library_cursor(pool, &g.library_id)
                .await
                .unwrap_or(0);
            libs.push(PingLibraryGrant {
                grant_id: g.grant_id,
                library_id: g.library_id,
                name,
                cache: g.cache_policy,
                cursor: cursor.to_string(),
            });
        }
    }

    let ping = PingResponse {
        instance_id: state.core.instance.instance_id.clone(),
        connection_id: peer.connection_id.clone(),
        name: state.current_server_name().await,
        grant_revision: peer.outbound_grant_revision.to_string(),
        libraries: libs,
    };
    let bytes = serde_json::to_vec(&ping).unwrap();
    let hash = sha256_hex(&bytes);
    let sk = state
        .signing_key()
        .map_err(|_| fed_error(StatusCode::INTERNAL_SERVER_ERROR, "unavailable"))?;
    let sig = sign_response(
        &sk,
        &state.core.instance.instance_id,
        &peer.peer_instance_id,
        &peer.connection_id,
        request_nonce,
        200,
        &hash,
    );

    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Butyrka-Signature", sig)
        .body(Body::from(bytes))
        .unwrap())
}

async fn handle_accept_invite(
    State(state): State<FederationContext>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if body.len() > 64 * 1024 {
        return fed_error(StatusCode::PAYLOAD_TOO_LARGE, "body_too_large");
    }
    let sh = match extract_signed_headers(&headers, false) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let req: AcceptInviteBody = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(_) => return fed_error(StatusCode::BAD_REQUEST, "invalid_request"),
    };

    if req.invite_id != sh.connection_id || req.peer.instance_id != sh.sender_id {
        return fed_error(StatusCode::BAD_REQUEST, "invalid_request");
    }
    if req.peer.instance_id == state.core.instance.instance_id {
        return fed_error(StatusCode::CONFLICT, "identity_conflict");
    }

    let peer_vk = match verifying_key_from_b64u(&req.peer.public_key) {
        Ok(vk) => vk,
        Err(_) => return fed_error(StatusCode::UNAUTHORIZED, "invalid_signature"),
    };

    let path_and_query = uri
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or(uri.path());
    let body_hash = sha256_hex(&body);
    if !verify_request_signature(
        &peer_vk,
        &sh.sender_id,
        &state.core.instance.instance_id,
        &sh.connection_id,
        method.as_str(),
        path_and_query,
        sh.timestamp,
        &sh.nonce,
        None,
        &body_hash,
        &sh.signature,
    ) {
        return fed_error(StatusCode::UNAUTHORIZED, "invalid_signature");
    }

    let pool = state.core.db.pool();
    let now_ts = Utc::now().timestamp();
    if let Err(ne) = check_and_record_nonce(
        pool,
        &sh.sender_id,
        &sh.connection_id,
        &sh.nonce,
        sh.timestamp,
        now_ts,
    )
    .await
    {
        return match ne {
            NonceError::ClockSkew => fed_error(StatusCode::UNAUTHORIZED, "clock_skew"),
            NonceError::Replay => fed_error(StatusCode::UNAUTHORIZED, "replay"),
            NonceError::Db(_) => fed_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        };
    }

    // Lookup invitation and verify secret in constant time before revealing state
    let invite = match sqlx::query_as::<_, InvitationRow>(
        "SELECT * FROM federation_invitations WHERE invite_id = ?",
    )
    .bind(&req.invite_id)
    .fetch_optional(pool)
    .await
    {
        Ok(Some(i)) => i,
        Ok(None) => return fed_error(StatusCode::UNAUTHORIZED, "invalid_invite"),
        Err(_) => return fed_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };

    let supplied_secret_sha = sha256_hex(req.secret.as_bytes());
    if !constant_time_eq(supplied_secret_sha.as_bytes(), invite.secret_sha256.as_bytes()) {
        return fed_error(StatusCode::UNAUTHORIZED, "invalid_invite");
    }

    if invite.status == "consumed" {
        return fed_error(StatusCode::CONFLICT, "invite_used");
    }
    if invite.status == "cancelled" {
        return fed_error(StatusCode::GONE, "invite_cancelled");
    }
    if now_ts >= invite.expires_at {
        let _ = sqlx::query("UPDATE federation_invitations SET status = 'expired' WHERE invite_id = ?")
            .bind(&invite.invite_id)
            .execute(pool)
            .await;
        return fed_error(StatusCode::GONE, "invite_expired");
    }

    let normalized_peer_url =
        match validate_peer_base_url(&req.peer.base_url, state.allow_insecure_http) {
            Ok(u) => u,
            Err(_) => return fed_error(StatusCode::BAD_REQUEST, "invalid_request"),
        };

    // Atomically consume invitation (guards against concurrent claims!)
    let consumed = sqlx::query(
        "UPDATE federation_invitations SET status = 'consumed' WHERE invite_id = ? AND status = 'pending'",
    )
    .bind(&invite.invite_id)
    .execute(pool)
    .await;
    match consumed {
        Ok(r) if r.rows_affected() == 1 => {}
        _ => return fed_error(StatusCode::CONFLICT, "invite_used"),
    }

    let now = Utc::now().to_rfc3339();
    let fingerprint = fingerprint_from_verifying_key(&peer_vk);

    let insert_peer = sqlx::query(
        "INSERT INTO federation_peers
         (connection_id, peer_instance_id, peer_name, base_url, public_key_b64, fingerprint_sha256, status, last_contact_at, last_grant_revision, outbound_grant_revision, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, 'active', ?, 0, 1, ?, ?)",
    )
    .bind(&invite.invite_id)
    .bind(&req.peer.instance_id)
    .bind(&req.peer.name)
    .bind(&normalized_peer_url)
    .bind(&req.peer.public_key)
    .bind(&fingerprint)
    .bind(&now)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await;
    if insert_peer.is_err() {
        return fed_error(StatusCode::CONFLICT, "identity_conflict");
    }

    // Activate A's offered outbound grants
    let offers: Vec<GrantOffer> = serde_json::from_str(&invite.offers_json).unwrap_or_default();
    for o in offers {
        let _ = sqlx::query(
            "INSERT INTO federation_outbound_grants (grant_id, connection_id, library_id, cache_policy, status, created_at)
             VALUES (?, ?, ?, ?, 'active', ?)",
        )
        .bind(&o.grant_id)
        .bind(&invite.invite_id)
        .bind(&o.library_id)
        .bind(&o.cache)
        .bind(&now)
        .execute(pool)
        .await;
    }

    let peer = match state.get_peer(&invite.invite_id).await {
        Ok(p) => p,
        Err(_) => return fed_error(StatusCode::INTERNAL_SERVER_ERROR, "unavailable"),
    };

    // If peer announced reciprocal libraries, schedule a background sync after returning signed response
    if !req.reciprocal.is_empty() {
        let fed_clone = state.clone();
        let cid = invite.invite_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            let _ = fed_clone.sync_peer(&cid).await;
        });
    }

    match build_signed_ping_response(&state, &peer, &sh.nonce).await {
        Ok(r) => r,
        Err(r) => r,
    }
}

async fn handle_ping(
    State(state): State<FederationContext>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response<Body> {
    let (peer, sh) =
        match authenticate_peer_request(&state, &method, &uri, &headers, &[], false, false).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    let now = Utc::now().to_rfc3339();
    let _ = sqlx::query(
        "UPDATE federation_peers SET last_contact_at = ?, updated_at = ? WHERE connection_id = ?",
    )
    .bind(&now)
    .bind(&now)
    .bind(&peer.connection_id)
    .execute(state.core.db.pool())
    .await;

    match build_signed_ping_response(&state, &peer, &sh.nonce).await {
        Ok(r) => r,
        Err(r) => r,
    }
}

async fn find_active_outbound_grant(
    state: &FederationContext,
    connection_id: &str,
    library_id: &str,
) -> Result<OutboundGrantRow, Response<Body>> {
    sqlx::query_as::<_, OutboundGrantRow>(
        "SELECT * FROM federation_outbound_grants
         WHERE connection_id = ? AND library_id = ? AND status = 'active'
         LIMIT 1",
    )
    .bind(connection_id)
    .bind(library_id)
    .fetch_optional(state.core.db.pool())
    .await
    .map_err(|_| fed_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?
    .ok_or_else(|| fed_error(StatusCode::FORBIDDEN, "grant_revoked"))
}

async fn handle_snapshot(
    State(state): State<FederationContext>,
    Path(library_id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response<Body> {
    let (peer, _) =
        match authenticate_peer_request(&state, &method, &uri, &headers, &[], false, false).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    let grant = match find_active_outbound_grant(&state, &peer.connection_id, &library_id).await {
        Ok(g) => g,
        Err(r) => return r,
    };

    match build_library_snapshot(state.core.db.pool(), &library_id, &grant.grant_id).await {
        Ok(snap) => {
            let bytes = serde_json::to_vec(&snap).unwrap();
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::CACHE_CONTROL, "no-store")
                .body(Body::from(bytes))
                .unwrap()
        }
        Err(CoreError::Forbidden(_)) => fed_error(StatusCode::FORBIDDEN, "grant_revoked"),
        Err(_) => fed_error(StatusCode::INTERNAL_SERVER_ERROR, "unavailable"),
    }
}

#[derive(Deserialize)]
struct ChangesQuery {
    since: i64,
    limit: Option<i64>,
}

async fn handle_changes(
    State(state): State<FederationContext>,
    Path(library_id): Path<String>,
    Query(q): Query<ChangesQuery>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response<Body> {
    let (peer, _) =
        match authenticate_peer_request(&state, &method, &uri, &headers, &[], false, false).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    // Always verify grant BEFORE revealing cursor status!
    let grant = match find_active_outbound_grant(&state, &peer.connection_id, &library_id).await {
        Ok(g) => g,
        Err(r) => return r,
    };

    match build_library_changes(
        state.core.db.pool(),
        &library_id,
        &grant.grant_id,
        q.since,
        q.limit.unwrap_or(500),
    )
    .await
    {
        Ok(res) => {
            let bytes = serde_json::to_vec(&res).unwrap();
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::CACHE_CONTROL, "no-store")
                .body(Body::from(bytes))
                .unwrap()
        }
        Err(CoreError::Conflict(m)) if m == "cursor_expired" => {
            fed_error(StatusCode::GONE, "cursor_expired")
        }
        Err(_) => fed_error(StatusCode::INTERNAL_SERVER_ERROR, "unavailable"),
    }
}

async fn handle_artwork(
    State(state): State<FederationContext>,
    Path(artwork_id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response<Body> {
    let (peer, _) =
        match authenticate_peer_request(&state, &method, &uri, &headers, &[], false, false).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    let pool = state.core.db.pool();

    // Verify artwork is referenced by at least one actively granted LOCAL library
    let permitted: Option<(i64,)> = sqlx::query_as(
        "SELECT 1 FROM federation_outbound_grants g
         JOIN libraries l ON l.id = g.library_id AND l.kind != 'remote'
         WHERE g.connection_id = ? AND g.status = 'active'
           AND (
               EXISTS (SELECT 1 FROM tracks t WHERE t.library_id = l.id AND t.cover_art_id = ? AND t.is_available = 1)
               OR EXISTS (SELECT 1 FROM albums a WHERE a.library_id = l.id AND a.cover_art_id = ? AND a.is_available = 1)
           )
         LIMIT 1",
    )
    .bind(&peer.connection_id)
    .bind(&artwork_id)
    .bind(&artwork_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    if permitted.is_none() {
        return fed_error(StatusCode::NOT_FOUND, "not_found");
    }

    let art = match sqlx::query_as::<_, ArtworkRow>("SELECT * FROM artworks WHERE id = ?")
        .bind(&artwork_id)
        .fetch_optional(pool)
        .await
    {
        Ok(Some(a)) => a,
        _ => return fed_error(StatusCode::NOT_FOUND, "not_found"),
    };

    let full_path = state.core.artwork_dir.join(&art.file_path);
    let bytes = match tokio::fs::read(&full_path).await {
        Ok(b) => b,
        Err(_) => return fed_error(StatusCode::NOT_FOUND, "not_found"),
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, art.mime_type)
        .header(header::CONTENT_LENGTH, bytes.len().to_string())
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(bytes))
        .unwrap()
}

async fn handle_stream(
    State(state): State<FederationContext>,
    Path(track_id): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response<Body> {
    let (peer, sh) =
        match authenticate_peer_request(&state, &method, &uri, &headers, &[], true, false).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    let pool = state.core.db.pool();

    // Resolve local track & verify active outbound grant (NEVER follow remote sources!)
    let grant_and_src: Option<(String, String)> = sqlx::query_as(
        "SELECT g.grant_id, s.id
         FROM tracks t
         JOIN libraries l ON l.id = t.library_id AND l.kind != 'remote'
         JOIN federation_outbound_grants g ON g.library_id = l.id AND g.connection_id = ? AND g.status = 'active'
         JOIN audio_sources s ON s.track_id = t.id AND s.source_kind = 'local' AND s.is_available = 1
         WHERE t.id = ? AND t.is_available = 1
         ORDER BY s.is_primary DESC
         LIMIT 1",
    )
    .bind(&peer.connection_id)
    .bind(&track_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    let Some((grant_id, source_id)) = grant_and_src else {
        return fed_error(StatusCode::NOT_FOUND, "not_found");
    };

    let source = match sqlx::query_as::<_, AudioSourceRow>("SELECT * FROM audio_sources WHERE id = ?")
        .bind(&source_id)
        .fetch_one(pool)
        .await
    {
        Ok(s) => s,
        Err(_) => return fed_error(StatusCode::NOT_FOUND, "not_found"),
    };

    let lib = match sqlx::query_as::<_, LibraryRow>("SELECT * FROM libraries WHERE id = ?")
        .bind(&source.library_id)
        .fetch_one(pool)
        .await
    {
        Ok(l) => l,
        Err(_) => return fed_error(StatusCode::NOT_FOUND, "not_found"),
    };

    let (Some(root), Some(rel)) = (lib.root_path, source.relative_path) else {
        return fed_error(StatusCode::NOT_FOUND, "not_found");
    };
    let full_path = PathBuf::from(root).join(rel);
    let meta = match tokio::fs::metadata(&full_path).await {
        Ok(m) => m,
        Err(_) => return fed_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };
    let total_size = meta.len();

    let parsed_range = match sh.range.as_deref() {
        Some(h) => {
            if h.contains(',') {
                return fed_error(StatusCode::BAD_REQUEST, "invalid_range");
            }
            match parse_range_header(h, total_size) {
                Ok(r) => r,
                Err(_) => {
                    return Response::builder()
                        .status(StatusCode::RANGE_NOT_SATISFIABLE)
                        .header(header::CONTENT_RANGE, format!("bytes */{total_size}"))
                        .header(header::CACHE_CONTROL, "no-store")
                        .body(Body::empty())
                        .unwrap();
                }
            }
        }
        None => None,
    };

    let (len, stream) = match open_range_stream(&full_path, parsed_range).await {
        Ok(v) => v,
        Err(_) => return fed_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };

    let mut builder = Response::builder()
        .header(header::CONTENT_TYPE, &source.mime_type)
        .header(header::CONTENT_LENGTH, len.to_string())
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Butyrka-Grant-Id", &grant_id)
        .header("X-Butyrka-Source-Version", &source.source_version)
        .header(header::ETAG, format!("\"{}\"", source.source_version));

    if let Some(r) = parsed_range {
        builder = builder
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, r.content_range_header());
    } else {
        builder = builder.status(StatusCode::OK);
    }

    builder.body(Body::from_stream(stream)).unwrap()
}

async fn handle_grants_check(
    State(state): State<FederationContext>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if body.len() > 64 * 1024 {
        return fed_error(StatusCode::PAYLOAD_TOO_LARGE, "body_too_large");
    }
    let (peer, _) =
        match authenticate_peer_request(&state, &method, &uri, &headers, &body, false, false).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    let req: GrantCheckRequest = match serde_json::from_slice::<GrantCheckRequest>(&body) {
        Ok(r) if !r.checks.is_empty() && r.checks.len() <= 64 => r,
        _ => return fed_error(StatusCode::BAD_REQUEST, "invalid_request"),
    };

    let pool = state.core.db.pool();
    let mut results = Vec::with_capacity(req.checks.len());

    for chk in req.checks {
        // 1. Check active matching grant with bounded caching policy
        let grant = sqlx::query_as::<_, OutboundGrantRow>(
            "SELECT * FROM federation_outbound_grants
             WHERE grant_id = ? AND connection_id = ? AND library_id = ? AND status = 'active'",
        )
        .bind(&chk.grant_id)
        .bind(&peer.connection_id)
        .bind(&chk.library_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();

        let Some(g) = grant else {
            results.push(GrantCheckResult {
                status: "denied".into(),
                size_bytes: None,
            });
            continue;
        };
        if g.cache_policy != "bounded" {
            results.push(GrantCheckResult {
                status: "denied".into(),
                size_bytes: None,
            });
            continue;
        }

        // 2. Check track & local source version
        let src = sqlx::query_as::<_, AudioSourceRow>(
            "SELECT s.* FROM audio_sources s
             JOIN tracks t ON t.id = s.track_id
             WHERE t.id = ? AND t.library_id = ? AND s.source_kind = 'local'
             ORDER BY s.is_primary DESC LIMIT 1",
        )
        .bind(&chk.track_id)
        .bind(&chk.library_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();

        let Some(s) = src else {
            results.push(GrantCheckResult {
                status: "stale".into(),
                size_bytes: None,
            });
            continue;
        };
        if !s.is_available {
            results.push(GrantCheckResult {
                status: "unavailable".into(),
                size_bytes: None,
            });
            continue;
        }
        if s.source_version != chk.source_version {
            results.push(GrantCheckResult {
                status: "stale".into(),
                size_bytes: None,
            });
            continue;
        }
        results.push(GrantCheckResult {
            status: "allowed".into(),
            size_bytes: Some(s.file_size),
        });
    }

    let bytes = serde_json::to_vec(&GrantCheckResponse { results }).unwrap();
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(bytes))
        .unwrap()
}

async fn handle_revoke(
    State(state): State<FederationContext>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    if body.len() > 64 * 1024 {
        return fed_error(StatusCode::PAYLOAD_TOO_LARGE, "body_too_large");
    }
    // Allow authenticated repeat notifications on already-revoked connections (idempotent 204)
    let (peer, _) =
        match authenticate_peer_request(&state, &method, &uri, &headers, &body, false, true).await {
            Ok(v) => v,
            Err(r) => return r,
        };
    let req: RevokeRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(_) => return fed_error(StatusCode::BAD_REQUEST, "invalid_request"),
    };

    let pool = state.core.db.pool();
    let now = Utc::now().to_rfc3339();

    match req.scope.as_str() {
        "connection" => {
            let _ = state.apply_local_disconnect(&peer.connection_id).await;
            Response::builder()
                .status(StatusCode::NO_CONTENT)
                .header(header::CACHE_CONTROL, "no-store")
                .body(Body::empty())
                .unwrap()
        }
        "grants" => {
            for gid in &req.grant_ids {
                if let Ok(Some(g)) = sqlx::query_as::<_, crate::types::InboundGrantRow>(
                    "SELECT * FROM federation_inbound_grants WHERE grant_id = ? AND connection_id = ?",
                )
                .bind(gid)
                .bind(&peer.connection_id)
                .fetch_optional(pool)
                .await
                {
                    let _ = sqlx::query(
                        "UPDATE federation_inbound_grants SET status = 'revoked', revoked_at = COALESCE(revoked_at, ?) WHERE grant_id = ?",
                    )
                    .bind(&now)
                    .bind(gid)
                    .execute(pool)
                    .await;
                    let _ = hide_revoked_inbound_library(pool, &g.local_library_id).await;
                    let _ = state.cache.invalidate_grant(pool, gid).await;
                }
            }
            Response::builder()
                .status(StatusCode::NO_CONTENT)
                .header(header::CACHE_CONTROL, "no-store")
                .body(Body::empty())
                .unwrap()
        }
        _ => fed_error(StatusCode::BAD_REQUEST, "invalid_request"),
    }
}
