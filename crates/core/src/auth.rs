use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use chrono::{Duration, Utc};
use ed25519_dalek::SigningKey;
use md5::{Digest as Md5Digest, Md5};
use rand::RngCore;
use sha2::Sha256;
use uuid::Uuid;

use butyrka_db::models::{InstanceSettings, UserRole, UserRow};
use butyrka_db::Database;

use crate::error::CoreError;

pub async fn bootstrap_instance_settings(
    db: &Database,
    default_server_name: &str,
) -> Result<InstanceSettings, CoreError> {
    if let Some(existing) = sqlx::query_as::<_, InstanceSettings>(
        "SELECT id, instance_id, server_name, secret_key_hex, signing_private_key_b64, signing_public_key_b64, registration_open, created_at
         FROM instance_settings WHERE id = 1",
    )
    .fetch_optional(db.pool())
    .await?
    {
        return Ok(existing);
    }

    let instance_id = Uuid::new_v4().to_string();
    let mut secret_bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut secret_bytes);
    let secret_key_hex = hex::encode(secret_bytes);

    let signing_key = SigningKey::generate(&mut OsRng);
    let signing_private_key_b64 = BASE64.encode(signing_key.to_bytes());
    let signing_public_key_b64 = BASE64.encode(signing_key.verifying_key().to_bytes());
    let now = Utc::now().to_rfc3339();

    sqlx::query(
        "INSERT INTO instance_settings
         (id, instance_id, server_name, secret_key_hex, signing_private_key_b64, signing_public_key_b64, registration_open, created_at)
         VALUES (1, ?, ?, ?, ?, ?, 0, ?)",
    )
    .bind(&instance_id)
    .bind(default_server_name)
    .bind(&secret_key_hex)
    .bind(&signing_private_key_b64)
    .bind(&signing_public_key_b64)
    .bind(&now)
    .execute(db.pool())
    .await?;

    Ok(InstanceSettings {
        id: 1,
        instance_id,
        server_name: default_server_name.to_string(),
        secret_key_hex,
        signing_private_key_b64,
        signing_public_key_b64,
        registration_open: false,
        created_at: now,
    })
}

pub fn hash_password(password: &str) -> Result<String, CoreError> {
    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();
    argon2
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| CoreError::Internal(format!("password hash error: {e}")))
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub fn encrypt_subsonic_secret(secret_key_hex: &str, plaintext: &str) -> Result<String, CoreError> {
    let key_bytes = hex::decode(secret_key_hex)
        .map_err(|e| CoreError::Internal(format!("invalid instance key: {e}")))?;
    let cipher = ChaCha20Poly1305::new_from_slice(&key_bytes)
        .map_err(|e| CoreError::Internal(format!("cipher init error: {e}")))?;

    let mut nonce_bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(nonce, plaintext.as_bytes())
        .map_err(|e| CoreError::Internal(format!("encrypt error: {e}")))?;

    let mut combined = Vec::with_capacity(12 + ciphertext.len());
    combined.extend_from_slice(&nonce_bytes);
    combined.extend_from_slice(&ciphertext);
    Ok(hex::encode(combined))
}

pub fn decrypt_subsonic_secret(secret_key_hex: &str, encoded: &str) -> Result<String, CoreError> {
    let key_bytes = hex::decode(secret_key_hex)
        .map_err(|e| CoreError::Internal(format!("invalid instance key: {e}")))?;
    let cipher = ChaCha20Poly1305::new_from_slice(&key_bytes)
        .map_err(|e| CoreError::Internal(format!("cipher init error: {e}")))?;

    let combined = hex::decode(encoded)
        .map_err(|e| CoreError::Internal(format!("corrupt secret encoding: {e}")))?;
    if combined.len() < 13 {
        return Err(CoreError::Internal("corrupt encrypted secret".into()));
    }
    let nonce = Nonce::from_slice(&combined[..12]);
    let plaintext = cipher
        .decrypt(nonce, &combined[12..])
        .map_err(|e| CoreError::Internal(format!("decrypt error: {e}")))?;
    String::from_utf8(plaintext)
        .map_err(|e| CoreError::Internal(format!("invalid utf8 secret: {e}")))
}

pub fn hash_session_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

pub async fn user_count(db: &Database) -> Result<i64, CoreError> {
    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(db.pool())
        .await?;
    Ok(count.0)
}

