use std::collections::HashMap;
use std::ffi::OsStr;
use std::future::Future;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::header::{
    ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, ETAG, LAST_MODIFIED,
    RANGE, REFERER, USER_AGENT,
};
use reqwest::StatusCode;
use serde::Serialize;
use tokio::fs::{self, File, OpenOptions};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::sync::{mpsc, watch};
use url::Url;

use crate::categories::{classify_file, resolve_target_dir, FileCategory};
use crate::db::{now_epoch_ms, DownloadDb, DownloadKind, DownloadRecord, PersistedStatus, SegmentRecord};
use crate::error::DownloadError;
use crate::protocol::{RefreshedCredentials, RequestHeaders};
use crate::state::ControlSignal;
use crate::throttle::BandwidthLimiter;

const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const CHECKPOINT_INTERVAL: Duration = Duration::from_millis(300);
const SPEED_EMA_ALPHA: f64 = 0.35;
const FALLBACK_FILENAME: &str = "download.bin";
const MAX_CDN_RECOVERY_ATTEMPTS: u32 = 2;
const MAX_SEGMENT_RETRIES: u32 = 4;
const SEGMENT_RETRY_BASE_MS: u64 = 400;
const SEGMENT_RETRY_MAX_MS: u64 = 4_000;
const MIN_WORK_STEAL_BYTES: u64 = 256 * 1024;
const MAX_TOTAL_SEGMENTS: usize = 32;

/// Hook invoked by the Rust download engine when a multi-segment download fails with
/// an expired-token / `403 Forbidden` / `401` / `410` error, requesting fresh browser
/// cookies, headers, or a signed URL via Native Messaging.
pub trait CredentialRefresher: Send + Sync {
    fn refresh_credentials<'a>(
        &'a self,
        download_id: &'a str,
        url: &'a str,
        tab_url: Option<&'a str>,
        reason: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<RefreshedCredentials, DownloadError>> + Send + 'a>>;
}

pub const DEFAULT_SEGMENT_COUNT: u32 = 8;
pub const MAX_SEGMENT_COUNT: u32 = 16;
pub const MIN_BYTES_PER_SEGMENT: u64 = 64 * 1024; // 64 KiB minimum per segment

/// Real-time lifecycle and progress events emitted during a download.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "event", content = "data")]
pub enum DownloadEvent {
    #[serde(rename_all = "camelCase")]
    Queued {
        download_id: String,
        url: String,
    },
    #[serde(rename_all = "camelCase")]
    Started {
        download_id: String,
        url: String,
        file_name: String,
        output_path: String,
        category: FileCategory,
        total_bytes: Option<u64>,
        bytes_downloaded: u64,
        supports_ranges: bool,
        segment_count: u32,
        segments: Vec<SegmentRecord>,
    },
    #[serde(rename_all = "camelCase")]
    Progress {
        download_id: String,
        bytes_downloaded: u64,
        total_bytes: Option<u64>,
        speed_bytes_per_sec: f64,
        segments: Vec<SegmentRecord>,
    },
    #[serde(rename_all = "camelCase")]
    Paused {
        download_id: String,
        bytes_downloaded: u64,
        total_bytes: Option<u64>,
        segments: Vec<SegmentRecord>,
    },
    #[serde(rename_all = "camelCase")]
    Recovering {
        download_id: String,
        attempt: u32,
        max_attempts: u32,
        reason: String,
    },
    #[serde(rename_all = "camelCase")]
    Finished {
        download_id: String,
        output_path: String,
        bytes_downloaded: u64,
        elapsed_ms: u64,
    },
    #[serde(rename_all = "camelCase")]
    Cancelled { download_id: String },
    #[serde(rename_all = "camelCase")]
    Failed {
        download_id: String,
        message: String,
    },
}

/// Parameters for starting a new download.
#[derive(Debug, Clone)]
pub struct DownloadRequest {
    pub download_id: String,
    pub url: String,
    pub output_dir: PathBuf,
    pub max_segments: u32,
    pub headers: RequestHeaders,
    pub suggested_filename: Option<String>,
    pub tab_url: Option<String>,
    pub organize_by_category: bool,
}

/// Summary returned when a download finishes successfully.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadResult {
    pub download_id: String,
    pub file_name: String,
    pub output_path: String,
    pub category: FileCategory,
    pub bytes_downloaded: u64,
    pub elapsed_ms: u64,
    pub segment_count: u32,
    pub supports_ranges: bool,
}

#[derive(Debug, Clone)]
struct ProbeMetadata {
    final_url: Url,
    total_bytes: Option<u64>,
    supports_ranges: bool,
    etag: Option<String>,
    last_modified: Option<String>,
    content_disposition_filename: Option<String>,
    content_type: Option<String>,
}

/// Atomically coordinates a worker's live write cursor and mutable inclusive `end_byte`,
/// enabling race-free dynamic segment splitting (IDM-style work stealing).
struct SegmentBounds {
    cursor: u64,
    end_byte: u64,
}

enum WorkerMessage {
    ChunkWritten {
        segment_index: u32,
        delta_bytes: u64,
        downloaded_bytes: u64,
    },
    Completed {
        segment_index: u32,
        final_end_byte: u64,
    },
    Failed {
        error: DownloadError,
    },
    Exited {
        segment_index: u32,
    },
}

/// Starts a new download: probes via `HEAD` for `Accept-Ranges` and `Content-Length`,
/// persists metadata to SQLite, and executes either multi-segment parallel `Range`
/// downloads (with work stealing) or a single-stream fallback.
pub async fn download_file(
    client: &reqwest::Client,
    db: &DownloadDb,
    request: DownloadRequest,
    progress_tx: mpsc::Sender<DownloadEvent>,
    mut control_rx: watch::Receiver<ControlSignal>,
    refresher: Option<Arc<dyn CredentialRefresher>>,
    limiter: Arc<BandwidthLimiter>,
) -> Result<DownloadResult, DownloadError> {
    let parsed_url = validate_url(&request.url)?;

    if let Some(sig) = current_stop_signal(&control_rx) {
        return handle_prestart_stop(sig, &request.download_id, &progress_tx).await;
    }

    let probe = match probe_remote_file(client, &parsed_url, &request.headers, &mut control_rx).await {
        Ok(meta) => meta,
        Err(DownloadError::Cancelled) => {
            let _ = progress_tx
                .send(DownloadEvent::Cancelled {
                    download_id: request.download_id.clone(),
                })
                .await;
            return Err(DownloadError::Cancelled);
        }
        Err(DownloadError::Paused) => {
            return Err(DownloadError::Paused);
        }
        Err(err) => {
            let _ = progress_tx
                .send(DownloadEvent::Failed {
                    download_id: request.download_id.clone(),
                    message: err.to_string(),
                })
                .await;
            return Err(err);
        }
    };

    let requested_segments = request.max_segments.clamp(1, MAX_SEGMENT_COUNT);
    if let Some(meta) = probe {
        if meta.supports_ranges {
            if let Some(total_bytes) = meta
                .total_bytes
                .filter(|&len| len >= MIN_BYTES_PER_SEGMENT)
            {
                return start_segmented_download(
                    client,
                    db,
                    request,
                    parsed_url,
                    meta,
                    total_bytes,
                    requested_segments,
                    progress_tx,
                    control_rx,
                    refresher,
                    limiter,
                )
                .await;
            }
        }

        return start_single_stream_download(
            client,
            db,
            request,
            parsed_url,
            Some(meta),
            progress_tx,
            control_rx,
            limiter,
        )
        .await;
    }

    // Fallback: server disallowed HEAD, so fall back cleanly to a single-stream GET.
    start_single_stream_download(
        client,
        db,
        request,
        parsed_url,
        None,
        progress_tx,
        control_rx,
        limiter,
    )
    .await
}

