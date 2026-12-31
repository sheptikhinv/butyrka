use std::time::{Duration, Instant};

use chrono::Utc;
use ed25519_dalek::SigningKey;
use reqwest::Client;
use tracing::{info, warn};
use uuid::Uuid;

use butyrka_core::{CoreContext, CoreError};

use crate::cache::FederationCache;
use crate::crypto::{
    create_invite_token, decode_and_verify_invite_token, fingerprint_from_verifying_key,
    public_key_b64u_from_standard_b64, random_nonce_b64u, sha256_hex, sign_request,
    signing_key_from_standard_b64, validate_peer_base_url, verify_response_signature,
    verifying_key_from_b64u,
};
use crate::sync::{apply_changes, apply_snapshot, hide_revoked_inbound_library};
use crate::types::{
    AcceptInviteBody, ChangesResponse, DecodedInvite, GrantCheckItem, GrantCheckRequest,
    GrantCheckResponse, GrantOffer, InboundGrantRow, InvitePayload, OutboundGrantRow,
    PeerIdentity, PeerRow, PingResponse, RevokeRequest, SnapshotResponse,
};

#[derive(Clone)]
pub struct FederationContext {
    pub core: CoreContext,
    pub cache: FederationCache,
    pub http: Client,
    pub public_url: Option<String>,
    pub allow_insecure_http: bool,
    pub default_cache_max_bytes: u64,
}

impl FederationContext {
    pub fn new(
        core: CoreContext,
        public_url: Option<String>,
        allow_insecure_http: bool,
        default_cache_max_bytes: u64,
    ) -> Self {
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .no_proxy()
            .build()
            .expect("build federation http client");
        let cache = FederationCache {
            cache_root: core.cache_dir.join("federation"),
        };
        Self {
            core,
            cache,
            http,
            public_url,
            allow_insecure_http,
            default_cache_max_bytes,
        }
    }

    pub fn signing_key(&self) -> Result<SigningKey, CoreError> {
        signing_key_from_standard_b64(&self.core.instance.signing_private_key_b64)
            .map_err(CoreError::Internal)
    }

    pub fn public_key_b64u(&self) -> Result<String, CoreError> {
        public_key_b64u_from_standard_b64(&self.core.instance.signing_public_key_b64)
            .map_err(CoreError::Internal)
    }

    pub fn fingerprint_sha256(&self) -> Result<String, CoreError> {
        let sk = self.signing_key()?;
        Ok(fingerprint_from_verifying_key(&sk.verifying_key()))
    }

