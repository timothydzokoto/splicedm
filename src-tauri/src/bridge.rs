use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, watch, Mutex};
use url::Url;
use uuid::Uuid;

use crate::downloader::CredentialRefresher;
use crate::error::DownloadError;
use crate::media::detect_stream_url;
use crate::protocol::{
    BridgeConfig, BridgeEnvelope, BrowserHandoff, NativeRequest, NativeResponse,
    RefreshedCredentials, MAX_NATIVE_MESSAGE_BYTES,
};

const RECOVERY_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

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
    pub extension_connected: bool,
}

struct ActiveSubscriber {
    session_id: u64,
    tx: mpsc::Sender<NativeResponse>,
}

/// Coordinates reverse-direction CDN credential refresh requests from the Rust download
/// engine to the connected Chrome/Edge/Firefox extension over Native Messaging.
pub struct RecoveryBroker {
    next_session_id: AtomicU64,
    subscriber: Mutex<Option<ActiveSubscriber>>,
    pending: Mutex<HashMap<String, oneshot::Sender<Result<RefreshedCredentials, DownloadError>>>>,
    connected_tx: watch::Sender<bool>,
}

impl RecoveryBroker {
    pub fn new() -> (Arc<Self>, watch::Receiver<bool>) {
        let (connected_tx, connected_rx) = watch::channel(false);
        let broker = Arc::new(Self {
            next_session_id: AtomicU64::new(1),
            subscriber: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            connected_tx,
        });
        (broker, connected_rx)
    }

    pub fn is_extension_connected(&self) -> bool {
        *self.connected_tx.borrow()
    }

    async fn register_subscriber(&self, tx: mpsc::Sender<NativeResponse>) -> u64 {
        let session_id = self.next_session_id.fetch_add(1, Ordering::SeqCst);
        let mut guard = self.subscriber.lock().await;
        *guard = Some(ActiveSubscriber { session_id, tx });
        let _ = self.connected_tx.send(true);
        session_id
    }

    async fn unregister_subscriber(&self, session_id: u64) {
        let mut guard = self.subscriber.lock().await;
        if guard.as_ref().is_some_and(|s| s.session_id == session_id) {
            *guard = None;
            let _ = self.connected_tx.send(false);

            // Fail any in-flight refresh waiters immediately rather than waiting for timeout.
            let mut pending = self.pending.lock().await;
            for (_, waiter) in pending.drain() {
                let _ = waiter.send(Err(DownloadError::Bridge(
                    "Browser extension disconnected before returning refreshed credentials"
                        .to_owned(),
                )));
            }
        }
    }

    async fn resolve_refresh(
        &self,
        request_id: &str,
        result: Result<RefreshedCredentials, DownloadError>,
    ) {
        let mut pending = self.pending.lock().await;
        if let Some(waiter) = pending.remove(request_id) {
            let _ = waiter.send(result);
        }
    }

    pub async fn request_fresh_credentials(
        &self,
        download_id: &str,
        url: &str,
        tab_url: Option<&str>,
        reason: &str,
        timeout: Duration,
    ) -> Result<RefreshedCredentials, DownloadError> {
        let tx = {
            let guard = self.subscriber.lock().await;
            guard.as_ref().map(|s| s.tx.clone())
        }
        .ok_or_else(|| {
            DownloadError::Bridge(
                "No browser extension is currently connected for CDN credential recovery"
                    .to_owned(),
            )
        })?;

        let request_id = Uuid::new_v4().to_string();
        let (resp_tx, resp_rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().await;
            pending.insert(request_id.clone(), resp_tx);
        }

        let push = NativeResponse::RefreshCredentials {
            request_id: request_id.clone(),
            download_id: download_id.to_owned(),
            url: url.to_owned(),
            tab_url: tab_url.map(str::to_owned),
            reason: reason.to_owned(),
        };

        if tx.send(push).await.is_err() {
            let mut pending = self.pending.lock().await;
            pending.remove(&request_id);
            return Err(DownloadError::Bridge(
                "Failed to deliver credential refresh request to browser extension".to_owned(),
            ));
        }

        match tokio::time::timeout(timeout, resp_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(DownloadError::Bridge(
                "Credential refresh waiter closed unexpectedly".to_owned(),
            )),
            Err(_) => {
                let mut pending = self.pending.lock().await;
                pending.remove(&request_id);
                Err(DownloadError::Bridge(
                    "Timed out waiting for browser extension to refresh CDN credentials".to_owned(),
                ))
            }
        }
    }
}