/// Resumes a previously paused or failed range-capable download from its persisted
/// SQLite segment offsets.
pub async fn resume_download(
    client: &reqwest::Client,
    db: &DownloadDb,
    download_id: String,
    progress_tx: mpsc::Sender<DownloadEvent>,
    mut control_rx: watch::Receiver<ControlSignal>,
    refresher: Option<Arc<dyn CredentialRefresher>>,
    limiter: Arc<BandwidthLimiter>,
) -> Result<DownloadResult, DownloadError> {
    let mut record = db
        .get_download(download_id.clone())
        .await?
        .ok_or_else(|| DownloadError::NotFound(download_id.clone()))?;

    if !record.supports_ranges || record.segments.is_empty() {
        return Err(DownloadError::NotResumable {
            id: download_id,
            reason: "Server does not support byte-range resume for this file".to_owned(),
        });
    }

    if !matches!(
        record.status,
        PersistedStatus::Paused | PersistedStatus::Failed
    ) {
        return Err(DownloadError::NotResumable {
            id: download_id,
            reason: format!("Download is in '{}' state", record.status.as_str()),
        });
    }

    let total_bytes = record.total_bytes.ok_or_else(|| DownloadError::NotResumable {
        id: download_id.clone(),
        reason: "Unknown total file size".to_owned(),
    })?;

    let part_path = PathBuf::from(&record.part_path);
    if !fs::try_exists(&part_path).await.unwrap_or(false) {
        return Err(DownloadError::NotResumable {
            id: download_id,
            reason: "Partial (.part) file is missing from disk".to_owned(),
        });
    }

    let parsed_url = validate_url(&record.url)?;

    // Validate remote file identity (ETag / Last-Modified / Content-Length) before resuming.
    if let Ok(Some(meta)) =
        probe_remote_file(client, &parsed_url, &record.headers, &mut control_rx).await
    {
        let size_changed = meta.total_bytes.is_some_and(|len| len != total_bytes);
        let etag_changed = match (&record.etag, &meta.etag) {
            (Some(old), Some(new)) => old != new,
            _ => false,
        };
        let last_mod_changed = match (&record.last_modified, &meta.last_modified) {
            (Some(old), Some(new)) => old != new,
            _ => false,
        };

        if size_changed || etag_changed || last_mod_changed {
            let err = DownloadError::RemoteFileChanged;
            let _ = db
                .update_status(
                    record.id.clone(),
                    PersistedStatus::Failed,
                    Some(record.bytes_downloaded),
                    Some(err.to_string()),
                    None,
                )
                .await;
            let _ = progress_tx
                .send(DownloadEvent::Failed {
                    download_id: record.id.clone(),
                    message: err.to_string(),
                })
                .await;
            return Err(err);
        }
    }

    record.status = PersistedStatus::Downloading;
    record.error_message = None;
    db.update_status(
        record.id.clone(),
        PersistedStatus::Downloading,
        Some(record.bytes_downloaded),
        None,
        None,
    )
    .await?;

    let _ = progress_tx
        .send(DownloadEvent::Started {
            download_id: record.id.clone(),
            url: record.url.clone(),
            file_name: record.file_name.clone(),
            output_path: record.output_path.clone(),
            category: record.category,
            total_bytes: Some(total_bytes),
            bytes_downloaded: record.bytes_downloaded,
            supports_ranges: true,
            segment_count: record.segment_count,
            segments: record.segments.clone(),
        })
        .await;

    execute_segmented_transfer(
        client,
        db,
        record,
        total_bytes,
        progress_tx,
        control_rx,
        refresher,
        limiter,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn start_segmented_download(
    client: &reqwest::Client,
    db: &DownloadDb,
    request: DownloadRequest,
    fallback_url: Url,
    meta: ProbeMetadata,
    total_bytes: u64,
    requested_segments: u32,
    progress_tx: mpsc::Sender<DownloadEvent>,
    control_rx: watch::Receiver<ControlSignal>,
    refresher: Option<Arc<dyn CredentialRefresher>>,
    limiter: Arc<BandwidthLimiter>,
) -> Result<DownloadResult, DownloadError> {
    let raw_filename = meta
        .content_disposition_filename
        .clone()
        .or_else(|| {
            request
                .suggested_filename
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .or_else(|| filename_from_url(&meta.final_url))
        .or_else(|| filename_from_url(&fallback_url))
        .unwrap_or_else(|| FALLBACK_FILENAME.to_owned());
    let safe_filename = sanitize_filename(&raw_filename);
    let category = classify_file(&safe_filename, meta.content_type.as_deref());
    let target_dir = resolve_target_dir(&request.output_dir, category, request.organize_by_category);

    fs::create_dir_all(&target_dir).await?;

    let final_path =
        resolve_unique_path(&target_dir, &safe_filename, &request.download_id).await;
    let resolved_file_name = final_path
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or(&safe_filename)
        .to_owned();
    let final_path_str = final_path.to_string_lossy().into_owned();
    let part_path = build_part_path(&target_dir, &resolved_file_name, &request.download_id);
    let part_path_str = part_path.to_string_lossy().into_owned();

    // Pre-allocate the `.part` file to exact target size so concurrent segment workers
    // can seek directly to their assigned `SeekFrom::Start` byte offsets.
    let part_file = File::create(&part_path).await?;
    part_file.set_len(total_bytes).await?;
    drop(part_file);

    let segments = plan_segments(total_bytes, requested_segments);
    let segment_count = segments.len() as u32;
    let now = now_epoch_ms();

    let record = DownloadRecord {
        id: request.download_id.clone(),
        url: meta.final_url.to_string(),
        file_name: resolved_file_name.clone(),
        output_path: final_path_str.clone(),
        part_path: part_path_str,
        total_bytes: Some(total_bytes),
        bytes_downloaded: 0,
        supports_ranges: true,
        segment_count,
        etag: meta.etag,
        last_modified: meta.last_modified,
        headers: request.headers.sanitized(),
        tab_url: request.tab_url,
        category,
        kind: DownloadKind::Http,
        status: PersistedStatus::Downloading,
        error_message: None,
        created_at: now,
        updated_at: now,
        segments: segments.clone(),
    };

    if let Err(err) = db.insert_download(record.clone()).await {
        let _ = fs::remove_file(&part_path).await;
        return Err(err);
    }

    let _ = progress_tx
        .send(DownloadEvent::Started {
            download_id: record.id.clone(),
            url: record.url.clone(),
            file_name: resolved_file_name,
            output_path: final_path_str,
            category,
            total_bytes: Some(total_bytes),
            bytes_downloaded: 0,
            supports_ranges: true,
            segment_count,
            segments,
        })
        .await;

    execute_segmented_transfer(
        client,
        db,
        record,
        total_bytes,
        progress_tx,
        control_rx,
        refresher,
        limiter,
    )
    .await
}

fn is_recoverable_cdn_error(err: &DownloadError) -> bool {
    matches!(
        err,
        DownloadError::HttpStatus {
            status: 401 | 403 | 410
        }
    )
}

fn merge_refreshed_headers(
    current: &RequestHeaders,
    refreshed: &RequestHeaders,
) -> RequestHeaders {
    let clean = refreshed.sanitized();
    RequestHeaders {
        cookie: clean.cookie.or_else(|| current.cookie.clone()),
        user_agent: clean.user_agent.or_else(|| current.user_agent.clone()),
        referer: clean.referer.or_else(|| current.referer.clone()),
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_segmented_transfer(
    client: &reqwest::Client,
    db: &DownloadDb,
    mut record: DownloadRecord,
    total_bytes: u64,
    progress_tx: mpsc::Sender<DownloadEvent>,
    mut control_rx: watch::Receiver<ControlSignal>,
    refresher: Option<Arc<dyn CredentialRefresher>>,
    limiter: Arc<BandwidthLimiter>,
) -> Result<DownloadResult, DownloadError> {
    let started_at = Instant::now();
    let part_path = PathBuf::from(&record.part_path);
    let final_path = PathBuf::from(&record.output_path);

    let mut segments = record.segments.clone();
    let mut smoothed_speed: f64 = 0.0;
    let mut recovery_attempts: u32 = 0;

    loop {
        let mut bytes_downloaded: u64 = segments.iter().map(|s| s.downloaded_bytes).sum();

        let (worker_tx, mut worker_rx) = mpsc::channel::<WorkerMessage>(256);
        let (worker_stop_tx, worker_stop_rx) = watch::channel(ControlSignal::Running);

        let mut handles = Vec::new();
        let mut active_bounds: HashMap<u32, Arc<StdMutex<SegmentBounds>>> = HashMap::new();
        let mut active_workers: usize = 0;
        let mut next_segment_index: u32 = segments
            .iter()
            .map(|s| s.segment_index.saturating_add(1))
            .max()
            .unwrap_or(0);

        for seg in &segments {
            if seg.completed || seg.downloaded_bytes >= seg.total_bytes() {
                continue;
            }

            let bounds = Arc::new(StdMutex::new(SegmentBounds {
                cursor: seg.next_offset(),
                end_byte: seg.end_byte,
            }));
            active_bounds.insert(seg.segment_index, Arc::clone(&bounds));
            active_workers += 1;

            let worker_client = client.clone();
            let worker_url = record.url.clone();
            let worker_headers = record.headers.clone();
            let worker_part_path = part_path.clone();
            let seg_clone = seg.clone();
            let tx = worker_tx.clone();
            let stop_rx = worker_stop_rx.clone();
            let worker_limiter = Arc::clone(&limiter);

            handles.push(tokio::spawn(async move {
                run_segment_worker(
                    worker_client,
                    worker_url,
                    worker_headers,
                    worker_part_path,
                    seg_clone,
                    bounds,
                    tx,
                    stop_rx,
                    worker_limiter,
                )
                .await;
            }));
        }

        let mut window_bytes: u64 = 0;
        let mut last_emit = Instant::now();
        let mut last_checkpoint = Instant::now();
        let mut requested_stop: Option<ControlSignal> = current_stop_signal(&control_rx);
        let mut first_error: Option<DownloadError> = None;

        if let Some(sig) = requested_stop {
            let _ = worker_stop_tx.send(sig);
        }

        while active_workers > 0 {
            tokio::select! {
                biased;
                Some(sig) = wait_control_stop(&mut control_rx), if requested_stop.is_none() => {
                    requested_stop = Some(sig);
                    let _ = worker_stop_tx.send(sig);
                }
                msg = worker_rx.recv() => {
                    match msg {
                        Some(WorkerMessage::ChunkWritten {
                            segment_index,
                            delta_bytes,
                            downloaded_bytes,
                        }) => {
                            if let Some(seg) = segments.iter_mut().find(|s| s.segment_index == segment_index) {
                                seg.downloaded_bytes = downloaded_bytes;
                            }
                            bytes_downloaded = bytes_downloaded.saturating_add(delta_bytes);
                            window_bytes = window_bytes.saturating_add(delta_bytes);

                            let elapsed = last_emit.elapsed();
                            if elapsed >= PROGRESS_INTERVAL {
                                let instant_speed = window_bytes as f64 / elapsed.as_secs_f64();
                                smoothed_speed = if smoothed_speed == 0.0 {
                                    instant_speed
                                } else {
                                    SPEED_EMA_ALPHA * instant_speed
                                        + (1.0 - SPEED_EMA_ALPHA) * smoothed_speed
                                };

                                let _ = progress_tx
                                    .send(DownloadEvent::Progress {
                                        download_id: record.id.clone(),
                                        bytes_downloaded,
                                        total_bytes: Some(total_bytes),
                                        speed_bytes_per_sec: smoothed_speed,
                                        segments: segments.clone(),
                                    })
                                    .await;

                                window_bytes = 0;
                                last_emit = Instant::now();
                            }

                            if last_checkpoint.elapsed() >= CHECKPOINT_INTERVAL {
                                let _ = db
                                    .save_checkpoint(
                                        record.id.clone(),
                                        bytes_downloaded,
                                        segments.clone(),
                                    )
                                    .await;
                                last_checkpoint = Instant::now();
                            }
                        }
                        Some(WorkerMessage::Completed { segment_index, final_end_byte }) => {
                            active_bounds.remove(&segment_index);
                            if let Some(seg) = segments.iter_mut().find(|s| s.segment_index == segment_index) {
                                seg.end_byte = final_end_byte;
                                seg.completed = true;
                                seg.downloaded_bytes = seg.total_bytes();
                            }

                            // Dynamic Work Stealing (IDM-style): when a fast worker completes early,
                            // split the slowest remaining active segment in half to keep all slots busy.
                            if requested_stop.is_none()
                                && first_error.is_none()
                                && segments.len() < MAX_TOTAL_SEGMENTS
                            {
                                if let Some((victim_idx, stolen_seg)) = try_steal_segment(
                                    &active_bounds,
                                    &mut segments,
                                    next_segment_index,
                                ) {
                                    next_segment_index = next_segment_index.saturating_add(1);
                                    record.segment_count = segments.len() as u32;
                                    let _ = victim_idx;

                                    let new_bounds = Arc::new(StdMutex::new(SegmentBounds {
                                        cursor: stolen_seg.start_byte,
                                        end_byte: stolen_seg.end_byte,
                                    }));
                                    active_bounds
                                        .insert(stolen_seg.segment_index, Arc::clone(&new_bounds));
                                    active_workers += 1;

                                    let worker_client = client.clone();
                                    let worker_url = record.url.clone();
                                    let worker_headers = record.headers.clone();
                                    let worker_part_path = part_path.clone();
                                    let tx = worker_tx.clone();
                                    let stop_rx = worker_stop_rx.clone();
                                    let worker_limiter = Arc::clone(&limiter);

                                    handles.push(tokio::spawn(async move {
                                        run_segment_worker(
                                            worker_client,
                                            worker_url,
                                            worker_headers,
                                            worker_part_path,
                                            stolen_seg,
                                            new_bounds,
                                            tx,
                                            stop_rx,
                                            worker_limiter,
                                        )
                                        .await;
                                    }));
                                }
                            }

                            bytes_downloaded = segments.iter().map(|s| s.downloaded_bytes).sum();
                            let _ = progress_tx
                                .send(DownloadEvent::Progress {
                                    download_id: record.id.clone(),
                                    bytes_downloaded,
                                    total_bytes: Some(total_bytes),
                                    speed_bytes_per_sec: smoothed_speed,
                                    segments: segments.clone(),
                                })
                                .await;
                            let _ = db
                                .save_checkpoint(
                                    record.id.clone(),
                                    bytes_downloaded,
                                    segments.clone(),
                                )
                                .await;
                            last_checkpoint = Instant::now();
                        }
                        Some(WorkerMessage::Failed { error }) => {
                            if first_error.is_none() {
                                first_error = Some(error);
                                // Pause sibling workers cleanly so their downloaded bytes are flushed & saved.
                                let _ = worker_stop_tx.send(ControlSignal::Pause);
                            }
                        }
                        Some(WorkerMessage::Exited { segment_index }) => {
                            active_bounds.remove(&segment_index);
                            active_workers = active_workers.saturating_sub(1);
                        }
                        None => break,
                    }
                }
            }
        }

        drop(worker_tx);

        // Wait for every worker task to exit and drop its OS file handle before renaming/deleting/retrying.
        for handle in handles {
            let _ = handle.await;
        }

        bytes_downloaded = segments.iter().map(|s| s.downloaded_bytes).sum();
        let all_completed = segments
            .iter()
            .all(|s| s.completed || s.downloaded_bytes >= s.total_bytes());

        if matches!(requested_stop, Some(ControlSignal::Cancel)) {
            let _ = fs::remove_file(&part_path).await;
            let _ = db
                .update_status(
                    record.id.clone(),
                    PersistedStatus::Cancelled,
                    Some(bytes_downloaded),
                    None,
                    Some(segments),
                )
                .await;
            let _ = progress_tx
                .send(DownloadEvent::Cancelled {
                    download_id: record.id,
                })
                .await;
            return Err(DownloadError::Cancelled);
        }

        if matches!(requested_stop, Some(ControlSignal::Pause)) && !all_completed {
            db.update_status(
                record.id.clone(),
                PersistedStatus::Paused,
                Some(bytes_downloaded),
                None,
                Some(segments.clone()),
            )
            .await?;
            let _ = progress_tx
                .send(DownloadEvent::Paused {
                    download_id: record.id,
                    bytes_downloaded,
                    total_bytes: Some(total_bytes),
                    segments,
                })
                .await;
            return Err(DownloadError::Paused);
        }

        if let Some(err) = first_error {
            // Smart CDN Auto-Recovery hook: on HTTP 403/401/410, ask the browser extension
            // for fresh cookies/headers/signed URL via Native Messaging and resume seamlessly.
            if is_recoverable_cdn_error(&err) && recovery_attempts < MAX_CDN_RECOVERY_ATTEMPTS {
                if let Some(ref hook) = refresher {
                    recovery_attempts += 1;
                    let reason = err.to_string();

                    let _ = db
                        .save_checkpoint(
                            record.id.clone(),
                            bytes_downloaded,
                            segments.clone(),
                        )
                        .await;

                    let _ = progress_tx
                        .send(DownloadEvent::Recovering {
                            download_id: record.id.clone(),
                            attempt: recovery_attempts,
                            max_attempts: MAX_CDN_RECOVERY_ATTEMPTS,
                            reason: reason.clone(),
                        })
                        .await;

                    let select_result = {
                        let refresh_fut = hook.refresh_credentials(
                            &record.id,
                            &record.url,
                            record.tab_url.as_deref(),
                            &reason,
                        );
                        tokio::pin!(refresh_fut);

                        tokio::select! {
                            biased;
                            Some(sig) = wait_control_stop(&mut control_rx) => Err(sig),
                            res = &mut refresh_fut => Ok(res),
                        }
                    };

                    let refresh_outcome = match select_result {
                        Ok(res) => res,
                        Err(ControlSignal::Cancel) => {
                            let _ = fs::remove_file(&part_path).await;
                            let _ = db
                                .update_status(
                                    record.id.clone(),
                                    PersistedStatus::Cancelled,
                                    Some(bytes_downloaded),
                                    None,
                                    Some(segments),
                                )
                                .await;
                            let _ = progress_tx
                                .send(DownloadEvent::Cancelled {
                                    download_id: record.id,
                                })
                                .await;
                            return Err(DownloadError::Cancelled);
                        }
                        Err(ControlSignal::Pause | ControlSignal::Running) => {
                            db.update_status(
                                record.id.clone(),
                                PersistedStatus::Paused,
                                Some(bytes_downloaded),
                                None,
                                Some(segments.clone()),
                            )
                            .await?;
                            let _ = progress_tx
                                .send(DownloadEvent::Paused {
                                    download_id: record.id,
                                    bytes_downloaded,
                                    total_bytes: Some(total_bytes),
                                    segments,
                                })
                                .await;
                            return Err(DownloadError::Paused);
                        }
                    };

                    match refresh_outcome {
                        Ok(refreshed) => {
                            if let Some(new_url) = refreshed.url.as_deref() {
                                if validate_url(new_url).is_ok() {
                                    record.url = new_url.trim().to_owned();
                                }
                            }
                            record.headers =
                                merge_refreshed_headers(&record.headers, &refreshed.headers);
                            let _ = db
                                .update_credentials(
                                    record.id.clone(),
                                    record.url.clone(),
                                    record.headers.clone(),
                                )
                                .await;
                            // Loop around and resume all remaining incomplete segments seamlessly!
                            continue;
                        }
                        Err(refresh_err) => {
                            let combined_msg = format!(
                                "{err} (CDN auto-recovery failed: {refresh_err})"
                            );
                            let _ = db
                                .update_status(
                                    record.id.clone(),
                                    PersistedStatus::Failed,
                                    Some(bytes_downloaded),
                                    Some(combined_msg.clone()),
                                    Some(segments),
                                )
                                .await;
                            let _ = progress_tx
                                .send(DownloadEvent::Failed {
                                    download_id: record.id,
                                    message: combined_msg,
                                })
                                .await;
                            return Err(err);
                        }
                    }
                }
            }

            let _ = db
                .update_status(
                    record.id.clone(),
                    PersistedStatus::Failed,
                    Some(bytes_downloaded),
                    Some(err.to_string()),
                    Some(segments),
                )
                .await;
            let _ = progress_tx
                .send(DownloadEvent::Failed {
                    download_id: record.id,
                    message: err.to_string(),
                })
                .await;
            return Err(err);
        }

        if !all_completed {
            let err = DownloadError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "One or more segments ended prematurely before reaching their expected byte range",
            ));
            let _ = db
                .update_status(
                    record.id.clone(),
                    PersistedStatus::Failed,
                    Some(bytes_downloaded),
                    Some(err.to_string()),
                    Some(segments),
                )
                .await;
            let _ = progress_tx
                .send(DownloadEvent::Failed {
                    download_id: record.id,
                    message: err.to_string(),
                })
                .await;
            return Err(err);
        }

        if let Err(io_err) = fs::rename(&part_path, &final_path).await {
            let err = DownloadError::Io(io_err);
            let _ = db
                .update_status(
                    record.id.clone(),
                    PersistedStatus::Failed,
                    Some(bytes_downloaded),
                    Some(err.to_string()),
                    Some(segments),
                )
                .await;
            let _ = progress_tx
                .send(DownloadEvent::Failed {
                    download_id: record.id,
                    message: err.to_string(),
                })
                .await;
            return Err(err);
        }

        db.update_status(
            record.id.clone(),
            PersistedStatus::Completed,
            Some(total_bytes),
            None,
            Some(segments.clone()),
        )
        .await?;

        let elapsed_ms = started_at.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let total_secs = started_at.elapsed().as_secs_f64().max(f64::EPSILON);
        let final_speed = if smoothed_speed > 0.0 {
            smoothed_speed
        } else {
            bytes_downloaded as f64 / total_secs
        };

        let _ = progress_tx
            .send(DownloadEvent::Progress {
                download_id: record.id.clone(),
                bytes_downloaded: total_bytes,
                total_bytes: Some(total_bytes),
                speed_bytes_per_sec: final_speed,
                segments,
            })
            .await;

        let _ = progress_tx
            .send(DownloadEvent::Finished {
                download_id: record.id.clone(),
                output_path: record.output_path.clone(),
                bytes_downloaded: total_bytes,
                elapsed_ms,
            })
            .await;

        return Ok(DownloadResult {
            download_id: record.id,
            file_name: record.file_name,
            output_path: record.output_path,
            category: record.category,
            bytes_downloaded: total_bytes,
            elapsed_ms,
            segment_count: record.segment_count,
            supports_ranges: true,
        });
    }
}

fn is_transient_http_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 500 | 502 | 503 | 504)
}

fn segment_backoff_delay(attempt: u32) -> Duration {
    let shift = attempt.saturating_sub(1).min(4);
    let ms = SEGMENT_RETRY_BASE_MS
        .saturating_mul(1u64 << shift)
        .min(SEGMENT_RETRY_MAX_MS);
    Duration::from_millis(ms)
}

async fn sleep_or_stop(delay: Duration, stop_rx: &mut watch::Receiver<ControlSignal>) -> bool {
    let timer = tokio::time::sleep(delay);
    tokio::pin!(timer);
    tokio::select! {
        biased;
        Some(_) = wait_control_stop(stop_rx) => true,
        () = &mut timer => false,
    }
}

/// Atomically steals the upper half of the active segment with the largest remaining byte
/// range, updating both the victim's shared `SegmentBounds` and `segments` list with zero overlap.
fn try_steal_segment(
    active_bounds: &HashMap<u32, Arc<StdMutex<SegmentBounds>>>,
    segments: &mut Vec<SegmentRecord>,
    new_segment_index: u32,
) -> Option<(u32, SegmentRecord)> {
    let mut best_victim: Option<(u32, u64)> = None;

    for (&seg_idx, bounds_arc) in active_bounds {
        let Ok(b) = bounds_arc.lock() else {
            continue;
        };
        if b.cursor > b.end_byte {
            continue;
        }
        let remaining = b.end_byte - b.cursor + 1;
        if remaining >= MIN_WORK_STEAL_BYTES {
            if best_victim.is_none_or(|(_, best_rem)| remaining > best_rem) {
                best_victim = Some((seg_idx, remaining));
            }
        }
    }

    let (victim_idx, _) = best_victim?;
    let bounds_arc = active_bounds.get(&victim_idx)?;
    let (new_victim_end, stolen_start, stolen_end) = {
        let mut b = bounds_arc.lock().ok()?;
        if b.cursor > b.end_byte {
            return None;
        }
        let remaining = b.end_byte - b.cursor + 1;
        if remaining < MIN_WORK_STEAL_BYTES {
            return None;
        }
        let split_start = b.cursor + (remaining / 2);
        let old_end = b.end_byte;
        b.end_byte = split_start - 1;
        (split_start - 1, split_start, old_end)
    };

    if let Some(victim_seg) = segments.iter_mut().find(|s| s.segment_index == victim_idx) {
        victim_seg.end_byte = new_victim_end;
    }

    let stolen = SegmentRecord {
        segment_index: new_segment_index,
        start_byte: stolen_start,
        end_byte: stolen_end,
        downloaded_bytes: 0,
        completed: false,
    };
    segments.push(stolen.clone());
    Some((victim_idx, stolen))
}

#[allow(clippy::too_many_arguments)]
async fn run_segment_worker(
    client: reqwest::Client,
    url: String,
    headers: RequestHeaders,
    part_path: PathBuf,
    segment: SegmentRecord,
    bounds: Arc<StdMutex<SegmentBounds>>,
    worker_tx: mpsc::Sender<WorkerMessage>,
    mut stop_rx: watch::Receiver<ControlSignal>,
    limiter: Arc<BandwidthLimiter>,
) {
    run_segment_worker_inner(
        client,
        url,
        headers,
        part_path,
        segment.clone(),
        bounds,
        &worker_tx,
        &mut stop_rx,
        &limiter,
    )
    .await;

    let _ = worker_tx
        .send(WorkerMessage::Exited {
            segment_index: segment.segment_index,
        })
        .await;
}

#[allow(clippy::too_many_arguments)]
async fn run_segment_worker_inner(
    client: reqwest::Client,
    url: String,
    headers: RequestHeaders,
    part_path: PathBuf,
    segment: SegmentRecord,
    bounds: Arc<StdMutex<SegmentBounds>>,
    worker_tx: &mpsc::Sender<WorkerMessage>,
    stop_rx: &mut watch::Receiver<ControlSignal>,
    limiter: &Arc<BandwidthLimiter>,
) {
    if current_stop_signal(stop_rx).is_some() {
        return;
    }

    let mut attempt: u32 = 0;

    loop {
        if current_stop_signal(stop_rx).is_some() {
            return;
        }

        let bounds_snapshot = match bounds.lock() {
            Ok(b) => Ok((b.cursor, b.end_byte)),
            Err(_) => Err(()),
        };
        let (range_start, range_end) = match bounds_snapshot {
            Ok((cursor, end_byte)) if cursor > end_byte => {
                let _ = worker_tx
                    .send(WorkerMessage::Completed {
                        segment_index: segment.segment_index,
                        final_end_byte: end_byte,
                    })
                    .await;
                return;
            }
            Ok((cursor, end_byte)) => (cursor, end_byte),
            Err(()) => {
                let _ = worker_tx
                    .send(WorkerMessage::Failed {
                        error: DownloadError::TaskJoin("Segment bounds mutex poisoned".to_owned()),
                    })
                    .await;
                return;
            }
        };

        let range_header = format!("bytes={range_start}-{range_end}");
        let req = apply_request_headers(client.get(&url).header(RANGE, range_header), &headers);
        let send_fut = req.send();
        tokio::pin!(send_fut);

        let response = tokio::select! {
            biased;
            Some(_) = wait_control_stop(stop_rx) => return,
            res = &mut send_fut => match res {
                Ok(resp) => resp,
                Err(err) => {
                    if attempt < MAX_SEGMENT_RETRIES {
                        attempt += 1;
                        if sleep_or_stop(segment_backoff_delay(attempt), stop_rx).await {
                            return;
                        }
                        continue;
                    }
                    let _ = worker_tx
                        .send(WorkerMessage::Failed {
                            error: DownloadError::Http(err),
                        })
                        .await;
                    return;
                }
            }
        };

        if response.status() != StatusCode::PARTIAL_CONTENT {
            let status = response.status().as_u16();
            if is_transient_http_status(status) && attempt < MAX_SEGMENT_RETRIES {
                attempt += 1;
                if sleep_or_stop(segment_backoff_delay(attempt), stop_rx).await {
                    return;
                }
                continue;
            }
            let error = if response.status().is_success() {
                DownloadError::RangeNotHonored { status }
            } else {
                DownloadError::HttpStatus { status }
            };
            let _ = worker_tx.send(WorkerMessage::Failed { error }).await;
            return;
        }

        let mut file = match OpenOptions::new().write(true).open(&part_path).await {
            Ok(f) => f,
            Err(err) => {
                let _ = worker_tx
                    .send(WorkerMessage::Failed {
                        error: DownloadError::Io(err),
                    })
                    .await;
                return;
            }
        };

        if let Err(err) = file.seek(SeekFrom::Start(range_start)).await {
            let _ = worker_tx
                .send(WorkerMessage::Failed {
                    error: DownloadError::Io(err),
                })
                .await;
            return;
        }

        let mut stream = response.bytes_stream();
        let mut transient_stream_err: Option<DownloadError> = None;

        loop {
            let next_chunk = tokio::select! {
                biased;
                Some(sig) = wait_control_stop(stop_rx) => {
                    if sig == ControlSignal::Pause {
                        let _ = file.flush().await;
                    }
                    drop(file);
                    return;
                }
                item = stream.next() => item,
            };

            match next_chunk {
                Some(Ok(chunk)) => {
                    if !limiter.acquire(chunk.len(), stop_rx).await {
                        let _ = file.flush().await;
                        drop(file);
                        return;
                    }

                    // Atomically claim bytes under `SegmentBounds` so dynamic work stealing
                    // can never overlap our writes.
                    let claim = match bounds.lock() {
                        Ok(mut b) => {
                            if b.cursor > b.end_byte {
                                Ok((
                                    0usize,
                                    b.cursor.saturating_sub(segment.start_byte),
                                    true,
                                    b.end_byte,
                                ))
                            } else {
                                let remaining = b.end_byte - b.cursor + 1;
                                let take = (chunk.len() as u64).min(remaining) as usize;
                                b.cursor = b.cursor.saturating_add(take as u64);
                                let done = b.cursor > b.end_byte;
                                Ok((
                                    take,
                                    b.cursor.saturating_sub(segment.start_byte),
                                    done,
                                    b.end_byte,
                                ))
                            }
                        }
                        Err(_) => Err(()),
                    };
                    let (write_len, downloaded_after, hit_end, final_end) = match claim {
                        Ok(vals) => vals,
                        Err(()) => {
                            drop(file);
                            let _ = worker_tx
                                .send(WorkerMessage::Failed {
                                    error: DownloadError::TaskJoin(
                                        "Segment bounds mutex poisoned".to_owned(),
                                    ),
                                })
                                .await;
                            return;
                        }
                    };

                    if write_len > 0 {
                        if let Err(err) = file.write_all(&chunk[..write_len]).await {
                            let _ = file.flush().await;
                            drop(file);
                            let _ = worker_tx
                                .send(WorkerMessage::Failed {
                                    error: DownloadError::Io(err),
                                })
                                .await;
                            return;
                        }

                        attempt = 0;

                        if worker_tx
                            .send(WorkerMessage::ChunkWritten {
                                segment_index: segment.segment_index,
                                delta_bytes: write_len as u64,
                                downloaded_bytes: downloaded_after,
                            })
                            .await
                            .is_err()
                        {
                            let _ = file.flush().await;
                            drop(file);
                            return;
                        }
                    }

                    if hit_end {
                        if let Err(err) = file.flush().await {
                            drop(file);
                            let _ = worker_tx
                                .send(WorkerMessage::Failed {
                                    error: DownloadError::Io(err),
                                })
                                .await;
                            return;
                        }
                        drop(file);
                        let _ = worker_tx
                            .send(WorkerMessage::Completed {
                                segment_index: segment.segment_index,
                                final_end_byte: final_end,
                            })
                            .await;
                        return;
                    }
                }
                Some(Err(err)) => {
                    transient_stream_err = Some(DownloadError::Http(err));
                    break;
                }
                None => break,
            }
        }

        if let Err(err) = file.flush().await {
            drop(file);
            let _ = worker_tx
                .send(WorkerMessage::Failed {
                    error: DownloadError::Io(err),
                })
                .await;
            return;
        }
        drop(file);

        // Check if work stealing shrank our segment right up to our current cursor!
        let (done_now, current_downloaded, current_expected, final_end) = match bounds.lock() {
            Ok(b) => (
                b.cursor > b.end_byte,
                b.cursor.saturating_sub(segment.start_byte),
                b.end_byte.saturating_sub(segment.start_byte).saturating_add(1),
                b.end_byte,
            ),
            Err(_) => return,
        };

        if done_now {
            let _ = worker_tx
                .send(WorkerMessage::Completed {
                    segment_index: segment.segment_index,
                    final_end_byte: final_end,
                })
                .await;
            return;
        }

        let err = transient_stream_err.unwrap_or_else(|| {
            DownloadError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                format!(
                    "Segment {} ended early ({current_downloaded}/{current_expected} bytes)",
                    segment.segment_index
                ),
            ))
        });

        if attempt < MAX_SEGMENT_RETRIES {
            attempt += 1;
            if sleep_or_stop(segment_backoff_delay(attempt), stop_rx).await {
                return;
            }
            continue;
        }

        let _ = worker_tx.send(WorkerMessage::Failed { error: err }).await;
        return;
    }
}

