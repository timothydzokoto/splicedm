use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock as StdRwLock};
use std::time::Duration;

use tokio::sync::{watch, Mutex, Notify};
use url::Url;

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
/// Supports live resizing of `max_concurrent` and instant "Force Start" bypass for urgent items.
pub struct ConcurrencyGate {
    max_concurrent: AtomicUsize,
    active_count: Mutex<usize>,
    forced_ids: Mutex<HashSet<String>>,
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
            forced_ids: Mutex::new(HashSet::new()),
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

    /// Marks a queued download ID to bypass the concurrency limit immediately.
    pub async fn force_start(&self, download_id: &str) {
        let mut forced = self.forced_ids.lock().await;
        forced.insert(download_id.to_owned());
        drop(forced);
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

    async fn try_acquire_forced(self: &Arc<Self>, download_id: &str) -> Option<ConcurrencyPermit> {
        let mut forced = self.forced_ids.lock().await;
        if forced.remove(download_id) {
            drop(forced);
            let mut active = self.active_count.lock().await;
            *active += 1;
            Some(ConcurrencyPermit {
                gate: Arc::clone(self),
            })
        } else {
            None
        }
    }

    /// Waits for an active download slot, returning `Err(Cancelled | Paused)` immediately
    /// if the download is stopped while queued, or acquiring immediately if `force_start` is called.
    pub async fn acquire_or_stop(
        self: &Arc<Self>,
        download_id: &str,
        control_rx: &mut watch::Receiver<ControlSignal>,
    ) -> Result<ConcurrencyPermit, DownloadError> {
        loop {
            let sig = *control_rx.borrow();
            match sig {
                ControlSignal::Cancel => {
                    let mut forced = self.forced_ids.lock().await;
                    forced.remove(download_id);
                    return Err(DownloadError::Cancelled);
                }
                ControlSignal::Pause => {
                    let mut forced = self.forced_ids.lock().await;
                    forced.remove(download_id);
                    return Err(DownloadError::Paused);
                }
                ControlSignal::Running => {}
            }

            // Register notification BEFORE checking counters to avoid missed wakeups.
            let notified = self.notify.notified();
            tokio::pin!(notified);

            if let Some(permit) = self.try_acquire_forced(download_id).await {
                return Ok(permit);
            }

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
                let mut forced = self.forced_ids.lock().await;
                forced.remove(download_id);
                return match stop_sig {
                    ControlSignal::Pause => Err(DownloadError::Paused),
                    ControlSignal::Cancel | ControlSignal::Running => Err(DownloadError::Cancelled),
                };
            }
        }
    }
}

pub fn validate_proxy_url(raw: &str) -> Result<String, DownloadError> {
    let trimmed = raw.trim();
    let parsed = Url::parse(trimmed).map_err(|err| DownloadError::InvalidUrl {
        url: trimmed.to_owned(),
        reason: err.to_string(),
    })?;
    match parsed.scheme() {
        "http" | "https" | "socks5" | "socks5h" => Ok(trimmed.to_owned()),
        scheme => Err(DownloadError::UnsupportedScheme {
            scheme: scheme.to_owned(),
        }),
    }
}

