mod autostart;
mod bridge;
mod categories;
mod db;
mod downloader;
pub mod error;
mod media;
pub mod protocol;
mod state;
mod throttle;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::ipc::Channel;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, Position, Size, State,
    WebviewUrl, WebviewWindowBuilder, WindowEvent,
};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::bridge::{BridgeServer, BridgeStatus, BrowserHandoffEvent};
use crate::db::{DownloadKind, DownloadRecord, PersistedStatus};
use crate::downloader::{
    download_file, resume_download as engine_resume_download, CredentialRefresher, DownloadEvent,
    DownloadRequest, DownloadResult, DEFAULT_SEGMENT_COUNT,
};
use crate::error::DownloadError;
use crate::media::{
    detect_stream_url as media_detect_stream_url,
    download_media_stream as engine_download_media_stream,
    get_ytdlp_version as engine_get_ytdlp_version,
    inspect_media_formats as engine_inspect_media_formats,
    inspect_playlist as engine_inspect_playlist, is_playlist_url as media_is_playlist_url,
    resume_media_download as engine_resume_media_download, update_media_resume_meta_url,
    update_ytdlp as engine_update_ytdlp, MediaDownloadEvent, MediaDownloadRequest,
    MediaDownloadResult, MediaInfo, PlaylistInfo, StreamKind,
};
use crate::protocol::{
    HostLaunchConfig, RequestHeaders, BRIDGE_CONFIG_FILENAME, HOST_CONFIG_FILENAME,
};
use crate::state::DownloadManagerState;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineSettings {
    pub speed_limit_bps: u64,
    pub max_concurrent: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LatestReleaseInfo {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: String,
    pub release_notes: String,
}

#[derive(Debug, Deserialize)]
struct GitHubLatestReleasePayload {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
}

fn parse_semver_triplet(raw: &str) -> Option<(u64, u64, u64)> {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    let core = cleaned.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

fn is_newer_semver(current: &str, candidate: &str) -> bool {
    match (parse_semver_triplet(current), parse_semver_triplet(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

#[tauri::command]
async fn check_github_latest_release(
    state: State<'_, DownloadManagerState>,
) -> Result<LatestReleaseInfo, DownloadError> {
    let current_version = env!("CARGO_PKG_VERSION").to_owned();
    let client = state.client();
    let resp = client
        .get("https://api.github.com/repos/timothydzokoto/splicedm/releases/latest")
        .header(
            reqwest::header::USER_AGENT,
            format!("SpliceDM/{current_version}"),
        )
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await?;

    if !resp.status().is_success() {
        return Err(DownloadError::HttpStatus {
            status: resp.status().as_u16(),
        });
    }

    let body_text = resp.text().await?;
    let payload: GitHubLatestReleasePayload = serde_json::from_str(&body_text)
        .map_err(|err| DownloadError::MediaParse(format!("Invalid GitHub release JSON: {err}")))?;
    let latest_version = payload.tag_name.trim().trim_start_matches(['v', 'V']).to_owned();
    let update_available = is_newer_semver(&current_version, &latest_version);

    Ok(LatestReleaseInfo {
        current_version,
        latest_version,
        update_available,
        release_url: payload.html_url,
        release_notes: payload.body.unwrap_or_default(),
    })
}

#[tauri::command]
async fn get_diagnostics_summary(
    app: AppHandle,
    state: State<'_, DownloadManagerState>,
    bridge: State<'_, BridgeServer>,
    prefs: State<'_, Arc<MiniWindowPrefs>>,
) -> Result<String, DownloadError> {
    let ytdlp_ver = engine_get_ytdlp_version(&app)
        .await
        .unwrap_or_else(|_| "unavailable".to_owned());
    let bridge_status = bridge.status();
    let speed_limit = state.limiter().limit_bps();
    let max_concurrent = state.concurrency().max_concurrent();
    let proxy_configured = state.proxy_url().is_some();
    let compact_mode = prefs.is_compact_handoff();

    Ok(format!(
        "SpliceDM Diagnostics\n\
         - App Version: v{}\n\
         - Platform: {} / {}\n\
         - yt-dlp Version: {}\n\
         - Native Bridge: running={}, extension_connected={}\n\
         - Engine: max_concurrent={}, speed_limit_bps={}, proxy_configured={}\n\
         - Compact Floating Window: {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        ytdlp_ver,
        bridge_status.running,
        bridge_status.extension_connected,
        max_concurrent,
        speed_limit,
        proxy_configured,
        compact_mode,
    ))
}

/// Buffers browser handoffs that arrive during cold app launch before React mounts
/// its `browser-handoff` listener, preventing dropped downloads on auto-launch.
struct PendingHandoffQueue {
    state: std::sync::Mutex<(bool, Vec<BrowserHandoffEvent>)>,
}

impl PendingHandoffQueue {
    fn new() -> Self {
        Self {
            state: std::sync::Mutex::new((false, Vec::new())),
        }
    }

    fn push_or_ready(&self, event: BrowserHandoffEvent) -> bool {
        if let Ok(mut guard) = self.state.lock() {
            if guard.0 {
                true
            } else {
                guard.1.push(event);
                false
            }
        } else {
            true
        }
    }

    fn mark_ready_and_drain(&self) -> Vec<BrowserHandoffEvent> {
        if let Ok(mut guard) = self.state.lock() {
            guard.0 = true;
            std::mem::take(&mut guard.1)
        } else {
            Vec::new()
        }
    }
}

const MINI_WINDOW_WIDTH: f64 = 432.0;
const MINI_WINDOW_DEFAULT_HEIGHT: f64 = 220.0;
const MINI_WINDOW_MIN_HEIGHT: f64 = 124.0;
const MINI_WINDOW_MAX_HEIGHT: f64 = 468.0;
const MINI_WINDOW_MARGIN_X: f64 = 18.0;
const MINI_WINDOW_MARGIN_Y: f64 = 56.0;
const UI_PREFS_FILENAME: &str = "ui_prefs.json";
/// Set to `Some("<32-char Chrome Web Store ID>")` once SpliceDM Browser Companion is
/// published so first launch auto-registers `com.splicedm.host` with zero manual setup.
const OFFICIAL_CHROME_EXTENSION_ID: Option<&str> = None;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UiPrefsFile {
    #[serde(default = "default_compact_handoff_mode")]
    compact_handoff_mode: bool,
}

fn default_compact_handoff_mode() -> bool {
    true
}

impl Default for UiPrefsFile {
    fn default() -> Self {
        Self {
            compact_handoff_mode: true,
        }
    }
}

/// Persists compact floating mini-window preference so cold-start browser handoffs
/// know whether to open `"mini"` or `"main"` even before React finishes mounting.
struct MiniWindowPrefs {
    compact_handoff_mode: AtomicBool,
    prefs_path: PathBuf,
}

impl MiniWindowPrefs {
    fn load(prefs_path: PathBuf) -> Self {
        let initial = std::fs::read_to_string(&prefs_path)
            .ok()
            .and_then(|raw| serde_json::from_str::<UiPrefsFile>(&raw).ok())
            .unwrap_or_default();
        Self {
            compact_handoff_mode: AtomicBool::new(initial.compact_handoff_mode),
            prefs_path,
        }
    }

    fn is_compact_handoff(&self) -> bool {
        self.compact_handoff_mode.load(Ordering::Relaxed)
    }

    fn set_compact_handoff(&self, enabled: bool) {
        self.compact_handoff_mode.store(enabled, Ordering::Relaxed);
        if let Some(parent) = self.prefs_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let payload = UiPrefsFile {
            compact_handoff_mode: enabled,
        };
        if let Ok(json) = serde_json::to_string_pretty(&payload) {
            let _ = std::fs::write(&self.prefs_path, json);
        }
    }
}

fn clamp_mini_window_height(height: f64) -> f64 {
    if !height.is_finite() {
        return MINI_WINDOW_DEFAULT_HEIGHT;
    }
    height.clamp(MINI_WINDOW_MIN_HEIGHT, MINI_WINDOW_MAX_HEIGHT)
}

fn compute_mini_bottom_right_pos(
    monitor_pos_x: f64,
    monitor_pos_y: f64,
    monitor_w: f64,
    monitor_h: f64,
    scale: f64,
    win_w_logical: f64,
    win_h_logical: f64,
) -> (i32, i32) {
    let safe_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let win_w_phys = win_w_logical * safe_scale;
    let win_h_phys = win_h_logical * safe_scale;
    let margin_x = MINI_WINDOW_MARGIN_X * safe_scale;
    let margin_y = MINI_WINDOW_MARGIN_Y * safe_scale;
    let x = (monitor_pos_x + monitor_w - win_w_phys - margin_x).max(monitor_pos_x);
    let y = (monitor_pos_y + monitor_h - win_h_phys - margin_y).max(monitor_pos_y);
    (x.round() as i32, y.round() as i32)
}

#[tauri::command]
fn take_pending_handoffs(
    queue: State<'_, Arc<PendingHandoffQueue>>,
) -> Vec<BrowserHandoffEvent> {
    queue.mark_ready_and_drain()
}

#[tauri::command]
fn get_compact_handoff_mode(prefs: State<'_, Arc<MiniWindowPrefs>>) -> bool {
    prefs.is_compact_handoff()
}

#[tauri::command]
fn set_compact_handoff_mode(
    prefs: State<'_, Arc<MiniWindowPrefs>>,
    enabled: bool,
) -> Result<(), DownloadError> {
    prefs.set_compact_handoff(enabled);
    Ok(())
}

#[tauri::command]
fn show_mini_window(app: AppHandle) -> Result<(), DownloadError> {
    position_and_show_mini_window(&app);
    Ok(())
}

#[tauri::command]
fn hide_mini_window(app: AppHandle) -> Result<(), DownloadError> {
    if let Some(win) = app.get_webview_window("mini") {
        let _ = win.hide();
    }
    Ok(())
}

#[tauri::command]
fn resize_mini_window(app: AppHandle, height: f64) -> Result<(), DownloadError> {
    let Some(win) = app.get_webview_window("mini") else {
        return Ok(());
    };
    let clamped_h = clamp_mini_window_height(height);
    let scale = win.scale_factor().unwrap_or(1.0);
    let prev_pos = win.outer_position().ok();
    let prev_size = win.outer_size().ok();

    let _ = win.set_size(Size::Logical(LogicalSize::new(MINI_WINDOW_WIDTH, clamped_h)));

    // Keep the bottom edge anchored smoothly when cards appear or disappear.
    if let (Some(pos), Some(old_size)) = (prev_pos, prev_size) {
        let new_h_phys = (clamped_h * scale).round() as i32;
        let old_h_phys = old_size.height as i32;
        let delta_y = old_h_phys - new_h_phys;
        if delta_y != 0 {
            let min_y = win
                .current_monitor()
                .ok()
                .flatten()
                .map(|m| m.position().y + (12.0 * scale).round() as i32)
                .unwrap_or(0);
            let next_y = (pos.y + delta_y).max(min_y);
            let _ = win.set_position(Position::Physical(PhysicalPosition::new(pos.x, next_y)));
        }
    }

    Ok(())
}

#[tauri::command]
fn set_mini_always_on_top(app: AppHandle, pinned: bool) -> Result<(), DownloadError> {
    if let Some(win) = app.get_webview_window("mini") {
        let _ = win.set_always_on_top(pinned);
    }
    Ok(())
}

#[tauri::command]
fn open_main_from_mini(app: AppHandle) -> Result<(), DownloadError> {
    if let Some(mini) = app.get_webview_window("mini") {
        let _ = mini.hide();
    }
    show_main_window(&app);
    Ok(())
}

#[tauri::command]
fn get_engine_settings(state: State<'_, DownloadManagerState>) -> EngineSettings {
    EngineSettings {
        speed_limit_bps: state.limiter().limit_bps(),
        max_concurrent: state.concurrency().max_concurrent(),
    }
}

#[tauri::command]
async fn set_speed_limit(
    state: State<'_, DownloadManagerState>,
    bytes_per_sec: u64,
) -> Result<(), DownloadError> {
    state.limiter().set_limit_bps(bytes_per_sec).await;
    Ok(())
}

#[tauri::command]
fn set_max_concurrent_downloads(state: State<'_, DownloadManagerState>, max_concurrent: usize) {
    state.concurrency().set_max_concurrent(max_concurrent);
}

#[tauri::command]
fn get_proxy_url(state: State<'_, DownloadManagerState>) -> Option<String> {
    state.proxy_url()
}

#[tauri::command]
fn set_proxy_url(
    state: State<'_, DownloadManagerState>,
    proxy_url: Option<String>,
) -> Result<Option<String>, DownloadError> {
    state.set_proxy_url(proxy_url)
}

#[tauri::command]
fn get_autostart_enabled() -> Result<bool, DownloadError> {
    autostart::is_autostart_enabled()
}

#[tauri::command]
fn set_autostart_enabled(enabled: bool) -> Result<bool, DownloadError> {
    autostart::set_autostart_enabled(enabled)
}

#[tauri::command]
async fn force_start_download(
    state: State<'_, DownloadManagerState>,
    download_id: String,
) -> Result<(), DownloadError> {
    state.force_start_download(&download_id).await
}

#[tauri::command]
async fn get_ytdlp_version(app: AppHandle) -> Result<String, DownloadError> {
    engine_get_ytdlp_version(&app).await
}

#[tauri::command]
async fn update_ytdlp(app: AppHandle) -> Result<String, DownloadError> {
    engine_update_ytdlp(&app).await
}

fn validate_chromium_extension_id(raw: &str) -> Result<String, DownloadError> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.len() == 32 && trimmed.bytes().all(|b| (b'a'..=b'p').contains(&b)) {
        Ok(trimmed)
    } else {
        Err(DownloadError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Invalid Extension ID: expected 32 lowercase letters (a-p) from chrome://extensions",
        )))
    }
}

fn build_native_host_manifests(host_path: &Path, extension_id: &str) -> (String, String) {
    let host_str = host_path.to_string_lossy().into_owned();
    let chromium = serde_json::json!({
        "name": "com.splicedm.host",
        "description": "SpliceDM Native Messaging Host",
        "path": host_str,
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{extension_id}/")]
    });
    let firefox = serde_json::json!({
        "name": "com.splicedm.host",
        "description": "SpliceDM Native Messaging Host",
        "path": host_path.to_string_lossy().into_owned(),
        "type": "stdio",
        "allowed_extensions": ["splicedm@splicedm.app"]
    });
    (
        serde_json::to_string_pretty(&chromium).unwrap_or_default(),
        serde_json::to_string_pretty(&firefox).unwrap_or_default(),
    )
}

fn resolve_splicedm_host_binary() -> Result<PathBuf, DownloadError> {
    let exe_dir = std::env::current_exe()?
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            DownloadError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Could not determine application executable directory",
            ))
        })?;
    let candidates: &[&str] = if cfg!(target_os = "windows") {
        &["splicedm-native-host.exe", "splicedm-host.exe"]
    } else {
        &["splicedm-native-host", "splicedm-host"]
    };
    for bin_name in candidates {
        let direct = exe_dir.join(bin_name);
        if direct.exists() {
            return Ok(direct);
        }
    }

    if let Ok(entries) = std::fs::read_dir(&exe_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if (name_str.starts_with("splicedm-native-host")
                || name_str.starts_with("splicedm-host"))
                && entry.path().is_file()
            {
                return Ok(entry.path());
            }
        }
    }

    Err(DownloadError::Io(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        format!(
            "Native host binary not found in {}",
            exe_dir.display()
        ),
    )))
}

