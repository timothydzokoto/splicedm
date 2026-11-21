use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::DownloadError;

/// Chrome/Firefox Native Messaging spec limits host -> browser messages to 1 MiB.
pub const MAX_NATIVE_MESSAGE_BYTES: usize = 1024 * 1024;
pub const BRIDGE_CONFIG_FILENAME: &str = "bridge.json";
pub const HOST_CONFIG_FILENAME: &str = "host.json";
pub const NATIVE_HOST_NAME: &str = "com.splicedm.host";

/// Optional browser HTTP context attached to a download or media inspection request.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RequestHeaders {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookie: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referer: Option<String>,
}

impl RequestHeaders {
    pub fn is_empty(&self) -> bool {
        self.cookie.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.user_agent.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.referer.as_deref().is_none_or(|s| s.trim().is_empty())
    }

    pub fn sanitized(&self) -> Self {
        Self {
            cookie: clean_header_value(self.cookie.as_deref()),
            user_agent: clean_header_value(self.user_agent.as_deref()),
            referer: clean_header_value(self.referer.as_deref()),
        }
    }
}

fn clean_header_value(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Strip CR/LF to prevent HTTP header injection.
    let safe: String = trimmed
        .chars()
        .filter(|&c| c != '\r' && c != '\n')
        .collect();
    if safe.is_empty() {
        None
    } else {
        Some(safe)
    }
}

/// Payload handed off from the browser extension to the SpliceDM desktop engine.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserHandoff {
    pub url: String,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub headers: RequestHeaders,
    #[serde(default)]
    pub tab_url: Option<String>,
    #[serde(default)]
    pub tab_title: Option<String>,
    #[serde(default)]
    pub is_media_stream: bool,
}

/// Fresh credentials returned by the browser extension during CDN auto-recovery.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RefreshedCredentials {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: RequestHeaders,
}

/// Messages sent from the browser extension (via Native Messaging) into `splicedm-host`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum NativeRequest {
    Ping,
    Subscribe,
    HandoffDownload {
        #[serde(flatten)]
        handoff: BrowserHandoff,
    },
    CredentialRefreshResponse {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        headers: RequestHeaders,
        #[serde(default)]
        error: Option<String>,
    },
}

/// Responses and desktop-initiated push requests sent from `splicedm-host` to the browser extension.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum NativeResponse {
    Pong {
        #[serde(rename = "desktopConnected")]
        desktop_connected: bool,
        #[serde(default, rename = "extensionSubscribed")]
        extension_subscribed: bool,
        version: String,
    },
    Subscribed {
        version: String,
    },
    Accepted {
        #[serde(rename = "handoffId")]
        handoff_id: String,
        #[serde(rename = "isMediaStream")]
        is_media_stream: bool,
    },
    RefreshCredentials {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(rename = "downloadId")]
        download_id: String,
        url: String,
        #[serde(default, rename = "tabUrl")]
        tab_url: Option<String>,
        reason: String,
    },
    Error {
        code: String,
        message: String,
    },
}

/// Authenticated envelope sent over the local loopback bridge between `splicedm-host` and Tauri.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeEnvelope {
    pub token: String,
    pub request: NativeRequest,
}

/// Runtime discovery config written by the Tauri desktop app on startup.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BridgeConfig {
    pub port: u16,
    pub token: String,
    pub pid: u32,
}

/// Persistent launch config written by SpliceDM so `splicedm-host` can auto-launch
/// the desktop app when a browser download is intercepted while SpliceDM is closed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HostLaunchConfig {
    pub exe_path: String,
}

/// Resolves the cross-platform SpliceDM app data directory where `bridge.json` lives.
/// Matches Tauri's `app.path().app_data_dir()` for identifier `com.splicedm.app`.
pub fn default_app_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .map(|dir| dir.join("com.splicedm.app"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| {
                home.join("Library")
                    .join("Application Support")
                    .join("com.splicedm.app")
            })
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .map(|h| h.join(".local").join("share"))
            })?;
        Some(base.join("com.splicedm.app"))
    }
}

pub fn default_bridge_config_path() -> Option<PathBuf> {
    default_app_data_dir().map(|dir| dir.join(BRIDGE_CONFIG_FILENAME))
}

pub fn default_host_config_path() -> Option<PathBuf> {
    default_app_data_dir().map(|dir| dir.join(HOST_CONFIG_FILENAME))
}

pub fn load_bridge_config(path: &Path) -> Result<BridgeConfig, DownloadError> {
    let raw = std::fs::read_to_string(path)?;
    serde_json::from_str(&raw).map_err(|err| DownloadError::Bridge(err.to_string()))
}

pub fn load_host_config(path: &Path) -> Result<HostLaunchConfig, DownloadError> {
    let raw = std::fs::read_to_string(path)?;
    serde_json::from_str(&raw).map_err(|err| DownloadError::Bridge(err.to_string()))
}