/// Fallback single-threaded streaming downloader for servers without `Accept-Ranges`
/// or files below the multi-segment threshold.
#[allow(clippy::too_many_arguments)]
async fn start_single_stream_download(
    client: &reqwest::Client,
    db: &DownloadDb,
    request: DownloadRequest,
    parsed_url: Url,
    probe: Option<ProbeMetadata>,
    progress_tx: mpsc::Sender<DownloadEvent>,
    mut control_rx: watch::Receiver<ControlSignal>,
    limiter: Arc<BandwidthLimiter>,
) -> Result<DownloadResult, DownloadError> {
    let target_url = probe
        .as_ref()
        .map(|m| m.final_url.clone())
        .unwrap_or_else(|| parsed_url.clone());

    let req = apply_request_headers(client.get(target_url.clone()), &request.headers);
    let send_fut = req.send();
    tokio::pin!(send_fut);
    let response = tokio::select! {
        biased;
        Some(sig) = wait_control_stop(&mut control_rx) => {
            return handle_prestart_stop(sig, &request.download_id, &progress_tx).await;
        }
        res = &mut send_fut => res?,
    };

    if !response.status().is_success() {
        let err = DownloadError::HttpStatus {
            status: response.status().as_u16(),
        };
        let _ = progress_tx
            .send(DownloadEvent::Failed {
                download_id: request.download_id.clone(),
                message: err.to_string(),
            })
            .await;
        return Err(err);
    }

    let total_bytes = response
        .content_length()
        .or_else(|| probe.as_ref().and_then(|p| p.total_bytes));
    let raw_filename = response
        .headers()
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_disposition_filename)
        .or_else(|| {
            request
                .suggested_filename
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| extract_filename(&response, &parsed_url));
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or_else(|| probe.as_ref().and_then(|p| p.content_type.clone()));
    let safe_filename = sanitize_filename(&raw_filename);
    let category = classify_file(&safe_filename, content_type.as_deref());
    let target_dir = resolve_target_dir(&request.output_dir, category, request.organize_by_category);

    fs::create_dir_all(&target_dir).await?;

    let final_path =
        resolve_unique_path(&target_dir, &safe_filename, &request.download_id).await;
    let resolved_file_name = final_path
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or(&safe_filename)
        .to_owned();
    let final_path_str = final_path.to_string_lossy().into_owned();
    let part_path = build_part_path(&target_dir, &resolved_file_name, &request.download_id);
    let part_path_str = part_path.to_string_lossy().into_owned();

    let now = now_epoch_ms();
    let record = DownloadRecord {
        id: request.download_id.clone(),
        url: response.url().to_string(),
        file_name: resolved_file_name.clone(),
        output_path: final_path_str.clone(),
        part_path: part_path_str,
        total_bytes,
        bytes_downloaded: 0,
        supports_ranges: false,
        segment_count: 1,
        etag: probe.as_ref().and_then(|p| p.etag.clone()),
        last_modified: probe.as_ref().and_then(|p| p.last_modified.clone()),
        headers: request.headers.sanitized(),
        tab_url: request.tab_url,
        category,
        kind: DownloadKind::Http,
        status: PersistedStatus::Downloading,
        error_message: None,
        created_at: now,
        updated_at: now,
        segments: Vec::new(),
    };

    db.insert_download(record).await?;

    let _ = progress_tx
        .send(DownloadEvent::Started {
            download_id: request.download_id.clone(),
            url: request.url.clone(),
            file_name: resolved_file_name.clone(),
            output_path: final_path_str.clone(),
            category,
            total_bytes,
            bytes_downloaded: 0,
            supports_ranges: false,
            segment_count: 1,
            segments: Vec::new(),
        })
        .await;

    let started_at = Instant::now();
    let stream_outcome = stream_response_to_part_file(
        response,
        &part_path,
        &request.download_id,
        total_bytes,
        &progress_tx,
        &mut control_rx,
        &limiter,
    )
    .await;

    match stream_outcome {
        Ok(bytes_downloaded) => {
            if let Err(io_err) = fs::rename(&part_path, &final_path).await {
                let _ = fs::remove_file(&part_path).await;
                let err = DownloadError::Io(io_err);
                let _ = db
                    .update_status(
                        request.download_id.clone(),
                        PersistedStatus::Failed,
                        Some(bytes_downloaded),
                        Some(err.to_string()),
                        None,
                    )
                    .await;
                let _ = progress_tx
                    .send(DownloadEvent::Failed {
                        download_id: request.download_id.clone(),
                        message: err.to_string(),
                    })
                    .await;
                return Err(err);
            }

            let _ = db
                .update_status(
                    request.download_id.clone(),
                    PersistedStatus::Completed,
                    Some(bytes_downloaded),
                    None,
                    None,
                )
                .await;

            let elapsed_ms = started_at.elapsed().as_millis().min(u64::MAX as u128) as u64;
            let _ = progress_tx
                .send(DownloadEvent::Finished {
                    download_id: request.download_id.clone(),
                    output_path: final_path_str.clone(),
                    bytes_downloaded,
                    elapsed_ms,
                })
                .await;

            Ok(DownloadResult {
                download_id: request.download_id,
                file_name: resolved_file_name,
                output_path: final_path_str,
                category,
                bytes_downloaded,
                elapsed_ms,
                segment_count: 1,
                supports_ranges: false,
            })
        }
        Err(DownloadError::Cancelled) => {
            let _ = fs::remove_file(&part_path).await;
            let _ = db
                .update_status(
                    request.download_id.clone(),
                    PersistedStatus::Cancelled,
                    None,
                    None,
                    None,
                )
                .await;
            let _ = progress_tx
                .send(DownloadEvent::Cancelled {
                    download_id: request.download_id,
                })
                .await;
            Err(DownloadError::Cancelled)
        }
        Err(err) => {
            let _ = fs::remove_file(&part_path).await;
            let _ = db
                .update_status(
                    request.download_id.clone(),
                    PersistedStatus::Failed,
                    None,
                    Some(err.to_string()),
                    None,
                )
                .await;
            let _ = progress_tx
                .send(DownloadEvent::Failed {
                    download_id: request.download_id,
                    message: err.to_string(),
                })
                .await;
            Err(err)
        }
    }
}