#[tauri::command]
fn register_native_host(app: AppHandle, extension_id: String) -> Result<String, DownloadError> {
    let ext_id = validate_chromium_extension_id(&extension_id)?;
    let host_bin = resolve_splicedm_host_binary()?;
    let (chromium_json, firefox_json) = build_native_host_manifests(&host_bin, &ext_id);

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let base_dir = app
            .path()
            .app_local_data_dir()
            .or_else(|_| app.path().app_data_dir())
            .map_err(|_| DownloadError::NoSystemDir("app_data_dir"))?;
        let manifest_dir = base_dir.join("native-messaging");
        std::fs::create_dir_all(&manifest_dir)?;

        let chromium_path = manifest_dir.join("com.splicedm.host.chromium.json");
        let firefox_path = manifest_dir.join("com.splicedm.host.firefox.json");
        std::fs::write(&chromium_path, chromium_json)?;
        std::fs::write(&firefox_path, firefox_json)?;

        let targets = [
            (
                "HKCU\\Software\\Google\\Chrome\\NativeMessagingHosts\\com.splicedm.host",
                &chromium_path,
            ),
            (
                "HKCU\\Software\\Microsoft\\Edge\\NativeMessagingHosts\\com.splicedm.host",
                &chromium_path,
            ),
            (
                "HKCU\\Software\\BraveSoftware\\Brave-Browser\\NativeMessagingHosts\\com.splicedm.host",
                &chromium_path,
            ),
            (
                "HKCU\\Software\\Vivaldi\\NativeMessagingHosts\\com.splicedm.host",
                &chromium_path,
            ),
            (
                "HKCU\\Software\\Mozilla\\NativeMessagingHosts\\com.splicedm.host",
                &firefox_path,
            ),
        ];

        for (reg_key, manifest_path) in targets {
            let status = std::process::Command::new("reg")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "add",
                    reg_key,
                    "/ve",
                    "/t",
                    "REG_SZ",
                    "/d",
                    &manifest_path.to_string_lossy(),
                    "/f",
                ])
                .status()?;
            if !status.success() {
                return Err(DownloadError::Io(std::io::Error::other(format!(
                    "Failed to write registry key {reg_key}"
                ))));
            }
        }

        Ok("Registered for Chrome, Edge, Brave, Vivaldi & Firefox. Reload the extension to connect."
            .to_owned())
    }

    #[cfg(target_os = "macos")]
    {
        let _ = &app;
        // Strip macOS Gatekeeper quarantine from the bundled native host binary so Chrome can launch it.
        let _ = std::process::Command::new("/usr/bin/xattr")
            .args(["-d", "com.apple.quarantine"])
            .arg(&host_bin)
            .status();

        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or(DownloadError::NoSystemDir("HOME"))?;
        let app_support = home.join("Library/Application Support");
        let chromium_dirs = [
            app_support.join("Google/Chrome/NativeMessagingHosts"),
            app_support.join("Microsoft Edge/NativeMessagingHosts"),
            app_support.join("Chromium/NativeMessagingHosts"),
            app_support.join("BraveSoftware/Brave-Browser/NativeMessagingHosts"),
            app_support.join("Vivaldi/NativeMessagingHosts"),
            app_support.join("Arc/User Data/NativeMessagingHosts"),
        ];
        for dir in chromium_dirs {
            std::fs::create_dir_all(&dir)?;
            std::fs::write(dir.join("com.splicedm.host.json"), &chromium_json)?;
        }
        let ff_dir = app_support.join("Mozilla/NativeMessagingHosts");
        std::fs::create_dir_all(&ff_dir)?;
        std::fs::write(ff_dir.join("com.splicedm.host.json"), &firefox_json)?;
        Ok("Registered for Chrome, Edge, Brave, Vivaldi, Arc & Firefox. Reload the extension."
            .to_owned())
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let _ = &app;
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or(DownloadError::NoSystemDir("HOME"))?;
        let config_dir = home.join(".config");
        let chromium_dirs = [
            config_dir.join("google-chrome/NativeMessagingHosts"),
            config_dir.join("microsoft-edge/NativeMessagingHosts"),
            config_dir.join("chromium/NativeMessagingHosts"),
            config_dir.join("BraveSoftware/Brave-Browser/NativeMessagingHosts"),
            config_dir.join("vivaldi/NativeMessagingHosts"),
        ];
        for dir in chromium_dirs {
            std::fs::create_dir_all(&dir)?;
            std::fs::write(dir.join("com.splicedm.host.json"), &chromium_json)?;
        }
        let ff_dir = home.join(".mozilla/native-messaging-hosts");
        std::fs::create_dir_all(&ff_dir)?;
        std::fs::write(ff_dir.join("com.splicedm.host.json"), &firefox_json)?;
        Ok("Registered for Chrome, Edge, Chromium, Brave, Vivaldi & Firefox. Reload the extension."
            .to_owned())
    }
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), DownloadError> {
    let trimmed = url.trim();
    let parsed = url::Url::parse(trimmed).map_err(|err| DownloadError::InvalidUrl {
        url: trimmed.to_owned(),
        reason: err.to_string(),
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(DownloadError::UnsupportedScheme {
            scheme: parsed.scheme().to_owned(),
        });
    }

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(parsed.as_str())
            .spawn()?;
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(parsed.as_str())
            .spawn()?;
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(parsed.as_str())
            .spawn()?;
    }

    Ok(())
}

