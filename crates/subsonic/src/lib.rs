pub mod handlers;
pub mod params;
pub mod response;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, Response};
use axum::routing::any;
use axum::Router;

use butyrka_core::CoreContext;
use butyrka_db::models::{AudioSourceRow, TrackView, UserRow};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Extension hook allowing v0.2 federation to proxy remote track playback & artwork
/// without leaking origin URLs or credentials to Subsonic clients.
pub trait RemoteMediaHook: Send + Sync {
    #[allow(clippy::too_many_arguments)]
    fn stream_remote(
        &self,
        user: UserRow,
        track: TrackView,
        source: AudioSourceRow,
        peer_id: String,
        remote_track_id: String,
        range_header: Option<String>,
        transcode_format: Option<String>,
        max_bitrate: Option<u32>,
        time_offset: Option<u32>,
    ) -> BoxFuture<'_, Result<Response<Body>, butyrka_core::CoreError>>;

    fn fetch_remote_artwork(
        &self,
        origin_instance_id: String,
        remote_artwork_id: String,
        max_size: Option<u32>,
    ) -> BoxFuture<'_, Result<(Vec<u8>, String), butyrka_core::CoreError>>;
}

pub struct NoopRemoteMediaHook;

impl RemoteMediaHook for NoopRemoteMediaHook {
    fn stream_remote(
        &self,
        _user: UserRow,
        _track: TrackView,
        _source: AudioSourceRow,
        _peer_id: String,
        _remote_track_id: String,
        _range_header: Option<String>,
        _transcode_format: Option<String>,
        _max_bitrate: Option<u32>,
        _time_offset: Option<u32>,
    ) -> BoxFuture<'_, Result<Response<Body>, butyrka_core::CoreError>> {
        Box::pin(async {
            Err(butyrka_core::CoreError::Unavailable(
                "federation streaming not enabled".into(),
            ))
        })
    }

    fn fetch_remote_artwork(
        &self,
        _origin_instance_id: String,
        _remote_artwork_id: String,
        _max_size: Option<u32>,
    ) -> BoxFuture<'_, Result<(Vec<u8>, String), butyrka_core::CoreError>> {
        Box::pin(async {
            Err(butyrka_core::CoreError::Unavailable(
                "federation artwork not enabled".into(),
            ))
        })
    }
}

#[derive(Clone)]
pub struct SubsonicState {
    pub core: CoreContext,
    pub server_version: String,
    pub remote_hook: Arc<dyn RemoteMediaHook>,
}

pub fn subsonic_router(state: SubsonicState) -> Router {
    Router::new()
        .route("/rest/{endpoint}", any(handlers::dispatch_endpoint))
        .with_state(state)
}

pub fn extract_range_header(headers: &HeaderMap) -> Option<String> {
    headers
        .get(http::header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}