async fn stream_response_to_part_file(
    response: reqwest::Response,
    part_path: &Path,
    download_id: &str,
    total_bytes: Option<u64>,
    progress_tx: &mpsc::Sender<DownloadEvent>,
    control_rx: &mut watch::Receiver<ControlSignal>,
    limiter: &Arc<BandwidthLimiter>,
) -> Result<u64, DownloadError> {
    let mut file = File::create(part_path).await?;
    let mut stream = response.bytes_stream();

    let mut bytes_downloaded: u64 = 0;
    let mut window_bytes: u64 = 0;
    let mut last_emit = Instant::now();
    let started_at = last_emit;
    let mut smoothed_speed: f64 = 0.0;

    loop {
        let next_chunk = tokio::select! {
            biased;
            Some(sig) = wait_control_stop(control_rx) => {
                drop(file);
                return match sig {
                    ControlSignal::Pause => Err(DownloadError::NotResumable {
                        id: download_id.to_owned(),
                        reason: "Single-stream downloads cannot be paused without Range support".to_owned(),
                    }),
                    ControlSignal::Cancel | ControlSignal::Running => Err(DownloadError::Cancelled),
                };
            }
            item = stream.next() => item,
        };

        match next_chunk {
            Some(Ok(chunk)) => {
                if !limiter.acquire(chunk.len(), control_rx).await {
                    drop(file);
                    return Err(DownloadError::Cancelled);
                }
                file.write_all(&chunk).await?;
                let len = chunk.len() as u64;
                bytes_downloaded = bytes_downloaded.saturating_add(len);
                window_bytes = window_bytes.saturating_add(len);

                let elapsed = last_emit.elapsed();
                if elapsed >= PROGRESS_INTERVAL {
                    let instant_speed = window_bytes as f64 / elapsed.as_secs_f64();
                    smoothed_speed = if smoothed_speed == 0.0 {
                        instant_speed
                    } else {
                        SPEED_EMA_ALPHA * instant_speed + (1.0 - SPEED_EMA_ALPHA) * smoothed_speed
                    };

                    let _ = progress_tx
                        .send(DownloadEvent::Progress {
                            download_id: download_id.to_owned(),
                            bytes_downloaded,
                            total_bytes,
                            speed_bytes_per_sec: smoothed_speed,
                            segments: Vec::new(),
                        })
                        .await;

                    window_bytes = 0;
                    last_emit = Instant::now();
                }
            }
            Some(Err(err)) => {
                drop(file);
                return Err(DownloadError::Http(err));
            }
            None => break,
        }
    }

    file.flush().await?;
    drop(file);

    let total_secs = started_at.elapsed().as_secs_f64().max(f64::EPSILON);
    let final_speed = if smoothed_speed > 0.0 {
        smoothed_speed
    } else {
        bytes_downloaded as f64 / total_secs
    };

    let _ = progress_tx
        .send(DownloadEvent::Progress {
            download_id: download_id.to_owned(),
            bytes_downloaded,
            total_bytes,
            speed_bytes_per_sec: final_speed,
            segments: Vec::new(),
        })
        .await;

    Ok(bytes_downloaded)
}