#[tauri::command]
fn open_file(path: String) -> Result<(), DownloadError> {
    let target = PathBuf::from(path.trim());
    if !target.exists() {
        return Err(DownloadError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("File not found on disk: {}", target.display()),
        )));
    }

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer").arg(&target).spawn()?;
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(&target).spawn()?;
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open").arg(&target).spawn()?;
    }

    Ok(())
}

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

fn compute_sha256_path(path: &Path) -> Result<String, DownloadError> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];

    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }

    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

#[tauri::command]
async fn compute_file_sha256(path: String) -> Result<String, DownloadError> {
    let target = PathBuf::from(path.trim());
    tokio::task::spawn_blocking(move || compute_sha256_path(&target))
        .await
        .map_err(|err| DownloadError::TaskJoin(err.to_string()))?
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
fn is_playlist_url(url: String) -> bool {
    media_is_playlist_url(&url)
}

#[tauri::command]
async fn inspect_playlist(
    app: AppHandle,
    state: State<'_, DownloadManagerState>,
    url: String,
    headers: Option<RequestHeaders>,
) -> Result<PlaylistInfo, DownloadError> {
    let req_headers = headers.unwrap_or_default();
    let proxy = state.proxy_url();
    engine_inspect_playlist(&app, &url, &req_headers, proxy.as_deref()).await
}

#[tauri::command]
async fn inspect_media_formats(
    app: AppHandle,
    state: State<'_, DownloadManagerState>,
    url: String,
    headers: Option<RequestHeaders>,
) -> Result<MediaInfo, DownloadError> {
    let req_headers = headers.unwrap_or_default();
    let proxy = state.proxy_url();
    engine_inspect_media_formats(&app, &url, &req_headers, proxy.as_deref()).await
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
    embed_subtitles: Option<bool>,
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

    let mut control_rx = state.register_download(id.clone()).await?;

    let (progress_tx, mut progress_rx) = mpsc::channel::<MediaDownloadEvent>(128);
    let forwarder = tokio::spawn(async move {
        while let Some(event) = progress_rx.recv().await {
            if on_event.send(event).is_err() {
                break;
            }
        }
    });

    let concurrency = state.concurrency();
    let permit = match concurrency.try_acquire().await {
        Some(p) => p,
        None => {
            let queued_title = title
                .clone()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| "Media stream".to_owned());
            let _ = progress_tx
                .send(MediaDownloadEvent::Queued {
                    download_id: id.clone(),
                    url: url.clone(),
                    title: queued_title,
                })
                .await;
            match concurrency.acquire_or_stop(&id, &mut control_rx).await {
                Ok(p) => p,
                Err(err) => {
                    if matches!(err, DownloadError::Cancelled) {
                        let _ = progress_tx
                            .send(MediaDownloadEvent::Cancelled {
                                download_id: id.clone(),
                            })
                            .await;
                    }
                    drop(progress_tx);
                    let _ = forwarder.await;
                    state.unregister_download(&id).await;
                    return Err(err);
                }
            }
        }
    };

    let result = engine_download_media_stream(
        &app,
        state.db(),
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
            embed_subtitles: embed_subtitles.unwrap_or(false),
            limit_bps: state.limiter().limit_bps(),
            proxy_url: state.proxy_url(),
        },
        progress_tx,
        control_rx,
    )
    .await;

    drop(permit);
    let _ = forwarder.await;
    state.unregister_download(&id).await;

    result
}

