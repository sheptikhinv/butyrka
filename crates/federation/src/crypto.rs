use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rand::rngs::OsRng;
use rand::RngCore;
use reqwest::Url;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use thiserror::Error;

use crate::types::{DecodedInvite, InvitePayload};

/// Maximum permitted absolute clock difference in seconds between peers.
pub const MAX_CLOCK_SKEW_SECS: i64 = 60;

const REQUEST_DOMAIN: &str = "butyrka-request-v1";
const RESPONSE_DOMAIN: &str = "butyrka-response-v1";
const INVITE_PREFIX: &str = "bty1";

#[derive(Debug, Error)]
pub enum NonceError {
    #[error("request timestamp outside allowed clock skew window")]
    ClockSkew,
    #[error("request nonce has already been used")]
    Replay,
    #[error("replay store error: {0}")]
    Db(#[from] sqlx::Error),
}

/// Compute lowercase hex-encoded SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn decode_32_bytes_flexible(input: &str) -> Result<[u8; 32], String> {
    let bytes = URL_SAFE_NO_PAD
        .decode(input)
        .or_else(|_| STANDARD.decode(input))
        .map_err(|e| format!("invalid base64 key encoding: {e}"))?;
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|v: Vec<u8>| format!("expected 32 key bytes, got {}", v.len()))?;
    Ok(arr)
}

/// Convert a stored public key (standard base64 or base64url) to unpadded base64url for wire use.
pub fn public_key_b64u_from_standard_b64(std_b64: &str) -> Result<String, String> {
    let vk = verifying_key_from_b64u(std_b64)?;
    Ok(URL_SAFE_NO_PAD.encode(vk.to_bytes()))
}

/// Load an Ed25519 signing key from standard base64 (or unpadded base64url).
pub fn signing_key_from_standard_b64(std_b64: &str) -> Result<SigningKey, String> {
    let arr = decode_32_bytes_flexible(std_b64)?;
    Ok(SigningKey::from_bytes(&arr))
}

/// Load an Ed25519 verifying key from unpadded base64url (or standard base64 when reading from DB).
pub fn verifying_key_from_b64u(b64u: &str) -> Result<VerifyingKey, String> {
    let arr = decode_32_bytes_flexible(b64u)?;
    VerifyingKey::from_bytes(&arr).map_err(|e| format!("invalid Ed25519 public key: {e}"))
}

/// Compute the lowercase hex SHA-256 fingerprint of a raw 32-byte Ed25519 public key.
pub fn fingerprint_from_verifying_key(vk: &VerifyingKey) -> String {
    sha256_hex(vk.as_bytes())
}

