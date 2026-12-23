use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tauri_plugin_shell::process::CommandEvent;
use tauri_plugin_shell::ShellExt;
use tokio::fs;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command as TokioCommand;
use tokio::sync::{mpsc, watch, Mutex as AsyncMutex};
use url::Url;

use crate::categories::{classify_file, resolve_target_dir, FileCategory};
use crate::db::{now_epoch_ms, DownloadDb, DownloadKind, DownloadRecord, PersistedStatus};
use crate::downloader::{resolve_unique_path, sanitize_filename};
use crate::error::DownloadError;
use crate::protocol::RequestHeaders;
use crate::state::ControlSignal;

const PROGRESS_MARKER: &str = "SPLICEDM_PROGRESS|";
const MEDIA_META_FILENAME: &str = "splicedm_media_meta.json";

static MACOS_YTDLP_UNQUARANTINED: AtomicBool = AtomicBool::new(false);
static MACOS_FFMPEG_UNQUARANTINED: AtomicBool = AtomicBool::new(false);
static DETECTED_JS_RUNTIMES: OnceLock<Vec<String>> = OnceLock::new();
static LAST_AUTO_YTDLP_UPDATE_SECS: AtomicI64 = AtomicI64::new(0);
static AUTO_YTDLP_UPDATE_LOCK: OnceLock<AsyncMutex<()>> = OnceLock::new();

const AUTO_YTDLP_UPDATE_COOLDOWN_SECS: i64 = 6 * 60 * 60; // 6 hours

fn find_executable_in_dirs(bin_names: &[&str], extra_dirs: &[PathBuf]) -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in bin_names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    for dir in extra_dirs {
        for name in bin_names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Discovers installed JavaScript runtimes (`deno`, `node`, `bun`, `quickjs`) once per session
/// so `yt-dlp` can solve YouTube JS challenges and unlock full VP9/AV1/Opus/4K formats even
/// when launched from a GUI environment with a minimal `PATH`.
fn detect_js_runtime_specs() -> &'static [String] {
    DETECTED_JS_RUNTIMES.get_or_init(|| {
        let mut extra_dirs: Vec<PathBuf> = Vec::new();
        #[cfg(target_os = "windows")]
        {
            if let Some(pf) = std::env::var_os("ProgramFiles") {
                extra_dirs.push(PathBuf::from(pf).join("nodejs"));
            }
            if let Some(profile) = std::env::var_os("USERPROFILE") {
                let home = PathBuf::from(profile);
                extra_dirs.push(home.join(".deno").join("bin"));
                extra_dirs.push(home.join(".bun").join("bin"));
            }
            if let Some(local) = std::env::var_os("LOCALAPPDATA") {
                extra_dirs.push(PathBuf::from(local).join("Programs").join("nodejs"));
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            extra_dirs.push(PathBuf::from("/opt/homebrew/bin"));
            extra_dirs.push(PathBuf::from("/usr/local/bin"));
            if let Some(home) = std::env::var_os("HOME") {
                let h = PathBuf::from(home);
                extra_dirs.push(h.join(".deno/bin"));
                extra_dirs.push(h.join(".bun/bin"));
                extra_dirs.push(h.join(".volta/bin"));
            }
        }

        let probes: &[(&str, &[&str])] = if cfg!(target_os = "windows") {
            &[
                ("deno", &["deno.exe"]),
                ("node", &["node.exe"]),
                ("bun", &["bun.exe"]),
                ("quickjs", &["qjs.exe", "quickjs.exe"]),
            ]
        } else {
            &[
                ("deno", &["deno"]),
                ("node", &["node"]),
                ("bun", &["bun"]),
                ("quickjs", &["qjs", "quickjs"]),
            ]
        };

        let mut specs = Vec::new();
        for (runtime_id, bin_names) in probes {
            if let Some(path) = find_executable_in_dirs(bin_names, &extra_dirs) {
                specs.push(format!("{runtime_id}:{}", path.to_string_lossy()));
            }
        }
        specs
    })
}

fn append_js_runtime_args(args: &mut Vec<String>, specs: &[String]) {
    for spec in specs {
        args.push("--js-runtimes".to_owned());
        args.push(spec.clone());
    }
}

fn is_likely_stale_ytdlp_error(err: &DownloadError) -> bool {
    match err {
        DownloadError::Sidecar {
            binary: "yt-dlp",
            message,
        } => {
            let lower = message.to_ascii_lowercase();
            lower.contains("this video is not available")
                || lower.contains("unable to extract")
                || lower.contains("requested format is not available")
                || lower.contains("n challenge")
                || lower.contains("signature extraction failed")
                || lower.contains("sign in to confirm")
        }
        _ => false,
    }
}

fn ytdlp_update_changed_version(summary: &str) -> bool {
    let lower = summary.to_ascii_lowercase();
    !lower.contains("up to date") && !lower.contains("up-to-date")
}

/// Self-healing fallback: when YouTube extraction fails with a stale-extractor error,
/// runs `yt-dlp -U` at most once every 6 hours and returns `true` only if a newer
/// `yt-dlp` release was actually installed so the caller can transparently retry.
async fn try_auto_update_ytdlp(app: &AppHandle) -> bool {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let last = LAST_AUTO_YTDLP_UPDATE_SECS.load(Ordering::Relaxed);
    if now_secs > 0 && last > 0 && now_secs.saturating_sub(last) < AUTO_YTDLP_UPDATE_COOLDOWN_SECS {
        return false;
    }

    let lock = AUTO_YTDLP_UPDATE_LOCK.get_or_init(|| AsyncMutex::new(()));
    let _guard = lock.lock().await;

    // Re-check cooldown after acquiring the lock so concurrent tabs don't double-update.
    let recheck = LAST_AUTO_YTDLP_UPDATE_SECS.load(Ordering::Relaxed);
    if now_secs > 0
        && recheck > 0
        && now_secs.saturating_sub(recheck) < AUTO_YTDLP_UPDATE_COOLDOWN_SECS
    {
        return false;
    }
    LAST_AUTO_YTDLP_UPDATE_SECS.store(now_secs, Ordering::Relaxed);

    match update_ytdlp(app).await {
        Ok(summary) => ytdlp_update_changed_version(&summary),
        Err(_) => false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct MediaResumeMeta {
    url: String,
    output_dir: String,
    format_id: String,
    audio_format_id: Option<String>,
    needs_audio_merge: bool,
    title: Option<String>,
    preferred_ext: Option<String>,
    is_audio_only: bool,
    organize_by_category: bool,
    embed_subtitles: bool,
}

#[derive(Debug, Default, Clone, Copy)]
struct MediaProgressSnapshot {
    bytes_downloaded: u64,
    total_bytes: Option<u64>,
}

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn new_tokio_command(program: &Path) -> TokioCommand {
    let mut cmd = TokioCommand::new(program);
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

#[cfg(target_os = "macos")]
async fn clear_macos_quarantine(path: &Path) {
    let _ = TokioCommand::new("/usr/bin/xattr")
        .args(["-d", "com.apple.quarantine"])
        .arg(path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
}

#[cfg(not(target_os = "macos"))]
async fn clear_macos_quarantine(_path: &Path) {}

/// Copies a binary using raw byte I/O (never preserving macOS extended attributes such as
/// `com.apple.quarantine`, which causes Gatekeeper to flag PyInstaller's `Python.framework`
/// inside `yt-dlp_macos` as "damaged").
async fn copy_binary_without_xattrs(src: &Path, dst: &Path) -> std::io::Result<()> {
    let mut reader = fs::File::open(src).await?;
    let tmp_path = dst.with_extension("tmp");
    let mut writer = fs::File::create(&tmp_path).await?;
    tokio::io::copy(&mut reader, &mut writer).await?;
    writer.sync_all().await?;
    drop(writer);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o755)).await;
    }

    fs::rename(&tmp_path, dst).await?;
    clear_macos_quarantine(dst).await;
    Ok(())
}

/// Resolves a writable `yt-dlp` binary inside `<app_data_dir>/bin/` so `yt-dlp -U`
/// self-updates succeed even when SpliceDM is installed in a read-only directory.
/// Seeds the binary from the bundled sidecar next to the app executable on first use.
async fn resolve_writable_ytdlp(app: &AppHandle) -> Result<PathBuf, DownloadError> {
    let bin_name = if cfg!(target_os = "windows") {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    };

    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|_| DownloadError::NoSystemDir("app_data_dir"))?;
    let bin_dir = data_dir.join("bin");
    let writable_path = bin_dir.join(bin_name);

    if fs::try_exists(&writable_path).await.unwrap_or(false) {
        if !MACOS_YTDLP_UNQUARANTINED.swap(true, Ordering::Relaxed) {
            clear_macos_quarantine(&writable_path).await;
        }
        return Ok(writable_path);
    }

    let bundled = find_bundled_sidecar("yt-dlp", bin_name).ok_or_else(|| DownloadError::Sidecar {
        binary: "yt-dlp",
        message: "Bundled yt-dlp binary not found next to application executable".to_owned(),
    })?;

    if fs::create_dir_all(&bin_dir).await.is_ok()
        && copy_binary_without_xattrs(&bundled, &writable_path).await.is_ok()
    {
        MACOS_YTDLP_UNQUARANTINED.store(true, Ordering::Relaxed);
        return Ok(writable_path);
    }

    // Graceful fallback if app_data_dir is somehow unwritable.
    if !MACOS_YTDLP_UNQUARANTINED.swap(true, Ordering::Relaxed) {
        clear_macos_quarantine(&bundled).await;
    }
    Ok(bundled)
}

fn find_bundled_sidecar(prefix: &str, bin_name: &str) -> Option<PathBuf> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let direct = exe_dir.join(bin_name);
    if direct.exists() {
        return Some(direct);
    }

    let entries = std::fs::read_dir(&exe_dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with(prefix) && entry.path().is_file() {
            return Some(entry.path());
        }
    }
    None
}

/// Returns the installed version string of the writable `yt-dlp` binary (e.g. `"2025.03.31"`).
pub async fn get_ytdlp_version(app: &AppHandle) -> Result<String, DownloadError> {
    let ytdlp = resolve_writable_ytdlp(app).await?;
    let output = new_tokio_command(&ytdlp)
        .arg("--version")
        .output()
        .await
        .map_err(|err| DownloadError::Sidecar {
            binary: "yt-dlp",
            message: err.to_string(),
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(DownloadError::Sidecar {
            binary: "yt-dlp",
            message: if stderr.is_empty() {
                format!("exited with status {:?}", output.status.code())
            } else {
                stderr
            },
        });
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Self-updates the writable `yt-dlp` binary in `<app_data_dir>/bin/` using `yt-dlp -U`.
pub async fn update_ytdlp(app: &AppHandle) -> Result<String, DownloadError> {
    let ytdlp = resolve_writable_ytdlp(app).await?;
    let output = new_tokio_command(&ytdlp)
        .arg("-U")
        .output()
        .await
        .map_err(|err| DownloadError::Sidecar {
            binary: "yt-dlp",
            message: err.to_string(),
        })?;

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();

    if !output.status.success() {
        let detail = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("exited with status {:?}", output.status.code())
        };
        return Err(DownloadError::Sidecar {
            binary: "yt-dlp",
            message: detail,
        });
    }

    clear_macos_quarantine(&ytdlp).await;

    let summary = stdout
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "yt-dlp is up to date".to_owned());

    Ok(summary)
}

/// Category of streaming media URL detected by SpliceDM.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum StreamKind {
    Hls,
    Dash,
    YouTube,
    VideoSite,
}

