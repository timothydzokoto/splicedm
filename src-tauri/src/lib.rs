mod bridge;
mod categories;
mod db;
mod downloader;
pub mod error;
mod media;
pub mod protocol;
mod state;

use std::path::PathBuf;
use std::sync::Arc;

use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::bridge::{BridgeServer, BridgeStatus, BrowserHandoffEvent};
use crate::db::{DownloadRecord, PersistedStatus};
use crate::downloader::{
    download_file, resume_download as engine_resume_download, CredentialRefresher, DownloadEvent,
    DownloadRequest, DownloadResult, DEFAULT_SEGMENT_COUNT,
};
use crate::error::DownloadError;
use crate::media::{
    detect_stream_url as media_detect_stream_url,
    download_media_stream as engine_download_media_stream,
    inspect_media_formats as engine_inspect_media_formats, MediaDownloadEvent,
    MediaDownloadRequest, MediaDownloadResult, MediaInfo, StreamKind,
};
use crate::protocol::{RequestHeaders, BRIDGE_CONFIG_FILENAME};
use crate::state::DownloadManagerState;

#[tauri::command]
fn reveal_in_folder(path: String) -> Result<(), DownloadError> {
    let target = PathBuf::from(path.trim());
    if !target.exists() {
        return Err(DownloadError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("File not found on disk: {}", target.display()),
        )));
    }

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg("/select,")
            .arg(&target)
            .spawn()?;
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("-R")
            .arg(&target)
            .spawn()?;
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let dir = target.parent().unwrap_or(target.as_path());
        std::process::Command::new("xdg-open").arg(dir).spawn()?;
    }

    Ok(())
}

#[tauri::command]
fn get_default_download_dir(app: AppHandle) -> Result<String, DownloadError> {
    let dir = app
        .path()
        .download_dir()
        .map_err(|_| DownloadError::NoSystemDir("download_dir"))?;
    Ok(dir.to_string_lossy().into_owned())
}

#[tauri::command]
fn get_bridge_status(bridge: State<'_, BridgeServer>) -> BridgeStatus {
    bridge.status()
}

#[tauri::command]
fn detect_stream_url(url: String) -> Option<StreamKind> {
    media_detect_stream_url(&url)
}

