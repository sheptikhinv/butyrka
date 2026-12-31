use std::sync::Arc;

use axum::Router;
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;

use butyrka_core::CoreContext;
use butyrka_subsonic::{subsonic_router, NoopRemoteMediaHook, RemoteMediaHook, SubsonicState};

use crate::admin_api::admin_router;
use crate::assets::serve_spa;
use crate::config::ServerConfig;

#[derive(Clone)]
pub struct AppState {
    pub core: CoreContext,
    pub config: ServerConfig,
    pub server_version: String,
    pub remote_hook: Arc<dyn RemoteMediaHook>,
}

impl AppState {
    pub fn new(core: CoreContext, config: ServerConfig, server_version: impl Into<String>) -> Self {
        Self {
            core,
            config,
            server_version: server_version.into(),
            remote_hook: Arc::new(NoopRemoteMediaHook),
        }
    }
}

pub fn build_router(state: AppState) -> Router {
    let subsonic_state = SubsonicState {
        core: state.core.clone(),
        server_version: state.server_version.clone(),
        remote_hook: state.remote_hook.clone(),
    };

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    Router::new()
        .merge(subsonic_router(subsonic_state))
        .merge(admin_router(state))
        .fallback(serve_spa)
        .layer(cors)
        .layer(TraceLayer::new_for_http())
}
