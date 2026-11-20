use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Logical download categories mapped to clean subfolders inside the user's Save Directory.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum FileCategory {
    Video,
    Audio,
    Programs,
    Compressed,
    Documents,
    Images,
    #[default]
    Other,
}

impl FileCategory {
    pub fn folder_name(self) -> &'static str {
        match self {
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Programs => "Programs",
            Self::Compressed => "Compressed",
            Self::Documents => "Documents",
            Self::Images => "Images",
            Self::Other => "Other",
        }
    }

    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Programs => "programs",
            Self::Compressed => "compressed",
            Self::Documents => "documents",
            Self::Images => "images",
            Self::Other => "other",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "video" => Self::Video,
            "audio" => Self::Audio,
            "programs" => Self::Programs,
            "compressed" => Self::Compressed,
            "documents" => Self::Documents,
            "images" => Self::Images,
            _ => Self::Other,
        }
    }
}

/// Classifies a file into a category using its filename extension first (including
/// compound extensions like `.tar.gz`), then falling back to HTTP `Content-Type`.
pub fn classify_file(file_name: &str, content_type: Option<&str>) -> FileCategory {
    let lower_name = file_name.trim().to_ascii_lowercase();

    // Compound archive extensions take precedence over single suffix checks.
    const COMPOUND_ARCHIVES: &[&str] = &[
        ".tar.gz",
        ".tar.bz2",
        ".tar.xz",
        ".tar.zst",
        ".tar.lz4",
    ];
    if COMPOUND_ARCHIVES.iter().any(|suffix| lower_name.ends_with(suffix)) {
        return FileCategory::Compressed;
    }

    if let Some(ext) = Path::new(&lower_name).extension().and_then(OsStr::to_str) {
        if let Some(cat) = classify_extension(ext) {
            return cat;
        }
    }

    if let Some(ct) = content_type {
        if let Some(cat) = classify_content_type(ct) {
            return cat;
        }
    }

    FileCategory::Other
}

fn classify_extension(ext: &str) -> Option<FileCategory> {
    match ext {
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "wmv" | "flv" | "m4v" | "ts" | "mpeg"
        | "mpg" | "3gp" | "ogv" => Some(FileCategory::Video),

        "mp3" | "flac" | "wav" | "m4a" | "aac" | "ogg" | "opus" | "wma" | "alac" | "aiff"
        | "mid" | "midi" => Some(FileCategory::Audio),

        "exe" | "msi" | "msix" | "dmg" | "pkg" | "deb" | "rpm" | "appimage" | "apk" | "ipa"
        | "jar" | "bat" | "cmd" | "sh" | "ps1" => Some(FileCategory::Programs),

        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "lz4" | "iso"
        | "img" | "cab" => Some(FileCategory::Compressed),

        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp"
        | "rtf" | "txt" | "md" | "csv" | "tsv" | "epub" | "mobi" | "json" | "xml" | "yaml"
        | "yml" => Some(FileCategory::Documents),

        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "avif" | "bmp" | "ico" | "tiff"
        | "tif" | "heic" | "heif" | "psd" => Some(FileCategory::Images),

        _ => None,
    }
}

fn classify_content_type(raw_ct: &str) -> Option<FileCategory> {
    let mime = raw_ct.split(';').next()?.trim().to_ascii_lowercase();
    if mime.is_empty() {
        return None;
    }

    if mime.starts_with("video/") {
        return Some(FileCategory::Video);
    }
    if mime.starts_with("audio/") {
        return Some(FileCategory::Audio);
    }
    if mime.starts_with("image/") {
        return Some(FileCategory::Images);
    }

    match mime.as_str() {
        "application/pdf"
        | "application/msword"
        | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        | "application/vnd.ms-excel"
        | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        | "application/vnd.ms-powerpoint"
        | "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        | "application/epub+zip"
        | "text/plain"
        | "text/markdown"
        | "text/csv" => Some(FileCategory::Documents),

        "application/zip"
        | "application/x-zip-compressed"
        | "application/x-7z-compressed"
        | "application/x-rar-compressed"
        | "application/vnd.rar"
        | "application/gzip"
        | "application/x-gzip"
        | "application/x-tar"
        | "application/x-bzip2"
        | "application/x-xz"
        | "application/zstd"
        | "application/x-iso9660-image" => Some(FileCategory::Compressed),

        "application/vnd.microsoft.portable-executable"
        | "application/x-msdownload"
        | "application/x-msi"
        | "application/x-apple-diskimage"
        | "application/vnd.android.package-archive"
        | "application/x-debian-package"
        | "application/x-rpm" => Some(FileCategory::Programs),

        _ => None,
    }
}

/// Resolves the destination directory for a download. When `organize` is enabled,
/// appends the category subfolder unless `base_dir` already ends with that folder name.
pub fn resolve_target_dir(base_dir: &Path, category: FileCategory, organize: bool) -> PathBuf {
    if !organize {
        return base_dir.to_path_buf();
    }

    let folder = category.folder_name();
    let already_in_category = base_dir
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.eq_ignore_ascii_case(folder));

    if already_in_category {
        base_dir.to_path_buf()
    } else {
        base_dir.join(folder)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_extensions_and_compound_archives() {
        assert_eq!(classify_file("movie.mkv", None), FileCategory::Video);
        assert_eq!(classify_file("track.FLAC", None), FileCategory::Audio);
        assert_eq!(classify_file("setup.exe", None), FileCategory::Programs);
        assert_eq!(classify_file("ubuntu-24.04.iso", None), FileCategory::Compressed);
        assert_eq!(classify_file("backup.tar.gz", None), FileCategory::Compressed);
        assert_eq!(classify_file("report.pdf", None), FileCategory::Documents);
        assert_eq!(classify_file("wallpaper.webp", None), FileCategory::Images);
        assert_eq!(classify_file("100MB.bin", None), FileCategory::Other);
    }

    #[test]
    fn falls_back_to_content_type_when_extension_is_unknown() {
        assert_eq!(
            classify_file("download", Some("application/pdf; charset=utf-8")),
            FileCategory::Documents
        );
        assert_eq!(
            classify_file("stream.dat", Some("video/mp4")),
            FileCategory::Video
        );
        assert_eq!(
            classify_file("archive.bin", Some("application/zip")),
            FileCategory::Compressed
        );
        assert_eq!(
            classify_file("unknown.bin", Some("application/octet-stream")),
            FileCategory::Other
        );
    }

    #[test]
    fn resolves_category_subdir_without_double_nesting() {
        let base = Path::new("C:/Users/Tim/Downloads");
        assert_eq!(
            resolve_target_dir(base, FileCategory::Video, true),
            PathBuf::from("C:/Users/Tim/Downloads/Video")
        );
        assert_eq!(
            resolve_target_dir(base, FileCategory::Video, false),
            PathBuf::from("C:/Users/Tim/Downloads")
        );
        assert_eq!(
            resolve_target_dir(Path::new("C:/Users/Tim/Downloads/Video"), FileCategory::Video, true),
            PathBuf::from("C:/Users/Tim/Downloads/Video")
        );
    }
}
