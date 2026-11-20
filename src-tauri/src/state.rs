use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use tokio::sync::{watch, Mutex};

use crate::db::DownloadDb;
use crate::error::DownloadError;

/// Cooperative lifecycle signal sent to an in-flight download coordinator and its segment workers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlSignal {
    Running,
    Pause,
    Cancel,
}

/// Shared application state managed by Tauri (`tauri::State<DownloadManagerState>`).
///
/// Holds a pooled `reqwest::Client`, the SQLite persistence handle, and
/// cooperative pause/cancel channels for active downloads.
pub struct DownloadManagerState {
    client: reqwest::Client,
    db: DownloadDb,
    active_downloads: Mutex<HashMap<String, watch::Sender<ControlSignal>>>,
}

impl DownloadManagerState {
    pub fn new(db_path: &Path) -> Result<Self, DownloadError> {
        let client = reqwest::Client::builder()
            .user_agent(concat!("SpliceDM/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(20))
            .pool_idle_timeout(Duration::from_secs(90))
            .pool_max_idle_per_host(16)
            .build()?;

        let db = DownloadDb::open(db_path)?;

        Ok(Self {
            client,
            db,
            active_downloads: Mutex::new(HashMap::new()),
        })
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    pub fn db(&self) -> &DownloadDb {
        &self.db
    }

    /// Registers an active download and returns its control receiver.
    /// Fails if the same download ID is already running.
    pub async fn register_download(
        &self,
        id: String,
    ) -> Result<watch::Receiver<ControlSignal>, DownloadError> {
        let mut active = self.active_downloads.lock().await;
        if active.contains_key(&id) {
            return Err(DownloadError::AlreadyActive(id));
        }
        let (tx, rx) = watch::channel(ControlSignal::Running);
        active.insert(id, tx);
        Ok(rx)
    }

    /// Removes a completed, paused, failed, or cancelled download from the active registry.
    pub async fn unregister_download(&self, id: &str) {
        let mut active = self.active_downloads.lock().await;
        active.remove(id);
    }

    /// Returns whether a download ID is currently running.
    pub async fn is_active(&self, id: &str) -> bool {
        let active = self.active_downloads.lock().await;
        active.contains_key(id)
    }

    /// Signals an active download to pause cooperatively (preserving `.part` and SQLite offsets).
    pub async fn pause_download(&self, id: &str) -> Result<(), DownloadError> {
        let active = self.active_downloads.lock().await;
        match active.get(id) {
            Some(tx) => {
                let _ = tx.send(ControlSignal::Pause);
                Ok(())
            }
            None => Err(DownloadError::NotFound(id.to_owned())),
        }
    }

    /// Signals an active download to cancel cooperatively (removing `.part`).
    pub async fn cancel_download(&self, id: &str) -> Result<(), DownloadError> {
        let active = self.active_downloads.lock().await;
        match active.get(id) {
            Some(tx) => {
                let _ = tx.send(ControlSignal::Cancel);
                Ok(())
            }
            None => Err(DownloadError::NotFound(id.to_owned())),
        }
    }
}
