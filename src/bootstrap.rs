//! `sift index-existing`: index the photos already in a library.
//!
//! Every media file of the library is hashed and recorded (content hash ->
//! library-relative path), with a size + mtime stamp. The index is saved
//! every [`SAVE_EVERY`] files, so an interrupted run resumes where it stopped:
//! stamped, unchanged files are not read again.

use rayon::prelude::*;
use std::error::Error;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

use crate::hash;
use crate::import::load_index;
use crate::index::Index;
use crate::library::{self, INDEX_FILE};

/// Index save interval (files hashed).
pub const SAVE_EVERY: usize = 500;

/// Counters of an indexing run.
#[derive(Debug, Default, PartialEq)]
pub struct BootstrapReport {
    pub found: usize,
    pub already_indexed: usize,
    pub hashed: usize,
    /// Files whose content is already indexed under another path
    pub duplicates_in_library: usize,
    pub failed: Vec<String>,
}

fn stat(path: &Path) -> io::Result<(u64, i64)> {
    let meta = fs::metadata(path)?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Ok((meta.len(), mtime))
}

/// Lists the library files that still need hashing (not stamped, or changed).
pub fn files_to_hash(root: &Path, index: &Index) -> (usize, Vec<(PathBuf, u64, i64)>) {
    let files: Vec<PathBuf> = library::walk_media(root).collect();
    let found = files.len();
    let todo = files
        .into_par_iter()
        .filter_map(|p| {
            let (size, mtime) = stat(&p).ok()?;
            (!index.is_unchanged(&p.to_string_lossy(), size, mtime)).then_some((p, size, mtime))
        })
        .collect();
    (found, todo)
}

/// Hashes `todo` into `index`, calling `checkpoint` every [`SAVE_EVERY`] files.
pub fn index_files<F: FnMut(&Index) -> io::Result<()>>(
    root: &Path,
    todo: Vec<(PathBuf, u64, i64)>,
    index: &mut Index,
    mut checkpoint: F,
) -> io::Result<BootstrapReport> {
    let mut report = BootstrapReport::default();
    let start = Instant::now();
    let total = todo.len();
    for (n, chunk) in todo.chunks(SAVE_EVERY).enumerate() {
        let hashed: Vec<(PathBuf, u64, i64, io::Result<String>)> = chunk
            .par_iter()
            .map(|(p, s, m)| (p.clone(), *s, *m, hash::hash_file_with_retries(p).map(|h| h.to_hex().to_string())))
            .collect();
        for (path, size, mtime, h) in hashed {
            match h {
                Ok(h) => {
                    let key = library::rel_key(root, &path).unwrap_or_default();
                    let known_elsewhere = index
                        .get_entry(&h)
                        .map(|e| e.file_path != key && library::from_key(root, &e.file_path).is_file())
                        .unwrap_or(false);
                    if known_elsewhere {
                        report.duplicates_in_library += 1;
                    } else {
                        index.add_entry(h, key);
                    }
                    index.add_stamp(path.to_string_lossy().to_string(), size, mtime);
                    report.hashed += 1;
                }
                Err(e) => report.failed.push(format!("{}: {}", path.display(), e)),
            }
        }
        checkpoint(index)?;
        let done = ((n + 1) * SAVE_EVERY).min(total);
        let rate = done as f64 / start.elapsed().as_secs_f64().max(0.001);
        eprintln!("  indexed {}/{} ({:.1} files/s), index saved", done, total, rate);
    }
    Ok(report)
}

/// Runs `sift index-existing`.
pub fn run(root: &Path, jobs: Option<usize>, skip_bench: bool) -> Result<BootstrapReport, Box<dyn Error>> {
    if !root.is_dir() {
        return Err(format!("library {:?} not found", root).into());
    }
    let index_path = root.join(INDEX_FILE);
    let mut index = load_index(root)?;
    eprintln!("Listing media files in {}...", root.display());
    let (found, todo) = files_to_hash(root, &index);
    eprintln!("{} files, {} to hash ({} already indexed)", found, todo.len(), found - todo.len());

    if !skip_bench {
        crate::bench::require_recent_bench(root, todo.len())?;
    }

    let already = found - todo.len();
    let work = |index: &mut Index| index_files(root, todo, index, |idx| idx.save_to_file(&index_path));
    let mut report = match jobs {
        Some(n) => {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(n).build().map_err(io::Error::other)?;
            pool.install(|| work(&mut index))?
        }
        None => work(&mut index)?,
    };
    index.save_to_file(&index_path)?;
    report.found = found;
    report.already_indexed = already;
    eprintln!(
        "Index ready: {} hashed, {} already indexed, {} duplicate(s) inside the library, {} failed",
        report.hashed,
        report.already_indexed,
        report.duplicates_in_library,
        report.failed.len()
    );
    for f in report.failed.iter().take(50) {
        eprintln!("  - {}", f);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, key: &str, content: &[u8]) {
        let p = library::from_key(root, key);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }

    #[test]
    fn indexes_every_media_file_with_relative_keys() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(root, "2025/01/Alice/A_1.jpg", b"one");
        put(root, "old phone/x.mp4", b"two");
        put(root, "2025/01/Alice/notes.txt", b"not media");
        let report = run(root, None, true).unwrap();
        assert_eq!(report.found, 2);
        assert_eq!(report.hashed, 2);
        let index = load_index(root).unwrap();
        let h = hash::hash_bytes(b"one").to_hex().to_string();
        assert_eq!(index.get_entry(&h).unwrap().file_path, "2025/01/Alice/A_1.jpg");
    }

    #[test]
    fn interrupted_run_resumes_without_rereading() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for i in 0..(SAVE_EVERY + 20) {
            put(root, &format!("2025/01/Alice/A_{}.jpg", i), format!("photo {}", i).as_bytes());
        }
        // First run "crashes" right after the first checkpoint
        let mut index = Index::new();
        let (_, todo) = files_to_hash(root, &index);
        let index_path = root.join(INDEX_FILE);
        let mut calls = 0;
        let res = index_files(root, todo, &mut index, |idx| {
            idx.save_to_file(&index_path)?;
            calls += 1;
            if calls == 1 { Err(io::Error::other("simulated crash")) } else { Ok(()) }
        });
        assert!(res.is_err());

        // Resume: only the files after the checkpoint are hashed again
        let report = run(root, None, true).unwrap();
        assert_eq!(report.already_indexed, SAVE_EVERY);
        assert_eq!(report.hashed, 20);
    }

    #[test]
    fn duplicate_content_inside_library_is_counted() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(root, "a/x.jpg", b"same");
        put(root, "b/y.jpg", b"same");
        let report = run(root, None, true).unwrap();
        assert_eq!(report.hashed, 2);
        assert_eq!(report.duplicates_in_library, 1);
    }
}
