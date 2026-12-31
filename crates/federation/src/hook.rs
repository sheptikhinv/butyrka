use axum::body::Body;
use axum::http::{header, Response, StatusCode};
use bytes::Bytes;
use futures::StreamExt;
use tracing::warn;

use butyrka_core::CoreError;
use butyrka_db::models::{AudioSourceRow, TrackView, UserRow};
use butyrka_media::{
    open_range_stream, parse_range_header, spawn_transcode_stream, TranscodeRequest,
};
use butyrka_subsonic::{BoxFuture, RemoteMediaHook};

use crate::state::FederationContext;
use crate::types::{GrantCheckItem, InboundGrantRow, PeerRow};

/// Connects Subsonic & Admin playback to federated peer origins with strict grant enforcement
/// and optional bounded disk caching. Never leaks origin URLs or credentials to clients.
pub struct FederationRemoteHook {
    pub fed: FederationContext,
}

impl RemoteMediaHook for FederationRemoteHook {
    fn stream_remote(
        &self,
        _user: UserRow,
        _track: TrackView,
        source: AudioSourceRow,
        peer_id: String,
        remote_track_id: String,
        range_header: Option<String>,
        transcode_format: Option<String>,
        max_bitrate: Option<u32>,
        time_offset: Option<u32>,
    ) -> BoxFuture<'_, Result<Response<Body>, CoreError>> {
        Box::pin(async move {
            let pool = self.fed.core.db.pool();

            let peer = self.fed.get_peer(&peer_id).await?;
            if peer.status != "active" {
                return Err(CoreError::Unavailable("peer connection is no longer active".into()));
            }

            let grant = sqlx::query_as::<_, InboundGrantRow>(
                "SELECT * FROM federation_inbound_grants
                 WHERE connection_id = ? AND local_library_id = ? AND status = 'active'
                 LIMIT 1",
            )
            .bind(&peer.connection_id)
            .bind(&source.library_id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| CoreError::Forbidden("shared library access has been revoked".into()))?;

            let max_cache_bytes = self
                .fed
                .cache
                .get_max_bytes(pool, self.fed.default_cache_max_bytes)
                .await
                .unwrap_or(0);
            let cache_enabled = max_cache_bytes > 0 && grant.cache_policy == "bounded";

            let needs_transcode =
                transcode_format.is_some() || max_bitrate.is_some() || time_offset.is_some();

            // 1. Check bounded disk cache (if enabled and direct playback requested)
            if cache_enabled && !needs_transcode && source.file_size > 0 {
                let total_size = source.file_size as u64;
                let parsed_range = match range_header.as_deref() {
                    Some(h) => parse_range_header(h, total_size).ok().flatten(),
                    None => None,
                };
                let (req_start, req_end_excl) = match parsed_range {
                    Some(r) => (r.start, r.end + 1),
                    None => (0, total_size),
                };

                if let Ok(Some((cached_path, cached_total, cached_mime))) = self
                    .fed
                    .cache
                    .lookup_range(
                        pool,
                        &peer.connection_id,
                        &grant.grant_id,
                        &remote_track_id,
                        &source.source_version,
                        req_start,
                        req_end_excl,
                    )
                    .await
                {
                    // Strict v0.2 default: ALWAYS verify active origin grant before serving cached bytes!
                    let check = self
                        .fed
                        .check_origin_grant(
                            &peer,
                            GrantCheckItem {
                                library_id: grant.remote_library_id.clone(),
                                grant_id: grant.grant_id.clone(),
                                track_id: remote_track_id.clone(),
                                source_version: source.source_version.clone(),
                            },
                        )
                        .await;

                    match check {
                        Ok((status, size_bytes))
                            if status == "allowed" && size_bytes == Some(cached_total as i64) =>
                        {
                            let (len, stream) = open_range_stream(&cached_path, parsed_range).await?;
                            let mut builder = Response::builder()
                                .header(header::CONTENT_TYPE, cached_mime)
                                .header(header::ACCEPT_RANGES, "bytes")
                                .header(header::CONTENT_LENGTH, len.to_string())
                                .header("X-Butyrka-Delivery", "cached");
                            if let Some(r) = parsed_range {
                                builder = builder
                                    .status(StatusCode::PARTIAL_CONTENT)
                                    .header(header::CONTENT_RANGE, r.content_range_header());
                            } else {
                                builder = builder.status(StatusCode::OK);
                            }
                            return Ok(builder.body(Body::from_stream(stream)).unwrap());
                        }
                        Ok((status, _)) if status == "denied" => {
                            let _ = self.fed.revoke_inbound_grant_locally(&grant.grant_id).await;
                            return Err(CoreError::Forbidden(
                                "origin revoked access to this shared library".into(),
                            ));
                        }
                        Ok((status, _)) if status == "stale" => {
                            let _ = self
                                .fed
                                .cache
                                .invalidate_track(pool, &peer.connection_id, &remote_track_id)
                                .await;
                            // Fall through to live origin fetch
                        }
                        Ok(_) | Err(_) => {
                            // Origin unreachable or unavailable -> strict conservative v0.2 default refuses cached playback!
                            return Err(CoreError::Unavailable(
                                "cannot verify origin grant for cached playback".into(),
                            ));
                        }
                    }
                }
            }

            // 2. Proxy directly from origin server
            let path = format!("/api/federation/v1/tracks/{remote_track_id}/stream");
            let upstream_range = if needs_transcode {
                None
            } else {
                range_header.as_deref()
            };
            let (resp, _) = self
                .fed
                .signed_request(&peer, "GET", &path, upstream_range, None)
                .await?;

            let status = resp.status();
            if status.as_u16() == 403 {
                let _ = self.fed.revoke_inbound_grant_locally(&grant.grant_id).await;
                return Err(CoreError::Forbidden("origin denied track access".into()));
            }
            if status.as_u16() == 416 {
                let cr = resp
                    .headers()
                    .get(header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("bytes */0")
                    .to_string();
                return Ok(Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, cr)
                    .body(Body::empty())
                    .unwrap());
            }
            if !status.is_success() {
                return Err(CoreError::Unavailable(format!(
                    "origin track unavailable ({status})"
                )));
            }

            let resp_mime = resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or(&source.mime_type)
                .to_string();
            let resp_len = resp
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok());
            let resp_content_range = resp
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let resp_version = resp
                .headers()
                .get("X-Butyrka-Source-Version")
                .and_then(|v| v.to_str().ok())
                .unwrap_or(&source.source_version)
                .to_string();

            // If transcoding at home, write to a temporary file and transcode (never persisted in cache)
            if needs_transcode {
                let bytes = resp
                    .bytes()
                    .await
                    .map_err(|e| CoreError::Unavailable(e.to_string()))?;
                let tmp_path = self
                    .fed
                    .core
                    .cache_dir
                    .join(format!("transcode-tmp-{}.bin", uuid::Uuid::new_v4()));
                tokio::fs::write(&tmp_path, &bytes)
                    .await
                    .map_err(|e| CoreError::Internal(e.to_string()))?;
                let (mime, stream) = spawn_transcode_stream(
                    &self.fed.core.transcode_limiter,
                    TranscodeRequest {
                        input_path: tmp_path.clone(),
                        format: transcode_format.unwrap_or_else(|| "mp3".into()),
                        max_bitrate_kbps: max_bitrate,
                        time_offset_secs: time_offset,
                    },
                )
                .await?;
                // Clean up temp file once stream completes via wrapper
                let cleanup_stream = stream.chain(futures::stream::once(async move {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    Ok::<Bytes, std::io::Error>(Bytes::new())
                }));
                return Ok(Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, mime)
                    .header(header::ACCEPT_RANGES, "none")
                    .header(header::CACHE_CONTROL, "no-store")
                    .body(Body::from_stream(cleanup_stream))
                    .unwrap());
            }

