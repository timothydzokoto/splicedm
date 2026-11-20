use std::io::{self, BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use splicedm_lib::protocol::{
    default_bridge_config_path, load_bridge_config, read_native_message, write_native_message,
    BridgeEnvelope, NativeRequest, NativeResponse,
};

const BRIDGE_IO_TIMEOUT: Duration = Duration::from_secs(3);

fn forward_to_desktop(request: NativeRequest) -> NativeResponse {
    let Some(config_path) = default_bridge_config_path() else {
        return NativeResponse::Error {
            code: "CONFIG_PATH_ERROR".to_owned(),
            message: "Could not locate SpliceDM app data directory".to_owned(),
        };
    };

    let config = match load_bridge_config(&config_path) {
        Ok(cfg) => cfg,
        Err(_) => {
            return match request {
                NativeRequest::Ping => NativeResponse::Pong {
                    desktop_connected: false,
                    version: env!("CARGO_PKG_VERSION").to_owned(),
                },
                NativeRequest::HandoffDownload { .. } => NativeResponse::Error {
                    code: "APP_NOT_RUNNING".to_owned(),
                    message: "SpliceDM desktop app is not running. Launch SpliceDM to capture downloads."
                        .to_owned(),
                },
            };
        }
    };

    let addr: SocketAddr = ([127, 0, 0, 1], config.port).into();
    let stream = match TcpStream::connect_timeout(&addr, BRIDGE_IO_TIMEOUT) {
        Ok(s) => s,
        Err(_) => {
            return match request {
                NativeRequest::Ping => NativeResponse::Pong {
                    desktop_connected: false,
                    version: env!("CARGO_PKG_VERSION").to_owned(),
                },
                NativeRequest::HandoffDownload { .. } => NativeResponse::Error {
                    code: "APP_NOT_RUNNING".to_owned(),
                    message: "SpliceDM desktop bridge is unreachable. Launch or restart SpliceDM."
                        .to_owned(),
                },
            };
        }
    };

    let _ = stream.set_read_timeout(Some(BRIDGE_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(BRIDGE_IO_TIMEOUT));

    let envelope = BridgeEnvelope {
        token: config.token,
        request,
    };

    let mut payload = match serde_json::to_string(&envelope) {
        Ok(s) => s,
        Err(err) => {
            return NativeResponse::Error {
                code: "SERIALIZE_ERROR".to_owned(),
                message: err.to_string(),
            };
        }
    };
    payload.push('\n');

    let mut writer = match stream.try_clone() {
        Ok(s) => s,
        Err(err) => {
            return NativeResponse::Error {
                code: "BRIDGE_IO_ERROR".to_owned(),
                message: err.to_string(),
            };
        }
    };

    if let Err(err) = writer.write_all(payload.as_bytes()).and_then(|()| writer.flush()) {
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

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();

    loop {
        match read_native_message::<_, NativeRequest>(&mut input) {
            Ok(Some(request)) => {
                let response = forward_to_desktop(request);
                if write_native_message(&mut output, &response).is_err() {
                    break;
                }
            }
            Ok(None) => {
                // Browser closed Native Messaging port cleanly.
                break;
            }
            Err(err) => {
                let resp = NativeResponse::Error {
                    code: "PROTOCOL_ERROR".to_owned(),
                    message: err.to_string(),
                };
                let _ = write_native_message(&mut output, &resp);
                break;
            }
        }
    }
}
