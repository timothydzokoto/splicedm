use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{watch, Mutex, Notify};

use crate::db::DownloadDb;
use crate::error::DownloadError;
use crate::throttle::BandwidthLimiter;

pub const DEFAULT_MAX_CONCURRENT: usize = 3;
pub const MAX_CONCURRENT_LIMIT: usize = 8;

/// Cooperative lifecycle signal sent to an in-flight download coordinator and its segment workers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlSignal {
    Running,
    Pause,
    Cancel,
}

/// Dynamic concurrency gate that caps active downloads and queues excess ones cleanly.
/// Supports live resizing of `max_concurrent` without restarting active transfers.
pub struct ConcurrencyGate {
    max_concurrent: AtomicUsize,
    active_count: Mutex<usize>,
    notify: Notify,
}

pub struct ConcurrencyPermit {
    gate: Arc<ConcurrencyGate>,
}

impl Drop for ConcurrencyPermit {
    fn drop(&mut self) {
        let released = if let Ok(mut active) = self.gate.active_count.try_lock() {
            *active = active.saturating_sub(1);
            true
        } else {
            false
        };

        if released {
            self.gate.notify.notify_waiters();
        } else {
            let gate = Arc::clone(&self.gate);
            tokio::spawn(async move {
                let mut active = gate.active_count.lock().await;
                *active = active.saturating_sub(1);
                drop(active);
                gate.notify.notify_waiters();
            });
        }
    }
}

impl ConcurrencyGate {
    pub fn new(max_concurrent: usize) -> Arc<Self> {
        Arc::new(Self {
            max_concurrent: AtomicUsize::new(max_concurrent.clamp(1, MAX_CONCURRENT_LIMIT)),
            active_count: Mutex::new(0),
            notify: Notify::new(),
        })
    }

    pub fn max_concurrent(&self) -> usize {
        self.max_concurrent.load(Ordering::Relaxed)
    }

    pub fn set_max_concurrent(&self, max: usize) {
        let clamped = max.clamp(1, MAX_CONCURRENT_LIMIT);
        self.max_concurrent.store(clamped, Ordering::Relaxed);
        self.notify.notify_waiters();
    }

    /// Tries to acquire an active download slot immediately without waiting.
    pub async fn try_acquire(self: &Arc<Self>) -> Option<ConcurrencyPermit> {
        let max = self.max_concurrent.load(Ordering::Relaxed);
        let mut active = self.active_count.lock().await;
        if *active < max {
            *active += 1;
            Some(ConcurrencyPermit {
                gate: Arc::clone(self),
            })
        } else {
            None
        }
    }

    /// Waits for an active download slot, returning `Err(Cancelled | Paused)` immediately
    /// if the download is stopped while queued.
    pub async fn acquire_or_stop(
        self: &Arc<Self>,
        control_rx: &mut watch::Receiver<ControlSignal>,
    ) -> Result<ConcurrencyPermit, DownloadError> {
        loop {
            let sig = *control_rx.borrow();
            match sig {
                ControlSignal::Cancel => return Err(DownloadError::Cancelled),
                ControlSignal::Pause => return Err(DownloadError::Paused),
                ControlSignal::Running => {}
            }

            // Register notification BEFORE checking the counter to avoid missed wakeups.
            let notified = self.notify.notified();
            tokio::pin!(notified);

            if let Some(permit) = self.try_acquire().await {
                return Ok(permit);
            }

            let stopped = tokio::select! {
                biased;
                res = control_rx.wait_for(|&s| s != ControlSignal::Running) => {
                    res.ok().map(|guard| *guard)
                }
                () = &mut notified => None,
            };

            if let Some(stop_sig) = stopped {
                return match stop_sig {
                    ControlSignal::Pause => Err(DownloadError::Paused),
                    ControlSignal::Cancel | ControlSignal::Running => Err(DownloadError::Cancelled),
                };
            }
        }
    }
}

/// Shared application state managed by Tauri (`tauri::State<DownloadManagerState>`).
///
/// Holds a pooled `reqwest::Client`, SQLite handle, global token-bucket bandwidth
/// limiter, concurrency queue gate, and cooperative pause/cancel channels.
pub struct DownloadManagerState {
    client: reqwest::Client,
    db: DownloadDb,
    limiter: Arc<BandwidthLimiter>,
    concurrency: Arc<ConcurrencyGate>,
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
            limiter: Arc::new(BandwidthLimiter::new(0)),
            concurrency: ConcurrencyGate::new(DEFAULT_MAX_CONCURRENT),
            active_downloads: Mutex::new(HashMap::new()),
        })
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    pub fn db(&self) -> &DownloadDb {
        &self.db
    }

    pub fn limiter(&self) -> Arc<BandwidthLimiter> {
        Arc::clone(&self.limiter)
    }

    pub fn concurrency(&self) -> Arc<ConcurrencyGate> {
        Arc::clone(&self.concurrency)
    }

    /// Registers an active or queued download and returns its control receiver.
    /// Fails if the same download ID is already registered.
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

    /// Returns whether a download ID is currently running or queued.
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

    /// Signals an active or queued download to cancel cooperatively (removing `.part`).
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn concurrency_gate_queues_and_releases_cleanly() -> Result<(), Box<dyn std::error::Error>> {
        let gate = ConcurrencyGate::new(1);
        let (_tx1, mut rx1) = watch::channel(ControlSignal::Running);
        let permit1 = gate.acquire_or_stop(&mut rx1).await?;

        // Second waiter should queue until permit1 drops.
        let gate2 = Arc::clone(&gate);
        let waiter = tokio::spawn(async move {
            let (_tx2, mut rx2) = watch::channel(ControlSignal::Running);
            let p2 = gate2.acquire_or_stop(&mut rx2).await;
            p2.is_ok()
        });

        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!waiter.is_finished());

        drop(permit1);
        assert!(waiter.await?);
        Ok(())
    }

    #[tokio::test]
    async fn concurrency_gate_cancels_queued_waiter_immediately() {
        let gate = ConcurrencyGate::new(1);
        let _held = gate.try_acquire().await;
        assert!(_held.is_some());

        let (tx, mut rx) = watch::channel(ControlSignal::Running);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(25)).await;
            let _ = tx.send(ControlSignal::Cancel);
        });

        let res = gate.acquire_or_stop(&mut rx).await;
        assert!(matches!(res, Err(DownloadError::Cancelled)));
    }
}
