use serde::Serialize;
use thiserror::Error;

/// Domain errors returned by the SpliceDM download engine and Tauri IPC commands.
#[derive(Debug, Error)]
pub enum DownloadError {
    #[error("Invalid URL '{url}': {reason}")]
    InvalidUrl { url: String, reason: String },

    #[error("Unsupported URL scheme '{scheme}': only http and https are supported")]
    UnsupportedScheme { scheme: String },

    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("Server returned HTTP error status {status}")]
    HttpStatus { status: u16 },

    #[error("Server did not honor byte-range request (expected HTTP 206, got {status})")]
    RangeNotHonored { status: u16 },

    #[error("Remote file changed since download was paused; restart required")]
    RemoteFileChanged,

    #[error("Filesystem error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Database error: {0}")]
    Database(String),

    #[error("Could not resolve a default directory: {0}")]
    NoSystemDir(&'static str),

    #[error("Download was paused")]
    Paused,

    #[error("Download was cancelled")]
    Cancelled,

    #[error("Download with id '{0}' was not found")]
    NotFound(String),

    #[error("Download '{0}' is already active")]
    AlreadyActive(String),

    #[error("Download '{id}' cannot be resumed: {reason}")]
    NotResumable { id: String, reason: String },

    #[error("Internal worker task failed: {0}")]
    TaskJoin(String),

    #[error("Sidecar '{binary}' failed: {message}")]
    Sidecar {
        binary: &'static str,
        message: String,
    },

    #[error("Failed to parse media metadata: {0}")]
    MediaParse(String),

    #[error("Native Messaging bridge error: {0}")]
    Bridge(String),
}

impl From<rusqlite::Error> for DownloadError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Database(err.to_string())
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SerializedDownloadError {
    code: &'static str,
    message: String,
}

impl Serialize for DownloadError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let code = match self {
            Self::InvalidUrl { .. } => "INVALID_URL",
            Self::UnsupportedScheme { .. } => "UNSUPPORTED_SCHEME",
            Self::Http(_) => "HTTP_ERROR",
            Self::HttpStatus { .. } => "HTTP_STATUS",
            Self::RangeNotHonored { .. } => "RANGE_NOT_HONORED",
            Self::RemoteFileChanged => "REMOTE_FILE_CHANGED",
            Self::Io(_) => "IO_ERROR",
            Self::Database(_) => "DATABASE_ERROR",
            Self::NoSystemDir(_) => "NO_SYSTEM_DIR",
            Self::Paused => "PAUSED",
            Self::Cancelled => "CANCELLED",
            Self::NotFound(_) => "NOT_FOUND",
            Self::AlreadyActive(_) => "ALREADY_ACTIVE",
            Self::NotResumable { .. } => "NOT_RESUMABLE",
            Self::TaskJoin(_) => "TASK_JOIN_ERROR",
            Self::Sidecar { .. } => "SIDECAR_ERROR",
            Self::MediaParse(_) => "MEDIA_PARSE_ERROR",
            Self::Bridge(_) => "BRIDGE_ERROR",
        };

        SerializedDownloadError {
            code,
            message: self.to_string(),
        }
        .serialize(serializer)
    }
}