pub async fn create_user(
    db: &Database,
    secret_key_hex: &str,
    username: &str,
    password: &str,
    display_name: Option<&str>,
    email: Option<&str>,
    role: UserRole,
) -> Result<UserRow, CoreError> {
    let username = username.trim();
    if username.is_empty() || username.len() > 64 {
        return Err(CoreError::InvalidInput("username must be 1..64 characters".into()));
    }
    if password.len() < 6 {
        return Err(CoreError::InvalidInput("password must be at least 6 characters".into()));
    }

    let id = Uuid::new_v4().to_string();
    let password_hash = hash_password(password)?;
    let subsonic_secret_enc = encrypt_subsonic_secret(secret_key_hex, password)?;
    let now = Utc::now().to_rfc3339();

    let res = sqlx::query(
        "INSERT INTO users (id, username, display_name, email, role, password_hash, subsonic_secret_enc, is_active, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    )
    .bind(&id)
    .bind(username)
    .bind(display_name)
    .bind(email)
    .bind(role.as_str())
    .bind(&password_hash)
    .bind(&subsonic_secret_enc)
    .bind(&now)
    .bind(&now)
    .execute(db.pool())
    .await;

    match res {
        Ok(_) => get_user_by_id(db, &id).await,
        Err(sqlx::Error::Database(db_err)) if db_err.is_unique_violation() => {
            Err(CoreError::Conflict(format!("username '{username}' already exists")))
        }
        Err(e) => Err(CoreError::Sqlx(e)),
    }
}

pub async fn create_first_admin(
    db: &Database,
    secret_key_hex: &str,
    username: &str,
    password: &str,
    display_name: Option<&str>,
    server_name: Option<&str>,
) -> Result<UserRow, CoreError> {
    if user_count(db).await? > 0 {
        return Err(CoreError::Conflict("initial admin has already been created".into()));
    }
    if let Some(name) = server_name.map(str::trim).filter(|s| !s.is_empty()) {
        sqlx::query("UPDATE instance_settings SET server_name = ? WHERE id = 1")
            .bind(name)
            .execute(db.pool())
            .await?;
    }
    create_user(db, secret_key_hex, username, password, display_name, None, UserRole::Admin).await
}

pub async fn get_user_by_id(db: &Database, id: &str) -> Result<UserRow, CoreError> {
    sqlx::query_as::<_, UserRow>("SELECT * FROM users WHERE id = ?")
        .bind(id)
        .fetch_optional(db.pool())
        .await?
        .ok_or_else(|| CoreError::NotFound(format!("user '{id}' not found")))
}

pub async fn get_user_by_username(db: &Database, username: &str) -> Result<Option<UserRow>, CoreError> {
    Ok(
        sqlx::query_as::<_, UserRow>("SELECT * FROM users WHERE username = ? COLLATE NOCASE")
            .bind(username)
            .fetch_optional(db.pool())
            .await?,
    )
}

pub async fn list_users(db: &Database) -> Result<Vec<UserRow>, CoreError> {
    Ok(
        sqlx::query_as::<_, UserRow>("SELECT * FROM users ORDER BY created_at ASC")
            .fetch_all(db.pool())
            .await?,
    )
}

#[allow(clippy::too_many_arguments)]
pub async fn update_user(
    db: &Database,
    secret_key_hex: &str,
    user_id: &str,
    display_name: Option<Option<&str>>,
    email: Option<Option<&str>>,
    role: Option<UserRole>,
    is_active: Option<bool>,
    new_password: Option<&str>,
) -> Result<UserRow, CoreError> {
    let existing = get_user_by_id(db, user_id).await?;
    let now = Utc::now().to_rfc3339();

    let next_display = display_name.unwrap_or(existing.display_name.as_deref());
    let next_email = email.unwrap_or(existing.email.as_deref());
    let next_role = role.map(|r| r.as_str()).unwrap_or(&existing.role);
    let next_active = is_active.unwrap_or(existing.is_active);

    let (next_hash, next_enc) = if let Some(pw) = new_password {
        if pw.len() < 6 {
            return Err(CoreError::InvalidInput("password must be at least 6 characters".into()));
        }
        (hash_password(pw)?, encrypt_subsonic_secret(secret_key_hex, pw)?)
    } else {
        (existing.password_hash, existing.subsonic_secret_enc)
    };

    sqlx::query(
        "UPDATE users
         SET display_name = ?, email = ?, role = ?, is_active = ?, password_hash = ?, subsonic_secret_enc = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(next_display)
    .bind(next_email)
    .bind(next_role)
    .bind(next_active)
    .bind(&next_hash)
    .bind(&next_enc)
    .bind(&now)
    .bind(user_id)
    .execute(db.pool())
    .await?;

    get_user_by_id(db, user_id).await
}

pub async fn delete_user(db: &Database, user_id: &str) -> Result<(), CoreError> {
    let existing = get_user_by_id(db, user_id).await?;
    if existing.is_admin() {
        let admin_count: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM users WHERE role = 'admin' AND is_active = 1")
                .fetch_one(db.pool())
                .await?;
        if admin_count.0 <= 1 {
            return Err(CoreError::Conflict("cannot delete the last active admin".into()));
        }
    }
    sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(user_id)
        .execute(db.pool())
        .await?;
    Ok(())
}

pub async fn authenticate_password(
    db: &Database,
    username: &str,
    password: &str,
) -> Result<UserRow, CoreError> {
    let user = get_user_by_username(db, username)
        .await?
        .ok_or_else(|| CoreError::Unauthorized("invalid credentials".into()))?;
    if !user.is_active {
        return Err(CoreError::Unauthorized("account is disabled".into()));
    }
    if !verify_password(password, &user.password_hash) {
        return Err(CoreError::Unauthorized("invalid credentials".into()));
    }
    Ok(user)
}

/// Authenticate a Subsonic client using either `p` (plain or `enc:hex`) or `t` + `s` (MD5(password + salt)).
pub async fn authenticate_subsonic(
    db: &Database,
    secret_key_hex: &str,
    username: &str,
    password: Option<&str>,
    token: Option<&str>,
    salt: Option<&str>,
) -> Result<UserRow, CoreError> {
    let user = get_user_by_username(db, username)
        .await?
        .ok_or_else(|| CoreError::Unauthorized("wrong username or password".into()))?;
    if !user.is_active {
        return Err(CoreError::Unauthorized("account is disabled".into()));
    }

    if let (Some(tok), Some(slt)) = (token, salt) {
        let stored_pw = decrypt_subsonic_secret(secret_key_hex, &user.subsonic_secret_enc)?;
        let mut hasher = Md5::new();
        hasher.update(stored_pw.as_bytes());
        hasher.update(slt.as_bytes());
        let expected = hex::encode(hasher.finalize());
        if tok.eq_ignore_ascii_case(&expected) {
            return Ok(user);
        }
        return Err(CoreError::Unauthorized("wrong username or password".into()));
    }

    if let Some(raw_p) = password {
        let decoded = if let Some(hex_part) = raw_p.strip_prefix("enc:") {
            let bytes = hex::decode(hex_part)
                .map_err(|_| CoreError::Unauthorized("malformed hex password".into()))?;
            String::from_utf8(bytes)
                .map_err(|_| CoreError::Unauthorized("invalid password encoding".into()))?
        } else {
            raw_p.to_string()
        };
        if verify_password(&decoded, &user.password_hash) {
            return Ok(user);
        }
        return Err(CoreError::Unauthorized("wrong username or password".into()));
    }

    Err(CoreError::Unauthorized("missing authentication credentials".into()))
}

pub async fn create_session(db: &Database, user_id: &str) -> Result<String, CoreError> {
    let mut raw = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw);
    let token = hex::encode(raw);
    let token_hash = hash_session_token(&token);
    let id = Uuid::new_v4().to_string();
    let now = Utc::now();
    let expires = now + Duration::days(30);

    sqlx::query(
        "INSERT INTO sessions (id, user_id, token_hash, expires_at, created_at)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(user_id)
    .bind(&token_hash)
    .bind(expires.to_rfc3339())
    .bind(now.to_rfc3339())
    .execute(db.pool())
    .await?;

    Ok(token)
}

pub async fn validate_session(db: &Database, token: &str) -> Result<UserRow, CoreError> {
    let token_hash = hash_session_token(token);
    let now = Utc::now().to_rfc3339();
    let user = sqlx::query_as::<_, UserRow>(
        "SELECT u.*
         FROM sessions s
         JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = ? AND s.expires_at > ? AND u.is_active = 1",
    )
    .bind(&token_hash)
    .bind(&now)
    .fetch_optional(db.pool())
    .await?
    .ok_or_else(|| CoreError::Unauthorized("invalid or expired session".into()))?;
    Ok(user)
}

pub async fn delete_session(db: &Database, token: &str) -> Result<(), CoreError> {
    let token_hash = hash_session_token(token);
    sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
        .bind(&token_hash)
        .execute(db.pool())
        .await?;
    Ok(())
}