/// Sends an initial `HEAD` request to inspect `Accept-Ranges` and `Content-Length`.
/// Returns `Ok(None)` if the server disallows `HEAD` (`405`/`501`/`403`) so the caller
/// can cleanly fall back to a regular `GET` request.
async fn probe_remote_file(
    client: &reqwest::Client,
    url: &Url,
    headers: &RequestHeaders,
    control_rx: &mut watch::Receiver<ControlSignal>,
) -> Result<Option<ProbeMetadata>, DownloadError> {
    let head_fut = apply_request_headers(client.head(url.clone()), headers).send();
    tokio::pin!(head_fut);

    let response = tokio::select! {
        biased;
        Some(sig) = wait_control_stop(control_rx) => {
            return match sig {
                ControlSignal::Pause => Err(DownloadError::Paused),
                ControlSignal::Cancel | ControlSignal::Running => Err(DownloadError::Cancelled),
            };
        }
        res = &mut head_fut => res?,
    };

    let status = response.status();
    if matches!(
        status,
        StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED | StatusCode::FORBIDDEN
    ) {
        return Ok(None);
    }

    if !status.is_success() {
        return Err(DownloadError::HttpStatus {
            status: status.as_u16(),
        });
    }

    let headers = response.headers();
    let supports_ranges = headers
        .get(ACCEPT_RANGES)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|val| {
            val.split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("bytes"))
        });

    let total_bytes = headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());

    let etag = headers
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    let last_modified = headers
        .get(LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    let content_disposition_filename = headers
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_disposition_filename);

    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    Ok(Some(ProbeMetadata {
        final_url: response.url().clone(),
        total_bytes,
        supports_ranges,
        etag,
        last_modified,
        content_disposition_filename,
        content_type,
    }))
}

/// Splits `total_bytes` into inclusive `[start_byte, end_byte]` segments with exact
/// coverage and zero overlap.
pub fn plan_segments(total_bytes: u64, requested_segments: u32) -> Vec<SegmentRecord> {
    if total_bytes == 0 {
        return Vec::new();
    }

    let max_useful = (total_bytes / MIN_BYTES_PER_SEGMENT).max(1);
    let max_useful_u32 = u32::try_from(max_useful).unwrap_or(MAX_SEGMENT_COUNT);
    let count = requested_segments
        .clamp(1, MAX_SEGMENT_COUNT)
        .min(max_useful_u32)
        .max(1);

    let count_u64 = u64::from(count);
    let base_size = total_bytes / count_u64;
    let remainder = total_bytes % count_u64;

    let mut segments = Vec::with_capacity(count as usize);
    let mut cursor: u64 = 0;

    for idx in 0..count {
        let extra = if u64::from(idx) < remainder { 1 } else { 0 };
        let seg_len = base_size + extra;
        let end_byte = cursor + seg_len - 1;
        segments.push(SegmentRecord {
            segment_index: idx,
            start_byte: cursor,
            end_byte,
            downloaded_bytes: 0,
            completed: false,
        });
        cursor = end_byte + 1;
    }

    segments
}

fn current_stop_signal(control_rx: &watch::Receiver<ControlSignal>) -> Option<ControlSignal> {
    let sig = *control_rx.borrow();
    if sig == ControlSignal::Running {
        None
    } else {
        Some(sig)
    }
}

/// Awaits a pause/cancel signal while immediately dropping `watch::Ref` (which holds a
/// non-`Send` `RwLockReadGuard`) so the enclosing future remains `Send`.
async fn wait_control_stop(
    control_rx: &mut watch::Receiver<ControlSignal>,
) -> Option<ControlSignal> {
    control_rx
        .wait_for(|&sig| sig != ControlSignal::Running)
        .await
        .ok()
        .map(|guard| *guard)
}

async fn handle_prestart_stop(
    sig: ControlSignal,
    download_id: &str,
    progress_tx: &mpsc::Sender<DownloadEvent>,
) -> Result<DownloadResult, DownloadError> {
    match sig {
        ControlSignal::Pause => Err(DownloadError::Paused),
        ControlSignal::Cancel | ControlSignal::Running => {
            let _ = progress_tx
                .send(DownloadEvent::Cancelled {
                    download_id: download_id.to_owned(),
                })
                .await;
            Err(DownloadError::Cancelled)
        }
    }
}

fn build_part_path(output_dir: &Path, resolved_file_name: &str, download_id: &str) -> PathBuf {
    let short_id: String = download_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();
    output_dir.join(format!("{resolved_file_name}.{short_id}.part"))
}

fn apply_request_headers(
    mut req: reqwest::RequestBuilder,
    headers: &RequestHeaders,
) -> reqwest::RequestBuilder {
    let clean = headers.sanitized();
    if let Some(cookie) = clean.cookie {
        req = req.header(COOKIE, cookie);
    }
    if let Some(ua) = clean.user_agent {
        req = req.header(USER_AGENT, ua);
    }
    if let Some(referer) = clean.referer {
        req = req.header(REFERER, referer);
    }
    req
}

fn validate_url(raw: &str) -> Result<Url, DownloadError> {
    let trimmed = raw.trim();
    let parsed = Url::parse(trimmed).map_err(|err| DownloadError::InvalidUrl {
        url: trimmed.to_owned(),
        reason: err.to_string(),
    })?;

    match parsed.scheme() {
        "http" | "https" => Ok(parsed),
        scheme => Err(DownloadError::UnsupportedScheme {
            scheme: scheme.to_owned(),
        }),
    }
}

fn filename_from_url(url: &Url) -> Option<String> {
    url.path_segments()
        .and_then(|mut segments| segments.rfind(|s| !s.is_empty()))
        .map(percent_decode_lossy)
}

fn extract_filename(response: &reqwest::Response, fallback_url: &Url) -> String {
    if let Some(header_value) = response
        .headers()
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(name) = parse_content_disposition_filename(header_value) {
            return name;
        }
    }

    if let Some(name) = filename_from_url(response.url()) {
        return name;
    }

    if let Some(name) = filename_from_url(fallback_url) {
        return name;
    }

    FALLBACK_FILENAME.to_owned()
}

fn strip_prefix_ignore_ascii_case<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    let head = input.get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix) {
        input.get(prefix.len()..)
    } else {
        None
    }
}