/// Generate a fresh 16-byte random nonce encoded as unpadded base64url.
pub fn random_nonce_b64u() -> String {
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Generate a fresh 32-byte random secret encoded as unpadded base64url.
pub fn random_secret_b64u() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Constant-time byte-slice equality check.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

/// Build the canonical 10-line LF-joined request signing input (without trailing LF).
#[allow(clippy::too_many_arguments)]
pub fn canonical_request_bytes(
    sender_id: &str,
    recipient_id: &str,
    connection_id: &str,
    method: &str,
    path_and_query: &str,
    timestamp: i64,
    nonce: &str,
    range: Option<&str>,
    body_sha256: &str,
) -> Vec<u8> {
    let method_upper = method.to_ascii_uppercase();
    let range_val = range.unwrap_or("-");
    format!(
        "{REQUEST_DOMAIN}\n{sender_id}\n{recipient_id}\n{connection_id}\n{method_upper}\n{path_and_query}\n{timestamp}\n{nonce}\n{range_val}\n{body_sha256}"
    )
    .into_bytes()
}

/// Sign a federation request and return the unpadded base64url 64-byte Ed25519 signature.
#[allow(clippy::too_many_arguments)]
pub fn sign_request(
    key: &SigningKey,
    sender_id: &str,
    recipient_id: &str,
    connection_id: &str,
    method: &str,
    path_and_query: &str,
    timestamp: i64,
    nonce: &str,
    range: Option<&str>,
    body_sha256: &str,
) -> String {
    let msg = canonical_request_bytes(
        sender_id,
        recipient_id,
        connection_id,
        method,
        path_and_query,
        timestamp,
        nonce,
        range,
        body_sha256,
    );
    let sig = key.sign(&msg);
    URL_SAFE_NO_PAD.encode(sig.to_bytes())
}

/// Strictly verify a federation request's Ed25519 signature.
#[allow(clippy::too_many_arguments)]
pub fn verify_request_signature(
    vk: &VerifyingKey,
    sender_id: &str,
    recipient_id: &str,
    connection_id: &str,
    method: &str,
    path_and_query: &str,
    timestamp: i64,
    nonce: &str,
    range: Option<&str>,
    body_sha256: &str,
    sig_b64u: &str,
) -> bool {
    let Ok(sig_bytes) = URL_SAFE_NO_PAD.decode(sig_b64u) else {
        return false;
    };
    let Ok(sig_arr): Result<[u8; 64], _> = sig_bytes.try_into() else {
        return false;
    };
    let sig = Signature::from_bytes(&sig_arr);
    let msg = canonical_request_bytes(
        sender_id,
        recipient_id,
        connection_id,
        method,
        path_and_query,
        timestamp,
        nonce,
        range,
        body_sha256,
    );
    vk.verify_strict(&msg, &sig).is_ok()
}

/// Build the canonical 7-line LF-joined response signing input (without trailing LF).
pub fn canonical_response_bytes(
    responder_id: &str,
    request_sender_id: &str,
    connection_id: &str,
    request_nonce: &str,
    status: u16,
    body_sha256: &str,
) -> Vec<u8> {
    format!(
        "{RESPONSE_DOMAIN}\n{responder_id}\n{request_sender_id}\n{connection_id}\n{request_nonce}\n{status}\n{body_sha256}"
    )
    .into_bytes()
}

/// Sign a federation response and return the unpadded base64url 64-byte Ed25519 signature.
pub fn sign_response(
    key: &SigningKey,
    responder_id: &str,
    request_sender_id: &str,
    connection_id: &str,
    request_nonce: &str,
    status: u16,
    body_sha256: &str,
) -> String {
    let msg = canonical_response_bytes(
        responder_id,
        request_sender_id,
        connection_id,
        request_nonce,
        status,
        body_sha256,
    );
    let sig = key.sign(&msg);
    URL_SAFE_NO_PAD.encode(sig.to_bytes())
}

/// Strictly verify a federation response's Ed25519 signature.
#[allow(clippy::too_many_arguments)]
pub fn verify_response_signature(
    vk: &VerifyingKey,
    responder_id: &str,
    request_sender_id: &str,
    connection_id: &str,
    request_nonce: &str,
    status: u16,
    body_sha256: &str,
    sig_b64u: &str,
) -> bool {
    let Ok(sig_bytes) = URL_SAFE_NO_PAD.decode(sig_b64u) else {
        return false;
    };
    let Ok(sig_arr): Result<[u8; 64], _> = sig_bytes.try_into() else {
        return false;
    };
    let sig = Signature::from_bytes(&sig_arr);
    let msg = canonical_response_bytes(
        responder_id,
        request_sender_id,
        connection_id,
        request_nonce,
        status,
        body_sha256,
    );
    vk.verify_strict(&msg, &sig).is_ok()
}

/// Create a signed `bty1.<payload>.<secret>.<sig>` invitation token and return
/// `(token, secret_sha256)`, where `secret_sha256 = sha256_hex(secret_b64u.as_bytes())`.
pub fn create_invite_token(
    key: &SigningKey,
    payload: &InvitePayload,
) -> Result<(String, String), String> {
    let payload_json =
        serde_json::to_vec(payload).map_err(|e| format!("failed to serialize invite payload: {e}"))?;
    let payload_b64u = URL_SAFE_NO_PAD.encode(&payload_json);
    let secret_b64u = random_secret_b64u();
    let secret_sha256 = sha256_hex(secret_b64u.as_bytes());

    let signing_input = format!("{INVITE_PREFIX}.{payload_b64u}.{secret_b64u}");
    let sig = key.sign(signing_input.as_bytes());
    let sig_b64u = URL_SAFE_NO_PAD.encode(sig.to_bytes());

    let token = format!("{signing_input}.{sig_b64u}");
    Ok((token, secret_sha256))
}

/// Decode and strictly verify a `bty1.<payload>.<secret>.<sig>` invitation token.
pub fn decode_and_verify_invite_token(token: &str) -> Result<DecodedInvite, String> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 4 {
        return Err("invalid invite token structure".into());
    }
    if parts[0] != INVITE_PREFIX {
        return Err(format!("unsupported invite token prefix '{}'", parts[0]));
    }

    let payload_b64u = parts[1];
    let secret_b64u = parts[2];
    let sig_b64u = parts[3];

    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64u)
        .map_err(|e| format!("invalid invite payload encoding: {e}"))?;
    let payload: InvitePayload = serde_json::from_slice(&payload_bytes)
        .map_err(|e| format!("invalid invite payload JSON: {e}"))?;

    let secret_bytes = URL_SAFE_NO_PAD
        .decode(secret_b64u)
        .map_err(|e| format!("invalid invite secret encoding: {e}"))?;
    if secret_bytes.len() != 32 {
        return Err(format!(
            "invalid invite secret length: expected 32 bytes, got {}",
            secret_bytes.len()
        ));
    }

    let sig_bytes = URL_SAFE_NO_PAD
        .decode(sig_b64u)
        .map_err(|e| format!("invalid invite signature encoding: {e}"))?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|v: Vec<u8>| format!("invalid invite signature length: expected 64 bytes, got {}", v.len()))?;
    let sig = Signature::from_bytes(&sig_arr);

    let vk = verifying_key_from_b64u(&payload.issuer.public_key)?;
    let signing_input = format!("{}.{}.{}", parts[0], payload_b64u, secret_b64u);
    vk.verify_strict(signing_input.as_bytes(), &sig)
        .map_err(|_| "invite token signature verification failed".to_string())?;

    let fingerprint_sha256 = fingerprint_from_verifying_key(&vk);
    Ok(DecodedInvite {
        payload,
        secret_b64u: secret_b64u.to_string(),
        fingerprint_sha256,
    })
}