/// Normalized quality/format entry extracted from `yt-dlp --dump-single-json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MediaFormat {
    pub format_id: String,
    pub ext: String,
    pub resolution: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub filesize_approx: Option<u64>,
    pub tbr_kbps: Option<f64>,
    pub has_video: bool,
    pub has_audio: bool,
    pub needs_audio_merge: bool,
    pub note: Option<String>,
}

/// Metadata and available stream formats returned by `inspect_media_formats`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaInfo {
    pub url: String,
    pub stream_kind: StreamKind,
    pub title: String,
    pub uploader: Option<String>,
    pub duration_secs: Option<f64>,
    pub thumbnail: Option<String>,
    pub formats: Vec<MediaFormat>,
}

/// Single item extracted from `yt-dlp --flat-playlist --dump-single-json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistEntry {
    pub index: usize,
    pub id: String,
    pub title: String,
    pub url: String,
    pub duration_secs: Option<f64>,
    pub uploader: Option<String>,
    pub thumbnail: Option<String>,
}

/// Metadata and entries returned by `inspect_playlist`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistInfo {
    pub url: String,
    pub title: String,
    pub uploader: Option<String>,
    pub entries: Vec<PlaylistEntry>,
}

/// Parameters for downloading (and optionally merging) a media stream via sidecars.
#[derive(Debug, Clone)]
pub struct MediaDownloadRequest {
    pub download_id: String,
    pub url: String,
    pub output_dir: PathBuf,
    pub format_id: String,
    pub audio_format_id: Option<String>,
    pub needs_audio_merge: bool,
    pub title: Option<String>,
    pub preferred_ext: Option<String>,
    pub headers: RequestHeaders,
    pub is_audio_only: bool,
    pub organize_by_category: bool,
    pub embed_subtitles: bool,
    pub limit_bps: u64,
    pub proxy_url: Option<String>,
}