fn parse_content_disposition_filename(header: &str) -> Option<String> {
    // Prefer RFC 5987 `filename*=` over `filename=` when both are present.
    for part in header.split(';').map(str::trim) {
        if let Some(raw_val) = strip_prefix_ignore_ascii_case(part, "filename*=") {
            let trimmed = raw_val.trim().trim_matches('"');
            let encoded = trimmed.split("''").nth(1).unwrap_or(trimmed);
            let decoded = percent_decode_lossy(encoded);
            if !decoded.is_empty() {
                return Some(decoded);
            }
        }
    }

    for part in header.split(';').map(str::trim) {
        if let Some(raw_val) = strip_prefix_ignore_ascii_case(part, "filename=") {
            let unquoted = raw_val.trim().trim_matches('"');
            if !unquoted.is_empty() {
                return Some(unquoted.to_owned());
            }
        }
    }

    None
}

fn percent_decode_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }

    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn sanitize_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);

    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();

    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        return FALLBACK_FILENAME.to_owned();
    }

    let stem_upper = Path::new(trimmed)
        .file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or(trimmed)
        .to_ascii_uppercase();

    let is_windows_reserved = matches!(
        stem_upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );

    if is_windows_reserved {
        format!("_{trimmed}")
    } else {
        trimmed.to_owned()
    }
}

