use crate::error::AppError;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Permitted iOS AFC filesystem scopes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AfcScope {
    /// Standard Apple File Conduit chroot (`/var/mobile/Media`).
    Media,
    /// App-shared `Documents` via `com.apple.mobile.house_arrest` (`VendDocuments`).
    AppDocuments {
        #[serde(rename = "bundleId", alias = "bundle_id")]
        bundle_id: String,
    },
}

const MEDIA_PREFIX: &str = "/var/mobile/Media";
const DOCUMENTS_PREFIX: &str = "/Documents";

const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

const WINDOWS_INVALID_CHARS: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

/// Validates an iOS application bundle identifier for HouseArrest access.
pub fn validate_bundle_id(bundle_id: &str) -> Result<(), AppError> {
    if bundle_id.is_empty() || bundle_id.len() > 255 {
        return Err(AppError::UnsupportedPath);
    }

    if bundle_id.contains("..") || bundle_id.starts_with('.') || bundle_id.ends_with('.') {
        return Err(AppError::UnsupportedPath);
    }

    let valid = bundle_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    if !valid {
        return Err(AppError::UnsupportedPath);
    }

    Ok(())
}

/// Validates and normalizes an iOS AFC path to stay strictly within the permitted scope.
///
/// For `AfcScope::Media`, returns a path relative to the `com.apple.afc` chroot
/// (`/var/mobile/Media`), e.g. `"/DCIM/100APPLE"`. Paths targeting `/System`, `/private`,
/// `/var/mobile/Library`, etc. are rejected with `AppError::UnsupportedPath`.
///
/// For `AfcScope::AppDocuments`, returns a path rooted at `"/Documents"` for `VendDocuments`.
pub fn validate_afc_relative_path(scope: &AfcScope, raw_path: &str) -> Result<String, AppError> {
    if raw_path.contains('\0') || raw_path.contains('\\') || raw_path.chars().any(char::is_control)
    {
        return Err(AppError::UnsupportedPath);
    }

    let trimmed = raw_path.trim();
    match scope {
        AfcScope::Media => normalize_media_path(trimmed),
        AfcScope::AppDocuments { bundle_id } => {
            validate_bundle_id(bundle_id)?;
            normalize_app_documents_path(trimmed)
        }
    }
}

fn normalize_media_path(trimmed: &str) -> Result<String, AppError> {
    if trimmed.is_empty() || trimmed == "/" {
        return Ok("/".to_string());
    }

    let segments = parse_clean_segments(trimmed)?;
    if segments.is_empty() {
        return Ok("/".to_string());
    }

    let joined = format!("/{}", segments.join("/"));
    if joined == MEDIA_PREFIX {
        return Ok("/".to_string());
    }
    if let Some(rest) = joined.strip_prefix("/var/mobile/Media/") {
        return Ok(format!("/{rest}"));
    }

    // Reject explicit iOS paths outside /var/mobile/Media.
    if is_disallowed_ios_root(&segments) {
        return Err(AppError::UnsupportedPath);
    }

    Ok(joined)
}

fn normalize_app_documents_path(trimmed: &str) -> Result<String, AppError> {
    if trimmed.is_empty() || trimmed == "/" || trimmed == DOCUMENTS_PREFIX {
        return Ok(DOCUMENTS_PREFIX.to_string());
    }

    let segments = parse_clean_segments(trimmed)?;
    if segments.is_empty() {
        return Ok(DOCUMENTS_PREFIX.to_string());
    }

    if segments[0] == "Documents" {
        if segments.len() == 1 {
            return Ok(DOCUMENTS_PREFIX.to_string());
        }
        return Ok(format!("/{}", segments.join("/")));
    }

    // If caller passed a relative path without `/Documents` prefix, reject known
    // container siblings or absolute system roots, and otherwise anchor inside `/Documents`.
    if trimmed.starts_with('/') {
        return Err(AppError::UnsupportedPath);
    }

    Ok(format!("{DOCUMENTS_PREFIX}/{}", segments.join("/")))
}

fn parse_clean_segments(path: &str) -> Result<Vec<&str>, AppError> {
    let mut segments = Vec::new();
    for seg in path.split('/') {
        if seg.is_empty() {
            continue;
        }
        if seg == "." || seg == ".." || seg.contains(':') {
            return Err(AppError::UnsupportedPath);
        }
        segments.push(seg);
    }
    Ok(segments)
}

fn is_disallowed_ios_root(segments: &[&str]) -> bool {
    let Some(&first) = segments.first() else {
        return false;
    };

    matches!(
        first,
        "System"
            | "private"
            | "etc"
            | "usr"
            | "bin"
            | "sbin"
            | "dev"
            | "tmp"
            | "Applications"
            | "Library"
            | "var"
    )
}