#[tauri::command]
async fn resume_media_download(
    app: AppHandle,
    state: State<'_, DownloadManagerState>,
    download_id: String,
    on_event: Channel<MediaDownloadEvent>,
) -> Result<MediaDownloadResult, DownloadError> {
    let mut control_rx = state.register_download(download_id.clone()).await?;

    let (progress_tx, mut progress_rx) = mpsc::channel::<MediaDownloadEvent>(128);
    let forwarder = tokio::spawn(async move {
        while let Some(event) = progress_rx.recv().await {
            if on_event.send(event).is_err() {
                break;
            }
        }
    });

    let concurrency = state.concurrency();
    let permit = match concurrency.try_acquire().await {
        Some(p) => p,
        None => {
            let (queued_url, queued_title) = state
                .db()
                .get_download(download_id.clone())
                .await
                .ok()
                .flatten()
                .map(|r| (r.url, r.file_name))
                .unwrap_or_else(|| (String::new(), "Media stream".to_owned()));
            let _ = progress_tx
                .send(MediaDownloadEvent::Queued {
                    download_id: download_id.clone(),
                    url: queued_url,
                    title: queued_title,
                })
                .await;
            match concurrency.acquire_or_stop(&download_id, &mut control_rx).await {
                Ok(p) => p,
                Err(err) => {
                    if matches!(err, DownloadError::Cancelled) {
                        let _ = progress_tx
                            .send(MediaDownloadEvent::Cancelled {
                                download_id: download_id.clone(),
                            })
                            .await;
                    }
                    drop(progress_tx);
                    let _ = forwarder.await;
                    state.unregister_download(&download_id).await;
                    return Err(err);
                }
            }
        }
    };

    let result = engine_resume_media_download(
        &app,
        state.db(),
        download_id.clone(),
        state.limiter().limit_bps(),
        state.proxy_url(),
        progress_tx,
        control_rx,
    )
    .await;

    drop(permit);
    let _ = forwarder.await;
    state.unregister_download(&download_id).await;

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

    let mut control_rx = state.register_download(id.clone()).await?;
    let refresher: Arc<dyn CredentialRefresher> = bridge.broker();

    let (progress_tx, mut progress_rx) = mpsc::channel::<DownloadEvent>(128);
    let forwarder = tokio::spawn(async move {
        while let Some(event) = progress_rx.recv().await {
            if on_event.send(event).is_err() {
                break;
            }
        }
    });

    let concurrency = state.concurrency();
    let permit = match concurrency.try_acquire().await {
        Some(p) => p,
        None => {
            let _ = progress_tx
                .send(DownloadEvent::Queued {
                    download_id: id.clone(),
                    url: url.clone(),
                })
                .await;
            match concurrency.acquire_or_stop(&id, &mut control_rx).await {
                Ok(p) => p,
                Err(err) => {
                    if matches!(err, DownloadError::Cancelled) {
                        let _ = progress_tx
                            .send(DownloadEvent::Cancelled {
                                download_id: id.clone(),
                            })
                            .await;
                    }
                    drop(progress_tx);
                    let _ = forwarder.await;
                    state.unregister_download(&id).await;
                    return Err(err);
                }
            }
        }
    };

    let client = state.client();
    let result = download_file(
        &client,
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
        state.limiter(),
    )
    .await;

    drop(permit);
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
    let mut control_rx = state.register_download(download_id.clone()).await?;
    let refresher: Arc<dyn CredentialRefresher> = bridge.broker();

    let (progress_tx, mut progress_rx) = mpsc::channel::<DownloadEvent>(128);
    let forwarder = tokio::spawn(async move {
        while let Some(event) = progress_rx.recv().await {
            if on_event.send(event).is_err() {
                break;
            }
        }
    });

    let concurrency = state.concurrency();
    let permit = match concurrency.try_acquire().await {
        Some(p) => p,
        None => {
            let queued_url = state
                .db()
                .get_download(download_id.clone())
                .await
                .ok()
                .flatten()
                .map(|r| r.url)
                .unwrap_or_default();
            let _ = progress_tx
                .send(DownloadEvent::Queued {
                    download_id: download_id.clone(),
                    url: queued_url,
                })
                .await;
            match concurrency.acquire_or_stop(&download_id, &mut control_rx).await {
                Ok(p) => p,
                Err(err) => {
                    if matches!(err, DownloadError::Cancelled) {
                        let _ = progress_tx
                            .send(DownloadEvent::Cancelled {
                                download_id: download_id.clone(),
                            })
                            .await;
                    }
                    drop(progress_tx);
                    let _ = forwarder.await;
                    state.unregister_download(&download_id).await;
                    return Err(err);
                }
            }
        }
    };

    let client = state.client();
    let result = engine_resume_download(
        &client,
        state.db(),
        download_id.clone(),
        progress_tx,
        control_rx,
        Some(refresher),
        state.limiter(),
    )
    .await;

    drop(permit);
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

async fn cleanup_part_path(part_path: &str) {
    let target = Path::new(part_path);
    if target.is_dir() {
        let _ = tokio::fs::remove_dir_all(target).await;
    } else {
        let _ = tokio::fs::remove_file(target).await;
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum PostQueueAction {
    Quit,
    Sleep,
    Shutdown,
}

#[tauri::command]
async fn update_download_url(
    state: State<'_, DownloadManagerState>,
    download_id: String,
    new_url: String,
) -> Result<String, DownloadError> {
    if state.is_active(&download_id).await {
        return Err(DownloadError::AlreadyActive(download_id));
    }

    let trimmed = new_url.trim().to_owned();
    let parsed = url::Url::parse(&trimmed).map_err(|err| DownloadError::InvalidUrl {
        url: trimmed.clone(),
        reason: err.to_string(),
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(DownloadError::UnsupportedScheme {
            scheme: parsed.scheme().to_owned(),
        });
    }

    let record = state
        .db()
        .get_download(download_id.clone())
        .await?
        .ok_or_else(|| DownloadError::NotFound(download_id.clone()))?;

    if record.kind == DownloadKind::Media {
        update_media_resume_meta_url(Path::new(&record.part_path), &trimmed).await;
    }

    state
        .db()
        .update_download_url(download_id, trimmed.clone())
        .await?;
    Ok(trimmed)
}

#[tauri::command]
fn execute_post_queue_action(app: AppHandle, action: PostQueueAction) -> Result<(), DownloadError> {
    match action {
        PostQueueAction::Quit => {
            app.exit(0);
            Ok(())
        }
        PostQueueAction::Sleep => {
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                std::process::Command::new("rundll32.exe")
                    .creation_flags(CREATE_NO_WINDOW)
                    .args(["powrprof.dll,SetSuspendState", "0,1,0"])
                    .spawn()?;
            }
            #[cfg(target_os = "macos")]
            {
                std::process::Command::new("pmset")
                    .arg("sleepnow")
                    .spawn()?;
            }
            #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
            {
                std::process::Command::new("systemctl")
                    .arg("suspend")
                    .spawn()?;
            }
            Ok(())
        }
        PostQueueAction::Shutdown => {
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                std::process::Command::new("shutdown")
                    .creation_flags(CREATE_NO_WINDOW)
                    .args(["/s", "/t", "5"])
                    .spawn()?;
            }
            #[cfg(target_os = "macos")]
            {
                std::process::Command::new("osascript")
                    .args(["-e", "tell app \"System Events\" to shut down"])
                    .spawn()?;
            }
            #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
            {
                std::process::Command::new("systemctl")
                    .arg("poweroff")
                    .spawn()?;
            }
            Ok(())
        }
    }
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
            cleanup_part_path(&record.part_path).await;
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
                    cleanup_part_path(&deleted.part_path).await;
                }
                removed += 1;
            }
        }
    }

    Ok(removed)
}

fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

fn is_main_window_actively_visible(app: &AppHandle) -> bool {
    app.get_webview_window("main")
        .map(|win| {
            let visible = win.is_visible().unwrap_or(false);
            let minimized = win.is_minimized().unwrap_or(false);
            visible && !minimized
        })
        .unwrap_or(false)
}

fn create_mini_window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    if let Some(existing) = app.get_webview_window("mini") {
        return Some(existing);
    }

    let builder = WebviewWindowBuilder::new(
        app,
        "mini",
        WebviewUrl::App("index.html?view=mini".into()),
    )
    .title("SpliceDM — Active Transfers")
    .inner_size(MINI_WINDOW_WIDTH, MINI_WINDOW_DEFAULT_HEIGHT)
    .resizable(false)
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .shadow(true)
    .visible(false);

    builder.build().ok()
}

fn position_and_show_mini_window(app: &AppHandle) {
    let Some(win) = create_mini_window(app) else {
        show_main_window(app);
        return;
    };

    let was_visible = win.is_visible().unwrap_or(false);
    if !was_visible {
        if let Ok(Some(monitor)) = win
            .primary_monitor()
            .or_else(|_| win.current_monitor())
        {
            let scale = monitor.scale_factor();
            let current_h_logical = win
                .outer_size()
                .ok()
                .map(|s| clamp_mini_window_height(s.height as f64 / scale.max(0.1)))
                .unwrap_or(MINI_WINDOW_DEFAULT_HEIGHT);
            let (x, y) = compute_mini_bottom_right_pos(
                monitor.position().x as f64,
                monitor.position().y as f64,
                monitor.size().width as f64,
                monitor.size().height as f64,
                scale,
                MINI_WINDOW_WIDTH,
                current_h_logical,
            );
            let _ = win.set_position(Position::Physical(PhysicalPosition::new(x, y)));
        }
    }

    let _ = win.show();
    let _ = win.unminimize();
}

