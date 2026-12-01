//! File organization and folder structure management.
//!
//! This module provides functions to organize photos into folder hierarchies
//! based on capture dates and geographic locations. It handles creating the
//! necessary directory structure and copying files to their final locations.
//!
//! # Examples
//!
//! Organize a photo by date:
//! ```no_run
//! # use sift::organization;
//! # use chrono::NaiveDate;
//! let date = NaiveDate::from_ymd_opt(2023, 10, 15).unwrap();
//! let dest = organization::organize_by_date(
//!     "source.jpg",
//!     "/photos",
//!     date
//! )?;
//! println!("Organized to: {:?}", dest);
//! # Ok::<(), std::io::Error>(())
//! ```

use chrono::{NaiveDate, Datelike};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::io;

use crate::hash;
use crate::network_io;

/// Replaces characters that are invalid in Windows/SMB folder names.
///
/// Location names coming from the GeoNames database may contain characters
/// like `/` or `:` that cannot be used in folder names on SMB shares.
///
/// # Examples
///
/// ```
/// # use sift::organization;
/// assert_eq!(organization::sanitize_folder_name("Foo/Bar: Baz"), "Foo_Bar_ Baz");
/// ```
pub fn sanitize_folder_name(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c => c,
        })
        .collect()
}

/// Resolves a collision-free destination path inside `dest_dir`.
///
/// Behavior when a file already exists at the natural destination:
/// * identical content (same Blake3 hash) - returns the existing path with
///   `already_present = true` so the caller can skip the copy (idempotence)
/// * different content - appends `_1`, `_2`, ... to the file stem until a
///   free name is found, so distinct photos sharing a name are never
///   silently overwritten
fn resolve_destination(
    source: &Path,
    dest_dir: &Path,
    file_name: &OsStr,
) -> io::Result<(PathBuf, bool)> {
    let source_meta = std::fs::metadata(source)?;
    let source_len = source_meta.len();
    let mut cached_source_hash: Option<blake3::Hash> = None;

    // 1. Content-based duplicate detection in dest_dir:
    // Check if any existing file in dest_dir has the exact same content (even under a different name)
    if dest_dir.exists() {
        if let Ok(entries) = std::fs::read_dir(dest_dir) {
            for entry in entries.flatten() {
                if let Ok(entry_meta) = entry.metadata() {
                    if entry_meta.is_file() && entry_meta.len() == source_len {
                        let cand_path = entry.path();
                        let sh = match cached_source_hash {
                            Some(h) => h,
                            None => {
                                let h = hash::hash_file(source)?;
                                cached_source_hash = Some(h);
                                h
                            }
                        };
                        if let Ok(cand_hash) = hash::hash_file(&cand_path) {
                            if cand_hash == sh {
                                // Exact duplicate found in destination!
                                return Ok((cand_path, true));
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. If no content duplicate exists, find an available destination filename
    let primary = dest_dir.join(file_name);
    if !primary.exists() {
        return Ok((primary, false));
    }

    let name_path = Path::new(file_name);
    let stem = name_path
        .file_stem()
        .unwrap_or(file_name)
        .to_string_lossy()
        .to_string();
    let extension = name_path.extension().map(|e| e.to_string_lossy().to_string());

    for i in 1..10_000u32 {
        let numbered = match &extension {
            Some(ext) => format!("{}_{}.{}", stem, i, ext),
            None => format!("{}_{}", stem, i),
        };
        let candidate = dest_dir.join(&numbered);
        if !candidate.exists() {
            return Ok((candidate, false));
        }
    }

    Err(io::Error::other(format!(
        "Too many name collisions for {:?} in {:?}",
        file_name, dest_dir
    )))
}

/// Copies `source` into `dest_dir` under `file_name` (created if needed).
///
/// An identical file already at that name is reused (`copied = false`); a
/// different file at that name gets a free `_1`, `_2`... name instead.
/// Returns the final path and whether a copy was made.
pub fn copy_into(source: &Path, dest_dir: &Path, file_name: &OsStr) -> io::Result<(PathBuf, bool)> {
    fs::create_dir_all(dest_dir)?;
    let (dest_file, already_present) = resolve_destination(source, dest_dir, file_name)?;
    if !already_present {
        network_io::copy_file_with_retries(source, &dest_file)?;
    }
    Ok((dest_file, !already_present))
}

/// Returns `dir/name` if free, else the first free `stem_N.ext` (N >= 1).
pub fn free_name(dir: &Path, name: &OsStr) -> io::Result<PathBuf> {
    let primary = dir.join(name);
    if !primary.exists() {
        return Ok(primary);
    }
    let name_path = Path::new(name);
    let stem = name_path.file_stem().unwrap_or(name).to_string_lossy().to_string();
    let ext = name_path.extension().map(|e| e.to_string_lossy().to_string());
    for n in 1..10_000 {
        let candidate = match &ext {
            Some(e) => dir.join(format!("{}_{}.{}", stem, n, e)),
            None => dir.join(format!("{}_{}", stem, n)),
        };
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(io::Error::other(format!("no free name for {:?} in {:?}", name, dir)))
}

/// Organizes a file into a chronological folder structure (YYYY/MM/DD).
///
/// Creates the necessary directory structure and copies the file to the destination.
/// The file is placed in a subfolder hierarchy based on its capture date.
///
/// # Arguments
///
/// * `source_file` - Path to the source file
/// * `dest_root` - Root destination directory
/// * `date` - The date to use for folder organization
///
/// # Returns
///
/// * `Ok((PathBuf, bool))` - Destination path and whether the file was
///   actually copied (`false` = an identical copy was already there)
/// * `Err(io::Error)` - If the operation fails
///
/// # Examples
///
/// ```no_run
/// # use sift::organization;
/// # use chrono::NaiveDate;
/// let date = NaiveDate::from_ymd_opt(2023, 10, 15).unwrap();
/// let (dest, copied) = organization::organize_by_date(
///     "photo.jpg",
///     "/organized_photos",
///     date
/// )?;
/// assert!(dest.exists());
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn organize_by_date<P: AsRef<Path>>(
    source_file: P,
    dest_root: P,
    date: NaiveDate,
) -> io::Result<(PathBuf, bool)> {
    organize_by_date_with_custom_name(source_file, dest_root, date, None)
}

/// Organizes a file into a chronological folder structure (YYYY/MM/DD) with an optional custom filename.
pub fn organize_by_date_with_custom_name<P: AsRef<Path>>(
    source_file: P,
    dest_root: P,
    date: NaiveDate,
    custom_name: Option<&OsStr>,
) -> io::Result<(PathBuf, bool)> {
    let source = source_file.as_ref();
    let root = dest_root.as_ref();

    // Build destination path
    let chrono_path = format!(
        "{}/{:02}/{:02}",
        date.year(),
        date.month(),
        date.day()
    );
    let dest_dir = root.join(&chrono_path);

    // Create folder structure
    fs::create_dir_all(&dest_dir)?;

    // Copy or move file
    let default_name = source
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid file name"))?;
    let file_name = custom_name.unwrap_or(default_name);

    let (dest_file, already_present) = resolve_destination(source, &dest_dir, file_name)?;

    // Copy file (not move, to preserve source); skip if identical copy exists
    if !already_present {
        network_io::copy_file_with_retries(source, &dest_file)?;
    }

    Ok((dest_file, !already_present))
}

/// Organizes a file into a chronological folder structure with geographic location.
///
/// Creates a directory structure combining both chronological organization
/// (YYYY/MM/DD) and geographic clustering (by location name).
/// This is useful for organizing clustered photos geographically.
///
/// # Arguments
///
/// * `source_file` - Path to the source file
/// * `dest_root` - Root destination directory
/// * `date` - The date to use for folder organization
/// * `location` - The location name (e.g., "Paris", "New York")
///
/// # Returns
///
/// * `Ok(PathBuf)` - Path to the copied file in the destination
/// * `Err(io::Error)` - If the operation fails
///
/// # Examples
///
/// ```no_run
/// # use sift::organization;
/// # use chrono::NaiveDate;
/// let date = NaiveDate::from_ymd_opt(2023, 10, 15).unwrap();
/// let result = organization::organize_by_date_and_location(
///     "photo.jpg",
///     "/organized_photos",
///     date,
///     "Paris"
/// )?;
/// // File will be at: /organized_photos/2023/10/15/Paris/photo.jpg
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn organize_by_date_and_location<P: AsRef<Path>>(
    source_file: P,
    dest_root: P,
    date: NaiveDate,
    location: &str,
) -> io::Result<(PathBuf, bool)> {
    organize_by_date_and_location_with_custom_name(source_file, dest_root, date, location, None)
}

/// Organizes a file into a chronological folder structure with geographic location and custom filename.
pub fn organize_by_date_and_location_with_custom_name<P: AsRef<Path>>(
    source_file: P,
    dest_root: P,
    date: NaiveDate,
    location: &str,
    custom_name: Option<&OsStr>,
) -> io::Result<(PathBuf, bool)> {
    let source = source_file.as_ref();
    let root = dest_root.as_ref();

    // Build destination path with location subfolder
    let chrono_path = format!(
        "{}/{:02}/{:02}/{}",
        date.year(),
        date.month(),
        date.day(),
        sanitize_folder_name(location)
    );
    let dest_dir = root.join(&chrono_path);

    // Create folder structure
    fs::create_dir_all(&dest_dir)?;

    // Copy file
    let default_name = source
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid file name"))?;
    let file_name = custom_name.unwrap_or(default_name);

    let (dest_file, already_present) = resolve_destination(source, &dest_dir, file_name)?;
    if !already_present {
        network_io::copy_file_with_retries(source, &dest_file)?;
    }

    Ok((dest_file, !already_present))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::{tempdir, NamedTempFile};

    #[test]
    fn test_organize_by_date_basic() -> io::Result<()> {
        let source_dir = tempdir()?;
        let dest_dir = tempdir()?;

        let mut source_file = NamedTempFile::new_in(source_dir.path())?;
        source_file.write_all(b"Test image")?;
        source_file.flush()?;

        let date = NaiveDate::from_ymd_opt(2023, 10, 15).unwrap();
        let (result, _) = organize_by_date(source_file.path(), dest_dir.path(), date)?;

        assert!(result.exists());
        assert!(result.to_string_lossy().contains("2023/10/15"));
        assert!(result.to_string_lossy().ends_with(source_file.path().file_name().unwrap().to_str().unwrap()));

        Ok(())
    }

    #[test]
    fn test_organize_by_date_creates_hierarchy() -> io::Result<()> {
        let dest_dir = tempdir()?;
        let mut source_file = NamedTempFile::new()?;
        source_file.write_all(b"Test")?;
        source_file.flush()?;

        let date = NaiveDate::from_ymd_opt(2024, 12, 25).unwrap();
        let (result, _) = organize_by_date(source_file.path(), dest_dir.path(), date)?;

        // Check that all parent directories were created
        assert!(result.parent().unwrap().exists());
        assert!(result.parent().unwrap().parent().unwrap().exists());

        Ok(())
    }

    #[test]
    fn test_organize_by_date_copies_content() -> io::Result<()> {
        let source_dir = tempdir()?;
        let dest_dir = tempdir()?;

        let test_content = b"Unique test content for this file";
        let mut source_file = NamedTempFile::new_in(source_dir.path())?;
        source_file.write_all(test_content)?;
        source_file.flush()?;

        let date = NaiveDate::from_ymd_opt(2023, 6, 20).unwrap();
        let (result, _) = organize_by_date(source_file.path(), dest_dir.path(), date)?;

        let copied_content = fs::read(&result)?;
        assert_eq!(copied_content, test_content);

        Ok(())
    }

    #[test]
    fn test_organize_by_date_collision_different_content() -> io::Result<()> {
        let source_dir = tempdir()?;
        let dest_dir = tempdir()?;
        let date = NaiveDate::from_ymd_opt(2023, 10, 15).unwrap();

        // Two different files with the same name (from different source subdirs)
        let sub_a = source_dir.path().join("a");
        let sub_b = source_dir.path().join("b");
        fs::create_dir_all(&sub_a)?;
        fs::create_dir_all(&sub_b)?;
        let file_a = sub_a.join("photo.jpg");
        let file_b = sub_b.join("photo.jpg");
        fs::write(&file_a, b"content A")?;
        fs::write(&file_b, b"content B - totally different")?;

        let (dest_a, copied_a) = organize_by_date(file_a.as_path(), dest_dir.path(), date)?;
        let (dest_b, copied_b) = organize_by_date(file_b.as_path(), dest_dir.path(), date)?;

        assert!(copied_a && copied_b, "Both distinct files must be copied");
        assert_ne!(dest_a, dest_b, "Second file must not overwrite the first");
        assert!(dest_b.to_string_lossy().contains("photo_1"));
        assert_eq!(fs::read(&dest_a)?, b"content A");
        assert_eq!(fs::read(&dest_b)?, b"content B - totally different");

        Ok(())
    }

    #[test]
    fn test_organize_by_date_identical_content_idempotent() -> io::Result<()> {
        let source_dir = tempdir()?;
        let dest_dir = tempdir()?;
        let date = NaiveDate::from_ymd_opt(2023, 10, 15).unwrap();

        let file = source_dir.path().join("photo.jpg");
        fs::write(&file, b"same content")?;

        let (dest_1, copied_1) = organize_by_date(file.as_path(), dest_dir.path(), date)?;
        let (dest_2, copied_2) = organize_by_date(file.as_path(), dest_dir.path(), date)?;

        assert!(copied_1, "First pass must copy");
        assert!(!copied_2, "Second pass must detect the identical copy and skip");
        assert_eq!(dest_1, dest_2, "Re-organizing identical file must reuse the same destination");

        // Only one file in the destination day folder
        let day_dir = dest_1.parent().unwrap();
        let count = fs::read_dir(day_dir)?.count();
        assert_eq!(count, 1, "No duplicate copies should be created");

        Ok(())
    }

    #[test]
    fn test_organize_by_date_different_filename_same_content_deduplicates() -> io::Result<()> {
        let source_dir = tempdir()?;
        let dest_dir = tempdir()?;
        let date = NaiveDate::from_ymd_opt(2023, 10, 15).unwrap();

        // Two files with completely different names (e.g. PXL_... and G_PXL_... or copy_photo.jpg)
        let file_a = source_dir.path().join("PXL_20231015_120000.jpg");
        let file_b = source_dir.path().join("copy_of_beach.jpg");
        fs::write(&file_a, b"identical beach picture data 12345")?;
        fs::write(&file_b, b"identical beach picture data 12345")?;

        let (dest_a, copied_a) = organize_by_date(file_a.as_path(), dest_dir.path(), date)?;
        let (dest_b, copied_b) = organize_by_date(file_b.as_path(), dest_dir.path(), date)?;

        assert!(copied_a, "First file must be copied");
        assert!(!copied_b, "Second file with different name but identical content must be detected as duplicate and skipped");
        assert_eq!(dest_a, dest_b, "Should reference the existing destination file");

        let day_dir = dest_a.parent().unwrap();
        assert_eq!(fs::read_dir(day_dir)?.count(), 1, "Only one physical file in destination");
        Ok(())
    }

    #[test]
    fn test_sanitize_folder_name() {
        assert_eq!(sanitize_folder_name("Paris"), "Paris");
        assert_eq!(sanitize_folder_name("Foo/Bar"), "Foo_Bar");
        assert_eq!(sanitize_folder_name("A:B*C?D\"E<F>G|H\\I"), "A_B_C_D_E_F_G_H_I");
        assert_eq!(sanitize_folder_name(""), "");
    }

    #[test]
    fn test_organize_by_date_and_location_sanitizes_name() -> io::Result<()> {
        let source_dir = tempdir()?;
        let dest_dir = tempdir()?;
        let date = NaiveDate::from_ymd_opt(2023, 10, 15).unwrap();

        let file = source_dir.path().join("photo.jpg");
        fs::write(&file, b"data")?;

        let (result, _) = organize_by_date_and_location(
            file.as_path(),
            dest_dir.path(),
            date,
            "Val/Thorens",
        )?;

        assert!(result.exists());
        assert!(result.to_string_lossy().contains("Val_Thorens"));
        Ok(())
    }

    #[test]
    fn test_organize_by_date_and_location_basic() -> io::Result<()> {
        let source_dir = tempdir()?;
        let dest_dir = tempdir()?;

        let mut source_file = NamedTempFile::new_in(source_dir.path())?;
        source_file.write_all(b"Test image")?;
        source_file.flush()?;

        let date = NaiveDate::from_ymd_opt(2023, 10, 15).unwrap();
        let (result, _) = organize_by_date_and_location(
            source_file.path(),
            dest_dir.path(),
            date,
            "Paris",
        )?;

        assert!(result.exists());
        assert!(result.to_string_lossy().contains("2023/10/15/Paris"));

        Ok(())
    }

    #[test]
    fn test_organize_by_date_and_location_multiple_locations() -> io::Result<()> {
        let source_dir = tempdir()?;
        let dest_dir = tempdir()?;

        let locations = vec!["Paris", "London", "Berlin"];
        let date = NaiveDate::from_ymd_opt(2023, 5, 10).unwrap();

        for location in locations {
            let mut source_file = NamedTempFile::new_in(source_dir.path())?;
            source_file.write_all(b"Test")?;
            source_file.flush()?;

            let (result, _) = organize_by_date_and_location(
                source_file.path(),
                dest_dir.path(),
                date,
                location,
            )?;

            assert!(result.to_string_lossy().contains(location));
        }

        Ok(())
    }

    #[test]
    fn test_organize_by_date_january() -> io::Result<()> {
        let source_dir = tempdir()?;
        let dest_dir = tempdir()?;

        let mut source_file = NamedTempFile::new_in(source_dir.path())?;
        source_file.write_all(b"Test")?;
        source_file.flush()?;

        let date = NaiveDate::from_ymd_opt(2024, 1, 1).unwrap();
        let (result, _) = organize_by_date(source_file.path(), dest_dir.path(), date)?;

        assert!(result.to_string_lossy().contains("2024/01/01"));

        Ok(())
    }

    #[test]
    fn test_organize_by_date_preserves_filename() -> io::Result<()> {
        let source_dir = tempdir()?;
        let dest_dir = tempdir()?;

        let mut source_file = NamedTempFile::new_in(source_dir.path())?;
        source_file.write_all(b"Test")?;
        source_file.flush()?;

        let source_filename = source_file.path().file_name().unwrap().to_str().unwrap();

        let date = NaiveDate::from_ymd_opt(2023, 7, 4).unwrap();
        let (result, _) = organize_by_date(source_file.path(), dest_dir.path(), date)?;

        let dest_filename = result.file_name().unwrap().to_str().unwrap();
        assert_eq!(source_filename, dest_filename);

        Ok(())
    }

    #[test]
    fn test_organize_by_date_special_location_names() -> io::Result<()> {
        let source_dir = tempdir()?;
        let dest_dir = tempdir()?;

        let special_names = vec!["New York", "São Paulo", "Tokyo"];
        let date = NaiveDate::from_ymd_opt(2023, 8, 15).unwrap();

        for name in special_names {
            let mut source_file = NamedTempFile::new_in(source_dir.path())?;
            source_file.write_all(b"Test")?;
            source_file.flush()?;

            let (result, _) = organize_by_date_and_location(
                source_file.path(),
                dest_dir.path(),
                date,
                name,
            )?;

            assert!(result.to_string_lossy().contains(name));
        }

        Ok(())
    }
}