    pub async fn current_server_name(&self) -> String {
        sqlx::query_scalar::<_, String>("SELECT server_name FROM instance_settings WHERE id = 1")
            .fetch_optional(self.core.db.pool())
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| self.core.instance.server_name.clone())
    }

    /// Create a single-use, time-limited invitation offering selected locally owned libraries.
    pub async fn create_invitation(
        &self,
        issuer_base_url: &str,
        library_offers: Vec<(String /* library_id */, String /* cache_policy */)>,
        ttl_secs: i64,
    ) -> Result<(String /* token */, InvitePayload), CoreError> {
        if library_offers.is_empty() || library_offers.len() > 64 {
            return Err(CoreError::InvalidInput(
                "select between 1 and 64 locally owned libraries".into(),
            ));
        }

        let normalized_url = validate_peer_base_url(issuer_base_url, self.allow_insecure_http)
            .map_err(CoreError::InvalidInput)?;

        let pool = self.core.db.pool();
        let mut offers = Vec::with_capacity(library_offers.len());
        let mut seen = std::collections::HashSet::new();

        for (lib_id, cache_policy) in library_offers {
            if !seen.insert(lib_id.clone()) {
                continue;
            }
            if !matches!(cache_policy.as_str(), "deny" | "bounded") {
                return Err(CoreError::InvalidInput(
                    "cache policy must be 'deny' or 'bounded'".into(),
                ));
            }
            let row: Option<(String, String)> =
                sqlx::query_as("SELECT name, kind FROM libraries WHERE id = ?")
                    .bind(&lib_id)
                    .fetch_optional(pool)
                    .await?;
            let Some((name, kind)) = row else {
                return Err(CoreError::NotFound(format!("library '{lib_id}' not found")));
            };
            // Non-transitivity invariant: NEVER offer a remote library!
            if kind == "remote" {
                return Err(CoreError::Forbidden(
                    "remote libraries cannot be re-shared to other peers".into(),
                ));
            }
            offers.push(GrantOffer {
                grant_id: Uuid::new_v4().to_string(),
                library_id: lib_id,
                name,
                cache: cache_policy,
            });
        }

        let invite_id = Uuid::new_v4().to_string();
        let now = Utc::now();
        let expires_at = now.timestamp() + ttl_secs.clamp(60, 86400);
        let server_name = self.current_server_name().await;

        let payload = InvitePayload {
            invite_id: invite_id.clone(),
            issuer: PeerIdentity {
                instance_id: self.core.instance.instance_id.clone(),
                name: server_name,
                base_url: normalized_url,
                public_key: self.public_key_b64u()?,
            },
            expires_at,
            offers,
        };

        let sk = self.signing_key()?;
        let (token, secret_sha256) =
            create_invite_token(&sk, &payload).map_err(CoreError::Internal)?;
        let offers_json = serde_json::to_string(&payload.offers)
            .map_err(|e| CoreError::Internal(e.to_string()))?;

        sqlx::query(
            "INSERT INTO federation_invitations (invite_id, secret_sha256, offers_json, expires_at, status, created_at)
             VALUES (?, ?, ?, ?, 'pending', ?)",
        )
        .bind(&invite_id)
        .bind(&secret_sha256)
        .bind(&offers_json)
        .bind(expires_at)
        .bind(now.to_rfc3339())
        .execute(pool)
        .await?;

        Ok((token, payload))
    }

    pub fn preview_invitation(&self, token: &str) -> Result<DecodedInvite, CoreError> {
        let decoded = decode_and_verify_invite_token(token).map_err(CoreError::InvalidInput)?;
        if decoded.payload.issuer.instance_id == self.core.instance.instance_id {
            return Err(CoreError::InvalidInput(
                "cannot accept an invitation from this same instance".into(),
            ));
        }
        let _ = validate_peer_base_url(&decoded.payload.issuer.base_url, self.allow_insecure_http)
            .map_err(CoreError::InvalidInput)?;
        Ok(decoded)
    }

    /// Accept an invitation from peer A, optionally offering local libraries in return,
    /// then persist peer + directional grants and run initial catalog sync.
    pub async fn accept_invitation(
        &self,
        token: &str,
        my_base_url: &str,
        reciprocal_offers: Vec<(String /* library_id */, String /* cache_policy */)>,
    ) -> Result<PeerRow, CoreError> {
        let decoded = self.preview_invitation(token)?;
        let now_ts = Utc::now().timestamp();
        if now_ts >= decoded.payload.expires_at {
            return Err(CoreError::Conflict("invitation has expired".into()));
        }

        let my_url = validate_peer_base_url(my_base_url, self.allow_insecure_http)
            .map_err(CoreError::InvalidInput)?;
        let pool = self.core.db.pool();

        // Build reciprocal offers (strictly locally owned)
        let mut reciprocal = Vec::new();
        for (lib_id, cache_policy) in reciprocal_offers {
            if !matches!(cache_policy.as_str(), "deny" | "bounded") {
                return Err(CoreError::InvalidInput("invalid cache policy".into()));
            }
            let row: Option<(String, String)> =
                sqlx::query_as("SELECT name, kind FROM libraries WHERE id = ?")
                    .bind(&lib_id)
                    .fetch_optional(pool)
                    .await?;
            let Some((name, kind)) = row else {
                return Err(CoreError::NotFound(format!("library '{lib_id}' not found")));
            };
            if kind == "remote" {
                return Err(CoreError::Forbidden(
                    "remote libraries cannot be re-shared".into(),
                ));
            }
            reciprocal.push(GrantOffer {
                grant_id: Uuid::new_v4().to_string(),
                library_id: lib_id,
                name,
                cache: cache_policy,
            });
        }

        let my_name = self.current_server_name().await;
        let body = AcceptInviteBody {
            invite_id: decoded.payload.invite_id.clone(),
            secret: decoded.secret_b64u.clone(),
            peer: PeerIdentity {
                instance_id: self.core.instance.instance_id.clone(),
                name: my_name,
                base_url: my_url,
                public_key: self.public_key_b64u()?,
            },
            reciprocal: reciprocal.clone(),
        };
        let body_bytes =
            serde_json::to_vec(&body).map_err(|e| CoreError::Internal(e.to_string()))?;

        let path = "/api/federation/v1/invites/accept";
        let url = format!("{}{}", decoded.payload.issuer.base_url.trim_end_matches('/'), path);
        let nonce = random_nonce_b64u();
        let ts = Utc::now().timestamp();
        let body_hash = sha256_hex(&body_bytes);
        let sk = self.signing_key()?;
        let sig = sign_request(
            &sk,
            &self.core.instance.instance_id,
            &decoded.payload.issuer.instance_id,
            &decoded.payload.invite_id,
            "POST",
            path,
            ts,
            &nonce,
            None,
            &body_hash,
        );

        let started = Instant::now();
        let resp = self
            .http
            .post(&url)
            .header("Content-Type", "application/json")
            .header("X-Butyrka-Instance-Id", &self.core.instance.instance_id)
            .header("X-Butyrka-Connection-Id", &decoded.payload.invite_id)
            .header("X-Butyrka-Timestamp", ts.to_string())
            .header("X-Butyrka-Nonce", &nonce)
            .header("X-Butyrka-Signature", &sig)
            .body(body_bytes)
            .send()
            .await
            .map_err(|e| CoreError::Unavailable(format!("failed contacting issuer: {e}")))?;
        let latency_ms = started.elapsed().as_millis() as i64;

        let status = resp.status();
        let resp_sig = resp
            .headers()
            .get("X-Butyrka-Signature")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let resp_bytes = resp
            .bytes()
            .await
            .map_err(|e| CoreError::Unavailable(format!("failed reading issuer reply: {e}")))?;

        if !status.is_success() {
            let text = String::from_utf8_lossy(&resp_bytes);
            return Err(CoreError::Conflict(format!(
                "issuer rejected invitation ({status}): {text}"
            )));
        }

        // Verify issuer's signed response!
        let issuer_vk = verifying_key_from_b64u(&decoded.payload.issuer.public_key)
            .map_err(CoreError::InvalidInput)?;
        let resp_sig = resp_sig
            .ok_or_else(|| CoreError::Unauthorized("missing issuer response signature".into()))?;
        let resp_hash = sha256_hex(&resp_bytes);
        if !verify_response_signature(
            &issuer_vk,
            &decoded.payload.issuer.instance_id,
            &self.core.instance.instance_id,
            &decoded.payload.invite_id,
            &nonce,
            200,
            &resp_hash,
            &resp_sig,
        ) {
            return Err(CoreError::Unauthorized("invalid issuer response signature".into()));
        }

        let ping: PingResponse = serde_json::from_slice(&resp_bytes)
            .map_err(|e| CoreError::Internal(format!("invalid accept response: {e}")))?;

        // Persist pinned peer, inbound grants, and any outbound reciprocal grants
        let now = Utc::now().to_rfc3339();
        let conn_id = decoded.payload.invite_id.clone();
        let grant_rev = ping.grant_revision.parse::<i64>().unwrap_or(1);

        sqlx::query(
            "INSERT INTO federation_peers
             (connection_id, peer_instance_id, peer_name, base_url, public_key_b64, fingerprint_sha256, status, last_contact_at, last_latency_ms, last_grant_revision, outbound_grant_revision, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, 'active', ?, ?, ?, 1, ?, ?)",
        )
        .bind(&conn_id)
        .bind(&decoded.payload.issuer.instance_id)
        .bind(&decoded.payload.issuer.name)
        .bind(&decoded.payload.issuer.base_url)
        .bind(&decoded.payload.issuer.public_key)
        .bind(&decoded.fingerprint_sha256)
        .bind(&now)
        .bind(latency_ms)
        .bind(grant_rev)
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await?;

        // Store outbound reciprocal grants
        for r in &reciprocal {
            sqlx::query(
                "INSERT INTO federation_outbound_grants (grant_id, connection_id, library_id, cache_policy, status, created_at)
                 VALUES (?, ?, ?, ?, 'active', ?)",
            )
            .bind(&r.grant_id)
            .bind(&conn_id)
            .bind(&r.library_id)
            .bind(&r.cache)
            .bind(&now)
            .execute(pool)
            .await?;
        }

        // Reconcile inbound grants from issuer's signed ping response
        self.reconcile_inbound_grants(&conn_id, &decoded.payload.issuer.instance_id, &ping)
            .await?;

        // Trigger immediate initial catalog sync for all inbound grants
        let _ = self.sync_peer(&conn_id).await;

        self.get_peer(&conn_id).await
    }

    pub async fn get_peer(&self, connection_id: &str) -> Result<PeerRow, CoreError> {
        sqlx::query_as::<_, PeerRow>("SELECT * FROM federation_peers WHERE connection_id = ?")
            .bind(connection_id)
            .fetch_optional(self.core.db.pool())
            .await?
            .ok_or_else(|| CoreError::NotFound(format!("peer '{connection_id}' not found")))
    }

    pub async fn list_peers(&self) -> Result<Vec<PeerRow>, CoreError> {
        Ok(sqlx::query_as::<_, PeerRow>(
            "SELECT * FROM federation_peers ORDER BY created_at DESC",
        )
        .fetch_all(self.core.db.pool())
        .await?)
    }

    pub async fn list_outbound_grants(
        &self,
        connection_id: &str,
    ) -> Result<Vec<OutboundGrantRow>, CoreError> {
        Ok(sqlx::query_as::<_, OutboundGrantRow>(
            "SELECT * FROM federation_outbound_grants WHERE connection_id = ? ORDER BY created_at ASC",
        )
        .bind(connection_id)
        .fetch_all(self.core.db.pool())
        .await?)
    }

    pub async fn list_inbound_grants(
        &self,
        connection_id: &str,
    ) -> Result<Vec<InboundGrantRow>, CoreError> {
        Ok(sqlx::query_as::<_, InboundGrantRow>(
            "SELECT * FROM federation_inbound_grants WHERE connection_id = ? ORDER BY created_at ASC",
        )
        .bind(connection_id)
        .fetch_all(self.core.db.pool())
        .await?)
    }

    /// Reconcile inbound grants against an authoritative PingResponse from the peer.
    pub async fn reconcile_inbound_grants(
        &self,
        connection_id: &str,
        peer_instance_id: &str,
        ping: &PingResponse,
    ) -> Result<(), CoreError> {
        let pool = self.core.db.pool();
        let now = Utc::now().to_rfc3339();
        let existing = self.list_inbound_grants(connection_id).await?;
        let active_remote_ids: std::collections::HashSet<&str> =
            ping.libraries.iter().map(|l| l.grant_id.as_str()).collect();

        // 1. Apply withdrawals first
        for ex in &existing {
            if ex.status == "active" && !active_remote_ids.contains(ex.grant_id.as_str()) {
                sqlx::query(
                    "UPDATE federation_inbound_grants SET status = 'revoked', revoked_at = ? WHERE grant_id = ?",
                )
                .bind(&now)
                .bind(&ex.grant_id)
                .execute(pool)
                .await?;
                hide_revoked_inbound_library(pool, &ex.local_library_id).await?;
                let _ = self.cache.invalidate_grant(pool, &ex.grant_id).await;
            }
        }

        // 2. Apply additions / updates
        for lib in &ping.libraries {
            if let Some(ex) = existing.iter().find(|e| e.grant_id == lib.grant_id) {
                if ex.cache_policy != lib.cache && lib.cache == "deny" {
                    let _ = self.cache.invalidate_grant(pool, &ex.grant_id).await;
                }
                sqlx::query(
                    "UPDATE federation_inbound_grants SET library_name = ?, cache_policy = ? WHERE grant_id = ?",
                )
                .bind(&lib.name)
                .bind(&lib.cache)
                .bind(&lib.grant_id)
                .execute(pool)
                .await?;
            } else {
                // Reuse existing local remote library shell if re-granted for same (origin, remote_library_id), else create new
                let local_lib_id = if let Some((lid,)) = sqlx::query_as::<_, (String,)>(
                    "SELECT id FROM libraries WHERE owner_instance_id = ? AND remote_library_id = ?",
                )
                .bind(peer_instance_id)
                .bind(&lib.library_id)
                .fetch_optional(pool)
                .await?
                {
                    sqlx::query(
                        "UPDATE libraries SET name = ?, is_available = 1, updated_at = ? WHERE id = ?",
                    )
                    .bind(&lib.name)
                    .bind(&now)
                    .bind(&lid)
                    .execute(pool)
                    .await?;
                    lid
                } else {
                    let lid = Uuid::new_v4().to_string();
                    sqlx::query(
                        "INSERT INTO libraries (id, name, kind, root_path, owner_instance_id, remote_library_id, is_available, created_at, updated_at)
                         VALUES (?, ?, 'remote', NULL, ?, ?, 1, ?, ?)",
                    )
                    .bind(&lid)
                    .bind(&lib.name)
                    .bind(peer_instance_id)
                    .bind(&lib.library_id)
                    .bind(&now)
                    .bind(&now)
                    .execute(pool)
                    .await?;
                    lid
                };

                sqlx::query(
                    "INSERT INTO federation_inbound_grants
                     (grant_id, connection_id, peer_instance_id, remote_library_id, local_library_id, library_name, cache_policy, status, sync_cursor, created_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?, 'active', 0, ?)",
                )
                .bind(&lib.grant_id)
                .bind(connection_id)
                .bind(peer_instance_id)
                .bind(&lib.library_id)
                .bind(&local_lib_id)
                .bind(&lib.name)
                .bind(&lib.cache)
                .bind(&now)
                .execute(pool)
                .await?;
            }
        }

        let rev = ping.grant_revision.parse::<i64>().unwrap_or(0);
        sqlx::query(
            "UPDATE federation_peers
             SET peer_name = ?, last_grant_revision = MAX(last_grant_revision, ?), last_error = NULL, updated_at = ?
             WHERE connection_id = ?",
        )
        .bind(&ping.name)
        .bind(rev)
        .bind(&now)
        .bind(connection_id)
        .execute(pool)
        .await?;

        Ok(())
    }

    /// Send a signed GET/POST request to a peer.
    pub async fn signed_request(
        &self,
        peer: &PeerRow,
        method: &str,
        path_and_query: &str,
        range_header: Option<&str>,
        body: Option<Vec<u8>>,
    ) -> Result<(reqwest::Response, String /* nonce */), CoreError> {
        let url = format!("{}{}", peer.base_url.trim_end_matches('/'), path_and_query);
        let nonce = random_nonce_b64u();
        let ts = Utc::now().timestamp();
        let body_bytes = body.unwrap_or_default();
        let body_hash = sha256_hex(&body_bytes);
        let sk = self.signing_key()?;
        let sig = sign_request(
            &sk,
            &self.core.instance.instance_id,
            &peer.peer_instance_id,
            &peer.connection_id,
            method,
            path_and_query,
            ts,
            &nonce,
            range_header,
            &body_hash,
        );

        let mut req = match method {
            "POST" => self
                .http
                .post(&url)
                .header("Content-Type", "application/json")
                .body(body_bytes),
            _ => self.http.get(&url),
        };
        req = req
            .header("X-Butyrka-Instance-Id", &self.core.instance.instance_id)
            .header("X-Butyrka-Connection-Id", &peer.connection_id)
            .header("X-Butyrka-Timestamp", ts.to_string())
            .header("X-Butyrka-Nonce", &nonce)
            .header("X-Butyrka-Signature", &sig);
        if let Some(r) = range_header {
            req = req.header("Range", r);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| CoreError::Unavailable(format!("peer unreachable: {e}")))?;
        Ok((resp, nonce))
    }

    /// Ping a peer, verify its signed response, record latency, and reconcile grants.
    pub async fn ping_peer(&self, connection_id: &str) -> Result<PingResponse, CoreError> {
        let peer = self.get_peer(connection_id).await?;
        if peer.status != "active" {
            return Err(CoreError::Forbidden("peer connection is revoked".into()));
        }

        let started = Instant::now();
        let res = self
            .signed_request(&peer, "GET", "/api/federation/v1/ping", None, None)
            .await;

        let now = Utc::now().to_rfc3339();
        let (resp, nonce) = match res {
            Ok(v) => v,
            Err(e) => {
                let _ = sqlx::query(
                    "UPDATE federation_peers SET last_error = ?, updated_at = ? WHERE connection_id = ?",
                )
                .bind(e.to_string())
                .bind(&now)
                .bind(connection_id)
                .execute(self.core.db.pool())
                .await;
                return Err(e);
            }
        };

        let latency_ms = started.elapsed().as_millis() as i64;
        let status = resp.status();
        let resp_sig = resp
            .headers()
            .get("X-Butyrka-Signature")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| CoreError::Unavailable(e.to_string()))?;

        if status.as_u16() == 403 {
            // Peer revoked connection!
            let _ = self.apply_local_disconnect(connection_id).await;
            return Err(CoreError::Forbidden("peer revoked connection".into()));
        }
        if !status.is_success() {
            let msg = format!("ping failed ({status})");
            let _ = sqlx::query(
                "UPDATE federation_peers SET last_error = ?, updated_at = ? WHERE connection_id = ?",
            )
            .bind(&msg)
            .bind(&now)
            .bind(connection_id)
            .execute(self.core.db.pool())
            .await;
            return Err(CoreError::Unavailable(msg));
        }

        let vk = verifying_key_from_b64u(&peer.public_key_b64).map_err(CoreError::Internal)?;
        let resp_sig = resp_sig
            .ok_or_else(|| CoreError::Unauthorized("missing ping response signature".into()))?;
        let resp_hash = sha256_hex(&bytes);
        if !verify_response_signature(
            &vk,
            &peer.peer_instance_id,
            &self.core.instance.instance_id,
            &peer.connection_id,
            &nonce,
            200,
            &resp_hash,
            &resp_sig,
        ) {
            return Err(CoreError::Unauthorized("invalid ping response signature".into()));
        }

        let ping: PingResponse = serde_json::from_slice(&bytes)
            .map_err(|e| CoreError::Internal(format!("invalid ping payload: {e}")))?;

        sqlx::query(
            "UPDATE federation_peers SET last_contact_at = ?, last_latency_ms = ?, last_error = NULL, updated_at = ? WHERE connection_id = ?",
        )
        .bind(&now)
        .bind(latency_ms)
        .bind(&now)
        .bind(connection_id)
        .execute(self.core.db.pool())
        .await?;

        self.reconcile_inbound_grants(connection_id, &peer.peer_instance_id, &ping)
            .await?;

        Ok(ping)
    }

    /// Synchronize all active inbound grants for a peer (snapshot when cursor == 0 or expired, else incremental changes).
    pub async fn sync_peer(&self, connection_id: &str) -> Result<usize, CoreError> {
        let peer = self.get_peer(connection_id).await?;
        if peer.status != "active" {
            return Err(CoreError::Forbidden("peer connection is revoked".into()));
        }
        // Reconcile grants first via ping
        let _ = self.ping_peer(connection_id).await?;

        let grants = self.list_inbound_grants(connection_id).await?;
        let mut synced = 0usize;
        for grant in grants {
            if grant.status != "active" {
                continue;
            }
            if let Err(err) = self.sync_single_grant(&peer, &grant).await {
                warn!(grant_id = %grant.grant_id, error = %err, "peer library sync failed");
                let _ = sqlx::query(
                    "UPDATE federation_inbound_grants SET last_error = ? WHERE grant_id = ?",
                )
                .bind(err.to_string())
                .bind(&grant.grant_id)
                .execute(self.core.db.pool())
                .await;
            } else {
                synced += 1;
            }
        }
        Ok(synced)
    }

    async fn sync_single_grant(
        &self,
        peer: &PeerRow,
        grant: &InboundGrantRow,
    ) -> Result<(), CoreError> {
        let pool = self.core.db.pool();

        if grant.sync_cursor == 0 {
            let path = format!("/api/federation/v1/libraries/{}/snapshot", grant.remote_library_id);
            let (resp, _) = self.signed_request(peer, "GET", &path, None, None).await?;
            if resp.status().as_u16() == 403 {
                self.revoke_inbound_grant_locally(&grant.grant_id).await?;
                return Err(CoreError::Forbidden("grant revoked by origin".into()));
            }
            if !resp.status().is_success() {
                return Err(CoreError::Unavailable(format!(
                    "snapshot failed ({})",
                    resp.status()
                )));
            }
            let snap: SnapshotResponse = resp
                .json()
                .await
                .map_err(|e| CoreError::Internal(e.to_string()))?;
            let new_cursor = apply_snapshot(pool, grant, &snap).await?;
            info!(grant_id = %grant.grant_id, cursor = new_cursor, records = snap.records.len(), "applied peer snapshot");
            return Ok(());
        }

        // Incremental sync loop
        let mut cursor = grant.sync_cursor;
        loop {
            let path = format!(
                "/api/federation/v1/libraries/{}/changes?since={}&limit=500",
                grant.remote_library_id, cursor
            );
            let (resp, _) = self.signed_request(peer, "GET", &path, None, None).await?;
            let status = resp.status().as_u16();
            if status == 403 {
                self.revoke_inbound_grant_locally(&grant.grant_id).await?;
                return Err(CoreError::Forbidden("grant revoked by origin".into()));
            }
            if status == 410 {
                // Cursor expired -> refresh full snapshot!
                let snap_path =
                    format!("/api/federation/v1/libraries/{}/snapshot", grant.remote_library_id);
                let (sresp, _) = self.signed_request(peer, "GET", &snap_path, None, None).await?;
                if !sresp.status().is_success() {
                    return Err(CoreError::Unavailable(format!(
                        "snapshot refresh failed ({})",
                        sresp.status()
                    )));
                }
                let snap: SnapshotResponse = sresp
                    .json()
                    .await
                    .map_err(|e| CoreError::Internal(e.to_string()))?;
                apply_snapshot(pool, grant, &snap).await?;
                return Ok(());
            }
            if !resp.status().is_success() {
                return Err(CoreError::Unavailable(format!("changes failed ({status})")));
            }
            let batch: ChangesResponse = resp
                .json()
                .await
                .map_err(|e| CoreError::Internal(e.to_string()))?;
            cursor = apply_changes(pool, grant, &batch).await?;
            if !batch.has_more {
                break;
            }
        }
        Ok(())
    }

    /// Add an independent outbound library grant to an existing active peer connection.
    pub async fn add_outbound_grant(
        &self,
        connection_id: &str,
        library_id: &str,
        cache_policy: &str,
    ) -> Result<OutboundGrantRow, CoreError> {
        if !matches!(cache_policy, "deny" | "bounded") {
            return Err(CoreError::InvalidInput("cache policy must be 'deny' or 'bounded'".into()));
        }
        let peer = self.get_peer(connection_id).await?;
        if peer.status != "active" {
            return Err(CoreError::Forbidden("peer connection is not active".into()));
        }
        let pool = self.core.db.pool();
        let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM libraries WHERE id = ?")
            .bind(library_id)
            .fetch_optional(pool)
            .await?;
        match kind.as_deref() {
            Some("external" | "managed") => {}
            Some("remote") => {
                return Err(CoreError::Forbidden("cannot re-share a remote library".into()));
            }
            _ => return Err(CoreError::NotFound(format!("library '{library_id}' not found"))),
        }

        let now = Utc::now().to_rfc3339();
        // Retire any previous active grant for the same (connection, library) so grant_id is fresh
        sqlx::query(
            "UPDATE federation_outbound_grants SET status = 'revoked', revoked_at = ?
             WHERE connection_id = ? AND library_id = ? AND status = 'active'",
        )
        .bind(&now)
        .bind(connection_id)
        .bind(library_id)
        .execute(pool)
        .await?;

        let grant_id = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO federation_outbound_grants (grant_id, connection_id, library_id, cache_policy, status, created_at)
             VALUES (?, ?, ?, ?, 'active', ?)",
        )
        .bind(&grant_id)
        .bind(connection_id)
        .bind(library_id)
        .bind(cache_policy)
        .bind(&now)
        .execute(pool)
        .await?;

        sqlx::query(
            "UPDATE federation_peers SET outbound_grant_revision = outbound_grant_revision + 1, updated_at = ? WHERE connection_id = ?",
        )
        .bind(&now)
        .bind(connection_id)
        .execute(pool)
        .await?;

        Ok(sqlx::query_as::<_, OutboundGrantRow>(
            "SELECT * FROM federation_outbound_grants WHERE grant_id = ?",
        )
        .bind(&grant_id)
        .fetch_one(pool)
        .await?)
    }

    /// Revoke a single outbound grant and send a best-effort signed revocation notification.
    pub async fn revoke_outbound_grant(
        &self,
        connection_id: &str,
        grant_id: &str,
    ) -> Result<bool /* notified */, CoreError> {
        let peer = self.get_peer(connection_id).await?;
        let pool = self.core.db.pool();
        let now = Utc::now().to_rfc3339();

        let res = sqlx::query(
            "UPDATE federation_outbound_grants SET status = 'revoked', revoked_at = ?
             WHERE grant_id = ? AND connection_id = ?",
        )
        .bind(&now)
        .bind(grant_id)
        .bind(connection_id)
        .execute(pool)
        .await?;
        if res.rows_affected() == 0 {
            return Err(CoreError::NotFound(format!("outbound grant '{grant_id}' not found")));
        }

        sqlx::query(
            "UPDATE federation_peers SET outbound_grant_revision = outbound_grant_revision + 1, updated_at = ? WHERE connection_id = ?",
        )
        .bind(&now)
        .bind(connection_id)
        .execute(pool)
        .await?;

        let new_rev: (i64,) = sqlx::query_as(
            "SELECT outbound_grant_revision FROM federation_peers WHERE connection_id = ?",
        )
        .bind(connection_id)
        .fetch_one(pool)
        .await?;

        // Best-effort signed notification
        let body = serde_json::to_vec(&RevokeRequest {
            scope: "grants".into(),
            grant_revision: Some(new_rev.0.to_string()),
            grant_ids: vec![grant_id.to_string()],
        })
        .unwrap();
        let notified = self
            .signed_request(&peer, "POST", "/api/federation/v1/peers/revoke", None, Some(body))
            .await
            .map(|(r, _)| r.status().is_success())
            .unwrap_or(false);

        Ok(notified)
    }

    /// Disconnect a peer in both directions, purge cache, hide remote catalog, and notify peer best-effort.
    pub async fn disconnect_peer(&self, connection_id: &str) -> Result<bool /* notified */, CoreError> {
        let peer = self.get_peer(connection_id).await?;
        self.apply_local_disconnect(connection_id).await?;

        let body = serde_json::to_vec(&RevokeRequest {
            scope: "connection".into(),
            grant_revision: None,
            grant_ids: Vec::new(),
        })
        .unwrap();
        let notified = self
            .signed_request(&peer, "POST", "/api/federation/v1/peers/revoke", None, Some(body))
            .await
            .map(|(r, _)| r.status().is_success())
            .unwrap_or(false);
        Ok(notified)
    }

    pub async fn apply_local_disconnect(&self, connection_id: &str) -> Result<(), CoreError> {
        let pool = self.core.db.pool();
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "UPDATE federation_peers SET status = 'revoked', updated_at = ? WHERE connection_id = ?",
        )
        .bind(&now)
        .bind(connection_id)
        .execute(pool)
        .await?;

        sqlx::query(
            "UPDATE federation_outbound_grants SET status = 'revoked', revoked_at = COALESCE(revoked_at, ?)
             WHERE connection_id = ?",
        )
        .bind(&now)
        .bind(connection_id)
        .execute(pool)
        .await?;

        let inbound = self.list_inbound_grants(connection_id).await?;
        for g in inbound {
            sqlx::query(
                "UPDATE federation_inbound_grants SET status = 'revoked', revoked_at = COALESCE(revoked_at, ?)
                 WHERE grant_id = ?",
            )
            .bind(&now)
            .bind(&g.grant_id)
            .execute(pool)
            .await?;
            hide_revoked_inbound_library(pool, &g.local_library_id).await?;
        }

        let _ = self.cache.invalidate_connection(pool, connection_id).await;
        Ok(())
    }

    pub async fn revoke_inbound_grant_locally(&self, grant_id: &str) -> Result<(), CoreError> {
        let pool = self.core.db.pool();
        let now = Utc::now().to_rfc3339();
        if let Some(g) = sqlx::query_as::<_, InboundGrantRow>(
            "SELECT * FROM federation_inbound_grants WHERE grant_id = ?",
        )
        .bind(grant_id)
        .fetch_optional(pool)
        .await?
        {
            sqlx::query(
                "UPDATE federation_inbound_grants SET status = 'revoked', revoked_at = COALESCE(revoked_at, ?) WHERE grant_id = ?",
            )
            .bind(&now)
            .bind(grant_id)
            .execute(pool)
            .await?;
            hide_revoked_inbound_library(pool, &g.local_library_id).await?;
            let _ = self.cache.invalidate_grant(pool, grant_id).await;
        }
        Ok(())
    }

    /// Verify a cached remote track's grant directly with the origin server (strict v0.2 default).
    pub async fn check_origin_grant(
        &self,
        peer: &PeerRow,
        item: GrantCheckItem,
    ) -> Result<(String /* status */, Option<i64> /* size_bytes */), CoreError> {
        let body = serde_json::to_vec(&GrantCheckRequest { checks: vec![item] })
            .map_err(|e| CoreError::Internal(e.to_string()))?;
        let (resp, _) = self
            .signed_request(peer, "POST", "/api/federation/v1/grants/check", None, Some(body))
            .await?;
        if resp.status().as_u16() == 403 {
            return Ok(("denied".into(), None));
        }
        if !resp.status().is_success() {
            return Err(CoreError::Unavailable(format!(
                "grant check failed ({})",
                resp.status()
            )));
        }
        let parsed: GrantCheckResponse = resp
            .json()
            .await
            .map_err(|e| CoreError::Unavailable(format!("invalid grant check response: {e}")))?;
        let first = parsed
            .results
            .into_iter()
            .next()
            .ok_or_else(|| CoreError::Unavailable("empty grant check response".into()))?;
        Ok((first.status, first.size_bytes))
    }
}
