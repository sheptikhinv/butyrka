use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Parser;
use serde::{Deserialize, Serialize};

#[derive(Debug, Parser)]
#[command(name = "butyrka", version, about = "Self-hosted music server with trusted federation")]
pub struct CliArgs {
    /// Path to optional TOML configuration file
    #[arg(long, env = "BUTYRKA_CONFIG")]
    pub config: Option<PathBuf>,

    /// Bind address (host:port)
    #[arg(long, env = "BUTYRKA_BIND")]
    pub bind: Option<String>,

    /// Persistent data directory (SQLite DB, artwork, keys, cache)
    #[arg(long, env = "BUTYRKA_DATA_DIR")]
    pub data_dir: Option<PathBuf>,

    /// Display name for this Butyrka instance
    #[arg(long, env = "BUTYRKA_SERVER_NAME")]
    pub server_name: Option<String>,

    /// Public base URL of this instance (used for federation invitations)
    #[arg(long, env = "BUTYRKA_PUBLIC_URL")]
    pub public_url: Option<String>,

    /// Maximum concurrent FFmpeg transcode jobs
    #[arg(long, env = "BUTYRKA_MAX_TRANSCODES")]
    pub max_transcodes: Option<usize>,

    /// Maximum concurrent library scans
    #[arg(long, env = "BUTYRKA_MAX_SCANS")]
    pub max_scans: Option<usize>,

    /// Maximum federation audio cache size in bytes (0 disables caching)
    #[arg(long, env = "BUTYRKA_FEDERATION_CACHE_BYTES")]
    pub federation_cache_bytes: Option<u64>,

    /// Allow plain HTTP federation inside a protected LAN/overlay network
    #[arg(long, env = "BUTYRKA_ALLOW_INSECURE_FEDERATION_HTTP")]
    pub allow_insecure_federation_http: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_bind")]
    pub bind: String,
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    #[serde(default = "default_server_name")]
    pub server_name: String,
    #[serde(default)]
    pub public_url: Option<String>,
    #[serde(default = "default_max_transcodes")]
    pub max_transcodes: usize,
    #[serde(default = "default_max_scans")]
    pub max_scans: usize,
    #[serde(default)]
    pub federation_cache_max_bytes: u64,
    #[serde(default)]
    pub allow_insecure_federation_http: bool,
}

fn default_bind() -> String {
    "0.0.0.0:4533".to_string()
}

fn default_data_dir() -> PathBuf {
    PathBuf::from("./data")
}

fn default_server_name() -> String {
    "Butyrka".to_string()
}

fn default_max_transcodes() -> usize {
    4
}

fn default_max_scans() -> usize {
    2
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: default_bind(),
            data_dir: default_data_dir(),
            server_name: default_server_name(),
            public_url: None,
            max_transcodes: default_max_transcodes(),
            max_scans: default_max_scans(),
            federation_cache_max_bytes: 0,
            allow_insecure_federation_http: false,
        }
    }
}

impl ServerConfig {
    pub fn load(args: &CliArgs) -> anyhow::Result<Self> {
        let mut cfg = if let Some(ref path) = args.config {
            let text = std::fs::read_to_string(path)?;
            toml::from_str::<ServerConfig>(&text)?
        } else {
            let default_path = PathBuf::from("butyrka.toml");
            if default_path.is_file() {
                let text = std::fs::read_to_string(default_path)?;
                toml::from_str::<ServerConfig>(&text)?
            } else {
                ServerConfig::default()
            }
        };

        if let Some(ref bind) = args.bind {
            cfg.bind = bind.clone();
        }
        if let Some(ref data_dir) = args.data_dir {
            cfg.data_dir = data_dir.clone();
        }
        if let Some(ref server_name) = args.server_name {
            cfg.server_name = server_name.clone();
        }
        if let Some(ref public_url) = args.public_url {
            cfg.public_url = Some(public_url.clone());
        }
        if let Some(mt) = args.max_transcodes {
            cfg.max_transcodes = mt;
        }
        if let Some(ms) = args.max_scans {
            cfg.max_scans = ms;
        }
        if let Some(fcb) = args.federation_cache_bytes {
            cfg.federation_cache_max_bytes = fcb;
        }
        if args.allow_insecure_federation_http {
            cfg.allow_insecure_federation_http = true;
        }
        Ok(cfg)
    }

    pub fn socket_addr(&self) -> anyhow::Result<SocketAddr> {
        Ok(self.bind.parse()?)
    }
}
