use std::path::PathBuf;
use std::sync::Arc;

use butyrka_db::models::InstanceSettings;
use butyrka_db::Database;
use butyrka_media::TranscodeLimiter;
use tokio::sync::Semaphore;

use crate::auth::bootstrap_instance_settings;
use crate::error::CoreError;

#[derive(Clone)]
pub struct CoreContext {
    pub db: Database,
    pub data_dir: PathBuf,
    pub artwork_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub instance: InstanceSettings,
    pub transcode_limiter: TranscodeLimiter,
    pub scan_semaphore: Arc<Semaphore>,
}

impl CoreContext {
    pub async fn initialize(
        db: Database,
        data_dir: PathBuf,
        default_server_name: &str,
        max_concurrent_transcodes: usize,
        max_concurrent_scans: usize,
    ) -> Result<Self, CoreError> {
        let artwork_dir = data_dir.join("artwork");
        let cache_dir = data_dir.join("cache");
        tokio::fs::create_dir_all(&artwork_dir)
            .await
            .map_err(|e| CoreError::Internal(format!("failed to create artwork dir: {e}")))?;
        tokio::fs::create_dir_all(&cache_dir)
            .await
            .map_err(|e| CoreError::Internal(format!("failed to create cache dir: {e}")))?;

        let instance = bootstrap_instance_settings(&db, default_server_name).await?;

        Ok(Self {
            db,
            data_dir,
            artwork_dir,
            cache_dir,
            instance,
            transcode_limiter: TranscodeLimiter::new(max_concurrent_transcodes.max(1)),
            scan_semaphore: Arc::new(Semaphore::new(max_concurrent_scans.max(1))),
        })
    }
}