fn build_http_client(proxy_url: Option<&str>) -> Result<reqwest::Client, DownloadError> {
    let mut builder = reqwest::Client::builder()
        .user_agent(concat!("SpliceDM/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(16);

    if let Some(proxy_str) = proxy_url {
        let proxy = reqwest::Proxy::all(proxy_str)?;
        builder = builder.proxy(proxy);
    }

    Ok(builder.build()?)
}

/// Shared application state managed by Tauri (`tauri::State<DownloadManagerState>`).
///
/// Holds a pooled `reqwest::Client` (reconfigurable live for HTTP/HTTPS/SOCKS5 proxies),
/// SQLite handle, global token-bucket bandwidth limiter, concurrency queue gate,
/// and cooperative pause/cancel channels.
pub struct DownloadManagerState {
    client: StdRwLock<reqwest::Client>,
    proxy_url: StdRwLock<Option<String>>,
    db: DownloadDb,
    limiter: Arc<BandwidthLimiter>,
    concurrency: Arc<ConcurrencyGate>,
    active_downloads: Mutex<HashMap<String, watch::Sender<ControlSignal>>>,
}

impl DownloadManagerState {
    pub fn new(db_path: &Path) -> Result<Self, DownloadError> {
        let client = build_http_client(None)?;
        let db = DownloadDb::open(db_path)?;

        Ok(Self {
            client: StdRwLock::new(client),
            proxy_url: StdRwLock::new(None),
            db,
            limiter: Arc::new(BandwidthLimiter::new(0)),
            concurrency: ConcurrencyGate::new(DEFAULT_MAX_CONCURRENT),
            active_downloads: Mutex::new(HashMap::new()),
        })
    }

    pub fn client(&self) -> reqwest::Client {
        match self.client.read() {
            Ok(guard) => guard.clone(),
            Err(_) => build_http_client(None).unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    pub fn proxy_url(&self) -> Option<String> {
        self.proxy_url.read().ok().and_then(|g| g.clone())
    }

    /// Updates the global proxy URL (`http://`, `https://`, `socks5://`, `socks5h://`)
    /// and atomically swaps the pooled `reqwest::Client` for all subsequent transfers.
    pub fn set_proxy_url(
        &self,
        raw_proxy: Option<String>,
    ) -> Result<Option<String>, DownloadError> {
        let cleaned = raw_proxy
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());

        let validated = match cleaned {
            Some(url) => Some(validate_proxy_url(&url)?),
            None => None,
        };

        let next_client = build_http_client(validated.as_deref())?;

        if let Ok(mut guard) = self.client.write() {
            *guard = next_client;
        }
        if let Ok(mut guard) = self.proxy_url.write() {
            *guard = validated.clone();
        }

        Ok(validated)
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

    /// Forces a queued download to start immediately, bypassing `max_concurrent`.
    pub async fn force_start_download(&self, id: &str) -> Result<(), DownloadError> {
        if !self.is_active(id).await {
            return Err(DownloadError::NotFound(id.to_owned()));
        }
        self.concurrency.force_start(id).await;
        Ok(())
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
        let permit1 = gate.acquire_or_stop("dl-1", &mut rx1).await?;

        // Second waiter should queue until permit1 drops.
        let gate2 = Arc::clone(&gate);
        let waiter = tokio::spawn(async move {
            let (_tx2, mut rx2) = watch::channel(ControlSignal::Running);
            let p2 = gate2.acquire_or_stop("dl-2", &mut rx2).await;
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

        let res = gate.acquire_or_stop("dl-cancel", &mut rx).await;
        assert!(matches!(res, Err(DownloadError::Cancelled)));
    }

    #[tokio::test]
    async fn concurrency_gate_force_starts_queued_waiter_immediately(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let gate = ConcurrencyGate::new(1);
        let _held = gate.try_acquire().await;
        assert!(_held.is_some());

        let gate2 = Arc::clone(&gate);
        let waiter = tokio::spawn(async move {
            let (_tx, mut rx) = watch::channel(ControlSignal::Running);
            gate2.acquire_or_stop("urgent-dl", &mut rx).await.is_ok()
        });

        tokio::time::sleep(Duration::from_millis(25)).await;
        assert!(!waiter.is_finished());

        gate.force_start("urgent-dl").await;
        assert!(waiter.await?);
        Ok(())
    }

    #[test]
    fn validates_and_builds_http_and_socks5_proxy_clients() -> Result<(), Box<dyn std::error::Error>>
    {
        assert_eq!(
            validate_proxy_url("http://127.0.0.1:8080")?,
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            validate_proxy_url("socks5://user:pass@127.0.0.1:1080")?,
            "socks5://user:pass@127.0.0.1:1080"
        );
        assert!(validate_proxy_url("ftp://127.0.0.1:21").is_err());

        let _http_client = build_http_client(Some("http://127.0.0.1:8080"))?;
        let _socks_client = build_http_client(Some("socks5://127.0.0.1:1080"))?;
        Ok(())
    }
}