impl CredentialRefresher for RecoveryBroker {
    fn refresh_credentials<'a>(
        &'a self,
        download_id: &'a str,
        url: &'a str,
        tab_url: Option<&'a str>,
        reason: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<RefreshedCredentials, DownloadError>> + Send + 'a>> {
        Box::pin(async move {
            self.request_fresh_credentials(
                download_id,
                url,
                tab_url,
                reason,
                RECOVERY_REQUEST_TIMEOUT,
            )
            .await
        })
    }
}

/// Running local loopback IPC server that receives authenticated Native Messaging
/// handoffs from `splicedm-host` and relays CDN recovery prompts back to Chrome.
pub struct BridgeServer {
    port: u16,
    config_path: PathBuf,
    broker: Arc<RecoveryBroker>,
    task: tokio::task::JoinHandle<()>,
}

impl BridgeServer {
    pub async fn start(
        config_path: PathBuf,
        handoff_tx: mpsc::Sender<BrowserHandoffEvent>,
    ) -> Result<(Self, watch::Receiver<bool>), DownloadError> {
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

        let (broker, connected_rx) = RecoveryBroker::new();
        let shared_token = Arc::new(token);
        let task_broker = Arc::clone(&broker);

        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _peer)) = listener.accept().await else {
                    break;
                };
                let _ = stream.set_nodelay(true);
                let expected_token = Arc::clone(&shared_token);
                let tx = handoff_tx.clone();
                let conn_broker = Arc::clone(&task_broker);
                tokio::spawn(async move {
                    let _ =
                        handle_bridge_connection(stream, &expected_token, &tx, conn_broker).await;
                });
            }
        });

        Ok((
            Self {
                port,
                config_path,
                broker,
                task,
            },
            connected_rx,
        ))
    }

    pub fn broker(&self) -> Arc<RecoveryBroker> {
        Arc::clone(&self.broker)
    }

    pub fn status(&self) -> BridgeStatus {
        BridgeStatus {
            running: !self.task.is_finished(),
            port: self.port,
            config_path: self.config_path.to_string_lossy().into_owned(),
            extension_connected: self.broker.is_extension_connected(),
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
    broker: Arc<RecoveryBroker>,
) -> Result<(), DownloadError> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();

    let mut session_id: Option<u64> = None;
    let mut push_rx: Option<mpsc::Receiver<NativeResponse>> = None;

    loop {
        line.clear();

        if let Some(ref mut rx) = push_rx {
            tokio::select! {
                biased;
                maybe_push = rx.recv() => {
                    match maybe_push {
                        Some(msg) => {
                            if write_json_line(&mut write_half, &msg).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                read_res = reader.read_line(&mut line) => {
                    let bytes_read = match read_res {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    if !handle_incoming_line(
                        &line,
                        bytes_read,
                        expected_token,
                        handoff_tx,
                        &broker,
                        &mut write_half,
                        &mut session_id,
                        &mut None,
                    ).await? {
                        break;
                    }
                }
            }
        } else {
            let bytes_read = reader.read_line(&mut line).await?;
            if bytes_read == 0 {
                break;
            }
            if !handle_incoming_line(
                &line,
                bytes_read,
                expected_token,
                handoff_tx,
                &broker,
                &mut write_half,
                &mut session_id,
                &mut push_rx,
            )
            .await?
            {
                break;
            }
        }
    }

    if let Some(id) = session_id {
        broker.unregister_subscriber(id).await;
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn handle_incoming_line<W: AsyncWriteExt + Unpin>(
    line: &str,
    bytes_read: usize,
    expected_token: &str,
    handoff_tx: &mpsc::Sender<BrowserHandoffEvent>,
    broker: &Arc<RecoveryBroker>,
    write_half: &mut W,
    session_id: &mut Option<u64>,
    push_rx_slot: &mut Option<mpsc::Receiver<NativeResponse>>,
) -> Result<bool, DownloadError> {
    if bytes_read > MAX_NATIVE_MESSAGE_BYTES {
        let err_resp = NativeResponse::Error {
            code: "PAYLOAD_TOO_LARGE".to_owned(),
            message: "Bridge message exceeded maximum allowed size".to_owned(),
        };
        write_json_line(write_half, &err_resp).await?;
        return Ok(false);
    }

    let envelope = match serde_json::from_str::<BridgeEnvelope>(line.trim()) {
        Ok(env) => env,
        Err(err) => {
            let resp = NativeResponse::Error {
                code: "INVALID_JSON".to_owned(),
                message: format!("Malformed bridge request: {err}"),
            };
            write_json_line(write_half, &resp).await?;
            return Ok(true);
        }
    };

    if !constant_time_eq(envelope.token.as_bytes(), expected_token.as_bytes()) {
        let resp = NativeResponse::Error {
            code: "UNAUTHORIZED".to_owned(),
            message: "Invalid bridge session token".to_owned(),
        };
        write_json_line(write_half, &resp).await?;
        return Ok(true);
    }

    match envelope.request {
        NativeRequest::Ping => {
            let resp = NativeResponse::Pong {
                desktop_connected: true,
                extension_subscribed: broker.is_extension_connected(),
                version: env!("CARGO_PKG_VERSION").to_owned(),
            };
            write_json_line(write_half, &resp).await?;
        }
        NativeRequest::Subscribe => {
            if session_id.is_none() {
                let (tx, rx) = mpsc::channel::<NativeResponse>(32);
                let id = broker.register_subscriber(tx).await;
                *session_id = Some(id);
                *push_rx_slot = Some(rx);
            }
            let resp = NativeResponse::Subscribed {
                version: env!("CARGO_PKG_VERSION").to_owned(),
            };
            write_json_line(write_half, &resp).await?;
        }
        NativeRequest::HandoffDownload { handoff } => {
            let resp = handle_handoff(handoff, handoff_tx).await;
            write_json_line(write_half, &resp).await?;
        }
        NativeRequest::CredentialRefreshResponse {
            request_id,
            url,
            headers,
            error,
        } => {
            let outcome = match error {
                Some(msg) if !msg.trim().is_empty() => Err(DownloadError::Bridge(msg)),
                _ => Ok(RefreshedCredentials {
                    url: url.map(|u| u.trim().to_owned()).filter(|u| !u.is_empty()),
                    headers: headers.sanitized(),
                }),
            };
            broker.resolve_refresh(&request_id, outcome).await;
        }
    }

    Ok(true)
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

        let (server, _conn_rx) = BridgeServer::start(config_path.clone(), tx).await?;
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

    #[tokio::test]
    async fn bridge_roundtrips_bidirectional_credential_refresh(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let temp_dir = tempfile::tempdir()?;
        let config_path = temp_dir.path().join("bridge.json");
        let (tx, _rx) = mpsc::channel(16);

        let (server, _conn_rx) = BridgeServer::start(config_path.clone(), tx).await?;
        let cfg = load_bridge_config(&config_path)?;
        let broker = server.broker();

        let stream = TcpStream::connect(("127.0.0.1", cfg.port)).await?;
        let (read_half, mut write_half) = stream.into_split();
        let mut reader = BufReader::new(read_half);

        // Extension subscribes on its persistent Native Messaging connection.
        write_json_line(
            &mut write_half,
            &BridgeEnvelope {
                token: cfg.token.clone(),
                request: NativeRequest::Subscribe,
            },
        )
        .await?;

        let mut line = String::new();
        reader.read_line(&mut line).await?;
        let sub_ack: NativeResponse = serde_json::from_str(line.trim())?;
        assert!(matches!(sub_ack, NativeResponse::Subscribed { .. }));
        assert!(broker.is_extension_connected());

        // Simulate Chrome extension listening for desktop push and replying with fresh cookies.
        let token_for_ext = cfg.token.clone();
        let ext_task = tokio::spawn(async move {
            let mut push_line = String::new();
            let _ = reader.read_line(&mut push_line).await;
            let parsed: NativeResponse = serde_json::from_str(push_line.trim()).ok()?;
            if let NativeResponse::RefreshCredentials { request_id, .. } = parsed {
                let reply = BridgeEnvelope {
                    token: token_for_ext,
                    request: NativeRequest::CredentialRefreshResponse {
                        request_id,
                        url: Some("https://cdn.example.com/archive.iso?sig=fresh".to_owned()),
                        headers: RequestHeaders {
                            cookie: Some("session=fresh_cookie".to_owned()),
                            user_agent: Some("Chrome/131".to_owned()),
                            referer: Some("https://portal.example.com/".to_owned()),
                        },
                        error: None,
                    },
                };
                let _ = write_json_line(&mut write_half, &reply).await;
                return Some(());
            }
            None
        });

        let refreshed = broker
            .request_fresh_credentials(
                "dl-403",
                "https://cdn.example.com/archive.iso?sig=expired",
                Some("https://portal.example.com/"),
                "HTTP 403 Forbidden",
                Duration::from_secs(5),
            )
            .await?;

        ext_task.await?;

        assert_eq!(
            refreshed.url.as_deref(),
            Some("https://cdn.example.com/archive.iso?sig=fresh")
        );
        assert_eq!(
            refreshed.headers.cookie.as_deref(),
            Some("session=fresh_cookie")
        );
        assert_eq!(refreshed.headers.user_agent.as_deref(), Some("Chrome/131"));

        Ok(())
    }

    #[tokio::test]
    async fn bridge_handles_handoff_on_persistent_subscribed_connection(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let cfg_path = dir.path().join("bridge.json");
        let (handoff_tx, mut handoff_rx) = mpsc::channel(8);
        let (_server, _conn_rx) = BridgeServer::start(cfg_path.clone(), handoff_tx).await?;
        let cfg = crate::protocol::load_bridge_config(&cfg_path)?;

        let stream = TcpStream::connect(("127.0.0.1", cfg.port)).await?;
        let (read_half, mut write_half) = stream.into_split();
        let mut reader = BufReader::new(read_half);

        write_json_line(
            &mut write_half,
            &BridgeEnvelope {
                token: cfg.token.clone(),
                request: NativeRequest::Subscribe,
            },
        )
        .await?;
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        assert!(matches!(
            serde_json::from_str::<NativeResponse>(line.trim())?,
            NativeResponse::Subscribed { .. }
        ));

        // Send a HandoffDownload over the exact same persistent subscribed TCP connection.
        write_json_line(
            &mut write_half,
            &BridgeEnvelope {
                token: cfg.token,
                request: NativeRequest::HandoffDownload {
                    handoff: BrowserHandoff {
                        url: "https://cdn.example.com/fast.zip".to_owned(),
                        filename: Some("fast.zip".to_owned()),
                        headers: RequestHeaders::default(),
                        tab_url: None,
                        tab_title: None,
                        is_media_stream: false,
                    },
                },
            },
        )
        .await?;

        line.clear();
        reader.read_line(&mut line).await?;
        assert!(matches!(
            serde_json::from_str::<NativeResponse>(line.trim())?,
            NativeResponse::Accepted {
                is_media_stream: false,
                ..
            }
        ));

        let received = handoff_rx.recv().await.ok_or("missing handoff event")?;
        assert_eq!(received.url, "https://cdn.example.com/fast.zip");
        Ok(())
    }
}