/// Reads a single Chrome/Firefox Native Messaging frame (4-byte LE length + JSON body).
/// Returns `Ok(None)` cleanly on EOF when the browser closes the port.
pub fn read_native_message<R: Read, T: for<'de> Deserialize<'de>>(
    reader: &mut R,
) -> Result<Option<T>, DownloadError> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(DownloadError::Io(err)),
    }

    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_NATIVE_MESSAGE_BYTES {
        return Err(DownloadError::Bridge(format!(
            "Invalid Native Messaging frame length: {len} bytes"
        )));
    }

    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;

    let parsed = serde_json::from_slice(&payload)
        .map_err(|err| DownloadError::Bridge(format!("Invalid Native Messaging JSON: {err}")))?;
    Ok(Some(parsed))
}

/// Writes a single Chrome/Firefox Native Messaging frame (4-byte LE length + JSON body).
pub fn write_native_message<W: Write, T: Serialize>(
    writer: &mut W,
    message: &T,
) -> Result<(), DownloadError> {
    let bytes = serde_json::to_vec(message)
        .map_err(|err| DownloadError::Bridge(format!("Failed to serialize response: {err}")))?;

    if bytes.len() > MAX_NATIVE_MESSAGE_BYTES {
        return Err(DownloadError::Bridge(format!(
            "Native Messaging response exceeds 1 MiB limit ({} bytes)",
            bytes.len()
        )));
    }

    let len = u32::try_from(bytes.len())
        .map_err(|_| DownloadError::Bridge("Message length overflow".to_owned()))?;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn roundtrips_native_messaging_frames() -> Result<(), Box<dyn std::error::Error>> {
        let req = NativeRequest::HandoffDownload {
            handoff: BrowserHandoff {
                url: "https://cdn.example.com/private/video.mp4".to_owned(),
                filename: Some("video.mp4".to_owned()),
                headers: RequestHeaders {
                    cookie: Some("session=abc123; theme=dark".to_owned()),
                    user_agent: Some("Mozilla/5.0 Chrome/130".to_owned()),
                    referer: Some("https://example.com/watch".to_owned()),
                },
                tab_url: Some("https://example.com/watch".to_owned()),
                tab_title: Some("Example Video".to_owned()),
                is_media_stream: false,
            },
        };

        let mut buf = Vec::new();
        write_native_message(&mut buf, &req)?;

        // Verify 4-byte LE prefix matches payload length.
        let encoded_len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        assert_eq!(encoded_len, buf.len() - 4);

        let mut cursor = Cursor::new(buf);
        let decoded: Option<NativeRequest> = read_native_message(&mut cursor)?;
        assert_eq!(decoded, Some(req));

        // Clean EOF returns Ok(None).
        let eof: Option<NativeRequest> = read_native_message(&mut cursor)?;
        assert_eq!(eof, None);

        Ok(())
    }

    #[test]
    fn rejects_oversized_native_frame() {
        let huge_len = ((MAX_NATIVE_MESSAGE_BYTES + 1) as u32).to_le_bytes();
        let mut cursor = Cursor::new(huge_len.to_vec());
        let res: Result<Option<NativeRequest>, _> = read_native_message(&mut cursor);
        assert!(matches!(res, Err(DownloadError::Bridge(_))));
    }

    #[test]
    fn strips_crlf_from_request_headers() {
        let dirty = RequestHeaders {
            cookie: Some("a=1\r\nX-Injected: evil".to_owned()),
            user_agent: Some("  SpliceTest\n ".to_owned()),
            referer: Some("   ".to_owned()),
        };
        let clean = dirty.sanitized();
        assert_eq!(clean.cookie.as_deref(), Some("a=1X-Injected: evil"));
        assert_eq!(clean.user_agent.as_deref(), Some("SpliceTest"));
        assert_eq!(clean.referer, None);
    }

    #[test]
    fn roundtrips_credential_refresh_messages() -> Result<(), Box<dyn std::error::Error>> {
        let push = NativeResponse::RefreshCredentials {
            request_id: "req-42".to_owned(),
            download_id: "dl-99".to_owned(),
            url: "https://cdn.example.com/file.bin?token=old".to_owned(),
            tab_url: Some("https://portal.example.com/downloads".to_owned()),
            reason: "HTTP 403 Forbidden".to_owned(),
        };
        let mut buf = Vec::new();
        write_native_message(&mut buf, &push)?;
        let mut cursor = Cursor::new(buf);
        let decoded: Option<NativeResponse> = read_native_message(&mut cursor)?;
        assert_eq!(decoded, Some(push));

        let reply = NativeRequest::CredentialRefreshResponse {
            request_id: "req-42".to_owned(),
            url: Some("https://cdn.example.com/file.bin?token=fresh".to_owned()),
            headers: RequestHeaders {
                cookie: Some("sid=fresh999".to_owned()),
                user_agent: Some("Chrome/130".to_owned()),
                referer: Some("https://portal.example.com/downloads".to_owned()),
            },
            error: None,
        };
        let mut buf2 = Vec::new();
        write_native_message(&mut buf2, &reply)?;
        let mut cursor2 = Cursor::new(buf2);
        let decoded2: Option<NativeRequest> = read_native_message(&mut cursor2)?;
        assert_eq!(decoded2, Some(reply));

        Ok(())
    }
}