/// Real-time lifecycle and progress events emitted during a sidecar media download.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "event", content = "data")]
pub enum MediaDownloadEvent {
    #[serde(rename_all = "camelCase")]
    Queued {
        download_id: String,
        url: String,
        title: String,
    },
    #[serde(rename_all = "camelCase")]
    Started {
        download_id: String,
        url: String,
        title: String,
        format_id: String,
        needs_audio_merge: bool,
        category: FileCategory,
    },
    #[serde(rename_all = "camelCase")]
    Progress {
        download_id: String,
        stage: String,
        bytes_downloaded: u64,
        total_bytes: Option<u64>,
        speed_bytes_per_sec: f64,
    },
    #[serde(rename_all = "camelCase")]
    Paused {
        download_id: String,
        bytes_downloaded: u64,
        total_bytes: Option<u64>,
    },
    #[serde(rename_all = "camelCase")]
    Merging {
        download_id: String,
        output_file_name: String,
    },
    #[serde(rename_all = "camelCase")]
    Finished {
        download_id: String,
        file_name: String,
        output_path: String,
        category: FileCategory,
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

/// Final summary returned when a sidecar media download & merge completes.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaDownloadResult {
    pub download_id: String,
    pub file_name: String,
    pub output_path: String,
    pub category: FileCategory,
    pub bytes_downloaded: u64,
    pub elapsed_ms: u64,
    pub merged_with_ffmpeg: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct YtDlpProgress {
    pub bytes_downloaded: u64,
    pub total_bytes: Option<u64>,
    pub speed_bytes_per_sec: f64,
}

/// Detects whether a URL points to a streaming manifest (`.m3u8`, `.mpd`) or a
/// known streaming video platform (YouTube, Vimeo, Twitch, etc.).
pub fn detect_stream_url(raw_url: &str) -> Option<StreamKind> {
    let parsed = Url::parse(raw_url.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }

    let path_lower = parsed.path().to_ascii_lowercase();
    if path_lower.ends_with(".m3u8") || path_lower.contains(".m3u8/") {
        return Some(StreamKind::Hls);
    }
    if path_lower.ends_with(".mpd") || path_lower.contains(".mpd/") {
        return Some(StreamKind::Dash);
    }

    // Some CDNs put the manifest name inside a query parameter (e.g., `?file=index.m3u8`).
    if let Some(query) = parsed.query() {
        let query_lower = query.to_ascii_lowercase();
        if query_lower.contains(".m3u8") {
            return Some(StreamKind::Hls);
        }
        if query_lower.contains(".mpd") {
            return Some(StreamKind::Dash);
        }
    }

    let host = parsed.host_str()?.to_ascii_lowercase();
    if host_matches(&host, "youtube.com")
        || host_matches(&host, "youtu.be")
        || host_matches(&host, "youtube-nocookie.com")
    {
        return Some(StreamKind::YouTube);
    }

    const VIDEO_HOSTS: &[&str] = &[
        "vimeo.com",
        "twitch.tv",
        "dailymotion.com",
        "dai.ly",
        "tiktok.com",
        "soundcloud.com",
        "bilibili.com",
        "rumble.com",
    ];

    if VIDEO_HOSTS.iter().any(|domain| host_matches(&host, domain)) {
        return Some(StreamKind::VideoSite);
    }

    None
}

fn host_matches(host: &str, domain: &str) -> bool {
    if host == domain {
        return true;
    }
    host.strip_suffix(domain)
        .is_some_and(|prefix| prefix.ends_with('.'))
}

/// Detects whether a URL points to a multi-item media playlist (YouTube playlist,
/// SoundCloud set, Vimeo showcase/album, etc.).
pub fn is_playlist_url(raw_url: &str) -> bool {
    let Ok(parsed) = Url::parse(raw_url.trim()) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = parsed.host_str().map(|h| h.to_ascii_lowercase()) else {
        return false;
    };
    let path_lower = parsed.path().to_ascii_lowercase();

    if host_matches(&host, "youtube.com") || host_matches(&host, "youtu.be") {
        let has_list_param = parsed
            .query_pairs()
            .any(|(k, v)| k.eq_ignore_ascii_case("list") && !v.trim().is_empty());
        if path_lower.starts_with("/playlist") || has_list_param {
            return true;
        }
    }

    if host_matches(&host, "soundcloud.com") && path_lower.contains("/sets/") {
        return true;
    }

    if host_matches(&host, "vimeo.com")
        && (path_lower.starts_with("/showcase/") || path_lower.starts_with("/album/"))
    {
        return true;
    }

    false
}

/// Runs writable `yt-dlp --flat-playlist --dump-single-json` to enumerate all entries in
/// a playlist quickly without inspecting every video individually.
pub async fn inspect_playlist(
    app: &AppHandle,
    raw_url: &str,
    headers: &RequestHeaders,
    proxy_url: Option<&str>,
) -> Result<PlaylistInfo, DownloadError> {
    let trimmed = raw_url.trim();
    let parsed = Url::parse(trimmed).map_err(|err| DownloadError::InvalidUrl {
        url: trimmed.to_owned(),
        reason: err.to_string(),
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(DownloadError::UnsupportedScheme {
            scheme: parsed.scheme().to_owned(),
        });
    }

    let is_youtube = detect_stream_url(trimmed) == Some(StreamKind::YouTube);
    let clean_headers = headers.sanitized();

    if is_youtube {
        match run_ytdlp_playlist_inspect(app, trimmed, &parsed, None, proxy_url).await {
            Ok(stdout) => return parse_ytdlp_playlist_json(&stdout, trimmed),
            Err(first_err) => {
                if is_likely_stale_ytdlp_error(&first_err) && try_auto_update_ytdlp(app).await {
                    if let Ok(stdout) =
                        run_ytdlp_playlist_inspect(app, trimmed, &parsed, None, proxy_url).await
                    {
                        return parse_ytdlp_playlist_json(&stdout, trimmed);
                    }
                }
                if clean_headers.cookie.is_some() {
                    if let Ok(stdout) = run_ytdlp_playlist_inspect(
                        app,
                        trimmed,
                        &parsed,
                        Some(&clean_headers),
                        proxy_url,
                    )
                    .await
                    {
                        return parse_ytdlp_playlist_json(&stdout, trimmed);
                    }
                }
                return Err(first_err);
            }
        }
    }

    let stdout =
        run_ytdlp_playlist_inspect(app, trimmed, &parsed, Some(&clean_headers), proxy_url).await?;
    parse_ytdlp_playlist_json(&stdout, trimmed)
}

async fn run_ytdlp_playlist_inspect(
    app: &AppHandle,
    trimmed: &str,
    parsed: &Url,
    headers: Option<&RequestHeaders>,
    proxy_url: Option<&str>,
) -> Result<String, DownloadError> {
    let ytdlp = resolve_writable_ytdlp(app).await?;
    let mut args = vec![
        "--flat-playlist".to_owned(),
        "--dump-single-json".to_owned(),
        "--yes-playlist".to_owned(),
        "--no-warnings".to_owned(),
        "--skip-download".to_owned(),
    ];
    append_js_runtime_args(&mut args, detect_js_runtime_specs());

    if let Some(proxy) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--proxy".to_owned());
        args.push(proxy.to_owned());
    }

    let _cookie_guard = if let Some(h) = headers {
        append_ytdlp_header_args(&mut args, parsed, h)?
    } else {
        None
    };
    args.push(trimmed.to_owned());

    let output = new_tokio_command(&ytdlp)
        .args(args)
        .output()
        .await
        .map_err(|err| DownloadError::Sidecar {
            binary: "yt-dlp",
            message: err.to_string(),
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let detail = if stderr.is_empty() {
            format!("exited with status {:?}", output.status.code())
        } else {
            stderr
        };
        return Err(DownloadError::Sidecar {
            binary: "yt-dlp",
            message: detail,
        });
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Runs the bundled `yt-dlp` sidecar with `--dump-single-json` to extract title,
/// metadata, and all downloadable quality formats without downloading media bytes.
pub async fn inspect_media_formats(
    app: &AppHandle,
    raw_url: &str,
    headers: &RequestHeaders,
    proxy_url: Option<&str>,
) -> Result<MediaInfo, DownloadError> {
    let trimmed = raw_url.trim();
    let parsed = Url::parse(trimmed).map_err(|err| DownloadError::InvalidUrl {
        url: trimmed.to_owned(),
        reason: err.to_string(),
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(DownloadError::UnsupportedScheme {
            scheme: parsed.scheme().to_owned(),
        });
    }

    let stream_kind = detect_stream_url(trimmed).unwrap_or(StreamKind::VideoSite);
    let clean_headers = headers.sanitized();

    // For YouTube, passing raw browser User-Agent/cookies disables yt-dlp's default
    // client fallback chain and can trigger PO-token / format-unavailable errors on
    // public videos. Try yt-dlp's native defaults first, and retry with a Netscape
    // cookies file only if YouTube requires sign-in/age-verification.
    if stream_kind == StreamKind::YouTube {
        match run_ytdlp_inspect(app, trimmed, &parsed, None, proxy_url).await {
            Ok(stdout) => return parse_ytdlp_info_json(&stdout, trimmed, stream_kind),
            Err(first_err) => {
                if is_likely_stale_ytdlp_error(&first_err) && try_auto_update_ytdlp(app).await {
                    if let Ok(stdout) =
                        run_ytdlp_inspect(app, trimmed, &parsed, None, proxy_url).await
                    {
                        return parse_ytdlp_info_json(&stdout, trimmed, stream_kind);
                    }
                }
                if clean_headers.cookie.is_some() {
                    if let Ok(stdout) =
                        run_ytdlp_inspect(app, trimmed, &parsed, Some(&clean_headers), proxy_url)
                            .await
                    {
                        return parse_ytdlp_info_json(&stdout, trimmed, stream_kind);
                    }
                }
                return Err(first_err);
            }
        }
    }

    let stdout = run_ytdlp_inspect(app, trimmed, &parsed, Some(&clean_headers), proxy_url).await?;
    parse_ytdlp_info_json(&stdout, trimmed, stream_kind)
}

async fn run_ytdlp_inspect(
    app: &AppHandle,
    trimmed: &str,
    parsed: &Url,
    headers: Option<&RequestHeaders>,
    proxy_url: Option<&str>,
) -> Result<String, DownloadError> {
    let ytdlp = resolve_writable_ytdlp(app).await?;

    let mut args = vec![
        "--dump-single-json".to_owned(),
        "--no-playlist".to_owned(),
        "--no-warnings".to_owned(),
        "--skip-download".to_owned(),
    ];
    append_js_runtime_args(&mut args, detect_js_runtime_specs());

    if let Some(proxy) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--proxy".to_owned());
        args.push(proxy.to_owned());
    }

    let _cookie_guard = if let Some(h) = headers {
        append_ytdlp_header_args(&mut args, parsed, h)?
    } else {
        None
    };
    args.push(trimmed.to_owned());

    let output = new_tokio_command(&ytdlp)
        .args(args)
        .output()
        .await
        .map_err(|err| DownloadError::Sidecar {
            binary: "yt-dlp",
            message: err.to_string(),
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let detail = if stderr.is_empty() {
            format!("exited with status {:?}", output.status.code())
        } else {
            stderr
        };
        return Err(DownloadError::Sidecar {
            binary: "yt-dlp",
            message: detail,
        });
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn save_media_resume_meta(temp_dir: &Path, request: &MediaDownloadRequest) {
    let meta = MediaResumeMeta {
        url: request.url.trim().to_owned(),
        output_dir: request.output_dir.to_string_lossy().into_owned(),
        format_id: request.format_id.clone(),
        audio_format_id: request.audio_format_id.clone(),
        needs_audio_merge: request.needs_audio_merge,
        title: request.title.clone(),
        preferred_ext: request.preferred_ext.clone(),
        is_audio_only: request.is_audio_only,
        organize_by_category: request.organize_by_category,
        embed_subtitles: request.embed_subtitles,
    };
    if let Ok(json) = serde_json::to_string_pretty(&meta) {
        let _ = fs::write(temp_dir.join(MEDIA_META_FILENAME), json).await;
    }
}

async fn load_media_resume_meta(
    download_id: &str,
    temp_dir: &Path,
) -> Result<MediaResumeMeta, DownloadError> {
    let raw = fs::read_to_string(temp_dir.join(MEDIA_META_FILENAME))
        .await
        .map_err(|_| DownloadError::NotResumable {
            id: download_id.to_owned(),
            reason: "Media staging metadata is missing — cannot resume this stream.".to_owned(),
        })?;
    serde_json::from_str::<MediaResumeMeta>(&raw).map_err(|err| DownloadError::NotResumable {
        id: download_id.to_owned(),
        reason: format!("Invalid media resume metadata: {err}"),
    })
}

/// Updates the saved stream URL inside a paused/failed media download's staging metadata.
pub async fn update_media_resume_meta_url(temp_dir: &Path, new_url: &str) {
    let meta_path = temp_dir.join(MEDIA_META_FILENAME);
    let Ok(raw) = fs::read_to_string(&meta_path).await else {
        return;
    };
    let Ok(mut meta) = serde_json::from_str::<MediaResumeMeta>(&raw) else {
        return;
    };
    meta.url = new_url.trim().to_owned();
    if let Ok(json) = serde_json::to_string_pretty(&meta) {
        let _ = fs::write(&meta_path, json).await;
    }
}

async fn measure_staged_bytes(temp_dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(mut entries) = fs::read_dir(temp_dir).await else {
        return 0;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name();
        if name.to_string_lossy() == MEDIA_META_FILENAME {
            continue;
        }
        if let Ok(meta) = entry.metadata().await {
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// Downloads a streaming URL using the bundled `yt-dlp` sidecar and merges separate
/// video/audio streams (or remuxes raw `.ts` HLS output) using the bundled `ffmpeg` sidecar.
/// Persists the download lifecycle into SQLite so media history and paused `.part` streams
/// survive app restarts.
pub async fn download_media_stream(
    app: &AppHandle,
    db: &DownloadDb,
    request: MediaDownloadRequest,
    progress_tx: mpsc::Sender<MediaDownloadEvent>,
    control_rx: watch::Receiver<ControlSignal>,
) -> Result<MediaDownloadResult, DownloadError> {
    let trimmed_url = request.url.trim().to_owned();
    let parsed = Url::parse(&trimmed_url).map_err(|err| DownloadError::InvalidUrl {
        url: trimmed_url.clone(),
        reason: err.to_string(),
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(DownloadError::UnsupportedScheme {
            scheme: parsed.scheme().to_owned(),
        });
    }

    let display_title = request
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "media_stream".to_owned());
    let category = infer_media_category(&request);
    let target_dir = resolve_target_dir(&request.output_dir, category, request.organize_by_category);
    fs::create_dir_all(&target_dir).await?;

    let short_id: String = request
        .download_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();
    let temp_dir = target_dir.join(format!(".splicedm-tmp-{short_id}"));
    fs::create_dir_all(&temp_dir).await?;
    save_media_resume_meta(&temp_dir, &request).await;

    let now = now_epoch_ms();
    let initial_record = DownloadRecord {
        id: request.download_id.clone(),
        url: trimmed_url.clone(),
        file_name: display_title.clone(),
        output_path: target_dir.to_string_lossy().into_owned(),
        part_path: temp_dir.to_string_lossy().into_owned(),
        total_bytes: None,
        bytes_downloaded: 0,
        supports_ranges: true,
        segment_count: 1,
        etag: None,
        last_modified: None,
        headers: request.headers.sanitized(),
        tab_url: None,
        category,
        kind: DownloadKind::Media,
        status: PersistedStatus::Downloading,
        error_message: None,
        created_at: now,
        updated_at: now,
        segments: Vec::new(),
    };
    let _ = db.insert_download(initial_record).await;

    run_media_lifecycle(
        app,
        db,
        request,
        trimmed_url,
        display_title,
        category,
        target_dir,
        temp_dir,
        MediaProgressSnapshot::default(),
        progress_tx,
        control_rx,
    )
    .await
}

/// Resumes a paused or interrupted `yt-dlp` media stream using its preserved `.part`
/// staging directory and `yt-dlp --continue`.
pub async fn resume_media_download(
    app: &AppHandle,
    db: &DownloadDb,
    download_id: String,
    limit_bps: u64,
    proxy_url: Option<String>,
    progress_tx: mpsc::Sender<MediaDownloadEvent>,
    control_rx: watch::Receiver<ControlSignal>,
) -> Result<MediaDownloadResult, DownloadError> {
    let record = db
        .get_download(download_id.clone())
        .await?
        .ok_or_else(|| DownloadError::NotFound(download_id.clone()))?;

    if record.kind != DownloadKind::Media {
        return Err(DownloadError::NotResumable {
            id: download_id,
            reason: "Download is not a media stream".to_owned(),
        });
    }

    let temp_dir = PathBuf::from(&record.part_path);
    if !fs::try_exists(&temp_dir).await.unwrap_or(false) {
        return Err(DownloadError::NotResumable {
            id: download_id,
            reason: "Media partial folder no longer exists on disk".to_owned(),
        });
    }

    let meta = load_media_resume_meta(&download_id, &temp_dir).await?;
    let trimmed_url = meta.url.trim().to_owned();
    let request = MediaDownloadRequest {
        download_id: download_id.clone(),
        url: trimmed_url.clone(),
        output_dir: PathBuf::from(&meta.output_dir),
        format_id: meta.format_id,
        audio_format_id: meta.audio_format_id,
        needs_audio_merge: meta.needs_audio_merge,
        title: meta.title.or_else(|| Some(record.file_name.clone())),
        preferred_ext: meta.preferred_ext,
        headers: record.headers,
        is_audio_only: meta.is_audio_only,
        organize_by_category: meta.organize_by_category,
        embed_subtitles: meta.embed_subtitles,
        limit_bps,
        proxy_url,
    };

    let display_title = request
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| record.file_name.clone());
    let category = record.category;
    let target_dir = resolve_target_dir(&request.output_dir, category, request.organize_by_category);
    fs::create_dir_all(&target_dir).await?;

    let _ = db
        .update_media_outcome(
            download_id.clone(),
            None,
            None,
            None,
            None,
            PersistedStatus::Downloading,
            None,
        )
        .await;

    let initial_progress = MediaProgressSnapshot {
        bytes_downloaded: record.bytes_downloaded,
        total_bytes: record.total_bytes,
    };

    run_media_lifecycle(
        app,
        db,
        request,
        trimmed_url,
        display_title,
        category,
        target_dir,
        temp_dir,
        initial_progress,
        progress_tx,
        control_rx,
    )
    .await
}

fn infer_media_category(request: &MediaDownloadRequest) -> FileCategory {
    if request.is_audio_only {
        FileCategory::Audio
    } else if let Some(ref ext) = request.preferred_ext {
        let inferred = classify_file(&format!("stream.{ext}"), None);
        if matches!(inferred, FileCategory::Audio | FileCategory::Video) {
            inferred
        } else {
            FileCategory::Video
        }
    } else {
        FileCategory::Video
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_media_lifecycle(
    app: &AppHandle,
    db: &DownloadDb,
    request: MediaDownloadRequest,
    trimmed_url: String,
    display_title: String,
    category: FileCategory,
    target_dir: PathBuf,
    temp_dir: PathBuf,
    mut progress_snap: MediaProgressSnapshot,
    progress_tx: mpsc::Sender<MediaDownloadEvent>,
    mut control_rx: watch::Receiver<ControlSignal>,
) -> Result<MediaDownloadResult, DownloadError> {
    if is_cancelled(&control_rx) {
        let _ = fs::remove_dir_all(&temp_dir).await;
        let _ = db
            .update_media_outcome(
                request.download_id.clone(),
                None,
                None,
                None,
                None,
                PersistedStatus::Cancelled,
                None,
            )
            .await;
        let _ = progress_tx
            .send(MediaDownloadEvent::Cancelled {
                download_id: request.download_id.clone(),
            })
            .await;
        return Err(DownloadError::Cancelled);
    }

    if *control_rx.borrow() == ControlSignal::Pause {
        let bytes = progress_snap
            .bytes_downloaded
            .max(measure_staged_bytes(&temp_dir).await);
        let _ = db
            .update_media_outcome(
                request.download_id.clone(),
                None,
                None,
                progress_snap.total_bytes,
                Some(bytes),
                PersistedStatus::Paused,
                None,
            )
            .await;
        let _ = progress_tx
            .send(MediaDownloadEvent::Paused {
                download_id: request.download_id.clone(),
                bytes_downloaded: bytes,
                total_bytes: progress_snap.total_bytes,
            })
            .await;
        return Err(DownloadError::Paused);
    }

    let started_at = Instant::now();
    let base_stem = sanitize_filename(&display_title);

    let _ = progress_tx
        .send(MediaDownloadEvent::Started {
            download_id: request.download_id.clone(),
            url: trimmed_url.clone(),
            title: display_title.clone(),
            format_id: request.format_id.clone(),
            needs_audio_merge: request.needs_audio_merge,
            category,
        })
        .await;

    let outcome = execute_sidecar_pipeline(
        app,
        &request,
        &trimmed_url,
        &base_stem,
        &target_dir,
        &temp_dir,
        &mut progress_snap,
        &progress_tx,
        &mut control_rx,
    )
    .await;

    match outcome {
        Ok((final_path, merged_with_ffmpeg)) => {
            let _ = fs::remove_dir_all(&temp_dir).await;
            let bytes_downloaded = fs::metadata(&final_path)
                .await
                .map(|m| m.len())
                .unwrap_or(0);
            let file_name = final_path
                .file_name()
                .and_then(OsStr::to_str)
                .unwrap_or(&base_stem)
                .to_owned();
            let output_path = final_path.to_string_lossy().into_owned();
            let elapsed_ms = started_at.elapsed().as_millis().min(u64::MAX as u128) as u64;

            let _ = db
                .update_media_outcome(
                    request.download_id.clone(),
                    Some(file_name.clone()),
                    Some(output_path.clone()),
                    Some(bytes_downloaded),
                    Some(bytes_downloaded),
                    PersistedStatus::Completed,
                    None,
                )
                .await;

            let _ = progress_tx
                .send(MediaDownloadEvent::Finished {
                    download_id: request.download_id.clone(),
                    file_name: file_name.clone(),
                    output_path: output_path.clone(),
                    category,
                    bytes_downloaded,
                    elapsed_ms,
                })
                .await;

            Ok(MediaDownloadResult {
                download_id: request.download_id,
                file_name,
                output_path,
                category,
                bytes_downloaded,
                elapsed_ms,
                merged_with_ffmpeg,
            })
        }
        Err(DownloadError::Paused) => {
            // Preserve `temp_dir` so `yt-dlp --continue` can resume from partial `.part` bytes.
            let bytes = progress_snap
                .bytes_downloaded
                .max(measure_staged_bytes(&temp_dir).await);
            let _ = db
                .update_media_outcome(
                    request.download_id.clone(),
                    None,
                    None,
                    progress_snap.total_bytes,
                    Some(bytes),
                    PersistedStatus::Paused,
                    None,
                )
                .await;
            let _ = progress_tx
                .send(MediaDownloadEvent::Paused {
                    download_id: request.download_id,
                    bytes_downloaded: bytes,
                    total_bytes: progress_snap.total_bytes,
                })
                .await;
            Err(DownloadError::Paused)
        }
        Err(DownloadError::Cancelled) => {
            let _ = fs::remove_dir_all(&temp_dir).await;
            let _ = db
                .update_media_outcome(
                    request.download_id.clone(),
                    None,
                    None,
                    None,
                    None,
                    PersistedStatus::Cancelled,
                    None,
                )
                .await;
            let _ = progress_tx
                .send(MediaDownloadEvent::Cancelled {
                    download_id: request.download_id,
                })
                .await;
            Err(DownloadError::Cancelled)
        }
        Err(err) => {
            // Keep `temp_dir` on transient network failure so users can resume without losing progress.
            let bytes = progress_snap
                .bytes_downloaded
                .max(measure_staged_bytes(&temp_dir).await);
            let _ = db
                .update_media_outcome(
                    request.download_id.clone(),
                    None,
                    None,
                    progress_snap.total_bytes,
                    Some(bytes),
                    PersistedStatus::Failed,
                    Some(err.to_string()),
                )
                .await;
            let _ = progress_tx
                .send(MediaDownloadEvent::Failed {
                    download_id: request.download_id,
                    message: err.to_string(),
                })
                .await;
            Err(err)
        }
    }
}

fn is_format_unavailable_error(err: &DownloadError) -> bool {
    match err {
        DownloadError::Sidecar { message, .. } => {
            message.to_ascii_lowercase().contains("requested format is not available")
        }
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
async fn finalize_single_media_file(
    app: &AppHandle,
    request: &MediaDownloadRequest,
    downloaded_file: &Path,
    subtitle_file: Option<&Path>,
    base_stem: &str,
    target_dir: &Path,
    temp_dir: &Path,
    progress_tx: &mpsc::Sender<MediaDownloadEvent>,
    control_rx: &mut watch::Receiver<ControlSignal>,
) -> Result<(PathBuf, bool), DownloadError> {
    let downloaded_ext = file_ext_lower(downloaded_file);

    // Raw MPEG-TS outputs from HLS `.m3u8` streams remux cleanly into `.mp4` via ffmpeg.
    if downloaded_ext == "ts" {
        let desired_name = format!("{base_stem}.mp4");
        let final_path =
            resolve_unique_path(target_dir, &desired_name, &request.download_id).await;
        let final_name = final_path
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or(&desired_name)
            .to_owned();

        let _ = progress_tx
            .send(MediaDownloadEvent::Merging {
                download_id: request.download_id.clone(),
                output_file_name: final_name,
            })
            .await;

        let staged_mp4 = temp_dir.join("remuxed.mp4");
        if run_ffmpeg_remux_ts(app, downloaded_file, subtitle_file, &staged_mp4, control_rx)
            .await
            .is_ok()
        {
            fs::rename(&staged_mp4, &final_path).await?;
            return Ok((final_path, true));
        }
    }

    // If subtitles were fetched for a muxed single-stream video, embed them losslessly.
    if let Some(sub_path) = subtitle_file {
        let container = if matches!(downloaded_ext.as_str(), "mp4" | "m4v") {
            "mp4"
        } else {
            "mkv"
        };
        let desired_name = format!("{base_stem}.{container}");
        let final_path =
            resolve_unique_path(target_dir, &desired_name, &request.download_id).await;
        let final_name = final_path
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or(&desired_name)
            .to_owned();

        let _ = progress_tx
            .send(MediaDownloadEvent::Merging {
                download_id: request.download_id.clone(),
                output_file_name: final_name,
            })
            .await;

        let staged_subbed = temp_dir.join(format!("subbed.{container}"));
        if run_ffmpeg_embed_subtitles(
            app,
            downloaded_file,
            sub_path,
            &staged_subbed,
            container,
            control_rx,
        )
        .await
        .is_ok()
        {
            fs::rename(&staged_subbed, &final_path).await?;
            return Ok((final_path, true));
        }
    }

    let ext = if downloaded_ext.is_empty() {
        request
            .preferred_ext
            .as_deref()
            .unwrap_or("mp4")
            .to_owned()
    } else {
        downloaded_ext
    };
    let desired_name = format!("{base_stem}.{ext}");
    let final_path = resolve_unique_path(target_dir, &desired_name, &request.download_id).await;
    fs::rename(downloaded_file, &final_path).await?;
    Ok((final_path, false))
}

#[allow(clippy::too_many_arguments)]
async fn execute_sidecar_pipeline(
    app: &AppHandle,
    request: &MediaDownloadRequest,
    url: &str,
    base_stem: &str,
    target_dir: &Path,
    temp_dir: &Path,
    progress_snap: &mut MediaProgressSnapshot,
    progress_tx: &mpsc::Sender<MediaDownloadEvent>,
    control_rx: &mut watch::Receiver<ControlSignal>,
) -> Result<(PathBuf, bool), DownloadError> {
    let want_subs = request.embed_subtitles && !request.is_audio_only;
    let proxy = request.proxy_url.as_deref();

    if request.needs_audio_merge {
        if find_staged_file(temp_dir, "video.").await.is_err() {
            let video_template = temp_dir.join("video.%(ext)s");
            let video_res = run_ytdlp_download(
                app,
                url,
                Some(&request.format_id),
                &video_template,
                &request.headers,
                &request.download_id,
                "video",
                request.limit_bps,
                want_subs,
                proxy,
                progress_snap,
                progress_tx,
                control_rx,
            )
            .await;

            if let Err(err) = video_res {
                if is_format_unavailable_error(&err) {
                    // Format IDs on generic HTML5/HLS players can rotate between inspect and download;
                    // retry letting yt-dlp choose the best available muxed/combined stream automatically.
                    let fallback_template = temp_dir.join("media.%(ext)s");
                    run_ytdlp_download(
                        app,
                        url,
                        None,
                        &fallback_template,
                        &request.headers,
                        &request.download_id,
                        "stream",
                        request.limit_bps,
                        want_subs,
                        proxy,
                        progress_snap,
                        progress_tx,
                        control_rx,
                    )
                    .await?;
                    let downloaded_file = find_staged_file(temp_dir, "media.").await?;
                    let subtitle_file = if want_subs {
                        find_staged_subtitle(temp_dir).await
                    } else {
                        None
                    };
                    return finalize_single_media_file(
                        app,
                        request,
                        &downloaded_file,
                        subtitle_file.as_deref(),
                        base_stem,
                        target_dir,
                        temp_dir,
                        progress_tx,
                        control_rx,
                    )
                    .await;
                }
                return Err(err);
            }
        }

        let video_file = find_staged_file(temp_dir, "video.").await?;
        let video_ext = file_ext_lower(&video_file);
        let subtitle_file = if want_subs {
            find_staged_subtitle(temp_dir).await
        } else {
            None
        };

        let audio_selector = match request.audio_format_id.as_deref() {
            Some(id) if !id.trim().is_empty() => id.trim().to_owned(),
            _ if video_ext == "mp4" || video_ext == "m4v" => {
                "bestaudio[ext=m4a]/bestaudio".to_owned()
            }
            _ => "bestaudio".to_owned(),
        };

        if find_staged_file(temp_dir, "audio.").await.is_err() {
            let audio_template = temp_dir.join("audio.%(ext)s");
            let audio_res = run_ytdlp_download(
                app,
                url,
                Some(&audio_selector),
                &audio_template,
                &request.headers,
                &request.download_id,
                "audio",
                request.limit_bps,
                false,
                proxy,
                progress_snap,
                progress_tx,
                control_rx,
            )
            .await;

            if let Err(err) = audio_res {
                if is_format_unavailable_error(&err) {
                    // No separate audio-only stream exists (common for HTML5/HLS streams where audio
                    // is already muxed into the video track). Save the downloaded stream directly.
                    return finalize_single_media_file(
                        app,
                        request,
                        &video_file,
                        subtitle_file.as_deref(),
                        base_stem,
                        target_dir,
                        temp_dir,
                        progress_tx,
                        control_rx,
                    )
                    .await;
                }
                return Err(err);
            }
        }

        let audio_file = find_staged_file(temp_dir, "audio.").await?;
        let audio_ext = file_ext_lower(&audio_file);

        let container = choose_merge_container(&video_ext, &audio_ext);
        let desired_name = format!("{base_stem}.{container}");
        let final_path =
            resolve_unique_path(target_dir, &desired_name, &request.download_id).await;
        let final_name = final_path
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or(&desired_name)
            .to_owned();

        let _ = progress_tx
            .send(MediaDownloadEvent::Merging {
                download_id: request.download_id.clone(),
                output_file_name: final_name,
            })
            .await;

        let staged_merged = temp_dir.join(format!("merged.{container}"));
        run_ffmpeg_merge(
            app,
            &video_file,
            &audio_file,
            subtitle_file.as_deref(),
            &staged_merged,
            container,
            control_rx,
        )
        .await?;

        fs::rename(&staged_merged, &final_path).await?;
        Ok((final_path, true))
    } else {
        if find_staged_file(temp_dir, "media.").await.is_err() {
            let single_template = temp_dir.join("media.%(ext)s");
            let trimmed_fmt = request.format_id.trim();
            let selector = if trimmed_fmt.is_empty() || trimmed_fmt.eq_ignore_ascii_case("best") {
                None
            } else {
                Some(trimmed_fmt)
            };

            let dl_res = run_ytdlp_download(
                app,
                url,
                selector,
                &single_template,
                &request.headers,
                &request.download_id,
                "stream",
                request.limit_bps,
                want_subs,
                proxy,
                progress_snap,
                progress_tx,
                control_rx,
            )
            .await;

            if let Err(err) = dl_res {
                if selector.is_some() && is_format_unavailable_error(&err) {
                    run_ytdlp_download(
                        app,
                        url,
                        None,
                        &single_template,
                        &request.headers,
                        &request.download_id,
                        "stream",
                        request.limit_bps,
                        want_subs,
                        proxy,
                        progress_snap,
                        progress_tx,
                        control_rx,
                    )
                    .await?;
                } else {
                    return Err(err);
                }
            }
        }

        let downloaded_file = find_staged_file(temp_dir, "media.").await?;
        let subtitle_file = if want_subs {
            find_staged_subtitle(temp_dir).await
        } else {
            None
        };

        finalize_single_media_file(
            app,
            request,
            &downloaded_file,
            subtitle_file.as_deref(),
            base_stem,
            target_dir,
            temp_dir,
            progress_tx,
            control_rx,
        )
        .await
    }
}

fn build_ytdlp_download_args(
    format_selector: Option<&str>,
    output_str: String,
    limit_bps: u64,
    download_subs: bool,
    proxy_url: Option<&str>,
) -> Vec<String> {
    let progress_template = format!(
        "download:{PROGRESS_MARKER}%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s"
    );

    let mut args = vec![
        "--no-playlist".to_owned(),
        "--no-warnings".to_owned(),
        "--newline".to_owned(),
        "--continue".to_owned(),
        "--progress-template".to_owned(),
        progress_template,
    ];

    if let Some(selector) = format_selector.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("-f".to_owned());
        args.push(selector.to_owned());
    }

    args.push("-o".to_owned());
    args.push(output_str);

    if limit_bps > 0 {
        args.push("--limit-rate".to_owned());
        args.push(limit_bps.to_string());
    }

    if let Some(proxy) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--proxy".to_owned());
        args.push(proxy.to_owned());
    }

    if download_subs {
        args.push("--write-subs".to_owned());
        args.push("--write-auto-subs".to_owned());
        args.push("--sub-langs".to_owned());
        args.push("en.*,en".to_owned());
        args.push("--convert-subs".to_owned());
        args.push("srt".to_owned());
    }

    args
}

#[allow(clippy::too_many_arguments)]
async fn run_ytdlp_download(
    app: &AppHandle,
    url: &str,
    format_selector: Option<&str>,
    output_template: &Path,
    headers: &RequestHeaders,
    download_id: &str,
    stage: &str,
    limit_bps: u64,
    download_subs: bool,
    proxy_url: Option<&str>,
    progress_snap: &mut MediaProgressSnapshot,
    progress_tx: &mpsc::Sender<MediaDownloadEvent>,
    control_rx: &mut watch::Receiver<ControlSignal>,
) -> Result<(), DownloadError> {
    let ytdlp = resolve_writable_ytdlp(app).await?;
    let output_str = output_template.to_string_lossy().into_owned();
    let mut args =
        build_ytdlp_download_args(format_selector, output_str, limit_bps, download_subs, proxy_url);
    append_js_runtime_args(&mut args, detect_js_runtime_specs());

    let parsed_url = Url::parse(url).ok();
    let is_youtube = detect_stream_url(url) == Some(StreamKind::YouTube);
    let _cookie_guard = if !is_youtube {
        if let Some(ref parsed) = parsed_url {
            append_ytdlp_header_args(&mut args, parsed, headers)?
        } else {
            None
        }
    } else {
        None
    };
    args.push(url.to_owned());

    let mut child = new_tokio_command(&ytdlp)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| DownloadError::Sidecar {
            binary: "yt-dlp",
            message: err.to_string(),
        })?;

    let stdout = child.stdout.take().ok_or_else(|| DownloadError::Sidecar {
        binary: "yt-dlp",
        message: "Failed to capture yt-dlp stdout".to_owned(),
    })?;
    let stderr = child.stderr.take().ok_or_else(|| DownloadError::Sidecar {
        binary: "yt-dlp",
        message: "Failed to capture yt-dlp stderr".to_owned(),
    })?;

    let mut stdout_lines = BufReader::new(stdout).lines();
    let mut stderr_lines_reader = BufReader::new(stderr).lines();
    let mut stdout_done = false;
    let mut stderr_done = false;
    let mut stderr_lines: Vec<String> = Vec::new();

    while !stdout_done || !stderr_done {
        tokio::select! {
            biased;
            sig = wait_stop_signal(control_rx) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(match sig {
                    ControlSignal::Pause => DownloadError::Paused,
                    _ => DownloadError::Cancelled,
                });
            }
            line = stdout_lines.next_line(), if !stdout_done => {
                match line {
                    Ok(Some(text)) => {
                        if let Some(prog) = parse_ytdlp_progress_line(&text) {
                            progress_snap.bytes_downloaded = prog.bytes_downloaded;
                            if prog.total_bytes.is_some() {
                                progress_snap.total_bytes = prog.total_bytes;
                            }
                            let _ = progress_tx
                                .send(MediaDownloadEvent::Progress {
                                    download_id: download_id.to_owned(),
                                    stage: stage.to_owned(),
                                    bytes_downloaded: prog.bytes_downloaded,
                                    total_bytes: prog.total_bytes,
                                    speed_bytes_per_sec: prog.speed_bytes_per_sec,
                                })
                                .await;
                        }
                    }
                    Ok(None) | Err(_) => {
                        stdout_done = true;
                    }
                }
            }
            line = stderr_lines_reader.next_line(), if !stderr_done => {
                match line {
                    Ok(Some(text)) => {
                        let trimmed = text.trim();
                        if !trimmed.is_empty() {
                            stderr_lines.push(trimmed.to_owned());
                            if stderr_lines.len() > 12 {
                                stderr_lines.remove(0);
                            }
                        }
                    }
                    Ok(None) | Err(_) => {
                        stderr_done = true;
                    }
                }
            }
        }
    }

    let status = tokio::select! {
        biased;
        sig = wait_stop_signal(control_rx) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(match sig {
                ControlSignal::Pause => DownloadError::Paused,
                _ => DownloadError::Cancelled,
            });
        }
        res = child.wait() => res.map_err(|err| DownloadError::Sidecar {
            binary: "yt-dlp",
            message: err.to_string(),
        })?,
    };

    if status.success() {
        Ok(())
    } else {
        let detail = if stderr_lines.is_empty() {
            format!("exited with code {:?}", status.code())
        } else {
            stderr_lines.join(" | ")
        };
        Err(DownloadError::Sidecar {
            binary: "yt-dlp",
            message: detail,
        })
    }
}

fn subtitle_codec_for_container(container: &str) -> &'static str {
    if matches!(
        container.to_ascii_lowercase().as_str(),
        "mp4" | "m4v" | "mov"
    ) {
        "mov_text"
    } else {
        "srt"
    }
}

async fn run_ffmpeg_merge(
    app: &AppHandle,
    video_path: &Path,
    audio_path: &Path,
    subtitle_path: Option<&Path>,
    output_path: &Path,
    container: &str,
    control_rx: &mut watch::Receiver<ControlSignal>,
) -> Result<(), DownloadError> {
    let video_str = video_path.to_string_lossy().into_owned();
    let audio_str = audio_path.to_string_lossy().into_owned();
    let out_str = output_path.to_string_lossy().into_owned();

    let mut args = vec![
        "-y".to_owned(),
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
        "-i".to_owned(),
        video_str,
        "-i".to_owned(),
        audio_str,
    ];

    if let Some(sub) = subtitle_path {
        args.push("-i".to_owned());
        args.push(sub.to_string_lossy().into_owned());
    }

    args.extend([
        "-map".to_owned(),
        "0:v:0".to_owned(),
        "-map".to_owned(),
        "1:a:0".to_owned(),
    ]);

    if subtitle_path.is_some() {
        args.extend([
            "-map".to_owned(),
            "2:s:0".to_owned(),
            "-c:v".to_owned(),
            "copy".to_owned(),
            "-c:a".to_owned(),
            "copy".to_owned(),
            "-c:s".to_owned(),
            subtitle_codec_for_container(container).to_owned(),
            "-metadata:s:s:0".to_owned(),
            "language=eng".to_owned(),
        ]);
    } else {
        args.extend(["-c".to_owned(), "copy".to_owned()]);
    }

    if container == "mp4" {
        args.push("-movflags".to_owned());
        args.push("+faststart".to_owned());
    }
    args.push(out_str);

    run_ffmpeg_sidecar(app, args, control_rx).await
}

async fn run_ffmpeg_remux_ts(
    app: &AppHandle,
    input_path: &Path,
    subtitle_path: Option<&Path>,
    output_path: &Path,
    control_rx: &mut watch::Receiver<ControlSignal>,
) -> Result<(), DownloadError> {
    let mut args = vec![
        "-y".to_owned(),
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
        "-i".to_owned(),
        input_path.to_string_lossy().into_owned(),
    ];

    if let Some(sub) = subtitle_path {
        args.extend([
            "-i".to_owned(),
            sub.to_string_lossy().into_owned(),
            "-map".to_owned(),
            "0:v?".to_owned(),
            "-map".to_owned(),
            "0:a?".to_owned(),
            "-map".to_owned(),
            "1:s:0".to_owned(),
            "-c:v".to_owned(),
            "copy".to_owned(),
            "-c:a".to_owned(),
            "copy".to_owned(),
            "-c:s".to_owned(),
            "mov_text".to_owned(),
            "-metadata:s:s:0".to_owned(),
            "language=eng".to_owned(),
        ]);
    } else {
        args.extend(["-c".to_owned(), "copy".to_owned()]);
    }

    args.extend([
        "-bsf:a".to_owned(),
        "aac_adtstoasc".to_owned(),
        "-movflags".to_owned(),
        "+faststart".to_owned(),
        output_path.to_string_lossy().into_owned(),
    ]);

    run_ffmpeg_sidecar(app, args, control_rx).await
}

async fn run_ffmpeg_embed_subtitles(
    app: &AppHandle,
    input_path: &Path,
    subtitle_path: &Path,
    output_path: &Path,
    container: &str,
    control_rx: &mut watch::Receiver<ControlSignal>,
) -> Result<(), DownloadError> {
    let mut args = vec![
        "-y".to_owned(),
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
        "-i".to_owned(),
        input_path.to_string_lossy().into_owned(),
        "-i".to_owned(),
        subtitle_path.to_string_lossy().into_owned(),
        "-map".to_owned(),
        "0".to_owned(),
        "-map".to_owned(),
        "1:s:0".to_owned(),
        "-c:v".to_owned(),
        "copy".to_owned(),
        "-c:a".to_owned(),
        "copy".to_owned(),
        "-c:s".to_owned(),
        subtitle_codec_for_container(container).to_owned(),
        "-metadata:s:s:0".to_owned(),
        "language=eng".to_owned(),
    ];

    if container == "mp4" {
        args.push("-movflags".to_owned());
        args.push("+faststart".to_owned());
    }
    args.push(output_path.to_string_lossy().into_owned());

    run_ffmpeg_sidecar(app, args, control_rx).await
}

async fn run_ffmpeg_sidecar(
    app: &AppHandle,
    args: Vec<String>,
    control_rx: &mut watch::Receiver<ControlSignal>,
) -> Result<(), DownloadError> {
    if !MACOS_FFMPEG_UNQUARANTINED.swap(true, Ordering::Relaxed) {
        if let Some(bundled_ffmpeg) = find_bundled_sidecar(
            "ffmpeg",
            if cfg!(target_os = "windows") {
                "ffmpeg.exe"
            } else {
                "ffmpeg"
            },
        ) {
            clear_macos_quarantine(&bundled_ffmpeg).await;
        }
    }

    let sidecar = app
        .shell()
        .sidecar("ffmpeg")
        .map_err(|err| DownloadError::Sidecar {
            binary: "ffmpeg",
            message: err.to_string(),
        })?;

    let (mut rx, child) = sidecar
        .args(args)
        .spawn()
        .map_err(|err| DownloadError::Sidecar {
            binary: "ffmpeg",
            message: err.to_string(),
        })?;

    let mut stderr_lines: Vec<String> = Vec::new();
    let mut exit_code: Option<i32> = None;

    loop {
        tokio::select! {
            biased;
            true = wait_cancelled(control_rx) => {
                let _ = child.kill();
                return Err(DownloadError::Cancelled);
            }
            event = rx.recv() => {
                match event {
                    Some(CommandEvent::Stderr(bytes)) => {
                        let text = String::from_utf8_lossy(&bytes);
                        for line in text.lines() {
                            let trimmed = line.trim();
                            if !trimmed.is_empty() {
                                stderr_lines.push(trimmed.to_owned());
                                if stderr_lines.len() > 12 {
                                    stderr_lines.remove(0);
                                }
                            }
                        }
                    }
                    Some(CommandEvent::Error(err_msg)) => {
                        return Err(DownloadError::Sidecar {
                            binary: "ffmpeg",
                            message: err_msg,
                        });
                    }
                    Some(CommandEvent::Terminated(payload)) => {
                        exit_code = payload.code;
                        break;
                    }
                    Some(_) => {}
                    None => break,
                }
            }
        }
    }

    if exit_code == Some(0) {
        Ok(())
    } else {
        let detail = if stderr_lines.is_empty() {
            format!("exited with code {exit_code:?}")
        } else {
            stderr_lines.join(" | ")
        };
        Err(DownloadError::Sidecar {
            binary: "ffmpeg",
            message: detail,
        })
    }
}

async fn find_staged_file(temp_dir: &Path, prefix: &str) -> Result<PathBuf, DownloadError> {
    let mut entries = fs::read_dir(temp_dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let lower = name_str.to_ascii_lowercase();
        if name_str.starts_with(prefix)
            && !lower.ends_with(".part")
            && !lower.ends_with(".ytdl")
            && !lower.ends_with(".srt")
            && !lower.ends_with(".vtt")
            && !lower.ends_with(".ass")
            && !lower.ends_with(".lrc")
        {
            return Ok(entry.path());
        }
    }

    Err(DownloadError::Sidecar {
        binary: "yt-dlp",
        message: format!("Expected downloaded stream starting with '{prefix}' was not created"),
    })
}

async fn find_staged_subtitle(temp_dir: &Path) -> Option<PathBuf> {
    let mut entries = fs::read_dir(temp_dir).await.ok()?;
    let mut fallback_vtt: Option<PathBuf> = None;

    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name();
        let lower = name.to_string_lossy().to_ascii_lowercase();
        if lower.ends_with(".srt") {
            return Some(entry.path());
        }
        if lower.ends_with(".vtt") && fallback_vtt.is_none() {
            fallback_vtt = Some(entry.path());
        }
    }

    fallback_vtt
}

struct TempCookieFile {
    path: PathBuf,
}

impl Drop for TempCookieFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn format_netscape_cookies_file(url: &Url, cookie_header: &str) -> Option<String> {
    let host = url.host_str()?.trim();
    if host.is_empty() {
        return None;
    }
    let domain = if host.starts_with('.') {
        host.to_owned()
    } else {
        format!(".{host}")
    };
    let secure = if url.scheme().eq_ignore_ascii_case("https") {
        "TRUE"
    } else {
        "FALSE"
    };

    let mut out = String::from("# Netscape HTTP Cookie File\n");
    let mut count = 0usize;

    for pair in cookie_header.split(';') {
        let trimmed = pair.trim();
        let Some((name, value)) = trimmed.split_once('=') else {
            continue;
        };
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() {
            continue;
        }
        out.push_str(&format!(
            "{domain}\tTRUE\t/\t{secure}\t0\t{name}\t{value}\n"
        ));
        count += 1;
    }

    if count == 0 {
        None
    } else {
        Some(out)
    }
}

fn append_ytdlp_header_args(
    args: &mut Vec<String>,
    url: &Url,
    headers: &RequestHeaders,
) -> Result<Option<TempCookieFile>, DownloadError> {
    let clean = headers.sanitized();
    if let Some(ua) = clean.user_agent {
        args.push("--user-agent".to_owned());
        args.push(ua);
    }
    if let Some(referer) = clean.referer {
        args.push("--referer".to_owned());
        args.push(referer);
    }

    if let Some(cookie) = clean.cookie {
        if let Some(netscape) = format_netscape_cookies_file(url, &cookie) {
            let file_name = format!("splicedm-cookies-{}.txt", uuid::Uuid::new_v4().simple());
            let path = std::env::temp_dir().join(file_name);
            std::fs::write(&path, netscape)?;
            args.push("--cookies".to_owned());
            args.push(path.to_string_lossy().into_owned());
            return Ok(Some(TempCookieFile { path }));
        }
    }

    Ok(None)
}

fn file_ext_lower(path: &Path) -> String {
    path.extension()
        .and_then(OsStr::to_str)
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Chooses the cleanest lossless container for `-c copy` merging in `ffmpeg`.
/// MP4 accepts H.264/H.265 + AAC/M4A; MKV losslessly accepts any codec combination (VP9/AV1/Opus).
pub fn choose_merge_container(video_ext: &str, audio_ext: &str) -> &'static str {
    let v = video_ext.to_ascii_lowercase();
    let a = audio_ext.to_ascii_lowercase();
    if matches!(v.as_str(), "mp4" | "m4v") && matches!(a.as_str(), "m4a" | "mp4" | "aac") {
        "mp4"
    } else {
        "mkv"
    }
}

#[derive(Debug, Deserialize)]
struct RawYtDlpInfo {
    title: Option<String>,
    uploader: Option<String>,
    channel: Option<String>,
    duration: Option<f64>,
    thumbnail: Option<String>,
    formats: Option<Vec<RawYtDlpFormat>>,
}

#[derive(Debug, Deserialize)]
struct RawYtDlpFormat {
    format_id: Option<String>,
    ext: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<f64>,
    vcodec: Option<String>,
    acodec: Option<String>,
    filesize: Option<u64>,
    filesize_approx: Option<u64>,
    tbr: Option<f64>,
    format_note: Option<String>,
}

/// Parses raw stdout JSON from `yt-dlp --dump-single-json` into a clean, sorted `MediaInfo`.
pub fn parse_ytdlp_info_json(
    raw_json: &str,
    url: &str,
    stream_kind: StreamKind,
) -> Result<MediaInfo, DownloadError> {
    let parsed: RawYtDlpInfo = serde_json::from_str(raw_json)
        .map_err(|err| DownloadError::MediaParse(err.to_string()))?;

    let mut formats: Vec<MediaFormat> = Vec::new();
    for raw in parsed.formats.unwrap_or_default() {
        let Some(format_id) = raw.format_id.filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let ext = raw.ext.unwrap_or_else(|| "mp4".to_owned());
        if ext.eq_ignore_ascii_case("mhtml") {
            continue;
        }

        let vcodec = normalize_codec(raw.vcodec);
        let acodec = normalize_codec(raw.acodec);

        // Many HLS manifests and generic HTML5 extractors omit `acodec`/`vcodec` even for valid
        // muxed video+audio streams; only an explicit `"none"` indicates a stream lacks that track.
        let explicit_none_video = vcodec.as_deref() == Some("none");
        let explicit_none_audio = acodec.as_deref() == Some("none");
        let ext_lower = ext.to_ascii_lowercase();

        let has_video = if explicit_none_video {
            false
        } else {
            vcodec.is_some()
                || raw.height.is_some()
                || raw.width.is_some()
                || (!explicit_none_audio
                    && matches!(
                        ext_lower.as_str(),
                        "mp4" | "webm" | "mkv" | "ts" | "m4v" | "mov" | "flv"
                    ))
        };
        let has_audio = if explicit_none_audio {
            false
        } else {
            acodec.is_some()
                || has_video
                || matches!(
                    ext_lower.as_str(),
                    "m4a" | "mp3" | "opus" | "webm" | "aac" | "flac"
                )
        };

        if !has_video && !has_audio {
            continue;
        }

        let resolution = match (raw.width, raw.height) {
            (Some(w), Some(h)) => format!("{w}x{h}"),
            (None, Some(h)) => format!("{h}p"),
            _ if has_audio && !has_video => "Audio only".to_owned(),
            _ => raw
                .format_note
                .clone()
                .unwrap_or_else(|| "Stream".to_owned()),
        };

        formats.push(MediaFormat {
            format_id,
            ext,
            resolution,
            width: raw.width,
            height: raw.height,
            fps: raw.fps,
            vcodec: vcodec.filter(|c| c != "none"),
            acodec: acodec.filter(|c| c != "none"),
            filesize_approx: raw.filesize.or(raw.filesize_approx),
            tbr_kbps: raw.tbr,
            has_video,
            has_audio,
            needs_audio_merge: has_video && explicit_none_audio,
            note: raw.format_note,
        });
    }

    // Only request a separate `bestaudio` merge pass if this source actually exposes at least
    // one separate audio-only format; otherwise HTML5/HLS streams with no separate audio fail.
    let has_separate_audio = formats.iter().any(|f| !f.has_video && f.has_audio);
    if !has_separate_audio {
        for fmt in &mut formats {
            fmt.needs_audio_merge = false;
        }
    }

    // Sort: highest video resolution first, then highest bitrate; audio-only entries at the end.
    formats.sort_by(|a, b| {
        b.has_video
            .cmp(&a.has_video)
            .then_with(|| b.height.unwrap_or(0).cmp(&a.height.unwrap_or(0)))
            .then_with(|| {
                b.tbr_kbps
                    .unwrap_or(0.0)
                    .total_cmp(&a.tbr_kbps.unwrap_or(0.0))
            })
    });

    Ok(MediaInfo {
        url: url.to_owned(),
        stream_kind,
        title: parsed
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "Untitled Stream".to_owned()),
        uploader: parsed.uploader.or(parsed.channel),
        duration_secs: parsed.duration,
        thumbnail: parsed.thumbnail,
        formats,
    })
}

#[derive(Debug, Deserialize)]
struct RawYtDlpPlaylist {
    title: Option<String>,
    uploader: Option<String>,
    channel: Option<String>,
    entries: Option<Vec<RawYtDlpPlaylistEntry>>,
}

#[derive(Debug, Deserialize)]
struct RawYtDlpPlaylistEntry {
    id: Option<String>,
    title: Option<String>,
    url: Option<String>,
    webpage_url: Option<String>,
    duration: Option<f64>,
    uploader: Option<String>,
    channel: Option<String>,
    thumbnails: Option<Vec<RawThumbnail>>,
    thumbnail: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawThumbnail {
    url: Option<String>,
}

/// Parses `yt-dlp --flat-playlist --dump-single-json` output into a clean `PlaylistInfo`.
pub fn parse_ytdlp_playlist_json(
    raw_json: &str,
    source_url: &str,
) -> Result<PlaylistInfo, DownloadError> {
    let parsed: RawYtDlpPlaylist = serde_json::from_str(raw_json)
        .map_err(|err| DownloadError::MediaParse(err.to_string()))?;

    let is_youtube = detect_stream_url(source_url) == Some(StreamKind::YouTube);
    let mut entries: Vec<PlaylistEntry> = Vec::new();

    for (idx, raw) in parsed.entries.unwrap_or_default().into_iter().enumerate() {
        let id = raw.id.clone().unwrap_or_else(|| format!("item-{}", idx + 1));
        let candidate_url = raw
            .webpage_url
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
            .or_else(|| {
                raw.url.and_then(|u| {
                    let t = u.trim();
                    if t.starts_with("http://") || t.starts_with("https://") {
                        Some(t.to_owned())
                    } else if is_youtube && !t.is_empty() {
                        Some(format!("https://www.youtube.com/watch?v={t}"))
                    } else {
                        None
                    }
                })
            })
            .or_else(|| {
                if is_youtube && raw.id.is_some() {
                    Some(format!("https://www.youtube.com/watch?v={id}"))
                } else {
                    None
                }
            });

        let Some(entry_url) = candidate_url else {
            continue;
        };

        let title = raw
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| format!("Video #{}", idx + 1));

        // Skip unavailable/private deleted placeholders on YouTube playlists.
        if title == "[Deleted video]" || title == "[Private video]" {
            continue;
        }

        let thumb = raw.thumbnail.or_else(|| {
            raw.thumbnails
                .and_then(|list| list.into_iter().rev().find_map(|t| t.url))
        });

        entries.push(PlaylistEntry {
            index: entries.len() + 1,
            id,
            title,
            url: entry_url,
            duration_secs: raw.duration,
            uploader: raw.uploader.or(raw.channel),
            thumbnail: thumb,
        });
    }

    Ok(PlaylistInfo {
        url: source_url.to_owned(),
        title: parsed
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "Media Playlist".to_owned()),
        uploader: parsed.uploader.or(parsed.channel),
        entries,
    })
}

fn normalize_codec(codec: Option<String>) -> Option<String> {
    codec.and_then(|c| {
        let trimmed = c.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    })
}

/// Parses a single machine-readable progress line emitted by `yt-dlp --progress-template`.
pub fn parse_ytdlp_progress_line(line: &str) -> Option<YtDlpProgress> {
    let trimmed = line.trim();
    let payload = trimmed.strip_prefix(PROGRESS_MARKER)?;
    let mut parts = payload.split('|');

    let downloaded = parse_optional_u64(parts.next()?)?;
    let total = parse_optional_u64(parts.next()?);
    let total_est = parse_optional_u64(parts.next()?);
    let speed = parse_optional_f64(parts.next()?).unwrap_or(0.0);

    Some(YtDlpProgress {
        bytes_downloaded: downloaded,
        total_bytes: total.or(total_est),
        speed_bytes_per_sec: speed.max(0.0),
    })
}

fn parse_optional_u64(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("na") || s.eq_ignore_ascii_case("none") {
        return None;
    }
    s.parse::<u64>()
        .ok()
        .or_else(|| s.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0).map(|v| v as u64))
}

fn parse_optional_f64(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("na") || s.eq_ignore_ascii_case("none") {
        return None;
    }
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn is_cancelled(control_rx: &watch::Receiver<ControlSignal>) -> bool {
    *control_rx.borrow() == ControlSignal::Cancel
}

async fn wait_cancelled(control_rx: &mut watch::Receiver<ControlSignal>) -> bool {
    control_rx
        .wait_for(|&sig| sig == ControlSignal::Cancel)
        .await
        .is_ok()
}

async fn wait_stop_signal(control_rx: &mut watch::Receiver<ControlSignal>) -> ControlSignal {
    match control_rx
        .wait_for(|&sig| matches!(sig, ControlSignal::Pause | ControlSignal::Cancel))
        .await
    {
        Ok(sig) => *sig,
        Err(_) => ControlSignal::Cancel,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_hls_dash_youtube_and_ignores_direct_files() {
        assert_eq!(
            detect_stream_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            Some(StreamKind::YouTube)
        );
        assert_eq!(
            detect_stream_url("https://youtu.be/dQw4w9WgXcQ"),
            Some(StreamKind::YouTube)
        );
        assert_eq!(
            detect_stream_url("https://music.youtube.com/watch?v=abc123"),
            Some(StreamKind::YouTube)
        );
        assert_eq!(
            detect_stream_url("https://cdn.example.com/live/master.m3u8?token=xyz"),
            Some(StreamKind::Hls)
        );
        assert_eq!(
            detect_stream_url("https://cdn.example.com/vod/manifest.mpd"),
            Some(StreamKind::Dash)
        );
        assert_eq!(
            detect_stream_url("https://vimeo.com/123456789"),
            Some(StreamKind::VideoSite)
        );

        // Direct binary downloads must remain None so they route to the Milestone 2 HTTP engine.
        assert_eq!(
            detect_stream_url("https://ash-speed.hetzner.com/100MB.bin"),
            None
        );
        assert_eq!(
            detect_stream_url("https://releases.ubuntu.com/24.04/ubuntu.iso"),
            None
        );
        assert_eq!(
            detect_stream_url("https://example.com/archive.zip"),
            None
        );
    }

    #[test]
    fn parses_and_sorts_ytdlp_formats_cleanly() -> Result<(), Box<dyn std::error::Error>> {
        let sample = r#"{
            "title": "Sample 4K Video",
            "uploader": "SpliceChannel",
            "duration": 215.5,
            "thumbnail": "https://i.ytimg.com/vi/test/maxresdefault.jpg",
            "formats": [
                {
                    "format_id": "sb0",
                    "ext": "mhtml",
                    "vcodec": "none",
                    "acodec": "none",
                    "format_note": "storyboard"
                },
                {
                    "format_id": "140",
                    "ext": "m4a",
                    "vcodec": "none",
                    "acodec": "mp4a.40.2",
                    "filesize": 3500000,
                    "tbr": 129.5,
                    "format_note": "medium"
                },
                {
                    "format_id": "18",
                    "ext": "mp4",
                    "width": 640,
                    "height": 360,
                    "fps": 30.0,
                    "vcodec": "avc1.42001E",
                    "acodec": "mp4a.40.2",
                    "filesize": 12000000,
                    "tbr": 450.0,
                    "format_note": "360p"
                },
                {
                    "format_id": "137",
                    "ext": "mp4",
                    "width": 1920,
                    "height": 1080,
                    "fps": 60.0,
                    "vcodec": "avc1.640028",
                    "acodec": "none",
                    "filesize_approx": 85000000,
                    "tbr": 3200.0,
                    "format_note": "1080p60"
                }
            ]
        }"#;

        let info = parse_ytdlp_info_json(sample, "https://youtu.be/test", StreamKind::YouTube)?;
        assert_eq!(info.title, "Sample 4K Video");
        assert_eq!(info.uploader.as_deref(), Some("SpliceChannel"));
        assert_eq!(info.formats.len(), 3); // storyboard filtered out

        // Sorted: 1080p video-only -> 360p muxed -> audio-only
        assert_eq!(info.formats[0].format_id, "137");
        assert!(info.formats[0].has_video);
        assert!(!info.formats[0].has_audio);
        assert!(info.formats[0].needs_audio_merge);
        assert_eq!(info.formats[0].filesize_approx, Some(85_000_000));

        assert_eq!(info.formats[1].format_id, "18");
        assert!(info.formats[1].has_video && info.formats[1].has_audio);
        assert!(!info.formats[1].needs_audio_merge);

        assert_eq!(info.formats[2].format_id, "140");
        assert!(!info.formats[2].has_video && info.formats[2].has_audio);
        assert_eq!(info.formats[2].resolution, "Audio only");

        Ok(())
    }

    #[test]
    fn parses_ytdlp_progress_template_lines() {
        let exact = parse_ytdlp_progress_line("SPLICEDM_PROGRESS|524288|1048576|NA|262144.5");
        assert_eq!(
            exact,
            Some(YtDlpProgress {
                bytes_downloaded: 524_288,
                total_bytes: Some(1_048_576),
                speed_bytes_per_sec: 262_144.5,
            })
        );

        let estimated = parse_ytdlp_progress_line("SPLICEDM_PROGRESS|10000|NA|50000|NA");
        assert_eq!(
            estimated,
            Some(YtDlpProgress {
                bytes_downloaded: 10_000,
                total_bytes: Some(50_000),
                speed_bytes_per_sec: 0.0,
            })
        );

        assert_eq!(
            parse_ytdlp_progress_line("[download] Destination: video.mp4"),
            None
        );
    }

    #[test]
    fn selects_lossless_merge_container() {
        assert_eq!(choose_merge_container("mp4", "m4a"), "mp4");
        assert_eq!(choose_merge_container("webm", "webm"), "mkv");
        assert_eq!(choose_merge_container("mp4", "webm"), "mkv");
        assert_eq!(choose_merge_container("webm", "m4a"), "mkv");
    }

    #[test]
    fn formats_netscape_cookie_jar_from_header() -> Result<(), Box<dyn std::error::Error>> {
        let url = Url::parse("https://cdn.example.com/live/master.m3u8")?;
        let jar = format_netscape_cookies_file(&url, "sid=abc123; token=xyz=456")
            .ok_or("expected cookie jar")?;
        assert!(jar.starts_with("# Netscape HTTP Cookie File\n"));
        assert!(jar.contains(".cdn.example.com\tTRUE\t/\tTRUE\t0\tsid\tabc123\n"));
        assert!(jar.contains(".cdn.example.com\tTRUE\t/\tTRUE\t0\ttoken\txyz=456\n"));
        Ok(())
    }

    #[test]
    fn builds_ytdlp_rate_limit_and_subtitle_args_cleanly() {
        let args = build_ytdlp_download_args(
            Some("137"),
            "video.%(ext)s".to_owned(),
            5_242_880,
            true,
            Some("socks5://127.0.0.1:1080"),
        );
        assert!(args.contains(&"--continue".to_owned()));
        assert!(!args.contains(&"--no-part".to_owned()));
        assert!(args.windows(2).any(|w| w == ["-f", "137"]));
        assert!(args.windows(2).any(|w| w == ["--limit-rate", "5242880"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["--proxy", "socks5://127.0.0.1:1080"]));
        assert!(args.contains(&"--write-subs".to_owned()));
        assert!(args.contains(&"--write-auto-subs".to_owned()));
        assert!(args.windows(2).any(|w| w == ["--convert-subs", "srt"]));

        let unlimited =
            build_ytdlp_download_args(None, "media.%(ext)s".to_owned(), 0, false, None);
        assert!(!unlimited.contains(&"-f".to_owned()));
        assert!(!unlimited.contains(&"--limit-rate".to_owned()));
        assert!(!unlimited.contains(&"--proxy".to_owned()));
        assert!(!unlimited.contains(&"--write-subs".to_owned()));

        assert_eq!(subtitle_codec_for_container("mp4"), "mov_text");
        assert_eq!(subtitle_codec_for_container("mkv"), "srt");
    }

    #[test]
    fn treats_html5_and_hls_omitted_acodec_as_muxed_without_audio_merge(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let sample = r#"{
            "title": "Embedded HTML5 Stream",
            "formats": [
                {
                    "format_id": "hls-1080",
                    "ext": "mp4",
                    "width": 1920,
                    "height": 1080
                },
                {
                    "format_id": "html5-0",
                    "ext": "mp4"
                }
            ]
        }"#;

        let info = parse_ytdlp_info_json(sample, "https://stream.example/watch", StreamKind::Hls)?;
        assert_eq!(info.formats.len(), 2);
        assert!(info.formats[0].has_video && info.formats[0].has_audio);
        assert!(!info.formats[0].needs_audio_merge);
        assert!(info.formats[1].has_video && info.formats[1].has_audio);
        assert!(!info.formats[1].needs_audio_merge);

        // Even if a stream marks acodec="none" explicitly, do not request bestaudio merge
        // when no separate audio-only format exists in the manifest.
        let silent_sample = r#"{
            "title": "Video Without Separate Audio",
            "formats": [
                {
                    "format_id": "0",
                    "ext": "mp4",
                    "width": 1280,
                    "height": 720,
                    "vcodec": "avc1",
                    "acodec": "none"
                }
            ]
        }"#;
        let silent =
            parse_ytdlp_info_json(silent_sample, "https://stream.example/v", StreamKind::VideoSite)?;
        assert_eq!(silent.formats.len(), 1);
        assert!(!silent.formats[0].needs_audio_merge);
        Ok(())
    }

    #[test]
    fn detects_playlist_urls_and_parses_flat_playlist_json(
    ) -> Result<(), Box<dyn std::error::Error>> {
        assert!(is_playlist_url(
            "https://www.youtube.com/playlist?list=PL1234567890"
        ));
        assert!(is_playlist_url(
            "https://www.youtube.com/watch?v=abc123&list=PL9999"
        ));
        assert!(is_playlist_url("https://soundcloud.com/artist/sets/album-1"));
        assert!(!is_playlist_url(
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
        ));
        assert!(!is_playlist_url("https://example.com/file.zip"));

        let sample = r#"{
            "title": "Rust Systems Series",
            "uploader": "SpliceDev",
            "entries": [
                {
                    "id": "vidA",
                    "title": "Episode 1",
                    "url": "vidA",
                    "duration": 612.0,
                    "uploader": "SpliceDev"
                },
                {
                    "id": "vidDeleted",
                    "title": "[Private video]",
                    "url": "vidDeleted"
                },
                {
                    "id": "vidB",
                    "title": "Episode 2",
                    "webpage_url": "https://www.youtube.com/watch?v=vidB",
                    "duration": 420.5
                }
            ]
        }"#;

        let info = parse_ytdlp_playlist_json(
            sample,
            "https://www.youtube.com/playlist?list=PL1234567890",
        )?;
        assert_eq!(info.title, "Rust Systems Series");
        assert_eq!(info.entries.len(), 2);
        assert_eq!(
            info.entries[0].url,
            "https://www.youtube.com/watch?v=vidA"
        );
        assert_eq!(info.entries[0].index, 1);
        assert_eq!(
            info.entries[1].url,
            "https://www.youtube.com/watch?v=vidB"
        );
        assert_eq!(info.entries[1].index, 2);
        Ok(())
    }

    #[tokio::test]
    async fn persists_and_loads_media_resume_metadata_and_measures_staged_bytes(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let req = MediaDownloadRequest {
            download_id: "media-resume-1".to_owned(),
            url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ".to_owned(),
            output_dir: dir.path().to_path_buf(),
            format_id: "137".to_owned(),
            audio_format_id: Some("140".to_owned()),
            needs_audio_merge: true,
            title: Some("Sample 4K Clip".to_owned()),
            preferred_ext: Some("mp4".to_owned()),
            headers: RequestHeaders::default(),
            is_audio_only: false,
            organize_by_category: true,
            embed_subtitles: true,
            limit_bps: 0,
            proxy_url: None,
        };

        save_media_resume_meta(dir.path(), &req).await;
        let loaded = load_media_resume_meta("media-resume-1", dir.path()).await?;
        assert_eq!(loaded.url, req.url);
        assert_eq!(loaded.format_id, "137");
        assert_eq!(loaded.audio_format_id.as_deref(), Some("140"));
        assert!(loaded.needs_audio_merge);
        assert!(loaded.embed_subtitles);

        // Staged byte measurement ignores the metadata JSON and sums partial media chunks.
        fs::write(dir.path().join("video.mp4.part"), vec![0u8; 4096]).await?;
        fs::write(dir.path().join("audio.m4a.part"), vec![0u8; 1024]).await?;
        assert_eq!(measure_staged_bytes(dir.path()).await, 5120);
        Ok(())
    }

    #[test]
    fn detects_stale_ytdlp_errors_and_formats_js_runtime_args() {
        assert!(is_likely_stale_ytdlp_error(&DownloadError::Sidecar {
            binary: "yt-dlp",
            message: "ERROR: [youtube] MYfPyJaJ0h4: This video is not available".to_owned(),
        }));
        assert!(is_likely_stale_ytdlp_error(&DownloadError::Sidecar {
            binary: "yt-dlp",
            message: "WARNING: n challenge solving failed".to_owned(),
        }));
        assert!(!is_likely_stale_ytdlp_error(&DownloadError::Sidecar {
            binary: "ffmpeg",
            message: "This video is not available".to_owned(),
        }));
        assert!(!is_likely_stale_ytdlp_error(&DownloadError::Cancelled));

        assert!(ytdlp_update_changed_version(
            "Updated yt-dlp to stable@2026.12.12 from yt-dlp/yt-dlp"
        ));
        assert!(!ytdlp_update_changed_version(
            "yt-dlp is up to date (stable@2026.12.12)"
        ));

        let mut args = vec!["--skip-download".to_owned()];
        append_js_runtime_args(
            &mut args,
            &[
                "deno:/usr/local/bin/deno".to_owned(),
                "node:C:\\Program Files\\nodejs\\node.exe".to_owned(),
            ],
        );
        assert!(args
            .windows(2)
            .any(|w| w == ["--js-runtimes", "deno:/usr/local/bin/deno"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["--js-runtimes", "node:C:\\Program Files\\nodejs\\node.exe"]));
    }
}
