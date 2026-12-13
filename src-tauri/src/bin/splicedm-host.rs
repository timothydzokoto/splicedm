use std::io::{self, BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use splicedm_lib::protocol::{
    default_bridge_config_path, default_host_config_path, load_bridge_config, load_host_config,
    read_native_message, write_native_message, BridgeConfig, BridgeEnvelope, NativeRequest,
    NativeResponse,
};

const BRIDGE_CONNECT_TIMEOUT: Duration = Duration::from_millis(200);
const BRIDGE_IO_TIMEOUT: Duration = Duration::from_secs(3);
const AUTO_LAUNCH_WAIT: Duration = Duration::from_secs(12);
const AUTO_LAUNCH_POLL_INTERVAL: Duration = Duration::from_millis(50);

fn connect_bridge() -> Result<(TcpStream, BridgeConfig), NativeResponse> {
    let Some(config_path) = default_bridge_config_path() else {
        return Err(NativeResponse::Error {
            code: "CONFIG_PATH_ERROR".to_owned(),
            message: "Could not locate SpliceDM app data directory".to_owned(),
        });
    };

    let config = load_bridge_config(&config_path).map_err(|_| NativeResponse::Error {
        code: "APP_NOT_RUNNING".to_owned(),
        message: "SpliceDM desktop app is not running. Launch SpliceDM to capture downloads."
            .to_owned(),
    })?;

    let addr: SocketAddr = ([127, 0, 0, 1], config.port).into();
    let stream = TcpStream::connect_timeout(&addr, BRIDGE_CONNECT_TIMEOUT).map_err(|_| {
        NativeResponse::Error {
            code: "APP_NOT_RUNNING".to_owned(),
            message: "SpliceDM desktop bridge is unreachable. Launch or restart SpliceDM."
                .to_owned(),
        }
    })?;
    let _ = stream.set_nodelay(true);

    Ok((stream, config))
}

fn resolve_desktop_executable() -> Option<PathBuf> {
    if let Some(host_cfg_path) = default_host_config_path() {
        if let Ok(cfg) = load_host_config(&host_cfg_path) {
            let candidate = PathBuf::from(cfg.exe_path);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // Fallback: look for sibling `splicedm(.exe)` next to `splicedm-host(.exe)`.
    let current = std::env::current_exe().ok()?;
    let parent = current.parent()?;
    #[cfg(target_os = "windows")]
    let sibling = parent.join("splicedm.exe");
    #[cfg(not(target_os = "windows"))]
    let sibling = parent.join("splicedm");

    if sibling.is_file() {
        Some(sibling)
    } else {
        None
    }
}

/// Spawns SpliceDM desktop detached and waits until its loopback bridge comes online.
fn try_auto_launch_and_connect() -> Result<(TcpStream, BridgeConfig), NativeResponse> {
    let exe_path = resolve_desktop_executable().ok_or_else(|| NativeResponse::Error {
        code: "APP_NOT_RUNNING".to_owned(),
        message: "SpliceDM desktop app is not running and executable path could not be located."
            .to_owned(),
    })?;

    // Remove any stale `bridge.json` left behind by a previous unclean exit so the
    // poll loop never stalls retrying a dead port while the new instance starts up.
    if let Some(config_path) = default_bridge_config_path() {
        let _ = std::fs::remove_file(config_path);
    }

    let mut cmd = Command::new(&exe_path);
    // Launch with `--minimized` so cold-start browser handoffs do not flash the
    // full main window; the desktop app opens the compact floating mini-window
    // (or the main window if compact mode is disabled) once the handoff arrives.
    cmd.arg("--minimized")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }

    cmd.spawn().map_err(|err| NativeResponse::Error {
        code: "AUTO_LAUNCH_FAILED".to_owned(),
        message: format!("Could not auto-launch SpliceDM: {err}"),
    })?;

    let deadline = Instant::now() + AUTO_LAUNCH_WAIT;
    while Instant::now() < deadline {
        thread::sleep(AUTO_LAUNCH_POLL_INTERVAL);
        if let Ok(conn) = connect_bridge() {
            return Ok(conn);
        }
    }

    Err(NativeResponse::Error {
        code: "APP_LAUNCH_TIMEOUT".to_owned(),
        message: "SpliceDM desktop launched but bridge did not become ready in time.".to_owned(),
    })
}

fn write_envelope(writer: &mut TcpStream, token: &str, request: NativeRequest) -> io::Result<()> {
    let envelope = BridgeEnvelope {
        token: token.to_owned(),
        request,
    };
    let mut payload = serde_json::to_string(&envelope)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    payload.push('\n');
    writer.write_all(payload.as_bytes())?;
    writer.flush()
}

fn forward_oneshot(request: NativeRequest) -> NativeResponse {
    let allow_auto_launch = matches!(request, NativeRequest::HandoffDownload { .. });

    let (stream, config) = match connect_bridge() {
        Ok(pair) => pair,
        Err(err_resp) => {
            if allow_auto_launch {
                match try_auto_launch_and_connect() {
                    Ok(pair) => pair,
                    Err(launch_err) => return launch_err,
                }
            } else {
                return match request {
                    NativeRequest::Ping => NativeResponse::Pong {
                        desktop_connected: false,
                        extension_subscribed: false,
                        version: env!("CARGO_PKG_VERSION").to_owned(),
                    },
                    _ => err_resp,
                };
            }
        }
    };

    let _ = stream.set_read_timeout(Some(BRIDGE_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(BRIDGE_IO_TIMEOUT));

    let mut writer = match stream.try_clone() {
        Ok(s) => s,
        Err(err) => {
            return NativeResponse::Error {
                code: "BRIDGE_IO_ERROR".to_owned(),
                message: err.to_string(),
            };
        }
    };

    if let Err(err) = write_envelope(&mut writer, &config.token, request) {
        return NativeResponse::Error {
            code: "BRIDGE_WRITE_ERROR".to_owned(),
            message: err.to_string(),
        };
    }

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) => NativeResponse::Error {
            code: "BRIDGE_CLOSED".to_owned(),
            message: "Desktop bridge closed connection unexpectedly".to_owned(),
        },
        Ok(_) => serde_json::from_str::<NativeResponse>(line.trim()).unwrap_or_else(|err| {
            NativeResponse::Error {
                code: "INVALID_BRIDGE_RESPONSE".to_owned(),
                message: err.to_string(),
            }
        }),
        Err(err) => NativeResponse::Error {
            code: "BRIDGE_READ_ERROR".to_owned(),
            message: err.to_string(),
        },
    }
}

/// Runs a persistent bidirectional Native Messaging session after `NativeRequest::Subscribe`
/// so SpliceDM desktop can push `RefreshCredentials` requests to the browser extension.
fn run_subscribed_session(
    input: &mut impl io::Read,
    stdout: Arc<Mutex<io::Stdout>>,
) -> Result<(), ()> {
    let (stream, config) = match connect_bridge() {
        Ok(pair) => pair,
        Err(err_resp) => {
            if let Ok(mut out) = stdout.lock() {
                let _ = write_native_message(&mut *out, &err_resp);
            }
            return Err(());
        }
    };

    // Disable timeouts for the persistent full-duplex bridge stream.
    let _ = stream.set_read_timeout(None);
    let _ = stream.set_write_timeout(None);

    let mut writer = match stream.try_clone() {
        Ok(s) => s,
        Err(err) => {
            if let Ok(mut out) = stdout.lock() {
                let _ = write_native_message(
                    &mut *out,
                    &NativeResponse::Error {
                        code: "BRIDGE_IO_ERROR".to_owned(),
                        message: err.to_string(),
                    },
                );
            }
            return Err(());
        }
    };

    if let Err(err) = write_envelope(&mut writer, &config.token, NativeRequest::Subscribe) {
        if let Ok(mut out) = stdout.lock() {
            let _ = write_native_message(
                &mut *out,
                &NativeResponse::Error {
                    code: "BRIDGE_WRITE_ERROR".to_owned(),
                    message: err.to_string(),
                },
            );
        }
        return Err(());
    }

    // Background thread: forward desktop bridge JSON lines -> Chrome stdout frames.
    let stdout_reader_thread = Arc::clone(&stdout);
    let tcp_to_stdout = thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(resp) = serde_json::from_str::<NativeResponse>(trimmed) {
                        if let Ok(mut out) = stdout_reader_thread.lock() {
                            if write_native_message(&mut *out, &resp).is_err() {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                }
            }
        }
    });

    // Main thread: forward Chrome stdin frames -> authenticated desktop bridge JSON lines.
    loop {
        match read_native_message::<_, NativeRequest>(input) {
            Ok(Some(req)) => {
                if write_envelope(&mut writer, &config.token, req).is_err() {
                    break;
                }
            }
            Ok(None) | Err(_) => break,
        }
    }

    let _ = writer.shutdown(std::net::Shutdown::Both);
    let _ = tcp_to_stdout.join();
    Ok(())
}

fn main() {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let stdout = Arc::new(Mutex::new(io::stdout()));

    loop {
        match read_native_message::<_, NativeRequest>(&mut input) {
            Ok(Some(NativeRequest::Subscribe)) => {
                let _ = run_subscribed_session(&mut input, Arc::clone(&stdout));
                break;
            }
            Ok(Some(request)) => {
                let response = forward_oneshot(request);
                let write_ok = stdout
                    .lock()
                    .map(|mut out| write_native_message(&mut *out, &response).is_ok())
                    .unwrap_or(false);
                if !write_ok {
                    break;
                }
            }
            Ok(None) => {
                break;
            }
            Err(err) => {
                let resp = NativeResponse::Error {
                    code: "PROTOCOL_ERROR".to_owned(),
                    message: err.to_string(),
                };
                if let Ok(mut out) = stdout.lock() {
                    let _ = write_native_message(&mut *out, &resp);
                }
                break;
            }
        }
    }
}