pub(crate) async fn resolve_unique_path(dir: &Path, file_name: &str, download_id: &str) -> PathBuf {
    let initial = dir.join(file_name);
    if !fs::try_exists(&initial).await.unwrap_or(false) {
        return initial;
    }

    let path = Path::new(file_name);
    let stem = path
        .file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or(file_name);
    let ext = path.extension().and_then(OsStr::to_str);

    for idx in 1..=10_000_u32 {
        let candidate_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({idx}).{e}"),
            _ => format!("{stem} ({idx})"),
        };
        let candidate = dir.join(candidate_name);
        if !fs::try_exists(&candidate).await.unwrap_or(false) {
            return candidate;
        }
    }

    let fallback_suffix: String = download_id.chars().take(8).collect();
    dir.join(format!("{stem}-{fallback_suffix}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Full-featured local mock HTTP server supporting `HEAD`, `GET`, `Accept-Ranges`,
    /// byte-`Range` requests (`206 Partial Content`), `ETag`, and configurable per-chunk latency.
    struct MockRangeServer {
        base_url: String,
        range_requests: Arc<AtomicUsize>,
        handle: tokio::task::JoinHandle<()>,
    }

    impl Drop for MockRangeServer {
        fn drop(&mut self) {
            self.handle.abort();
        }
    }

    async fn spawn_range_http_server(
        payload: Vec<u8>,
        supports_ranges: bool,
        etag: Option<String>,
        filename: Option<String>,
        chunk_size: usize,
        chunk_delay: Duration,
    ) -> Result<MockRangeServer, Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let data = Arc::new(payload);
        let range_requests = Arc::new(AtomicUsize::new(0));
        let range_counter = Arc::clone(&range_requests);

        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let data = Arc::clone(&data);
                let etag = etag.clone();
                let filename = filename.clone();
                let range_counter = Arc::clone(&range_counter);

                tokio::spawn(async move {
                    let mut req_buf = [0u8; 4096];
                    let Ok(n) = socket.read(&mut req_buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req_str = String::from_utf8_lossy(&req_buf[..n]);
                    let first_line = req_str.lines().next().unwrap_or("");
                    let method = first_line.split_whitespace().next().unwrap_or("GET");
                    let path = first_line.split_whitespace().nth(1).unwrap_or("/");

                    if path.contains("missing") {
                        let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = socket.write_all(resp.as_bytes()).await;
                        let _ = socket.shutdown().await;
                        return;
                    }

                    let mut extra_headers = String::new();
                    if supports_ranges {
                        extra_headers.push_str("Accept-Ranges: bytes\r\n");
                    } else {
                        extra_headers.push_str("Accept-Ranges: none\r\n");
                    }
                    if let Some(ref tag) = etag {
                        extra_headers.push_str(&format!("ETag: {tag}\r\n"));
                    }
                    if let Some(ref fname) = filename {
                        extra_headers.push_str(&format!(
                            "Content-Disposition: attachment; filename=\"{fname}\"\r\n"
                        ));
                    }

                    if method == "HEAD" {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n",
                            data.len(),
                            extra_headers
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                        let _ = socket.shutdown().await;
                        return;
                    }

                    // Parse `Range: bytes=start-end` header if present.
                    let range_bounds = req_str.lines().find_map(|line| {
                        let rest = strip_prefix_ignore_ascii_case(line.trim(), "range:")?;
                        let spec = strip_prefix_ignore_ascii_case(rest.trim(), "bytes=")?;
                        let (s, e) = spec.split_once('-')?;
                        let start: usize = s.trim().parse().ok()?;
                        let end: usize = e.trim().parse().ok()?;
                        Some((start, end))
                    });

                    let (status_line, slice): (&str, &[u8]) = if supports_ranges {
                        if let Some((start, end)) = range_bounds {
                            range_counter.fetch_add(1, Ordering::SeqCst);
                            let bounded_end = end.min(data.len().saturating_sub(1));
                            extra_headers.push_str(&format!(
                                "Content-Range: bytes {start}-{bounded_end}/{}\r\n",
                                data.len()
                            ));
                            ("206 Partial Content", &data[start..=bounded_end])
                        } else {
                            ("200 OK", &data[..])
                        }
                    } else {
                        ("200 OK", &data[..])
                    };

                    let head = format!(
                        "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n",
                        slice.len(),
                        extra_headers
                    );
                    if socket.write_all(head.as_bytes()).await.is_err() {
                        return;
                    }

                    let step = chunk_size.max(1);
                    for piece in slice.chunks(step) {
                        if !chunk_delay.is_zero() {
                            tokio::time::sleep(chunk_delay).await;
                        }
                        if socket.write_all(piece).await.is_err() {
                            break;
                        }
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });

        Ok(MockRangeServer {
            base_url: format!("http://{addr}"),
            range_requests,
            handle,
        })
    }

    #[test]
    fn plans_exact_non_overlapping_segments() {
        let total: u64 = 512 * 1024 + 7; // odd byte count to test remainder distribution
        let segs = plan_segments(total, 4);
        assert_eq!(segs.len(), 4);
        assert_eq!(segs[0].start_byte, 0);
        assert_eq!(segs[3].end_byte, total - 1);

        let mut covered = 0u64;
        for w in segs.windows(2) {
            assert_eq!(w[0].end_byte + 1, w[1].start_byte);
        }
        for s in &segs {
            covered += s.total_bytes();
        }
        assert_eq!(covered, total);
    }

    #[test]
    fn sanitizes_traversal_and_reserved_names() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_filename("my:file*name?.zip"), "my_file_name_.zip");
        assert_eq!(sanitize_filename("..."), FALLBACK_FILENAME);
    }

    #[test]
    fn parses_content_disposition_headers() {
        assert_eq!(
            parse_content_disposition_filename("attachment; filename=\"archive.tar.gz\"").as_deref(),
            Some("archive.tar.gz")
        );
        assert_eq!(
            parse_content_disposition_filename(
                "attachment; filename=\"fallback.bin\"; filename*=UTF-8''hello%20world.pdf"
            )
            .as_deref(),
            Some("hello world.pdf")
        );
    }

    #[tokio::test]
    async fn multi_segment_parallel_download_preserves_exact_byte_integrity(
    ) -> Result<(), Box<dyn std::error::Error>> {
        // 512 KiB + 13 bytes of deterministic non-repeating pattern so any offset bug is caught!
        let payload: Vec<u8> = (0..(512 * 1024 + 13))
            .map(|i| ((i * 31 + 17) % 251) as u8)
            .collect();

        let server = spawn_range_http_server(
            payload.clone(),
            true,
            Some("\"v1-etag\"".to_owned()),
            Some("parallel.bin".to_owned()),
            16 * 1024,
            Duration::from_millis(5),
        )
        .await?;

        let temp_dir = tempfile::tempdir()?;
        let db = DownloadDb::open_in_memory()?;
        let client = reqwest::Client::builder().no_proxy().build()?;
        let (tx, mut rx) = mpsc::channel(64);
        let (_control_tx, control_rx) = watch::channel(ControlSignal::Running);

        let result = download_file(
            &client,
            &db,
            DownloadRequest {
                download_id: "multi-1".to_owned(),
                url: format!("{}/ignored.dat", server.base_url),
                output_dir: temp_dir.path().to_path_buf(),
                max_segments: 4,
                headers: RequestHeaders::default(),
                suggested_filename: None,
                tab_url: None,
                organize_by_category: false,
            },
            tx,
            control_rx,
            None,
            Arc::new(BandwidthLimiter::new(0)),
        )
        .await?;

        assert_eq!(result.file_name, "parallel.bin");
        assert_eq!(result.segment_count, 4);
        assert!(result.supports_ranges);
        assert_eq!(result.bytes_downloaded, payload.len() as u64);
        assert_eq!(server.range_requests.load(Ordering::SeqCst), 4);

        let on_disk = fs::read(&result.output_path).await?;
        assert_eq!(on_disk, payload);

        let persisted = db
            .get_download("multi-1".to_owned())
            .await?
            .ok_or("missing persisted record")?;
        assert_eq!(persisted.status, PersistedStatus::Completed);
        assert_eq!(persisted.segments.len(), 4);
        assert!(persisted.segments.iter().all(|s| s.completed));

        let mut events = Vec::new();
        while let Some(ev) = rx.recv().await {
            events.push(ev);
        }
        assert!(matches!(
            events.first(),
            Some(DownloadEvent::Started { segment_count: 4, .. })
        ));
        assert!(matches!(
            events.last(),
            Some(DownloadEvent::Finished { bytes_downloaded, .. }) if *bytes_downloaded == payload.len() as u64
        ));

        Ok(())
    }

    #[tokio::test]
    async fn pauses_persists_offsets_and_resumes_cleanly_to_completion(
    ) -> Result<(), Box<dyn std::error::Error>> {
        // 384 KiB of unique pattern across 4 segments (96 KiB each).
        let payload: Vec<u8> = (0..(384 * 1024))
            .map(|i| ((i * 73 + 11) % 253) as u8)
            .collect();

        let server = spawn_range_http_server(
            payload.clone(),
            true,
            Some("\"resume-etag\"".to_owned()),
            Some("resumable.iso".to_owned()),
            8 * 1024,
            Duration::from_millis(25),
        )
        .await?;

        let temp_dir = tempfile::tempdir()?;
        let db = DownloadDb::open_in_memory()?;
        let client = reqwest::Client::builder().no_proxy().build()?;

        // Phase 1: Start download and pause mid-flight.
        let (tx1, mut rx1) = mpsc::channel(64);
        let (control_tx1, control_rx1) = watch::channel(ControlSignal::Running);

        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            let _ = control_tx1.send(ControlSignal::Pause);
        });

        let pause_outcome = download_file(
            &client,
            &db,
            DownloadRequest {
                download_id: "resume-1".to_owned(),
                url: format!("{}/resumable.iso", server.base_url),
                output_dir: temp_dir.path().to_path_buf(),
                max_segments: 4,
                headers: RequestHeaders::default(),
                suggested_filename: None,
                tab_url: None,
                organize_by_category: false,
            },
            tx1,
            control_rx1,
            None,
            Arc::new(BandwidthLimiter::new(0)),
        )
        .await;

        assert!(matches!(pause_outcome, Err(DownloadError::Paused)));

        let mut saw_paused = false;
        while let Some(ev) = rx1.recv().await {
            if matches!(ev, DownloadEvent::Paused { .. }) {
                saw_paused = true;
            }
        }
        assert!(saw_paused);

        let paused_record = db
            .get_download("resume-1".to_owned())
            .await?
            .ok_or("paused record missing")?;
        assert_eq!(paused_record.status, PersistedStatus::Paused);
        assert!(paused_record.bytes_downloaded > 0);
        assert!(paused_record.bytes_downloaded < payload.len() as u64);
        assert!(Path::new(&paused_record.part_path).exists());

        // Phase 2: Resume from saved SQLite offsets and verify exact byte-for-byte integrity.
        let (tx2, _rx2) = mpsc::channel(64);
        let (_control_tx2, control_rx2) = watch::channel(ControlSignal::Running);

        let resumed_result = resume_download(
            &client,
            &db,
            "resume-1".to_owned(),
            tx2,
            control_rx2,
            None,
            Arc::new(BandwidthLimiter::new(0)),
        )
        .await?;

        assert_eq!(resumed_result.bytes_downloaded, payload.len() as u64);
        let on_disk = fs::read(&resumed_result.output_path).await?;
        assert_eq!(on_disk, payload);
        assert!(!Path::new(&paused_record.part_path).exists());

        let final_record = db
            .get_download("resume-1".to_owned())
            .await?
            .ok_or("final record missing")?;
        assert_eq!(final_record.status, PersistedStatus::Completed);

        Ok(())
    }

    #[tokio::test]
    async fn falls_back_to_single_stream_when_ranges_not_supported(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let payload = vec![b'Z'; 192 * 1024];
        let server = spawn_range_http_server(
            payload.clone(),
            false,
            None,
            Some("single.dat".to_owned()),
            32 * 1024,
            Duration::from_millis(5),
        )
        .await?;

        let temp_dir = tempfile::tempdir()?;
        let db = DownloadDb::open_in_memory()?;
        let client = reqwest::Client::builder().no_proxy().build()?;
        let (tx, _rx) = mpsc::channel(32);
        let (_control_tx, control_rx) = watch::channel(ControlSignal::Running);

        let result = download_file(
            &client,
            &db,
            DownloadRequest {
                download_id: "single-1".to_owned(),
                url: format!("{}/single.dat", server.base_url),
                output_dir: temp_dir.path().to_path_buf(),
                max_segments: 8,
                headers: RequestHeaders::default(),
                suggested_filename: None,
                tab_url: None,
                organize_by_category: false,
            },
            tx,
            control_rx,
            None,
            Arc::new(BandwidthLimiter::new(0)),
        )
        .await?;

        assert!(!result.supports_ranges);
        assert_eq!(result.segment_count, 1);
        assert_eq!(server.range_requests.load(Ordering::SeqCst), 0);
        assert_eq!(fs::read(&result.output_path).await?, payload);

        Ok(())
    }

    #[tokio::test]
    async fn cancels_in_flight_segmented_download_and_cleans_up_part_file(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let payload = vec![b'X'; 384 * 1024];
        let server = spawn_range_http_server(
            payload,
            true,
            None,
            Some("cancel-me.bin".to_owned()),
            8 * 1024,
            Duration::from_millis(30),
        )
        .await?;

        let temp_dir = tempfile::tempdir()?;
        let db = DownloadDb::open_in_memory()?;
        let client = reqwest::Client::builder().no_proxy().build()?;
        let (tx, mut rx) = mpsc::channel(64);
        let (control_tx, control_rx) = watch::channel(ControlSignal::Running);

        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let _ = control_tx.send(ControlSignal::Cancel);
        });

        let outcome = download_file(
            &client,
            &db,
            DownloadRequest {
                download_id: "cancel-1".to_owned(),
                url: format!("{}/cancel-me.bin", server.base_url),
                output_dir: temp_dir.path().to_path_buf(),
                max_segments: 4,
                headers: RequestHeaders::default(),
                suggested_filename: None,
                tab_url: None,
                organize_by_category: false,
            },
            tx,
            control_rx,
            None,
            Arc::new(BandwidthLimiter::new(0)),
        )
        .await;

        assert!(matches!(outcome, Err(DownloadError::Cancelled)));

        let mut saw_cancelled = false;
        while let Some(ev) = rx.recv().await {
            if matches!(ev, DownloadEvent::Cancelled { .. }) {
                saw_cancelled = true;
            }
        }
        assert!(saw_cancelled);

        let mut entries = fs::read_dir(temp_dir.path()).await?;
        assert!(entries.next_entry().await?.is_none());

        Ok(())
    }

    #[tokio::test]
    async fn rejects_http_404_status() -> Result<(), Box<dyn std::error::Error>> {
        let server = spawn_range_http_server(
            Vec::new(),
            true,
            None,
            None,
            1024,
            Duration::ZERO,
        )
        .await?;

        let temp_dir = tempfile::tempdir()?;
        let db = DownloadDb::open_in_memory()?;
        let client = reqwest::Client::builder().no_proxy().build()?;
        let (tx, _rx) = mpsc::channel(16);
        let (_control_tx, control_rx) = watch::channel(ControlSignal::Running);

        let err = download_file(
            &client,
            &db,
            DownloadRequest {
                download_id: "test-404".to_owned(),
                url: format!("{}/missing.iso", server.base_url),
                output_dir: temp_dir.path().to_path_buf(),
                max_segments: 4,
                headers: RequestHeaders::default(),
                suggested_filename: None,
                tab_url: None,
                organize_by_category: false,
            },
            tx,
            control_rx,
            None,
            Arc::new(BandwidthLimiter::new(0)),
        )
        .await;

        assert!(
            matches!(err, Err(DownloadError::HttpStatus { status: 404 })),
            "expected HTTP 404 error, got: {err:?}"
        );

        Ok(())
    }

    #[tokio::test]
    async fn forwards_browser_cookies_and_user_agent_on_all_requests(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let payload = vec![b'C'; 192 * 1024];
        let data = Arc::new(payload.clone());
        let auth_ok_count = Arc::new(AtomicUsize::new(0));
        let auth_counter = Arc::clone(&auth_ok_count);

        let server_handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let data = Arc::clone(&data);
                let auth_counter = Arc::clone(&auth_counter);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let has_cookie = req
                        .lines()
                        .any(|l| l.to_ascii_lowercase().contains("cookie: sid=secret123"));
                    let has_ua = req
                        .lines()
                        .any(|l| l.to_ascii_lowercase().contains("user-agent: customchrome/130"));
                    let has_ref = req
                        .lines()
                        .any(|l| l.to_ascii_lowercase().contains("referer: https://portal.example/"));

                    if !(has_cookie && has_ua && has_ref) {
                        let resp = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = socket.write_all(resp.as_bytes()).await;
                        let _ = socket.shutdown().await;
                        return;
                    }

                    auth_counter.fetch_add(1, Ordering::SeqCst);
                    let method = req.lines().next().unwrap_or("").split_whitespace().next().unwrap_or("GET");
                    if method == "HEAD" {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                        let _ = socket.shutdown().await;
                        return;
                    }

                    let range_bounds = req.lines().find_map(|line| {
                        let rest = strip_prefix_ignore_ascii_case(line.trim(), "range:")?;
                        let spec = strip_prefix_ignore_ascii_case(rest.trim(), "bytes=")?;
                        let (s, e) = spec.split_once('-')?;
                        Some((s.trim().parse::<usize>().ok()?, e.trim().parse::<usize>().ok()?))
                    });
                    if let Some((start, end)) = range_bounds {
                        let end = end.min(data.len() - 1);
                        let slice = &data[start..=end];
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nConnection: close\r\n\r\n",
                            slice.len(),
                            data.len()
                        );
                        let _ = socket.write_all(head.as_bytes()).await;
                        let _ = socket.write_all(slice).await;
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });

        let temp_dir = tempfile::tempdir()?;
        let db = DownloadDb::open_in_memory()?;
        let client = reqwest::Client::builder().no_proxy().build()?;
        let (tx, _rx) = mpsc::channel(32);
        let (_control_tx, control_rx) = watch::channel(ControlSignal::Running);

        let result = download_file(
            &client,
            &db,
            DownloadRequest {
                download_id: "auth-1".to_owned(),
                url: format!("http://{addr}/protected.bin"),
                output_dir: temp_dir.path().to_path_buf(),
                max_segments: 2,
                headers: RequestHeaders {
                    cookie: Some("sid=secret123".to_owned()),
                    user_agent: Some("CustomChrome/130".to_owned()),
                    referer: Some("https://portal.example/".to_owned()),
                },
                suggested_filename: Some("named-by-browser.bin".to_owned()),
                tab_url: Some("https://portal.example/".to_owned()),
                organize_by_category: false,
            },
            tx,
            control_rx,
            None,
            Arc::new(BandwidthLimiter::new(0)),
        )
        .await?;

        server_handle.abort();

        assert_eq!(result.file_name, "named-by-browser.bin");
        assert_eq!(fs::read(&result.output_path).await?, payload);
        // 1 HEAD + 2 Range GETs = 3 authenticated requests
        assert_eq!(auth_ok_count.load(Ordering::SeqCst), 3);

        Ok(())
    }

    struct MockCredentialRefresher {
        fresh_url: String,
        fresh_cookie: String,
        calls: AtomicUsize,
    }

    impl CredentialRefresher for MockCredentialRefresher {
        fn refresh_credentials<'a>(
            &'a self,
            _download_id: &'a str,
            _url: &'a str,
            _tab_url: Option<&'a str>,
            _reason: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<RefreshedCredentials, DownloadError>> + Send + 'a>>
        {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let fresh_url = self.fresh_url.clone();
            let fresh_cookie = self.fresh_cookie.clone();
            Box::pin(async move {
                Ok(RefreshedCredentials {
                    url: Some(fresh_url),
                    headers: RequestHeaders {
                        cookie: Some(fresh_cookie),
                        user_agent: None,
                        referer: None,
                    },
                })
            })
        }
    }

    #[tokio::test]
    async fn auto_recovers_multi_segment_download_on_403_expired_token(
    ) -> Result<(), Box<dyn std::error::Error>> {
        // 384 KiB of unique pattern across 4 segments (96 KiB each).
        let payload: Vec<u8> = (0..(384 * 1024))
            .map(|i| ((i * 59 + 23) % 247) as u8)
            .collect();
        let data = Arc::new(payload.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;

        // Simulate a CDN where HEAD succeeds with `token=expired-v1`, the first 2 Range
        // requests succeed with `token=expired-v1`, and all subsequent `token=expired-v1`
        // requests fail with `403 Forbidden` until refreshed to `token=fresh-v2` + `?sig=fresh`.
        let v1_range_grants = Arc::new(AtomicUsize::new(0));
        let v1_counter = Arc::clone(&v1_range_grants);

        let server_handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let data = Arc::clone(&data);
                let v1_counter = Arc::clone(&v1_counter);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let method = first_line.split_whitespace().next().unwrap_or("GET");
                    let path = first_line.split_whitespace().nth(1).unwrap_or("/");

                    let has_v1 = req
                        .lines()
                        .any(|l| l.to_ascii_lowercase().contains("cookie: token=expired-v1"));
                    let has_v2 = req
                        .lines()
                        .any(|l| l.to_ascii_lowercase().contains("cookie: token=fresh-v2"));

                    if method == "HEAD" {
                        if has_v1 || has_v2 {
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                data.len()
                            );
                            let _ = socket.write_all(resp.as_bytes()).await;
                        } else {
                            let _ = socket
                                .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                                .await;
                        }
                        let _ = socket.shutdown().await;
                        return;
                    }

                    let authorized = if has_v2 && path.contains("sig=fresh") {
                        true
                    } else if has_v1 {
                        // Only allow the first 2 segment requests on the old token; expire the rest!
                        v1_counter.fetch_add(1, Ordering::SeqCst) < 2
                    } else {
                        false
                    };

                    if !authorized {
                        let _ = socket
                            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        let _ = socket.shutdown().await;
                        return;
                    }

                    let range_bounds = req.lines().find_map(|line| {
                        let rest = strip_prefix_ignore_ascii_case(line.trim(), "range:")?;
                        let spec = strip_prefix_ignore_ascii_case(rest.trim(), "bytes=")?;
                        let (s, e) = spec.split_once('-')?;
                        Some((s.trim().parse::<usize>().ok()?, e.trim().parse::<usize>().ok()?))
                    });

                    if let Some((start, end)) = range_bounds {
                        let end = end.min(data.len() - 1);
                        let slice = &data[start..=end];
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nConnection: close\r\n\r\n",
                            slice.len(),
                            data.len()
                        );
                        let _ = socket.write_all(head.as_bytes()).await;
                        let _ = socket.write_all(slice).await;
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });

        let temp_dir = tempfile::tempdir()?;
        let db = DownloadDb::open_in_memory()?;
        let client = reqwest::Client::builder().no_proxy().build()?;
        let (tx, mut rx) = mpsc::channel(64);
        let (_control_tx, control_rx) = watch::channel(ControlSignal::Running);

        let refresher = Arc::new(MockCredentialRefresher {
            fresh_url: format!("http://{addr}/cdn/file.bin?sig=fresh"),
            fresh_cookie: "token=fresh-v2".to_owned(),
            calls: AtomicUsize::new(0),
        });

        let result = download_file(
            &client,
            &db,
            DownloadRequest {
                download_id: "recover-403".to_owned(),
                url: format!("http://{addr}/cdn/file.bin?sig=expired"),
                output_dir: temp_dir.path().to_path_buf(),
                max_segments: 4,
                headers: RequestHeaders {
                    cookie: Some("token=expired-v1".to_owned()),
                    user_agent: Some("SpliceTest/1.0".to_owned()),
                    referer: Some("https://portal.example/".to_owned()),
                },
                suggested_filename: Some("recovered.bin".to_owned()),
                tab_url: Some("https://portal.example/download".to_owned()),
                organize_by_category: false,
            },
            tx,
            control_rx,
            Some(refresher.clone()),
            Arc::new(BandwidthLimiter::new(0)),
        )
        .await?;

        server_handle.abort();

        assert_eq!(refresher.calls.load(Ordering::SeqCst), 1);
        assert_eq!(result.bytes_downloaded, payload.len() as u64);
        assert_eq!(fs::read(&result.output_path).await?, payload);

        let mut saw_recovering = false;
        while let Some(ev) = rx.recv().await {
            if matches!(ev, DownloadEvent::Recovering { attempt: 1, .. }) {
                saw_recovering = true;
            }
        }
        assert!(saw_recovering, "expected DownloadEvent::Recovering to be emitted");

        let persisted = db
            .get_download("recover-403".to_owned())
            .await?
            .ok_or("persisted record missing")?;
        assert_eq!(persisted.status, PersistedStatus::Completed);
        assert_eq!(persisted.url, format!("http://{addr}/cdn/file.bin?sig=fresh"));
        assert_eq!(persisted.headers.cookie.as_deref(), Some("token=fresh-v2"));
        assert_eq!(persisted.headers.user_agent.as_deref(), Some("SpliceTest/1.0"));

        Ok(())
    }

    #[tokio::test]
    async fn organizes_downloads_into_category_subfolders(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let payload = vec![b'K'; 128 * 1024];
        let server = spawn_range_http_server(
            payload.clone(),
            true,
            None,
            Some("bundle.zip".to_owned()),
            32 * 1024,
            Duration::ZERO,
        )
        .await?;

        let temp_dir = tempfile::tempdir()?;
        let db = DownloadDb::open_in_memory()?;
        let client = reqwest::Client::builder().no_proxy().build()?;
        let (tx, _rx) = mpsc::channel(32);
        let (_control_tx, control_rx) = watch::channel(ControlSignal::Running);

        let result = download_file(
            &client,
            &db,
            DownloadRequest {
                download_id: "cat-zip-1".to_owned(),
                url: format!("{}/bundle.zip", server.base_url),
                output_dir: temp_dir.path().to_path_buf(),
                max_segments: 2,
                headers: RequestHeaders::default(),
                suggested_filename: None,
                tab_url: None,
                organize_by_category: true,
            },
            tx,
            control_rx,
            None,
            Arc::new(BandwidthLimiter::new(0)),
        )
        .await?;

        assert_eq!(result.category, FileCategory::Compressed);
        let expected_path = temp_dir.path().join("Compressed").join("bundle.zip");
        assert_eq!(PathBuf::from(&result.output_path), expected_path);
        assert_eq!(fs::read(&expected_path).await?, payload);

        Ok(())
    }

    #[tokio::test]
    async fn retries_transient_segment_failure_with_backoff(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let payload: Vec<u8> = (0..(256 * 1024))
            .map(|i| ((i * 41 + 9) % 249) as u8)
            .collect();
        let data = Arc::new(payload.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let get_attempts = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&get_attempts);

        let server_handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let data = Arc::clone(&data);
                let counter = Arc::clone(&counter);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let method = req
                        .lines()
                        .next()
                        .unwrap_or("")
                        .split_whitespace()
                        .next()
                        .unwrap_or("GET");

                    if method == "HEAD" {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                        let _ = socket.shutdown().await;
                        return;
                    }

                    let attempt_num = counter.fetch_add(1, Ordering::SeqCst);
                    // Simulate transient HTTP 503 on first 2 Range GET attempts.
                    if attempt_num < 2 {
                        let _ = socket
                            .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        let _ = socket.shutdown().await;
                        return;
                    }

                    let range_bounds = req.lines().find_map(|line| {
                        let rest = strip_prefix_ignore_ascii_case(line.trim(), "range:")?;
                        let spec = strip_prefix_ignore_ascii_case(rest.trim(), "bytes=")?;
                        let (s, e) = spec.split_once('-')?;
                        Some((s.trim().parse::<usize>().ok()?, e.trim().parse::<usize>().ok()?))
                    });

                    if let Some((start, end)) = range_bounds {
                        let end = end.min(data.len() - 1);
                        let slice = &data[start..=end];
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nConnection: close\r\n\r\n",
                            slice.len(),
                            data.len()
                        );
                        let _ = socket.write_all(head.as_bytes()).await;
                        // On attempt 2, drop connection half-way to also exercise mid-stream EOF retry!
                        if attempt_num == 2 && slice.len() > 16384 {
                            let _ = socket.write_all(&slice[..16384]).await;
                        } else {
                            let _ = socket.write_all(slice).await;
                        }
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });

        let temp_dir = tempfile::tempdir()?;
        let db = DownloadDb::open_in_memory()?;
        let client = reqwest::Client::builder().no_proxy().build()?;
        let (tx, _rx) = mpsc::channel(64);
        let (_control_tx, control_rx) = watch::channel(ControlSignal::Running);

        let result = download_file(
            &client,
            &db,
            DownloadRequest {
                download_id: "retry-503".to_owned(),
                url: format!("http://{addr}/flaky.bin"),
                output_dir: temp_dir.path().to_path_buf(),
                max_segments: 2,
                headers: RequestHeaders::default(),
                suggested_filename: None,
                tab_url: None,
                organize_by_category: false,
            },
            tx,
            control_rx,
            None,
            Arc::new(BandwidthLimiter::new(0)),
        )
        .await?;

        server_handle.abort();

        assert_eq!(result.bytes_downloaded, payload.len() as u64);
        assert_eq!(fs::read(&result.output_path).await?, payload);
        // 2 initial 503s + 1 partial EOF + successful retries -> at least 5 GET attempts total
        assert!(get_attempts.load(Ordering::SeqCst) >= 5);

        Ok(())
    }

    #[tokio::test]
    async fn work_stealing_splits_slow_segment_and_preserves_exact_bytes(
    ) -> Result<(), Box<dyn std::error::Error>> {
        // 768 KiB unique pattern -> 2 initial segments of 384 KiB each.
        // Segment 0 (start == 0) finishes immediately; segment 1 (start == 393216) drips slowly,
        // so segment 0's completion steals the upper half of segment 1 (> 256 KiB remaining).
        let total_len = 768 * 1024;
        let half_len = total_len / 2;
        let payload: Vec<u8> = (0..total_len)
            .map(|i| ((i * 53 + 29) % 251) as u8)
            .collect();
        let data = Arc::new(payload.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;

        let server_handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let data = Arc::clone(&data);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let method = req
                        .lines()
                        .next()
                        .unwrap_or("")
                        .split_whitespace()
                        .next()
                        .unwrap_or("GET");

                    if method == "HEAD" {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                        let _ = socket.shutdown().await;
                        return;
                    }

                    let range_bounds = req.lines().find_map(|line| {
                        let rest = strip_prefix_ignore_ascii_case(line.trim(), "range:")?;
                        let spec = strip_prefix_ignore_ascii_case(rest.trim(), "bytes=")?;
                        let (s, e) = spec.split_once('-')?;
                        Some((s.trim().parse::<usize>().ok()?, e.trim().parse::<usize>().ok()?))
                    });

                    if let Some((start, end)) = range_bounds {
                        let end = end.min(data.len() - 1);
                        let slice = &data[start..=end];
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nConnection: close\r\n\r\n",
                            slice.len(),
                            data.len()
                        );
                        if socket.write_all(head.as_bytes()).await.is_err() {
                            return;
                        }
                        if start == half_len {
                            // Slow victim segment: drip 8 KiB every 20ms.
                            for chunk in slice.chunks(8 * 1024) {
                                tokio::time::sleep(Duration::from_millis(20)).await;
                                if socket.write_all(chunk).await.is_err() {
                                    break;
                                }
                            }
                        } else {
                            // Fast segment 0 and any stolen upper-half segments finish immediately.
                            let _ = socket.write_all(slice).await;
                        }
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });

        let temp_dir = tempfile::tempdir()?;
        let db = DownloadDb::open_in_memory()?;
        let client = reqwest::Client::builder().no_proxy().build()?;
        let (tx, _rx) = mpsc::channel(64);
        let (_control_tx, control_rx) = watch::channel(ControlSignal::Running);

        let result = download_file(
            &client,
            &db,
            DownloadRequest {
                download_id: "work-steal-1".to_owned(),
                url: format!("http://{addr}/steal.bin"),
                output_dir: temp_dir.path().to_path_buf(),
                max_segments: 2,
                headers: RequestHeaders::default(),
                suggested_filename: None,
                tab_url: None,
                organize_by_category: false,
            },
            tx,
            control_rx,
            None,
            Arc::new(BandwidthLimiter::new(0)),
        )
        .await?;

        server_handle.abort();

        assert!(
            result.segment_count > 2,
            "expected dynamic work stealing to split slow segment, got {} segments",
            result.segment_count
        );
        assert_eq!(result.bytes_downloaded, payload.len() as u64);
        assert_eq!(fs::read(&result.output_path).await?, payload);

        let persisted = db
            .get_download("work-steal-1".to_owned())
            .await?
            .ok_or("persisted record missing")?;
        assert_eq!(persisted.status, PersistedStatus::Completed);
        assert_eq!(persisted.segments.len(), result.segment_count as usize);
        assert!(persisted.segments.iter().all(|s| s.completed));

        Ok(())
    }
}