            // If bounded cache is enabled and response fits within cache cap, buffer and commit verified interval
            if cache_enabled {
                let (range_start, total_size) = parse_content_range_bounds(
                    resp_content_range.as_deref(),
                    resp_len.unwrap_or(source.file_size.max(0) as u64),
                );
                if total_size > 0 && total_size <= max_cache_bytes {
                    let data = resp
                        .bytes()
                        .await
                        .map_err(|e| CoreError::Unavailable(e.to_string()))?;
                    // Only commit to cache if received exact expected length (no truncated fill!)
                    if resp_len.map(|l| l as usize == data.len()).unwrap_or(true)
                        && let Err(e) = self
                            .fed
                            .cache
                            .write_range(
                                pool,
                                max_cache_bytes,
                                &peer.connection_id,
                                &grant.grant_id,
                                &grant.local_library_id,
                                &remote_track_id,
                                &resp_version,
                                total_size,
                                &resp_mime,
                                range_start,
                                &data,
                            )
                            .await
                    {
                        warn!(error = %e, "failed populating federation cache");
                    }
                    let mut builder = Response::builder()
                        .status(if status == reqwest::StatusCode::PARTIAL_CONTENT {
                            StatusCode::PARTIAL_CONTENT
                        } else {
                            StatusCode::OK
                        })
                        .header(header::CONTENT_TYPE, resp_mime)
                        .header(header::ACCEPT_RANGES, "bytes")
                        .header(header::CONTENT_LENGTH, data.len().to_string())
                        .header("X-Butyrka-Delivery", "proxied");
                    if let Some(cr) = resp_content_range {
                        builder = builder.header(header::CONTENT_RANGE, cr);
                    }
                    return Ok(builder.body(Body::from(data)).unwrap());
                }
            }

