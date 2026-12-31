use clap::Parser;
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;

use butyrka_core::CoreContext;
use butyrka_db::Database;
use butyrka_server::app::{build_router, AppState};
use butyrka_server::config::{CliArgs, ServerConfig};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,butyrka=debug,tower_http=info")),
        )
        .init();

    let args = CliArgs::parse();
    let config = ServerConfig::load(&args)?;

    tokio::fs::create_dir_all(&config.data_dir).await?;
    let db_path = config.data_dir.join("butyrka.db");
    let db = Database::connect(&db_path).await?;
    db.run_migrations().await?;

    let core = CoreContext::initialize(
        db,
        config.data_dir.clone(),
        &config.server_name,
        config.max_transcodes,
        config.max_scans,
    )
    .await?;

    let version = env!("CARGO_PKG_VERSION").to_string();
    let addr = config.socket_addr()?;
    let state = AppState::new(core.clone(), config, version.clone());
    let router = build_router(state);

    info!(
        version = %version,
        instance_id = %core.instance.instance_id,
        bind = %addr,
        "starting Butyrka server"
    );

    let listener = TcpListener::bind(addr).await?;
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    info!("Butyrka server stopped cleanly");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
