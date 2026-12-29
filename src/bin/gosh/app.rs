use anyhow::Result;
use gosh_dl::DownloadEvent;
use gosh_dl::{DownloadEngine, FileStorage};
use std::sync::Arc;
use tokio::sync::broadcast;

use crate::config::{CliConfig, StorageBackend};

/// Application state coordinator
pub struct App {
    /// The download engine instance
    engine: Arc<DownloadEngine>,

    /// Application configuration
    pub config: CliConfig,

    /// No other `gosh` process has this storage open. Only then is a saved,
    /// unfinished download certain not to be running somewhere else.
    pub exclusive: bool,

    _lock: StorageLock,
}

/// Marks the storage as in use until it is dropped.
pub struct StorageLock {
    /// Another process had it first.
    pub shared: bool,
    /// Held, not read: closing the file releases the lock.
    _file: Option<std::fs::File>,
}

impl StorageLock {
    pub fn acquire(config: &CliConfig) -> Self {
        let file = match config.general.storage_backend {
            StorageBackend::None => return Self::private(None),
            StorageBackend::Sqlite | StorageBackend::File => lock_storage(config),
        };
        match file {
            Ok(Some(file)) => Self::private(Some(file)),
            Ok(None) => Self {
                shared: true,
                _file: None,
            },
            // A file system without locks is no proof of another process.
            Err(e) => {
                tracing::debug!("Cannot lock the storage: {e}");
                Self::private(None)
            }
        }
    }

    fn private(file: Option<std::fs::File>) -> Self {
        Self {
            shared: false,
            _file: file,
        }
    }
}

/// Mark the storage as in use for as long as the returned file is open.
/// `Ok(None)` means another process got there first.
///
/// The lock is advisory and changes nothing for the other process.
fn lock_storage(config: &CliConfig) -> std::io::Result<Option<std::fs::File>> {
    let mut path = config.general.database_path.clone().into_os_string();
    path.push(".lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Build the download engine honoring the configured storage backend
pub async fn create_engine(config: &CliConfig) -> Result<Arc<DownloadEngine>> {
    config.validate()?;
    tokio::fs::create_dir_all(&config.general.download_dir).await?;
    if config.general.storage_backend != StorageBackend::None {
        if let Some(parent) = config
            .general
            .database_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
    }

    let engine_config = config.to_engine_config();
    let engine = match config.general.storage_backend {
        // to_engine_config sets database_path only for sqlite
        StorageBackend::Sqlite | StorageBackend::None => DownloadEngine::new(engine_config).await?,
        StorageBackend::File => {
            let state_dir = config
                .general
                .database_path
                .parent()
                .map(|p| p.join("state"))
                .unwrap_or_else(|| std::path::PathBuf::from("state"));
            let storage = FileStorage::new(state_dir).await?;
            DownloadEngine::with_storage(engine_config, Arc::new(storage)).await?
        }
    };
    // Engine-wide, not persisted by the engine: applied on every start.
    engine.set_file_conflict_policy(config.general.file_conflict.to_engine());
    Ok(engine)
}

impl App {
    /// Create a new application instance with the given configuration
    pub async fn new(config: CliConfig) -> Result<Self> {
        let engine = create_engine(&config).await?;
        let lock = StorageLock::acquire(&config);
        Ok(Self {
            engine,
            config,
            exclusive: !lock.shared,
            _lock: lock,
        })
    }

    /// Before restarting saved downloads: another process may be running
    /// them already, and two writers damage the file.
    pub fn warn_if_shared(&self) {
        if !self.exclusive {
            crate::format::print_warning(
                "another gosh process is using this storage; do not resume what it is downloading",
            );
        }
    }

    /// Get a reference to the download engine
    pub fn engine(&self) -> &Arc<DownloadEngine> {
        &self.engine
    }

    /// Subscribe to engine events
    pub fn subscribe(&self) -> broadcast::Receiver<DownloadEvent> {
        self.engine.subscribe()
    }

    /// Shutdown the engine gracefully
    pub async fn shutdown(&self) -> Result<()> {
        self.engine.shutdown().await?;
        Ok(())
    }
}