/// Validates and returns a safe single filename for Windows destination storage.
///
/// Rejects path traversal (`..`), path separators, drive/UNC prefixes, control
/// characters, Windows invalid characters, trailing spaces/dots, and Windows
/// reserved device names (`CON`, `NUL`, `COM1`, etc.).
pub fn sanitize_filename(raw_name: &str) -> Result<String, AppError> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err(AppError::UnsupportedPath);
    }

    if trimmed.len() > 255 || trimmed.chars().any(char::is_control) {
        return Err(AppError::UnsupportedPath);
    }

    if trimmed.ends_with('.') || trimmed.ends_with(' ') {
        return Err(AppError::UnsupportedPath);
    }

    if trimmed.chars().any(|c| WINDOWS_INVALID_CHARS.contains(&c)) {
        return Err(AppError::UnsupportedPath);
    }

    // Reject Windows reserved device names regardless of case or extension (e.g. "NUL.txt").
    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    if WINDOWS_RESERVED_NAMES
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
    {
        return Err(AppError::UnsupportedPath);
    }

    Ok(trimmed.to_string())
}

/// Resolves a destination file path strictly inside `base_dir`.
pub fn resolve_safe_destination(base_dir: &Path, raw_filename: &str) -> Result<PathBuf, AppError> {
    if base_dir.as_os_str().is_empty() {
        return Err(AppError::UnsupportedPath);
    }

    let clean_name = sanitize_filename(raw_filename)?;
    let candidate = base_dir.join(&clean_name);

    if candidate.parent() != Some(base_dir) {
        return Err(AppError::UnsupportedPath);
    }

    Ok(candidate)
}

/// Resolves a nested destination subdirectory strictly inside `base_dir`,
/// validating every path component with [`sanitize_filename`].
pub fn resolve_safe_subdir(
    base_dir: &Path,
    relative_components: &[String],
) -> Result<PathBuf, AppError> {
    if base_dir.as_os_str().is_empty() {
        return Err(AppError::UnsupportedPath);
    }

    let mut current = base_dir.to_path_buf();
    for raw_component in relative_components {
        let clean = sanitize_filename(raw_component)?;
        let next = current.join(&clean);
        if next.parent() != Some(current.as_path()) {
            return Err(AppError::UnsupportedPath);
        }
        current = next;
    }

    if !current.starts_with(base_dir) {
        return Err(AppError::UnsupportedPath);
    }

    Ok(current)
}

/// Formats a numbered collision-avoidance filename (e.g., `photo (1).jpg` or `notes (2)`).
#[must_use]
pub fn format_numbered_filename(clean_name: &str, index: u32) -> String {
    let path_ref = Path::new(clean_name);
    let stem = path_ref
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(clean_name);
    let ext = path_ref.extension().and_then(|e| e.to_str());

    match ext {
        Some(ext) => format!("{stem} ({index}).{ext}"),
        None => format!("{stem} ({index})"),
    }
}

/// Picks a non-colliding destination path inside `base_dir` (e.g., `photo (1).jpg`).
pub fn resolve_unique_destination(
    base_dir: &Path,
    raw_filename: &str,
) -> Result<PathBuf, AppError> {
    let initial = resolve_safe_destination(base_dir, raw_filename)?;
    if !initial.exists() && !part_path_for(&initial).exists() {
        return Ok(initial);
    }

    let clean = sanitize_filename(raw_filename)?;
    for index in 1..=9999u32 {
        let numbered = format_numbered_filename(&clean, index);
        let candidate = resolve_safe_destination(base_dir, &numbered)?;
        if !candidate.exists() && !part_path_for(&candidate).exists() {
            return Ok(candidate);
        }
    }

    Err(AppError::Io("Too many filename collisions".to_string()))
}