/// Validate request timestamp within ±60 seconds, prune expired replay entries, and
/// atomically insert `(sender_id, connection_id, nonce)` into `federation_replay_nonces`.
pub async fn check_and_record_nonce(
    pool: &SqlitePool,
    sender_id: &str,
    connection_id: &str,
    nonce: &str,
    timestamp: i64,
    now_secs: i64,
) -> Result<(), NonceError> {
    let diff = (now_secs as i128 - timestamp as i128).abs();
    if diff > MAX_CLOCK_SKEW_SECS as i128 {
        return Err(NonceError::ClockSkew);
    }

    // Purge only nonces strictly past their retention window (expires_at < now_secs)
    // so live entries through timestamp + 60 are never evicted early.
    sqlx::query("DELETE FROM federation_replay_nonces WHERE expires_at < ?")
        .bind(now_secs)
        .execute(pool)
        .await?;

    let expires_at = timestamp.saturating_add(MAX_CLOCK_SKEW_SECS);
    let res = sqlx::query(
        "INSERT INTO federation_replay_nonces (sender_instance_id, connection_id, nonce, expires_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT (sender_instance_id, connection_id, nonce) DO NOTHING",
    )
    .bind(sender_id)
    .bind(connection_id)
    .bind(nonce)
    .bind(expires_at)
    .execute(pool)
    .await?;

    if res.rows_affected() == 0 {
        return Err(NonceError::Replay);
    }

    Ok(())
}