#[tauri::command]
async fn inspect_media_formats(
    app: AppHandle,
    url: String,
    headers: Option<RequestHeaders>,
) -> Result<MediaInfo, DownloadError> {
    let req_headers = headers.unwrap_or_default();
    engine_inspect_media_formats(&app, &url, &req_headers).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn download_media_stream(
    app: AppHandle,
    state: State<'_, DownloadManagerState>,
    url: String,
    output_dir: Option<String>,
    download_id: Option<String>,
    format_id: String,
    audio_format_id: Option<String>,
    needs_audio_merge: bool,
    title: Option<String>,
    preferred_ext: Option<String>,
    headers: Option<RequestHeaders>,
    is_audio_only: Option<bool>,
    organize_by_category: Option<bool>,
    on_event: Channel<MediaDownloadEvent>,
) -> Result<MediaDownloadResult, DownloadError> {
    let resolved_dir = match output_dir.map(|d| d.trim().to_owned()) {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => app
            .path()
            .download_dir()
            .map_err(|_| DownloadError::NoSystemDir("download_dir"))?,
    };

    let id = match download_id.map(|s| s.trim().to_owned()) {
        Some(id) if !id.is_empty() => id,
        _ => Uuid::new_v4().to_string(),
    };

    let control_rx = state.register_download(id.clone()).await?;

    let (progress_tx, mut progress_rx) = mpsc::channel::<MediaDownloadEvent>(128);
    let forwarder = tokio::spawn(async move {
        while let Some(event) = progress_rx.recv().await {
            if on_event.send(event).is_err() {
                break;
            }
        }
    });

    let result = engine_download_media_stream(
        &app,
        MediaDownloadRequest {
            download_id: id.clone(),
            url,
            output_dir: resolved_dir,
            format_id,
            audio_format_id,
            needs_audio_merge,
            title,
            preferred_ext,
            headers: headers.unwrap_or_default(),
            is_audio_only: is_audio_only.unwrap_or(false),
            organize_by_category: organize_by_category.unwrap_or(true),
        },
        progress_tx,
        control_rx,
    )
    .await;

    let _ = forwarder.await;
    state.unregister_download(&id).await;

    result
}

#[tauri::command]
async fn list_downloads(
    state: State<'_, DownloadManagerState>,
) -> Result<Vec<DownloadRecord>, DownloadError> {
    state.db().list_downloads().await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn start_download(
    app: AppHandle,
    state: State<'_, DownloadManagerState>,
    bridge: State<'_, BridgeServer>,
    url: String,
    output_dir: Option<String>,
    download_id: Option<String>,
    segments: Option<u32>,
    headers: Option<RequestHeaders>,
    suggested_filename: Option<String>,
    tab_url: Option<String>,
    organize_by_category: Option<bool>,
    on_event: Channel<DownloadEvent>,
) -> Result<DownloadResult, DownloadError> {
    let resolved_dir = match output_dir.map(|d| d.trim().to_owned()) {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => app
            .path()
            .download_dir()
            .map_err(|_| DownloadError::NoSystemDir("download_dir"))?,
    };

    let id = match download_id.map(|s| s.trim().to_owned()) {
        Some(id) if !id.is_empty() => id,
        _ => Uuid::new_v4().to_string(),
    };

    let control_rx = state.register_download(id.clone()).await?;
    let refresher: Arc<dyn CredentialRefresher> = bridge.broker();

    let (progress_tx, mut progress_rx) = mpsc::channel::<DownloadEvent>(128);
    let forwarder = tokio::spawn(async move {
        while let Some(event) = progress_rx.recv().await {
            if on_event.send(event).is_err() {
                break;
            }
        }
    });

    let result = download_file(
        state.client(),
        state.db(),
        DownloadRequest {
            download_id: id.clone(),
            url,
            output_dir: resolved_dir,
            max_segments: segments.unwrap_or(DEFAULT_SEGMENT_COUNT),
            headers: headers.unwrap_or_default(),
            suggested_filename,
            tab_url,
            organize_by_category: organize_by_category.unwrap_or(true),
        },
        progress_tx,
        control_rx,
        Some(refresher),
    )
    .await;

    let _ = forwarder.await;
    state.unregister_download(&id).await;

    result
}

#[tauri::command]
async fn resume_download(
    state: State<'_, DownloadManagerState>,
    bridge: State<'_, BridgeServer>,
    download_id: String,
    on_event: Channel<DownloadEvent>,
) -> Result<DownloadResult, DownloadError> {
    let control_rx = state.register_download(download_id.clone()).await?;
    let refresher: Arc<dyn CredentialRefresher> = bridge.broker();

    let (progress_tx, mut progress_rx) = mpsc::channel::<DownloadEvent>(128);
    let forwarder = tokio::spawn(async move {
        while let Some(event) = progress_rx.recv().await {
            if on_event.send(event).is_err() {
                break;
            }
        }
    });

    let result = engine_resume_download(
        state.client(),
        state.db(),
        download_id.clone(),
        progress_tx,
        control_rx,
        Some(refresher),
    )
    .await;

    let _ = forwarder.await;
    state.unregister_download(&download_id).await;

    result
}

#[tauri::command]
async fn pause_download(
    state: State<'_, DownloadManagerState>,
    download_id: String,
) -> Result<(), DownloadError> {
    state.pause_download(&download_id).await
}

#[tauri::command]
async fn cancel_download(
    state: State<'_, DownloadManagerState>,
    download_id: String,
) -> Result<(), DownloadError> {
    state.cancel_download(&download_id).await
}

#[tauri::command]
async fn delete_download(
    state: State<'_, DownloadManagerState>,
    download_id: String,
) -> Result<(), DownloadError> {
    if state.is_active(&download_id).await {
        return Err(DownloadError::AlreadyActive(download_id));
    }

    if let Some(record) = state.db().delete_download(download_id).await? {
        if record.status != PersistedStatus::Completed {
            let _ = tokio::fs::remove_file(&record.part_path).await;
        }
    }

    Ok(())
}

#[tauri::command]
async fn clear_finished_downloads(
    state: State<'_, DownloadManagerState>,
) -> Result<u32, DownloadError> {
    let all = state.db().list_downloads().await?;
    let mut removed: u32 = 0;

    for rec in all {
        if matches!(
            rec.status,
            PersistedStatus::Completed | PersistedStatus::Cancelled
        ) && !state.is_active(&rec.id).await
        {
            if let Some(deleted) = state.db().delete_download(rec.id).await? {
                if deleted.status != PersistedStatus::Completed {
                    let _ = tokio::fs::remove_file(&deleted.part_path).await;
                }
                removed += 1;
            }
        }
    }

    Ok(removed)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .setup(|app| {
            let data_dir = app
                .path()
                .app_data_dir()
                .map_err(|_| {
                    Box::new(DownloadError::NoSystemDir("app_data_dir"))
                        as Box<dyn std::error::Error>
                })?;
            let db_path = data_dir.join("splicedm.db");
            let bridge_config_path = data_dir.join(BRIDGE_CONFIG_FILENAME);

            let manager_state = DownloadManagerState::new(&db_path)
                .map_err(|err| Box::new(err) as Box<dyn std::error::Error>)?;
            app.manage(manager_state);

            let (handoff_tx, mut handoff_rx) = mpsc::channel::<BrowserHandoffEvent>(64);
            let (bridge_server, mut extension_conn_rx) =
                tauri::async_runtime::block_on(BridgeServer::start(bridge_config_path, handoff_tx))
                    .map_err(|err| Box::new(err) as Box<dyn std::error::Error>)?;
            app.manage(bridge_server);

            let handle_for_handoff = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Some(event) = handoff_rx.recv().await {
                    let _ = handle_for_handoff.emit("browser-handoff", &event);
                    if let Some(win) = handle_for_handoff.get_webview_window("main") {
                        let _ = win.unminimize();
                        let _ = win.set_focus();
                    }
                }
            });

            let handle_for_status = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while extension_conn_rx.changed().await.is_ok() {
                    let connected = *extension_conn_rx.borrow();
                    let _ = handle_for_status.emit("bridge-extension-status", connected);
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_default_download_dir,
            reveal_in_folder,
            get_bridge_status,
            detect_stream_url,
            inspect_media_formats,
            download_media_stream,
            list_downloads,
            start_download,
            resume_download,
            pause_download,
            cancel_download,
            delete_download,
            clear_finished_downloads
        ])
        .run(tauri::generate_context!());

    if let Err(err) = app {
        eprintln!("Failed to run SpliceDM Tauri application: {err}");
        std::process::exit(1);
    }
}
