//! Helpers about the destination library itself.
//!
//! Index entries store paths **relative to the library root with `/`
//! separators**, so one index works both from a Windows share (`Y:\...`)
//! and on the NAS itself (`/volume/...`).

use std::path::{Component, Path, PathBuf};

use crate::organize::Orchestrator;

/// Folder for Sift's own files (journals, bench reports, temp files).
pub const SIFT_DIR: &str = ".sift";
/// Default index file name at the library root.
pub const INDEX_FILE: &str = ".sift_index.bin";

/// Path relative to the library root, with `/` separators.
pub fn rel_key(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Absolute path of a library-relative key.
pub fn from_key(root: &Path, key: &str) -> PathBuf {
    key.split('/').fold(root.to_path_buf(), |acc, part| acc.join(part))
}

/// Relative path (as `PathBuf`) of a key.
pub fn key_path(key: &str) -> PathBuf {
    key.split('/').collect()
}

/// `true` for photo and video extensions handled by Sift.
pub fn is_media(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .map(|e| {
            Orchestrator::PHOTO_EXTENSIONS.contains(&e.as_str())
                || Orchestrator::VIDEO_EXTENSIONS.contains(&e.as_str())
        })
        .unwrap_or(false)
}

/// Directories skipped when walking the library: hidden (`.sift`, `.git`…)
/// and NAS system folders (`@eaDir`, `#recycle`, `#snapshot`).
fn is_skipped_dir(name: &str) -> bool {
    name.starts_with('.') || name.starts_with('@') || name.starts_with('#')
}

/// Iterates the media files of the library (skipping Sift's and system folders).
pub fn walk_media(root: &Path) -> impl Iterator<Item = PathBuf> {
    walkdir::WalkDir::new(root)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || !(e.file_type().is_dir() && is_skipped_dir(&e.file_name().to_string_lossy()))
        })
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && is_media(e.path()))
        .map(|e| e.into_path())
}

/// `true` if the library already contains at least one media file.
pub fn has_media(root: &Path) -> bool {
    root.is_dir() && walk_media(root).next().is_some()
}

/// Test helper: (relative path, content hash) of every file under `root`,
/// skipping `.sift/`. Two equal snapshots mean nothing was touched.
#[cfg(test)]
pub fn snapshot(root: &Path) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = walkdir::WalkDir::new(root)
        .into_iter()
        .filter_entry(|e| e.file_name() != SIFT_DIR)
        .flatten()
        .filter(|e| e.file_type().is_file())
        .map(|e| {
            let key = rel_key(root, e.path()).unwrap_or_default();
            let h = crate::hash::hash_file(e.path()).map(|h| h.to_hex().to_string()).unwrap_or_default();
            (key, h)
        })
        .collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn keys_are_portable_and_round_trip() {
        let root = Path::new("/lib");
        let p = root.join("2025").join("07").join("Alice").join("A_1.jpg");
        let key = rel_key(root, &p).unwrap();
        assert_eq!(key, "2025/07/Alice/A_1.jpg");
        assert_eq!(from_key(root, &key), p);
        assert!(rel_key(root, Path::new("/elsewhere/x.jpg")).is_none());
    }

    #[test]
    fn walk_skips_sift_and_system_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for p in [".sift/bench-tmp/x.jpg", "@eaDir/y.jpg", "#recycle/z.jpg", "2025/07/A/a.jpg", "2025/notes.txt"] {
            let f = from_key(root, p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, b"x").unwrap();
        }
        let found: Vec<String> = walk_media(root).filter_map(|p| rel_key(root, &p)).collect();
        assert_eq!(found, vec!["2025/07/A/a.jpg".to_string()]);
        assert!(has_media(root));
        assert!(!has_media(&root.join("missing")));
    }
}
