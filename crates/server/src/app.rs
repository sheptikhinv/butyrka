use std::sync::Arc;

use axum::Router;
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;

use butyrka_core::CoreContext;
use butyrka_federation::{
    federation_admin_router, federation_wire_router, FederationContext, FederationRemoteHook,
};
use butyrka_subsonic::{subsonic_router, RemoteMediaHook, SubsonicState};

use crate::admin_api::admin_router;
use crate::assets::serve_spa;
use crate::config::ServerConfig;
use crate::managed_api::managed_router;

#[derive(Clone)]
pub struct AppState {
    pub core: CoreContext,
    pub federation: FederationContext,
    pub config: ServerConfig,
    pub server_version: String,
    pub remote_hook: Arc<dyn RemoteMediaHook>,
}

impl AppState {
    pub fn new(core: CoreContext, config: ServerConfig, server_version: impl Into<String>) -> Self {
        let federation = FederationContext::new(
            core.clone(),
            config.public_url.clone(),
            config.allow_insecure_federation_http,
            config.federation_cache_max_bytes,
        );
        let remote_hook: Arc<dyn RemoteMediaHook> = Arc::new(FederationRemoteHook {
            fed: federation.clone(),
        });
        Self {
            core,
            federation,
            config,
            server_version: server_version.into(),
            remote_hook,
        }
    }
}

pub fn build_router(state: AppState) -> Router {
    let subsonic_state = SubsonicState {
        core: state.core.clone(),
        server_version: state.server_version.clone(),
        remote_hook: state.remote_hook.clone(),
    };

    let fed_wire = federation_wire_router(state.federation.clone());
    let fed_admin = federation_admin_router(state.federation.clone());

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    Router::new()
        .merge(subsonic_router(subsonic_state))
        .merge(fed_wire)
        .merge(fed_admin)
        .merge(managed_router(state.clone()))
        .merge(admin_router(state))
        .fallback(serve_spa)
        .layer(cors)
        .layer(TraceLayer::new_for_http())
}