/// Validate and normalize a peer origin base URL.
///
/// Accepts `https` (and `http` only when `allow_http` is `true`), a non-empty host,
/// optional port, and an empty or `/` path. Rejects userinfo, paths beyond `/`,
/// queries, and fragments. Returns the normalized origin without a trailing slash.
pub fn validate_peer_base_url(raw: &str, allow_http: bool) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("peer base URL must not be empty".into());
    }

    if let Some((_, rest)) = trimmed.split_once("://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.contains('@') {
            return Err("peer base URL must not contain userinfo".into());
        }
    }

    let url = Url::parse(trimmed).map_err(|e| format!("invalid peer base URL: {e}"))?;

    match url.scheme() {
        "https" => {}
        "http" if allow_http => {}
        "http" => return Err("peer base URL must use https".into()),
        other => return Err(format!("unsupported URL scheme '{other}'")),
    }

    if !url.username().is_empty() || url.password().is_some() {
        return Err("peer base URL must not contain userinfo".into());
    }

    let host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "peer base URL must include a host".to_string())?;

    if !url.path().is_empty() && url.path() != "/" {
        return Err("peer base URL must not contain a path".into());
    }

    if url.query().is_some() {
        return Err("peer base URL must not contain a query".into());
    }

    if url.fragment().is_some() {
        return Err("peer base URL must not contain a fragment".into());
    }

    let normalized = match url.port() {
        Some(port) => format!("{}://{}:{}", url.scheme(), host, port),
        None => format!("{}://{}", url.scheme(), host),
    };
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{GrantOffer, PeerIdentity};
    use butyrka_db::Database;

    const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    fn gen_keypair() -> (SigningKey, VerifyingKey) {
        let sk = SigningKey::generate(&mut OsRng);
        let vk = sk.verifying_key();
        (sk, vk)
    }

    #[test]
    fn sha256_empty_matches_protocol_fixture() {
        assert_eq!(sha256_hex(b""), EMPTY_SHA256);
    }

    #[test]
    fn key_encoding_roundtrip_standard_and_b64u() {
        let (sk, vk) = gen_keypair();
        let sk_std = STANDARD.encode(sk.to_bytes());
        let vk_std = STANDARD.encode(vk.to_bytes());

        let loaded_sk = signing_key_from_standard_b64(&sk_std).unwrap();
        assert_eq!(loaded_sk.to_bytes(), sk.to_bytes());

        let vk_b64u = public_key_b64u_from_standard_b64(&vk_std).unwrap();
        assert!(!vk_b64u.contains('='));
        assert!(!vk_b64u.contains('+'));
        assert!(!vk_b64u.contains('/'));

        let loaded_from_b64u = verifying_key_from_b64u(&vk_b64u).unwrap();
        let loaded_from_std = verifying_key_from_b64u(&vk_std).unwrap();
        assert_eq!(loaded_from_b64u.to_bytes(), vk.to_bytes());
        assert_eq!(loaded_from_std.to_bytes(), vk.to_bytes());

        let fp = fingerprint_from_verifying_key(&vk);
        assert_eq!(fp.len(), 64);
        assert_eq!(fp, sha256_hex(vk.as_bytes()));
    }

    #[test]
    fn random_generators_produce_expected_decoded_lengths() {
        let n1 = random_nonce_b64u();
        let n2 = random_nonce_b64u();
        assert_ne!(n1, n2);
        assert_eq!(URL_SAFE_NO_PAD.decode(&n1).unwrap().len(), 16);

        let s1 = random_secret_b64u();
        let s2 = random_secret_b64u();
        assert_ne!(s1, s2);
        assert_eq!(URL_SAFE_NO_PAD.decode(&s1).unwrap().len(), 32);
    }

    #[test]
    fn constant_time_eq_works() {
        assert!(constant_time_eq(b"abcdef", b"abcdef"));
        assert!(!constant_time_eq(b"abcdef", b"abcdeg"));
        assert!(!constant_time_eq(b"abcdef", b"abcde"));
    }

    #[test]
    fn canonical_request_matches_protocol_example_and_rejects_tampering() {
        let canonical = canonical_request_bytes(
            "bb000000-0000-4000-8000-000000000002",
            "aa000000-0000-4000-8000-000000000001",
            "aa100000-0000-4000-8000-000000000001",
            "get",
            "/api/federation/v1/libraries/rap/changes?since=42&limit=500",
            1800000010,
            "AAECAwQFBgcICQoLDA0ODw",
            None,
            EMPTY_SHA256,
        );

        let expected = concat!(
            "butyrka-request-v1\n",
            "bb000000-0000-4000-8000-000000000002\n",
            "aa000000-0000-4000-8000-000000000001\n",
            "aa100000-0000-4000-8000-000000000001\n",
            "GET\n",
            "/api/federation/v1/libraries/rap/changes?since=42&limit=500\n",
            "1800000010\n",
            "AAECAwQFBgcICQoLDA0ODw\n",
            "-\n",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(String::from_utf8(canonical).unwrap(), expected);

        let (sk, vk) = gen_keypair();
        let (_, other_vk) = gen_keypair();

        let sig = sign_request(
            &sk,
            "sender-1",
            "recipient-1",
            "conn-1",
            "GET",
            "/api/federation/v1/tracks/t1/stream",
            1_800_000_010,
            "AAECAwQFBgcICQoLDA0ODw",
            Some("bytes=0-99"),
            EMPTY_SHA256,
        );

        assert!(verify_request_signature(
            &vk,
            "sender-1",
            "recipient-1",
            "conn-1",
            "GET",
            "/api/federation/v1/tracks/t1/stream",
            1_800_000_010,
            "AAECAwQFBgcICQoLDA0ODw",
            Some("bytes=0-99"),
            EMPTY_SHA256,
            &sig,
        ));

        // Tamper recipient
        assert!(!verify_request_signature(
            &vk,
            "sender-1",
            "recipient-2",
            "conn-1",
            "GET",
            "/api/federation/v1/tracks/t1/stream",
            1_800_000_010,
            "AAECAwQFBgcICQoLDA0ODw",
            Some("bytes=0-99"),
            EMPTY_SHA256,
            &sig,
        ));

        // Tamper range
        assert!(!verify_request_signature(
            &vk,
            "sender-1",
            "recipient-1",
            "conn-1",
            "GET",
            "/api/federation/v1/tracks/t1/stream",
            1_800_000_010,
            "AAECAwQFBgcICQoLDA0ODw",
            None,
            EMPTY_SHA256,
            &sig,
        ));

        // Tamper path/query
        assert!(!verify_request_signature(
            &vk,
            "sender-1",
            "recipient-1",
            "conn-1",
            "GET",
            "/api/federation/v1/tracks/t2/stream",
            1_800_000_010,
            "AAECAwQFBgcICQoLDA0ODw",
            Some("bytes=0-99"),
            EMPTY_SHA256,
            &sig,
        ));

        // Tamper body hash
        assert!(!verify_request_signature(
            &vk,
            "sender-1",
            "recipient-1",
            "conn-1",
            "GET",
            "/api/federation/v1/tracks/t1/stream",
            1_800_000_010,
            "AAECAwQFBgcICQoLDA0ODw",
            Some("bytes=0-99"),
            &sha256_hex(b"tampered"),
            &sig,
        ));

        // Wrong key
        assert!(!verify_request_signature(
            &other_vk,
            "sender-1",
            "recipient-1",
            "conn-1",
            "GET",
            "/api/federation/v1/tracks/t1/stream",
            1_800_000_010,
            "AAECAwQFBgcICQoLDA0ODw",
            Some("bytes=0-99"),
            EMPTY_SHA256,
            &sig,
        ));
    }

    #[test]
    fn canonical_response_sign_and_verify() {
        let body_hash = sha256_hex(b"{\"ok\":true}");
        let canonical = canonical_response_bytes(
            "aa000000-0000-4000-8000-000000000001",
            "bb000000-0000-4000-8000-000000000002",
            "aa100000-0000-4000-8000-000000000001",
            "AAECAwQFBgcICQoLDA0ODw",
            200,
            &body_hash,
        );
        let expected = format!(
            "butyrka-response-v1\naa000000-0000-4000-8000-000000000001\nbb000000-0000-4000-8000-000000000002\naa100000-0000-4000-8000-000000000001\nAAECAwQFBgcICQoLDA0ODw\n200\n{body_hash}"
        );
        assert_eq!(String::from_utf8(canonical).unwrap(), expected);

        let (sk, vk) = gen_keypair();
        let sig = sign_response(
            &sk,
            "resp-1",
            "req-1",
            "conn-1",
            "nonce-1",
            200,
            &body_hash,
        );

        assert!(verify_response_signature(
            &vk,
            "resp-1",
            "req-1",
            "conn-1",
            "nonce-1",
            200,
            &body_hash,
            &sig,
        ));

        // Tamper status
        assert!(!verify_response_signature(
            &vk,
            "resp-1",
            "req-1",
            "conn-1",
            "nonce-1",
            201,
            &body_hash,
            &sig,
        ));

        // Tamper request nonce
        assert!(!verify_response_signature(
            &vk,
            "resp-1",
            "req-1",
            "conn-1",
            "nonce-2",
            200,
            &body_hash,
            &sig,
        ));
    }

    #[test]
    fn invite_token_roundtrip_and_tamper_rejection() {
        let (sk, vk) = gen_keypair();
        let payload = InvitePayload {
            invite_id: "aa100000-0000-4000-8000-000000000001".into(),
            issuer: PeerIdentity {
                instance_id: "aa000000-0000-4000-8000-000000000001".into(),
                name: "Home archive".into(),
                base_url: "https://a.example".into(),
                public_key: URL_SAFE_NO_PAD.encode(vk.to_bytes()),
            },
            expires_at: 1_800_000_900,
            offers: vec![GrantOffer {
                grant_id: "aa200000-0000-4000-8000-000000000001".into(),
                library_id: "rap".into(),
                name: "Rap".into(),
                cache: "deny".into(),
            }],
        };

        let (token, secret_sha256) = create_invite_token(&sk, &payload).unwrap();
        assert!(token.starts_with("bty1."));

        let decoded = decode_and_verify_invite_token(&token).unwrap();
        assert_eq!(decoded.payload.invite_id, payload.invite_id);
        assert_eq!(decoded.payload.issuer.instance_id, payload.issuer.instance_id);
        assert_eq!(decoded.payload.offers.len(), 1);
        assert_eq!(decoded.fingerprint_sha256, fingerprint_from_verifying_key(&vk));
        assert_eq!(sha256_hex(decoded.secret_b64u.as_bytes()), secret_sha256);

        // Tamper with payload
        let mut parts: Vec<String> = token.split('.').map(String::from).collect();
        let mut tampered_payload = payload.clone();
        tampered_payload.offers[0].cache = "bounded".into();
        parts[1] = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&tampered_payload).unwrap());
        assert!(decode_and_verify_invite_token(&parts.join(".")).is_err());

        // Tamper with secret
        let mut parts: Vec<String> = token.split('.').map(String::from).collect();
        parts[2] = random_secret_b64u();
        assert!(decode_and_verify_invite_token(&parts.join(".")).is_err());

        // Tamper with prefix
        let bad_prefix = token.replacen("bty1.", "bty2.", 1);
        assert!(decode_and_verify_invite_token(&bad_prefix).is_err());

        // Missing segment
        assert!(decode_and_verify_invite_token("bty1.abc.def").is_err());
    }

    #[tokio::test]
    async fn check_and_record_nonce_clock_skew_and_replay() {
        let db = Database::connect_in_memory().await.unwrap();
        db.run_migrations().await.unwrap();
        let pool = db.pool();

        let now = 1_800_000_000;

        // Exact boundaries: -60 and +60 are accepted
        check_and_record_nonce(pool, "peer-a", "conn-1", "nonce-minus-60", now - 60, now)
            .await
            .unwrap();
        check_and_record_nonce(pool, "peer-a", "conn-1", "nonce-plus-60", now + 60, now)
            .await
            .unwrap();

        // Outside boundaries: -61 and +61 rejected with ClockSkew
        assert!(matches!(
            check_and_record_nonce(pool, "peer-a", "conn-1", "nonce-minus-61", now - 61, now).await,
            Err(NonceError::ClockSkew)
        ));
        assert!(matches!(
            check_and_record_nonce(pool, "peer-a", "conn-1", "nonce-plus-61", now + 61, now).await,
            Err(NonceError::ClockSkew)
        ));

        // Replay rejected
        assert!(matches!(
            check_and_record_nonce(pool, "peer-a", "conn-1", "nonce-plus-60", now + 60, now).await,
            Err(NonceError::Replay)
        ));

        // Different connection or sender with same nonce is allowed
        check_and_record_nonce(pool, "peer-a", "conn-2", "nonce-plus-60", now, now)
            .await
            .unwrap();
        check_and_record_nonce(pool, "peer-b", "conn-1", "nonce-plus-60", now, now)
            .await
            .unwrap();

        // Future timestamp (now + 60) must still be retained at now + 120 (expires_at = now + 120)
        assert!(matches!(
            check_and_record_nonce(pool, "peer-a", "conn-1", "nonce-plus-60", now + 60, now + 120)
                .await,
            Err(NonceError::Replay)
        ));
    }

    #[test]
    fn validate_peer_base_url_cases() {
        assert_eq!(
            validate_peer_base_url("https://A.Example/", false).unwrap(),
            "https://a.example"
        );
        assert_eq!(
            validate_peer_base_url("https://a.example:443", false).unwrap(),
            "https://a.example"
        );
        assert_eq!(
            validate_peer_base_url("https://a.example:8443/", false).unwrap(),
            "https://a.example:8443"
        );
        assert!(validate_peer_base_url("http://a.example:8080", false).is_err());
        assert_eq!(
            validate_peer_base_url("http://a.example:8080/", true).unwrap(),
            "http://a.example:8080"
        );
        assert_eq!(
            validate_peer_base_url("http://a.example:80", true).unwrap(),
            "http://a.example"
        );

        // Reject userinfo, path, query, fragment, unsupported schemes
        assert!(validate_peer_base_url("https://user:pass@a.example", false).is_err());
        assert!(validate_peer_base_url("https://user@a.example", false).is_err());
        assert!(validate_peer_base_url("https://@a.example", false).is_err());
        assert!(validate_peer_base_url("https://a.example/sub", false).is_err());
        assert!(validate_peer_base_url("https://a.example//", false).is_err());
        assert!(validate_peer_base_url("https://a.example/?x=1", false).is_err());
        assert!(validate_peer_base_url("https://a.example/?", false).is_err());
        assert!(validate_peer_base_url("https://a.example/#frag", false).is_err());
        assert!(validate_peer_base_url("https://a.example/#", false).is_err());
        assert!(validate_peer_base_url("ftp://a.example", true).is_err());
        assert!(validate_peer_base_url("", true).is_err());
    }
}