fn setup_system_tray(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let show_item = MenuItem::with_id(app, "tray-show", "Show SpliceDM", true, None::<&str>)?;
    let mini_item = MenuItem::with_id(
        app,
        "tray-mini",
        "Show Active Transfers",
        true,
        None::<&str>,
    )?;
    let quit_item = MenuItem::with_id(app, "tray-quit", "Quit SpliceDM", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &mini_item, &quit_item])?;

    let mut builder = TrayIconBuilder::with_id("splicedm-tray")
        .tooltip("SpliceDM — Download Manager")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app_handle, event| match event.id.as_ref() {
            "tray-show" => show_main_window(app_handle),
            "tray-mini" => position_and_show_mini_window(app_handle),
            "tray-quit" => app_handle.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    let _tray = builder.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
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
            let host_config_path = data_dir.join(HOST_CONFIG_FILENAME);
            let ui_prefs_path = data_dir.join(UI_PREFS_FILENAME);

            // Persist current executable path so `splicedm-host` can auto-launch SpliceDM
            // when a Chrome download is intercepted while the desktop app is closed.
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::fs::create_dir_all(&data_dir);
                let host_cfg = HostLaunchConfig {
                    exe_path: exe.to_string_lossy().into_owned(),
                };
                if let Ok(json) = serde_json::to_string_pretty(&host_cfg) {
                    let _ = std::fs::write(&host_config_path, json);
                }
            }

            let manager_state = DownloadManagerState::new(&db_path)
                .map_err(|err| Box::new(err) as Box<dyn std::error::Error>)?;
            app.manage(manager_state);

            let handoff_queue = Arc::new(PendingHandoffQueue::new());
            app.manage(Arc::clone(&handoff_queue));

            let mini_prefs = Arc::new(MiniWindowPrefs::load(ui_prefs_path));
            app.manage(Arc::clone(&mini_prefs));

            let (handoff_tx, mut handoff_rx) = mpsc::channel::<BrowserHandoffEvent>(64);
            let (bridge_server, mut extension_conn_rx) =
                tauri::async_runtime::block_on(BridgeServer::start(bridge_config_path, handoff_tx))
                    .map_err(|err| Box::new(err) as Box<dyn std::error::Error>)?;
            app.manage(bridge_server);

            setup_system_tray(app)?;

            // Once an official Chrome Web Store Extension ID is configured, auto-register the
            // native messaging host quietly on startup so browser handoffs work out of the box.
            if let Some(ext_id) = OFFICIAL_CHROME_EXTENSION_ID {
                let app_for_reg = app.handle().clone();
                let ext_id_owned = ext_id.to_owned();
                tauri::async_runtime::spawn_blocking(move || {
                    let _ = register_native_host(app_for_reg, ext_id_owned);
                });
            }

            // Pre-create the hidden compact floating mini-window so browser handoffs appear instantly.
            let _ = create_mini_window(app.handle());

            // When auto-launched at OS boot or by the native host with `--minimized`,
            // keep the main library window hidden in the system tray.
            if std::env::args().any(|arg| arg == "--minimized") {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.hide();
                }
            }

            let handle_for_handoff = app.handle().clone();
            let queue_for_handoff = Arc::clone(&handoff_queue);
            let prefs_for_handoff = Arc::clone(&mini_prefs);
            tauri::async_runtime::spawn(async move {
                while let Some(event) = handoff_rx.recv().await {
                    if queue_for_handoff.push_or_ready(event.clone()) {
                        let _ = handle_for_handoff.emit("browser-handoff", &event);
                    }
                    if is_main_window_actively_visible(&handle_for_handoff) {
                        show_main_window(&handle_for_handoff);
                    } else if prefs_for_handoff.is_compact_handoff() {
                        position_and_show_mini_window(&handle_for_handoff);
                    } else {
                        show_main_window(&handle_for_handoff);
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
        .on_window_event(|window, event| {
            // Keep active transfers and the Chrome bridge alive in the system tray on close.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_default_download_dir,
            get_engine_settings,
            check_github_latest_release,
            get_diagnostics_summary,
            set_speed_limit,
            set_max_concurrent_downloads,
            get_proxy_url,
            set_proxy_url,
            get_autostart_enabled,
            set_autostart_enabled,
            force_start_download,
            get_ytdlp_version,
            update_ytdlp,
            register_native_host,
            open_external_url,
            open_file,
            reveal_in_folder,
            compute_file_sha256,
            get_bridge_status,
            take_pending_handoffs,
            get_compact_handoff_mode,
            set_compact_handoff_mode,
            show_mini_window,
            hide_mini_window,
            resize_mini_window,
            set_mini_always_on_top,
            open_main_from_mini,
            detect_stream_url,
            is_playlist_url,
            inspect_playlist,
            inspect_media_formats,
            download_media_stream,
            resume_media_download,
            list_downloads,
            start_download,
            resume_download,
            pause_download,
            cancel_download,
            update_download_url,
            execute_post_queue_action,
            delete_download,
            clear_finished_downloads
        ])
        .run(tauri::generate_context!());

    if let Err(err) = app {
        eprintln!("Failed to run SpliceDM Tauri application: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_sha256_digest_accurately() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;

        // Canonical NIST FIPS 180-4 test vectors.
        let abc_path = dir.path().join("abc.txt");
        std::fs::write(&abc_path, b"abc")?;
        assert_eq!(
            compute_sha256_path(&abc_path)?,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        let empty_path = dir.path().join("empty.bin");
        std::fs::write(&empty_path, b"")?;
        assert_eq!(
            compute_sha256_path(&empty_path)?,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        Ok(())
    }

    #[test]
    fn validates_extension_id_and_builds_native_manifests() -> Result<(), Box<dyn std::error::Error>>
    {
        let valid_id = "nlainbdeimpdoacbbdgjfamooghpopoi";
        assert_eq!(validate_chromium_extension_id(valid_id)?, valid_id);
        assert!(validate_chromium_extension_id("short").is_err());
        assert!(validate_chromium_extension_id("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz").is_err());

        let (chromium, firefox) =
            build_native_host_manifests(Path::new("/opt/splicedm/splicedm-host"), valid_id);
        assert!(chromium.contains("chrome-extension://nlainbdeimpdoacbbdgjfamooghpopoi/"));
        assert!(chromium.contains("\"com.splicedm.host\""));
        assert!(firefox.contains("\"splicedm@splicedm.app\""));
        Ok(())
    }

    #[test]
    fn buffers_cold_start_handoffs_until_frontend_ready() {
        let queue = PendingHandoffQueue::new();
        let ev1 = BrowserHandoffEvent {
            handoff_id: "h1".to_owned(),
            url: "https://cdn.example.com/master.m3u8".to_owned(),
            filename: None,
            headers: RequestHeaders::default(),
            tab_url: Some("https://site.example/watch".to_owned()),
            tab_title: Some("Movie".to_owned()),
            is_media_stream: true,
        };
        let ev2 = BrowserHandoffEvent {
            handoff_id: "h2".to_owned(),
            url: "https://cdn.example.com/file.zip".to_owned(),
            filename: Some("file.zip".to_owned()),
            headers: RequestHeaders::default(),
            tab_url: None,
            tab_title: None,
            is_media_stream: false,
        };

        // Before frontend mounts, handoffs are buffered rather than emitted into the void.
        assert!(!queue.push_or_ready(ev1.clone()));
        assert!(!queue.push_or_ready(ev2.clone()));

        let drained = queue.mark_ready_and_drain();
        assert_eq!(drained.len(), 2);
        assert_eq!(drained[0].handoff_id, "h1");
        assert_eq!(drained[1].handoff_id, "h2");

        // Subsequent calls drain empty and new handoffs emit live immediately.
        assert!(queue.mark_ready_and_drain().is_empty());
        assert!(queue.push_or_ready(ev1));
    }

    #[test]
    fn clamps_mini_window_geometry_and_persists_compact_pref()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(clamp_mini_window_height(40.0), MINI_WINDOW_MIN_HEIGHT);
        assert_eq!(clamp_mini_window_height(999.0), MINI_WINDOW_MAX_HEIGHT);
        assert_eq!(clamp_mini_window_height(f64::NAN), MINI_WINDOW_DEFAULT_HEIGHT);
        assert_eq!(clamp_mini_window_height(260.0), 260.0);

        let (x, y) =
            compute_mini_bottom_right_pos(0.0, 0.0, 1920.0, 1080.0, 1.0, MINI_WINDOW_WIDTH, 220.0);
        assert_eq!(x, (1920.0 - MINI_WINDOW_WIDTH - MINI_WINDOW_MARGIN_X) as i32);
        assert_eq!(y, (1080.0 - 220.0 - MINI_WINDOW_MARGIN_Y) as i32);

        let dir = tempfile::tempdir()?;
        let prefs_path = dir.path().join(UI_PREFS_FILENAME);
        let prefs = MiniWindowPrefs::load(prefs_path.clone());
        assert!(prefs.is_compact_handoff());

        prefs.set_compact_handoff(false);
        assert!(!prefs.is_compact_handoff());

        let reloaded = MiniWindowPrefs::load(prefs_path);
        assert!(!reloaded.is_compact_handoff());
        Ok(())
    }

    #[test]
    fn compares_semver_versions_accurately() {
        assert!(is_newer_semver("0.6.0", "0.6.1"));
        assert!(is_newer_semver("0.6.0", "v0.7.0"));
        assert!(is_newer_semver("0.6.9", "1.0.0"));
        assert!(!is_newer_semver("0.6.0", "0.6.0"));
        assert!(!is_newer_semver("0.6.1", "0.6.0"));
        assert!(!is_newer_semver("1.0.0", "0.9.9"));
        assert!(!is_newer_semver("0.6.0", "invalid"));
    }
}
