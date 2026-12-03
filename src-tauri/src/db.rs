use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::categories::FileCategory;
use crate::error::DownloadError;
use crate::protocol::RequestHeaders;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DownloadKind {
    #[default]
    Http,
    Media,
}

impl DownloadKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Media => "media",
        }
    }

    pub fn from_db(value: &str) -> Self {
        match value {
            "media" => Self::Media,
            _ => Self::Http,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PersistedStatus {
    Downloading,
    Paused,
    Completed,
    Cancelled,
    Failed,
}

impl PersistedStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Downloading => "downloading",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    pub fn from_db(value: &str) -> Self {
        match value {
            "downloading" => Self::Downloading,
            "paused" => Self::Paused,
            "completed" => Self::Completed,
            "cancelled" => Self::Cancelled,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SegmentRecord {
    pub segment_index: u32,
    pub start_byte: u64,
    pub end_byte: u64,
    pub downloaded_bytes: u64,
    pub completed: bool,
}

impl SegmentRecord {
    pub fn total_bytes(&self) -> u64 {
        self.end_byte.saturating_sub(self.start_byte).saturating_add(1)
    }

    pub fn next_offset(&self) -> u64 {
        self.start_byte.saturating_add(self.downloaded_bytes)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadRecord {
    pub id: String,
    pub url: String,
    pub file_name: String,
    pub output_path: String,
    pub part_path: String,
    pub total_bytes: Option<u64>,
    pub bytes_downloaded: u64,
    pub supports_ranges: bool,
    pub segment_count: u32,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    #[serde(default)]
    pub headers: RequestHeaders,
    #[serde(default)]
    pub tab_url: Option<String>,
    #[serde(default)]
    pub category: FileCategory,
    #[serde(default)]
    pub kind: DownloadKind,
    pub status: PersistedStatus,
    pub error_message: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub segments: Vec<SegmentRecord>,
}

/// Thread-safe handle to the SQLite persistence database.
#[derive(Clone)]
pub struct DownloadDb {
    conn: Arc<Mutex<Connection>>,
}

impl DownloadDb {
    /// Opens (or creates) the SQLite database at `path`, initializes tables,
    /// and recovers any downloads left in `'downloading'` state from an unclean exit.
    pub fn open(path: &Path) -> Result<Self, DownloadError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let conn = Connection::open(path)?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;

            CREATE TABLE IF NOT EXISTS downloads (
                id TEXT PRIMARY KEY,
                url TEXT NOT NULL,
                file_name TEXT NOT NULL,
                output_path TEXT NOT NULL,
                part_path TEXT NOT NULL,
                total_bytes INTEGER,
                bytes_downloaded INTEGER NOT NULL DEFAULT 0,
                supports_ranges INTEGER NOT NULL DEFAULT 0,
                segment_count INTEGER NOT NULL DEFAULT 1,
                etag TEXT,
                last_modified TEXT,
                headers_json TEXT,
                tab_url TEXT,
                category TEXT NOT NULL DEFAULT 'other',
                kind TEXT NOT NULL DEFAULT 'http',
                status TEXT NOT NULL,
                error_message TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS segments (
                download_id TEXT NOT NULL REFERENCES downloads(id) ON DELETE CASCADE,
                segment_index INTEGER NOT NULL,
                start_byte INTEGER NOT NULL,
                end_byte INTEGER NOT NULL,
                downloaded_bytes INTEGER NOT NULL DEFAULT 0,
                completed INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (download_id, segment_index)
            );
            ",
        )?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.ensure_migrations_sync()?;
        db.recover_interrupted_sync()?;
        Ok(db)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, DownloadError> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(
            "
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS downloads (
                id TEXT PRIMARY KEY,
                url TEXT NOT NULL,
                file_name TEXT NOT NULL,
                output_path TEXT NOT NULL,
                part_path TEXT NOT NULL,
                total_bytes INTEGER,
                bytes_downloaded INTEGER NOT NULL DEFAULT 0,
                supports_ranges INTEGER NOT NULL DEFAULT 0,
                segment_count INTEGER NOT NULL DEFAULT 1,
                etag TEXT,
                last_modified TEXT,
                headers_json TEXT,
                tab_url TEXT,
                category TEXT NOT NULL DEFAULT 'other',
                kind TEXT NOT NULL DEFAULT 'http',
                status TEXT NOT NULL,
                error_message TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS segments (
                download_id TEXT NOT NULL REFERENCES downloads(id) ON DELETE CASCADE,
                segment_index INTEGER NOT NULL,
                start_byte INTEGER NOT NULL,
                end_byte INTEGER NOT NULL,
                downloaded_bytes INTEGER NOT NULL DEFAULT 0,
                completed INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (download_id, segment_index)
            );
            ",
        )?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    async fn run_blocking<T, F>(&self, op: F) -> Result<T, DownloadError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, DownloadError> + Send + 'static,
    {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut guard = conn
                .lock()
                .map_err(|_| DownloadError::Database("SQLite connection mutex poisoned".to_owned()))?;
            op(&mut guard)
        })
        .await
        .map_err(|err| DownloadError::TaskJoin(err.to_string()))?
    }

    fn ensure_migrations_sync(&self) -> Result<(), DownloadError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| DownloadError::Database("SQLite connection mutex poisoned".to_owned()))?;

        let mut stmt = conn.prepare("PRAGMA table_info(downloads)")?;
        let columns: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        if !columns.iter().any(|col| col == "headers_json") {
            conn.execute("ALTER TABLE downloads ADD COLUMN headers_json TEXT", [])?;
        }
        if !columns.iter().any(|col| col == "tab_url") {
            conn.execute("ALTER TABLE downloads ADD COLUMN tab_url TEXT", [])?;
        }
        if !columns.iter().any(|col| col == "category") {
            conn.execute(
                "ALTER TABLE downloads ADD COLUMN category TEXT NOT NULL DEFAULT 'other'",
                [],
            )?;
        }
        if !columns.iter().any(|col| col == "kind") {
            conn.execute(
                "ALTER TABLE downloads ADD COLUMN kind TEXT NOT NULL DEFAULT 'http'",
                [],
            )?;
        }
        Ok(())
    }

    fn recover_interrupted_sync(&self) -> Result<(), DownloadError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| DownloadError::Database("SQLite connection mutex poisoned".to_owned()))?;

        let now = now_epoch_ms();
        let mut stmt = conn.prepare(
            "SELECT id, part_path, supports_ranges FROM downloads WHERE status = 'downloading'",
        )?;
        let rows: Vec<(String, String, bool)> = stmt
            .query_map([], |row| {
                let id: String = row.get(0)?;
                let part_path: String = row.get(1)?;
                let supports_ranges: i64 = row.get(2)?;
                Ok((id, part_path, supports_ranges != 0))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        let tx = conn.transaction()?;
        for (id, part_path, supports_ranges) in rows {
            if supports_ranges && Path::new(&part_path).exists() {
                tx.execute(
                    "UPDATE downloads SET status = 'paused', error_message = NULL, updated_at = ?1 WHERE id = ?2",
                    params![now, id],
                )?;
            } else {
                tx.execute(
                    "UPDATE downloads SET status = 'failed', error_message = ?1, updated_at = ?2 WHERE id = ?3",
                    params!["Download interrupted before completion", now, id],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub async fn insert_download(&self, record: DownloadRecord) -> Result<(), DownloadError> {
        self.run_blocking(move |conn| {
            let headers_json = if record.headers.is_empty() {
                None
            } else {
                Some(
                    serde_json::to_string(&record.headers)
                        .map_err(|err| DownloadError::Database(err.to_string()))?,
                )
            };

            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO downloads (
                    id, url, file_name, output_path, part_path, total_bytes, bytes_downloaded,
                    supports_ranges, segment_count, etag, last_modified, headers_json, tab_url,
                    category, kind, status, error_message, created_at, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
                params![
                    record.id,
                    record.url,
                    record.file_name,
                    record.output_path,
                    record.part_path,
                    record.total_bytes.map(u64_to_i64).transpose()?,
                    u64_to_i64(record.bytes_downloaded)?,
                    i64::from(record.supports_ranges),
                    i64::from(record.segment_count),
                    record.etag,
                    record.last_modified,
                    headers_json,
                    record.tab_url,
                    record.category.as_db_str(),
                    record.kind.as_str(),
                    record.status.as_str(),
                    record.error_message,
                    record.created_at,
                    record.updated_at,
                ],
            )?;

            for seg in &record.segments {
                tx.execute(
                    "INSERT INTO segments (
                        download_id, segment_index, start_byte, end_byte, downloaded_bytes, completed
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        record.id,
                        i64::from(seg.segment_index),
                        u64_to_i64(seg.start_byte)?,
                        u64_to_i64(seg.end_byte)?,
                        u64_to_i64(seg.downloaded_bytes)?,
                        i64::from(seg.completed),
                    ],
                )?;
            }

            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Atomically persists segment byte offsets, dynamic work-stealing splits, and aggregate progress.
    pub async fn save_checkpoint(
        &self,
        download_id: String,
        bytes_downloaded: u64,
        segments: Vec<SegmentRecord>,
    ) -> Result<(), DownloadError> {
        self.run_blocking(move |conn| {
            let now = now_epoch_ms();
            let seg_count = i64::try_from(segments.len()).unwrap_or(1);
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE downloads
                 SET bytes_downloaded = ?1, segment_count = ?2, updated_at = ?3
                 WHERE id = ?4",
                params![u64_to_i64(bytes_downloaded)?, seg_count, now, download_id],
            )?;

            {
                let mut stmt = tx.prepare_cached(
                    "INSERT INTO segments (
                        download_id, segment_index, start_byte, end_byte, downloaded_bytes, completed
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(download_id, segment_index) DO UPDATE SET
                        start_byte = excluded.start_byte,
                        end_byte = excluded.end_byte,
                        downloaded_bytes = excluded.downloaded_bytes,
                        completed = excluded.completed",
                )?;
                for seg in &segments {
                    stmt.execute(params![
                        download_id,
                        i64::from(seg.segment_index),
                        u64_to_i64(seg.start_byte)?,
                        u64_to_i64(seg.end_byte)?,
                        u64_to_i64(seg.downloaded_bytes)?,
                        i64::from(seg.completed),
                    ])?;
                }
            }

            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Updates a download's URL and HTTP headers after CDN token/cookie auto-recovery.
    pub async fn update_credentials(
        &self,
        download_id: String,
        new_url: String,
        headers: RequestHeaders,
    ) -> Result<(), DownloadError> {
        self.run_blocking(move |conn| {
            let now = now_epoch_ms();
            let headers_json = if headers.is_empty() {
                None
            } else {
                Some(
                    serde_json::to_string(&headers)
                        .map_err(|err| DownloadError::Database(err.to_string()))?,
                )
            };
            conn.execute(
                "UPDATE downloads SET url = ?1, headers_json = ?2, updated_at = ?3 WHERE id = ?4",
                params![new_url, headers_json, now, download_id],
            )?;
            Ok(())
        })
        .await
    }

    /// Updates a paused or failed download's source URL while preserving its `.part` file
    /// and byte-segment offsets so the user can resume from an updated mirror or fresh token.
    pub async fn update_download_url(
        &self,
        download_id: String,
        new_url: String,
    ) -> Result<(), DownloadError> {
        self.run_blocking(move |conn| {
            let now = now_epoch_ms();
            let updated = conn.execute(
                "UPDATE downloads
                 SET url = ?1,
                     status = CASE WHEN status = 'failed' THEN 'paused' ELSE status END,
                     error_message = NULL,
                     updated_at = ?2
                 WHERE id = ?3",
                params![new_url, now, download_id],
            )?;
            if updated == 0 {
                return Err(DownloadError::NotFound(download_id));
            }
            Ok(())
        })
        .await
    }

    /// Updates a media download's resolved output metadata and completion status.
    pub async fn update_media_outcome(
        &self,
        download_id: String,
        file_name: Option<String>,
        output_path: Option<String>,
        total_bytes: Option<u64>,
        bytes_downloaded: Option<u64>,
        status: PersistedStatus,
        error_message: Option<String>,
    ) -> Result<(), DownloadError> {
        self.run_blocking(move |conn| {
            let now = now_epoch_ms();
            conn.execute(
                "UPDATE downloads
                 SET file_name = COALESCE(?1, file_name),
                     output_path = COALESCE(?2, output_path),
                     total_bytes = COALESCE(?3, total_bytes),
                     bytes_downloaded = COALESCE(?4, bytes_downloaded),
                     status = ?5,
                     error_message = ?6,
                     updated_at = ?7
                 WHERE id = ?8",
                params![
                    file_name,
                    output_path,
                    total_bytes.map(u64_to_i64).transpose()?,
                    bytes_downloaded.map(u64_to_i64).transpose()?,
                    status.as_str(),
                    error_message,
                    now,
                    download_id,
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// Updates a download's status, optional error message, byte count, and optional segment state.
    pub async fn update_status(
        &self,
        download_id: String,
        status: PersistedStatus,
        bytes_downloaded: Option<u64>,
        error_message: Option<String>,
        segments: Option<Vec<SegmentRecord>>,
    ) -> Result<(), DownloadError> {
        self.run_blocking(move |conn| {
            let now = now_epoch_ms();
            let tx = conn.transaction()?;

            if let Some(bytes) = bytes_downloaded {
                tx.execute(
                    "UPDATE downloads
                     SET status = ?1, bytes_downloaded = ?2, error_message = ?3, updated_at = ?4
                     WHERE id = ?5",
                    params![
                        status.as_str(),
                        u64_to_i64(bytes)?,
                        error_message,
                        now,
                        download_id,
                    ],
                )?;
            } else {
                tx.execute(
                    "UPDATE downloads
                     SET status = ?1, error_message = ?2, updated_at = ?3
                     WHERE id = ?4",
                    params![status.as_str(), error_message, now, download_id],
                )?;
            }

            if let Some(segs) = segments {
                let mut stmt = tx.prepare_cached(
                    "INSERT INTO segments (
                        download_id, segment_index, start_byte, end_byte, downloaded_bytes, completed
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(download_id, segment_index) DO UPDATE SET
                        start_byte = excluded.start_byte,
                        end_byte = excluded.end_byte,
                        downloaded_bytes = excluded.downloaded_bytes,
                        completed = excluded.completed",
                )?;
                for seg in &segs {
                    stmt.execute(params![
                        download_id,
                        i64::from(seg.segment_index),
                        u64_to_i64(seg.start_byte)?,
                        u64_to_i64(seg.end_byte)?,
                        u64_to_i64(seg.downloaded_bytes)?,
                        i64::from(seg.completed),
                    ])?;
                }
            }

            tx.commit()?;
            Ok(())
        })
        .await
    }

    pub async fn get_download(&self, download_id: String) -> Result<Option<DownloadRecord>, DownloadError> {
        self.run_blocking(move |conn| get_download_sync(conn, &download_id))
            .await
    }

    pub async fn list_downloads(&self) -> Result<Vec<DownloadRecord>, DownloadError> {
        self.run_blocking(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id FROM downloads ORDER BY created_at DESC",
            )?;
            let ids: Vec<String> = stmt
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(stmt);

            let mut results = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(record) = get_download_sync(conn, &id)? {
                    results.push(record);
                }
            }
            Ok(results)
        })
        .await
    }

    pub async fn delete_download(&self, download_id: String) -> Result<Option<DownloadRecord>, DownloadError> {
        self.run_blocking(move |conn| {
            let existing = get_download_sync(conn, &download_id)?;
            if existing.is_some() {
                conn.execute("DELETE FROM downloads WHERE id = ?1", params![download_id])?;
            }
            Ok(existing)
        })
        .await
    }
}

fn get_download_sync(conn: &Connection, download_id: &str) -> Result<Option<DownloadRecord>, DownloadError> {
    let row_opt = conn
        .query_row(
            "SELECT id, url, file_name, output_path, part_path, total_bytes, bytes_downloaded,
                    supports_ranges, segment_count, etag, last_modified, headers_json, tab_url,
                    category, kind, status, error_message, created_at, updated_at
             FROM downloads
             WHERE id = ?1",
            params![download_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, Option<String>>(10)?,
                    row.get::<_, Option<String>>(11)?,
                    row.get::<_, Option<String>>(12)?,
                    row.get::<_, String>(13)?,
                    row.get::<_, String>(14)?,
                    row.get::<_, String>(15)?,
                    row.get::<_, Option<String>>(16)?,
                    row.get::<_, i64>(17)?,
                    row.get::<_, i64>(18)?,
                ))
            },
        )
        .optional()?;

    let Some((
        id,
        url,
        file_name,
        output_path,
        part_path,
        total_bytes_i64,
        bytes_downloaded_i64,
        supports_ranges_i64,
        segment_count_i64,
        etag,
        last_modified,
        headers_json,
        tab_url,
        category_str,
        kind_str,
        status_str,
        error_message,
        created_at,
        updated_at,
    )) = row_opt
    else {
        return Ok(None);
    };

    let headers: RequestHeaders = headers_json
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();

    let mut seg_stmt = conn.prepare(
        "SELECT segment_index, start_byte, end_byte, downloaded_bytes, completed
         FROM segments
         WHERE download_id = ?1
         ORDER BY segment_index ASC",
    )?;
    let raw_segments = seg_stmt
        .query_map(params![&id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut segments = Vec::with_capacity(raw_segments.len());
    for (idx, start, end, downloaded, completed) in raw_segments {
        segments.push(SegmentRecord {
            segment_index: u32::try_from(idx)
                .map_err(|_| DownloadError::Database(format!("Invalid segment index {idx}")))?,
            start_byte: i64_to_u64(start)?,
            end_byte: i64_to_u64(end)?,
            downloaded_bytes: i64_to_u64(downloaded)?,
            completed: completed != 0,
        });
    }

    Ok(Some(DownloadRecord {
        id,
        url,
        file_name,
        output_path,
        part_path,
        total_bytes: total_bytes_i64.map(i64_to_u64).transpose()?,
        bytes_downloaded: i64_to_u64(bytes_downloaded_i64)?,
        supports_ranges: supports_ranges_i64 != 0,
        segment_count: u32::try_from(segment_count_i64)
            .map_err(|_| DownloadError::Database(format!("Invalid segment count {segment_count_i64}")))?,
        etag,
        last_modified,
        headers,
        tab_url,
        category: FileCategory::from_db(&category_str),
        kind: DownloadKind::from_db(&kind_str),
        status: PersistedStatus::from_db(&status_str),
        error_message,
        created_at,
        updated_at,
        segments,
    }))
}

pub fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn u64_to_i64(value: u64) -> Result<i64, DownloadError> {
    i64::try_from(value)
        .map_err(|_| DownloadError::Database(format!("Byte offset exceeds SQLite i64 range: {value}")))
}

fn i64_to_u64(value: i64) -> Result<u64, DownloadError> {
    u64::try_from(value)
        .map_err(|_| DownloadError::Database(format!("Negative byte offset in SQLite: {value}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn persists_and_checkpoints_download_with_segments() -> Result<(), Box<dyn std::error::Error>> {
        let db = DownloadDb::open_in_memory()?;
        let now = now_epoch_ms();

        let record = DownloadRecord {
            id: "dl-1".to_owned(),
            url: "https://example.com/archive.zip".to_owned(),
            file_name: "archive.zip".to_owned(),
            output_path: "/tmp/archive.zip".to_owned(),
            part_path: "/tmp/archive.zip.dl1.part".to_owned(),
            total_bytes: Some(1000),
            bytes_downloaded: 0,
            supports_ranges: true,
            segment_count: 2,
            etag: Some("\"abc\"".to_owned()),
            last_modified: None,
            headers: RequestHeaders::default(),
            tab_url: None,
            category: FileCategory::Compressed,
            kind: DownloadKind::Http,
            status: PersistedStatus::Downloading,
            error_message: None,
            created_at: now,
            updated_at: now,
            segments: vec![
                SegmentRecord {
                    segment_index: 0,
                    start_byte: 0,
                    end_byte: 499,
                    downloaded_bytes: 0,
                    completed: false,
                },
                SegmentRecord {
                    segment_index: 1,
                    start_byte: 500,
                    end_byte: 999,
                    downloaded_bytes: 0,
                    completed: false,
                },
            ],
        };

        db.insert_download(record).await?;

        let updated_segs = vec![
            SegmentRecord {
                segment_index: 0,
                start_byte: 0,
                end_byte: 499,
                downloaded_bytes: 500,
                completed: true,
            },
            SegmentRecord {
                segment_index: 1,
                start_byte: 500,
                end_byte: 999,
                downloaded_bytes: 225,
                completed: false,
            },
        ];

        db.save_checkpoint("dl-1".to_owned(), 725, updated_segs.clone())
            .await?;
        db.update_status(
            "dl-1".to_owned(),
            PersistedStatus::Paused,
            Some(725),
            None,
            Some(updated_segs.clone()),
        )
        .await?;

        let fetched = db
            .get_download("dl-1".to_owned())
            .await?
            .ok_or("record missing")?;
        assert_eq!(fetched.status, PersistedStatus::Paused);
        assert_eq!(fetched.bytes_downloaded, 725);
        assert_eq!(fetched.segments, updated_segs);

        let all = db.list_downloads().await?;
        assert_eq!(all.len(), 1);

        let deleted = db.delete_download("dl-1".to_owned()).await?;
        assert!(deleted.is_some());
        assert!(db.get_download("dl-1".to_owned()).await?.is_none());

        Ok(())
    }

    #[tokio::test]
    async fn recovers_interrupted_resumable_download_on_reopen() -> Result<(), Box<dyn std::error::Error>> {
        let temp_dir = tempfile::tempdir()?;
        let db_path = temp_dir.path().join("splicedm.db");
        let part_path = temp_dir.path().join("file.bin.part");
        std::fs::write(&part_path, vec![0u8; 512])?;

        {
            let db = DownloadDb::open(&db_path)?;
            let now = now_epoch_ms();
            db.insert_download(DownloadRecord {
                id: "crash-1".to_owned(),
                url: "https://example.com/file.bin".to_owned(),
                file_name: "file.bin".to_owned(),
                output_path: temp_dir.path().join("file.bin").to_string_lossy().into_owned(),
                part_path: part_path.to_string_lossy().into_owned(),
                total_bytes: Some(512),
                bytes_downloaded: 256,
                supports_ranges: true,
                segment_count: 2,
                etag: None,
                last_modified: None,
                headers: RequestHeaders::default(),
                tab_url: None,
                category: FileCategory::Other,
                kind: DownloadKind::Http,
                status: PersistedStatus::Downloading,
                error_message: None,
                created_at: now,
                updated_at: now,
                segments: vec![
                    SegmentRecord {
                        segment_index: 0,
                        start_byte: 0,
                        end_byte: 255,
                        downloaded_bytes: 256,
                        completed: true,
                    },
                    SegmentRecord {
                        segment_index: 1,
                        start_byte: 256,
                        end_byte: 511,
                        downloaded_bytes: 0,
                        completed: false,
                    },
                ],
            })
            .await?;
        }

        // Re-opening simulates app restart after an unexpected crash.
        let reopened = DownloadDb::open(&db_path)?;
        let recovered = reopened
            .get_download("crash-1".to_owned())
            .await?
            .ok_or("recovered record missing")?;
        assert_eq!(recovered.status, PersistedStatus::Paused);
        assert_eq!(recovered.bytes_downloaded, 256);

        Ok(())
    }

    #[tokio::test]
    async fn updates_download_url_while_preserving_segment_progress(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let db = DownloadDb::open_in_memory()?;
        let now = now_epoch_ms();
        db.insert_download(DownloadRecord {
            id: "refresh-1".to_owned(),
            url: "https://cdn.example.com/archive.zip?sig=expired".to_owned(),
            file_name: "archive.zip".to_owned(),
            output_path: "/tmp/archive.zip".to_owned(),
            part_path: "/tmp/archive.zip.part".to_owned(),
            total_bytes: Some(2048),
            bytes_downloaded: 1024,
            supports_ranges: true,
            segment_count: 2,
            etag: None,
            last_modified: None,
            headers: RequestHeaders::default(),
            tab_url: None,
            category: FileCategory::Compressed,
            kind: DownloadKind::Http,
            status: PersistedStatus::Failed,
            error_message: Some("HTTP 403".to_owned()),
            created_at: now,
            updated_at: now,
            segments: vec![
                SegmentRecord {
                    segment_index: 0,
                    start_byte: 0,
                    end_byte: 1023,
                    downloaded_bytes: 1024,
                    completed: true,
                },
                SegmentRecord {
                    segment_index: 1,
                    start_byte: 1024,
                    end_byte: 2047,
                    downloaded_bytes: 0,
                    completed: false,
                },
            ],
        })
        .await?;

        let fresh_url = "https://cdn.example.com/archive.zip?sig=fresh";
        db.update_download_url("refresh-1".to_owned(), fresh_url.to_owned())
            .await?;

        let updated = db
            .get_download("refresh-1".to_owned())
            .await?
            .ok_or("updated record missing")?;
        assert_eq!(updated.url, fresh_url);
        assert_eq!(updated.status, PersistedStatus::Paused);
        assert!(updated.error_message.is_none());
        assert_eq!(updated.bytes_downloaded, 1024);
        assert_eq!(updated.segments.len(), 2);
        assert!(updated.segments[0].completed);
        Ok(())
    }
}
