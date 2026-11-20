use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use url::Url;
use uuid::Uuid;

use crate::error::DownloadError;
use crate::media::detect_stream_url;
use crate::protocol::{
    BridgeConfig, BridgeEnvelope, BrowserHandoff, NativeRequest, NativeResponse,
    MAX_NATIVE_MESSAGE_BYTES,
};

/// Event emitted to the Tauri desktop frontend when the browser extension hands off a URL.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserHandoffEvent {
    pub handoff_id: String,
    pub url: String,
    pub filename: Option<String>,
    pub headers: crate::protocol::RequestHeaders,
    pub tab_url: Option<String>,
    pub tab_title: Option<String>,
    pub is_media_stream: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeStatus {
    pub running: bool,
    pub port: u16,
    pub config_path: String,
}

/// Running local loopback IPC server that receives authenticated Native Messaging
/// handoffs from `splicedm-host`.
pub struct BridgeServer {
    port: u16,
    config_path: PathBuf,
    task: tokio::task::JoinHandle<()>,
}

impl BridgeServer {
    pub async fn start(
        config_path: PathBuf,
        handoff_tx: mpsc::Sender<BrowserHandoffEvent>,
    ) -> Result<Self, DownloadError> {
        if let Some(parent) = config_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());

        let config = BridgeConfig {
            port,
            token: token.clone(),
            pid: std::process::id(),
        };
        let serialized = serde_json::to_string_pretty(&config)
            .map_err(|err| DownloadError::Bridge(err.to_string()))?;
        tokio::fs::write(&config_path, serialized).await?;

        let shared_token = Arc::new(token);
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _peer)) = listener.accept().await else {
                    break;
                };
                let expected_token = Arc::clone(&shared_token);
                let tx = handoff_tx.clone();
                tokio::spawn(async move {
                    let _ = handle_bridge_connection(stream, &expected_token, &tx).await;
                });
            }
        });

        Ok(Self {
            port,
            config_path,
            task,
        })
    }

    pub fn status(&self) -> BridgeStatus {
        BridgeStatus {
            running: !self.task.is_finished(),
            port: self.port,
            config_path: self.config_path.to_string_lossy().into_owned(),
        }
    }
}

impl Drop for BridgeServer {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.config_path);
    }
}

async fn handle_bridge_connection(
    stream: TcpStream,
    expected_token: &str,
    handoff_tx: &mpsc::Sender<BrowserHandoffEvent>,
) -> Result<(), DownloadError> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();

    loop {
        line.clear();
        let bytes_read = reader.read_line(&mut line).await?;
        if bytes_read == 0 {
            break;
        }
        if bytes_read > MAX_NATIVE_MESSAGE_BYTES {
            let err_resp = NativeResponse::Error {
                code: "PAYLOAD_TOO_LARGE".to_owned(),
                message: "Bridge message exceeded maximum allowed size".to_owned(),
            };
            write_json_line(&mut write_half, &err_resp).await?;
            break;
        }

        let response = match serde_json::from_str::<BridgeEnvelope>(line.trim()) {
            Ok(envelope) => {
                if !constant_time_eq(envelope.token.as_bytes(), expected_token.as_bytes()) {
                    NativeResponse::Error {
                        code: "UNAUTHORIZED".to_owned(),
                        message: "Invalid bridge session token".to_owned(),
                    }
                } else {
                    process_request(envelope.request, handoff_tx).await
                }
            }
            Err(err) => NativeResponse::Error {
                code: "INVALID_JSON".to_owned(),
                message: format!("Malformed bridge request: {err}"),
            },
        };

        write_json_line(&mut write_half, &response).await?;
    }

    Ok(())
}

async fn process_request(
    request: NativeRequest,
    handoff_tx: &mpsc::Sender<BrowserHandoffEvent>,
) -> NativeResponse {
    match request {
        NativeRequest::Ping => NativeResponse::Pong {
            desktop_connected: true,
            version: env!("CARGO_PKG_VERSION").to_owned(),
        },
        NativeRequest::HandoffDownload { handoff } => handle_handoff(handoff, handoff_tx).await,
    }
}