/// Computes the temporary `.part` path alongside a final destination file.
#[must_use]
pub fn part_path_for(final_path: &Path) -> PathBuf {
    let mut os = final_path.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_valid_media_paths_and_strips_prefix() {
        let scope = AfcScope::Media;
        assert_eq!(validate_afc_relative_path(&scope, "/").unwrap(), "/");
        assert_eq!(
            validate_afc_relative_path(&scope, "/var/mobile/Media").unwrap(),
            "/"
        );
        assert_eq!(
            validate_afc_relative_path(&scope, "/var/mobile/Media/DCIM/100APPLE/IMG_0001.JPG")
                .unwrap(),
            "/DCIM/100APPLE/IMG_0001.JPG"
        );
        assert_eq!(
            validate_afc_relative_path(&scope, "DCIM/100APPLE").unwrap(),
            "/DCIM/100APPLE"
        );
    }

    #[test]
    fn rejects_out_of_scope_and_traversal_afc_paths() {
        let media = AfcScope::Media;
        for bad in [
            "/DCIM/../../etc/passwd",
            "/System/Library/Caches",
            "/private/var/root",
            "/var/mobile/Library/Preferences",
            "/var/mobile",
            "DCIM\\100APPLE",
            "DCIM/\0bad",
        ] {
            assert_eq!(
                validate_afc_relative_path(&media, bad),
                Err(AppError::UnsupportedPath),
                "expected rejection for {bad}"
            );
        }
    }

    #[test]
    fn validates_app_documents_scope() {
        let scope = AfcScope::AppDocuments {
            bundle_id: "org.videolan.vlc-ios".to_string(),
        };
        assert_eq!(
            validate_afc_relative_path(&scope, "/").unwrap(),
            "/Documents"
        );
        assert_eq!(
            validate_afc_relative_path(&scope, "/Documents/Movies/clip.mp4").unwrap(),
            "/Documents/Movies/clip.mp4"
        );
        assert_eq!(
            validate_afc_relative_path(&scope, "notes.txt").unwrap(),
            "/Documents/notes.txt"
        );
        assert_eq!(
            validate_afc_relative_path(&scope, "/Library/Preferences"),
            Err(AppError::UnsupportedPath)
        );
        assert_eq!(
            validate_afc_relative_path(&scope, "/Documents/../Library"),
            Err(AppError::UnsupportedPath)
        );

        let bad_bundle = AfcScope::AppDocuments {
            bundle_id: "../evil".to_string(),
        };
        assert_eq!(
            validate_afc_relative_path(&bad_bundle, "/Documents"),
            Err(AppError::UnsupportedPath)
        );
    }

    #[test]
    fn sanitizes_filenames_and_blocks_traversal_and_reserved_names() {
        assert_eq!(sanitize_filename("IMG_1234.HEIC").unwrap(), "IMG_1234.HEIC");
        assert_eq!(sanitize_filename("my report.pdf").unwrap(), "my report.pdf");

        for bad in [
            "",
            "   ",
            ".",
            "..",
            "../secret.txt",
            "sub/file.txt",
            "sub\\file.txt",
            "C:\\Windows\\win.ini",
            "\\\\server\\share\\file.txt",
            "CON",
            "nul.txt",
            "COM1.log",
            "bad:name.txt",
            "bad?.txt",
            "trailing.",
            "null\0byte.txt",
        ] {
            assert_eq!(
                sanitize_filename(bad),
                Err(AppError::UnsupportedPath),
                "expected rejection for {bad}"
            );
        }
    }

    #[test]
    fn resolves_unique_destination_within_base_dir() {
        let temp = tempfile::tempdir().unwrap();
        let first = resolve_unique_destination(temp.path(), "video.mov").unwrap();
        assert_eq!(first, temp.path().join("video.mov"));

        std::fs::write(&first, b"done").unwrap();
        let second = resolve_unique_destination(temp.path(), "video.mov").unwrap();
        assert_eq!(second, temp.path().join("video (1).mov"));
    }

    #[test]
    fn resolves_safe_nested_subdirs_and_blocks_traversal() {
        let temp = tempfile::tempdir().unwrap();
        let nested = resolve_safe_subdir(
            temp.path(),
            &["100APPLE".to_string(), "Favorites".to_string()],
        )
        .unwrap();
        assert_eq!(nested, temp.path().join("100APPLE").join("Favorites"));

        let same = resolve_safe_subdir(temp.path(), &[]).unwrap();
        assert_eq!(same, temp.path());

        assert_eq!(
            resolve_safe_subdir(temp.path(), &["..".to_string(), "evil".to_string()]),
            Err(AppError::UnsupportedPath)
        );
        assert_eq!(
            resolve_safe_subdir(temp.path(), &["CON".to_string()]),
            Err(AppError::UnsupportedPath)
        );
    }

    #[test]
    fn formats_numbered_filenames_with_and_without_extension() {
        assert_eq!(format_numbered_filename("photo.heic", 1), "photo (1).heic");
        assert_eq!(format_numbered_filename("README", 2), "README (2)");
    }

    #[test]
    fn serializes_and_deserializes_afc_scope_with_camel_case_bundle_id() {
        let scope = AfcScope::AppDocuments {
            bundle_id: "org.videolan.vlc-ios".to_string(),
        };
        let json = serde_json::to_value(&scope).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "kind": "appDocuments",
                "bundleId": "org.videolan.vlc-ios"
            })
        );

        let from_camel: AfcScope =
            serde_json::from_str(r#"{"kind":"appDocuments","bundleId":"com.apple.Pages"}"#)
                .unwrap();
        assert_eq!(
            from_camel,
            AfcScope::AppDocuments {
                bundle_id: "com.apple.Pages".to_string()
            }
        );

        let from_snake: AfcScope =
            serde_json::from_str(r#"{"kind":"appDocuments","bundle_id":"com.apple.Pages"}"#)
                .unwrap();
        assert_eq!(from_snake, from_camel);
    }
}