            // Stream bytes straight through with backpressure & cancellation (zero disk retention!)
            let byte_stream = resp.bytes_stream().map(|res| {
                res.map_err(|e| std::io::Error::other(format!("upstream stream error: {e}")))
            });
            let mut builder = Response::builder()
                .status(if status == reqwest::StatusCode::PARTIAL_CONTENT {
                    StatusCode::PARTIAL_CONTENT
                } else {
                    StatusCode::OK
                })
                .header(header::CONTENT_TYPE, resp_mime)
                .header(header::ACCEPT_RANGES, "bytes")
                .header("X-Butyrka-Delivery", "proxied");
            if let Some(len) = resp_len {
                builder = builder.header(header::CONTENT_LENGTH, len.to_string());
            }
            if let Some(cr) = resp_content_range {
                builder = builder.header(header::CONTENT_RANGE, cr);
            }
            Ok(builder.body(Body::from_stream(byte_stream)).unwrap())
        })
    }

    fn fetch_remote_artwork(
        &self,
        origin_instance_id: String,
        remote_artwork_id: String,
        max_size: Option<u32>,
    ) -> BoxFuture<'_, Result<(Vec<u8>, String), CoreError>> {
        Box::pin(async move {
            let pool = self.fed.core.db.pool();
            let peer = sqlx::query_as::<_, PeerRow>(
                "SELECT * FROM federation_peers WHERE peer_instance_id = ? AND status = 'active' LIMIT 1",
            )
            .bind(&origin_instance_id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| CoreError::NotFound("peer not connected".into()))?;

            let path = format!("/api/federation/v1/artwork/{remote_artwork_id}");
            let (resp, _) = self.fed.signed_request(&peer, "GET", &path, None, None).await?;
            if !resp.status().is_success() {
                return Err(CoreError::NotFound("remote artwork unavailable".into()));
            }
            let mime = resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("image/jpeg")
                .to_string();
            let bytes = resp
                .bytes()
                .await
                .map_err(|e| CoreError::Unavailable(e.to_string()))?
                .to_vec();

            if let Some(sz) = max_size.filter(|&s| s > 0) {
                let resized = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, String), CoreError> {
                    let stored = butyrka_media::store_artwork(
                        &std::env::temp_dir().join("butyrka-rart-tmp"),
                        &bytes,
                        Some(&mime),
                    )?;
                    let out = butyrka_media::load_artwork_resized(
                        &std::env::temp_dir().join("butyrka-rart-tmp"),
                        &stored.relative_path,
                        Some(sz),
                    )?;
                    Ok(out)
                })
                .await
                .map_err(|e| CoreError::Internal(e.to_string()))??;
                return Ok(resized);
            }

            Ok((bytes, mime))
        })
    }
}

fn parse_content_range_bounds(content_range: Option<&str>, fallback_len: u64) -> (u64, u64) {
    let Some(cr) = content_range else {
        return (0, fallback_len);
    };
    // "bytes start-end/total"
    let Some(rest) = cr.strip_prefix("bytes ") else {
        return (0, fallback_len);
    };
    let Some((span, total_str)) = rest.split_once('/') else {
        return (0, fallback_len);
    };
    let start = span
        .split_once('-')
        .and_then(|(s, _)| s.parse::<u64>().ok())
        .unwrap_or(0);
    let total = total_str.parse::<u64>().unwrap_or(fallback_len);
    (start, total)
}