async fn handle_handoff(
    handoff: BrowserHandoff,
    handoff_tx: &mpsc::Sender<BrowserHandoffEvent>,
) -> NativeResponse {
    let trimmed_url = handoff.url.trim();
    let parsed = match Url::parse(trimmed_url) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => u,
        Ok(u) => {
            return NativeResponse::Error {
                code: "UNSUPPORTED_SCHEME".to_owned(),
                message: format!("Unsupported URL scheme '{}'", u.scheme()),
            };
        }
        Err(err) => {
            return NativeResponse::Error {
                code: "INVALID_URL".to_owned(),
                message: format!("Invalid URL: {err}"),
            };
        }
    };

    let is_media_stream = handoff.is_media_stream || detect_stream_url(parsed.as_str()).is_some();
    let handoff_id = Uuid::new_v4().to_string();

    let event = BrowserHandoffEvent {
        handoff_id: handoff_id.clone(),
        url: parsed.to_string(),
        filename: handoff
            .filename
            .map(|f| f.trim().to_owned())
            .filter(|f| !f.is_empty()),
        headers: handoff.headers.sanitized(),
        tab_url: handoff.tab_url,
        tab_title: handoff.tab_title,
        is_media_stream,
    };

    if handoff_tx.send(event).await.is_err() {
        return NativeResponse::Error {
            code: "DESKTOP_UNAVAILABLE".to_owned(),
            message: "SpliceDM desktop receiver is closed".to_owned(),
        };
    }

    NativeResponse::Accepted {
        handoff_id,
        is_media_stream,
    }
}

async fn write_json_line<W: AsyncWriteExt + Unpin, T: Serialize>(
    writer: &mut W,
    value: &T,
) -> Result<(), DownloadError> {
    let mut payload =
        serde_json::to_string(value).map_err(|err| DownloadError::Bridge(err.to_string()))?;
    payload.push('\n');
    writer.write_all(payload.as_bytes()).await?;
    writer.flush().await?;
    Ok(())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{load_bridge_config, RequestHeaders};

    #[tokio::test]
    async fn bridge_authenticates_and_forwards_browser_handoff(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let temp_dir = tempfile::tempdir()?;
        let config_path = temp_dir.path().join("bridge.json");
        let (tx, mut rx) = mpsc::channel(16);

        let server = BridgeServer::start(config_path.clone(), tx).await?;
        let cfg = load_bridge_config(&config_path)?;
        assert_eq!(cfg.port, server.status().port);

        let stream = TcpStream::connect(("127.0.0.1", cfg.port)).await?;
        let (read_half, mut write_half) = stream.into_split();
        let mut reader = BufReader::new(read_half);

        // 1. Reject invalid token.
        let bad_env = BridgeEnvelope {
            token: "wrong-token".to_owned(),
            request: NativeRequest::Ping,
        };
        write_json_line(&mut write_half, &bad_env).await?;
        let mut resp_line = String::new();
        reader.read_line(&mut resp_line).await?;
        let resp: NativeResponse = serde_json::from_str(resp_line.trim())?;
        assert!(matches!(resp, NativeResponse::Error { ref code, .. } if code == "UNAUTHORIZED"));

        // 2. Accept valid Ping.
        let ping_env = BridgeEnvelope {
            token: cfg.token.clone(),
            request: NativeRequest::Ping,
        };
        write_json_line(&mut write_half, &ping_env).await?;
        resp_line.clear();
        reader.read_line(&mut resp_line).await?;
        let pong: NativeResponse = serde_json::from_str(resp_line.trim())?;
        assert!(matches!(
            pong,
            NativeResponse::Pong {
                desktop_connected: true,
                ..
            }
        ));

        // 3. Forward HandoffDownload with cookies and User-Agent.
        let handoff_env = BridgeEnvelope {
            token: cfg.token,
            request: NativeRequest::HandoffDownload {
                handoff: BrowserHandoff {
                    url: "https://cdn.example.com/live/master.m3u8".to_owned(),
                    filename: None,
                    headers: RequestHeaders {
                        cookie: Some("auth=tok123".to_owned()),
                        user_agent: Some("Chrome/130".to_owned()),
                        referer: Some("https://site.example/player".to_owned()),
                    },
                    tab_url: Some("https://site.example/player".to_owned()),
                    tab_title: Some("Live Stream".to_owned()),
                    is_media_stream: false,
                },
            },
        };
        write_json_line(&mut write_half, &handoff_env).await?;
        resp_line.clear();
        reader.read_line(&mut resp_line).await?;
        let accepted: NativeResponse = serde_json::from_str(resp_line.trim())?;
        assert!(matches!(
            accepted,
            NativeResponse::Accepted {
                is_media_stream: true,
                ..
            }
        ));

        let delivered = rx.recv().await.ok_or("handoff event missing")?;
        assert_eq!(delivered.url, "https://cdn.example.com/live/master.m3u8");
        assert!(delivered.is_media_stream);
        assert_eq!(delivered.headers.cookie.as_deref(), Some("auth=tok123"));
        assert_eq!(delivered.headers.user_agent.as_deref(), Some("Chrome/130"));

        drop(server);
        assert!(!config_path.exists());

        Ok(())
    }
}
