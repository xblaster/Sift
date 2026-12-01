//! Photo metadata extraction from file attributes.
//!
//! This module provides functionality to extract temporal metadata from photos
//! using file modification time. It also provides utilities for organizing files
//! chronologically.
//!
//! # Examples
//!
//! Extract the date from a photo:
//! ```no_run
//! # use sift::metadata;
//! let date = metadata::extract_date("photo.jpg")?;
//! println!("Photo taken: {}", date);
//! # Ok::<(), std::io::Error>(())
//! ```

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime, Datelike};
use exif::{In, Tag};
use std::fs;
use std::io;
use std::path::Path;

/// Metadata extracted from a photo file.
///
/// # Fields
///
/// * `file_path` - The original path to the photo file
/// * `date_taken` - The date the photo was taken (from EXIF or mtime)
#[derive(Debug, Clone)]
pub struct PhotoMetadata {
    pub file_path: String,
    pub date_taken: NaiveDate,
}

/// Extracts the date taken from a photo file's EXIF data.
///
/// Priority is given to the `DateTimeOriginal` tag.
///
/// # Arguments
///
/// * `path` - Path to the photo file
///
/// # Returns
///
/// Reads EXIF data by prefetching up to 128KB in a single I/O read.
///
/// Parsing from a local memory cursor eliminates back-and-forth network seeks
/// over SMB/NFS storage shares.
fn read_exif_buffered<P: AsRef<Path>>(path: P) -> Option<exif::Exif> {
    use std::io::Read;
    let mut file = fs::File::open(path.as_ref()).ok()?;
    let mut header = vec![0u8; 131_072]; // 128 KB
    let n = file.read(&mut header).ok()?;
    header.truncate(n);

    let mut cursor = io::Cursor::new(&header);
    if let Ok(exif) = exif::Reader::new().read_from_container(&mut cursor) {
        return Some(exif);
    }

    // Fallback: if header was truncated at 128KB, try streaming BufReader
    if n == 131_072 {
        let file = fs::File::open(path.as_ref()).ok()?;
        let mut reader = io::BufReader::with_capacity(65_536, file);
        return exif::Reader::new().read_from_container(&mut reader).ok();
    }

    None
}

/// Extracts the date taken from a photo file's EXIF data.
///
/// Priority is given to the `DateTimeOriginal` tag.
///
/// # Arguments
///
/// * `path` - Path to the photo file
///
/// # Returns
///
/// * `Some(NaiveDate)` - The extracted date if found and valid
/// * `None` - If EXIF data is missing or doesn't contain a valid date
pub fn extract_exif_date<P: AsRef<Path>>(path: P) -> Option<NaiveDate> {
    let exif = read_exif_buffered(path)?;
    date_from_exif(&exif)
}

/// EXIF fields relevant to organization, extracted in a single parse.
///
/// Produced by [`extract_exif_quick`], which opens and parses the file once
/// for both the capture date and GPS coordinates, instead of one full EXIF
/// parse per field. On network storage this halves the metadata reads.
#[derive(Debug, Clone, Default)]
pub struct QuickExif {
    /// Capture date from `DateTimeOriginal`, if present
    pub date: Option<NaiveDate>,
    /// Capture date and local time from `DateTimeOriginal`, if present
    pub datetime: Option<NaiveDateTime>,
    /// GPS coordinates in decimal degrees, if present and valid
    pub gps: Option<(f64, f64)>,
    /// Whether EXIF indicates a Google Pixel camera device
    pub is_pixel: bool,
}

/// Extracts date, GPS, and Pixel camera tag from a photo in a single EXIF parse.
///
/// The EXIF reader only consumes the metadata segment at the start of the
/// file, so this never reads the full image content. All failures (missing
/// file, no EXIF, corrupt tags) yield empty fields rather than errors.
///
/// # Arguments
///
/// * `path` - Path to the photo file
/// * `with_gps` - Also extract GPS coordinates (skip the work when clustering is off)
pub fn extract_exif_quick<P: AsRef<Path>>(path: P, with_gps: bool) -> QuickExif {
    let mut quick = QuickExif::default();

    let Some(exif) = read_exif_buffered(path) else {
        return quick;
    };

    quick.datetime = datetime_from_exif(&exif);
    quick.date = quick.datetime.map(|dt| dt.date());
    if with_gps {
        quick.gps = gps_from_exif(&exif);
    }
    quick.is_pixel = is_pixel_from_exif(&exif);
    quick
}

/// Checks if EXIF data indicates a Google Pixel device (Make = Google or Model contains Pixel).
pub fn is_pixel_from_exif(exif: &exif::Exif) -> bool {
    let is_google_make = exif
        .get_field(Tag::Make, In::PRIMARY)
        .map(|f| f.display_value().to_string().to_lowercase().contains("google"))
        .unwrap_or(false);
    let is_pixel_model = exif
        .get_field(Tag::Model, In::PRIMARY)
        .map(|f| f.display_value().to_string().to_lowercase().contains("pixel"))
        .unwrap_or(false);
    is_google_make || is_pixel_model
}

/// Returns true if a filename matches Google Pixel standard naming conventions.
///
/// Google Camera saves photos and videos with `PXL_` or `MVIMG_` prefix.
pub fn is_pixel_filename(filename: &str) -> bool {
    filename.starts_with("PXL_") || filename.starts_with("MVIMG_")
}

/// Checks if a file originates from a Google Pixel device via filename or EXIF.
pub fn is_google_pixel<P: AsRef<Path>>(path: P) -> bool {
    let path_ref = path.as_ref();
    if let Some(name) = path_ref.file_name().and_then(|f| f.to_str()) {
        if is_pixel_filename(name) {
            return true;
        }
    }

    if let Some(exif) = read_exif_buffered(path_ref) {
        return is_pixel_from_exif(&exif);
    }

    false
}

/// Reads `DateTimeOriginal` from an already-parsed EXIF block.
fn date_from_exif(exif: &exif::Exif) -> Option<NaiveDate> {
    datetime_from_exif(exif).map(|dt| dt.date())
}

/// Reads `DateTimeOriginal` (date and local camera time) from a parsed EXIF block.
///
/// A value without a usable time part yields midnight.
fn datetime_from_exif(exif: &exif::Exif) -> Option<NaiveDateTime> {
    let field = exif.get_field(Tag::DateTimeOriginal, In::PRIMARY)?;
    parse_exif_datetime(&format!("{}", field.display_value()))
}

/// Parses an EXIF date-time string ("YYYY:MM:DD HH:MM:SS" or "YYYY-MM-DD HH:MM:SS").
pub fn parse_exif_datetime(value: &str) -> Option<NaiveDateTime> {
    let value = value.trim().trim_matches('"');
    if value.len() < 10 || !value.is_char_boundary(10) {
        return None;
    }
    let year = value[0..4].parse::<i32>().ok()?;
    let month = value[5..7].parse::<u32>().ok()?;
    let day = value[8..10].parse::<u32>().ok()?;
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let time = (value.len() >= 19 && value.is_char_boundary(19))
        .then(|| {
            let h = value[11..13].parse::<u32>().ok()?;
            let m = value[14..16].parse::<u32>().ok()?;
            let s = value[17..19].parse::<u32>().ok()?;
            NaiveTime::from_hms_opt(h, m, s)
        })
        .flatten()
        .unwrap_or(NaiveTime::MIN);
    Some(date.and_time(time))
}

/// Converts GPS DMS (degrees, minutes, seconds) coordinates to decimal degrees.
///
/// # Arguments
///
/// * `degrees` - Degrees component
/// * `minutes` - Minutes component
/// * `seconds` - Seconds component
/// * `negative` - Whether the coordinate is in the southern/western hemisphere
///
/// # Examples
///
/// ```
/// # use sift::metadata;
/// let lat = metadata::dms_to_decimal(48.0, 51.0, 24.0, false);
/// assert!((lat - 48.8567).abs() < 0.001); // Paris latitude
/// ```
pub fn dms_to_decimal(degrees: f64, minutes: f64, seconds: f64, negative: bool) -> f64 {
    let coord = degrees + minutes / 60.0 + seconds / 3600.0;
    if negative { -coord } else { coord }
}

/// Extracts GPS coordinates (latitude, longitude) from a photo's EXIF data.
///
/// Returns `None` when EXIF or GPS tags are missing, when coordinates are out
/// of valid range, or for the (0, 0) "null island" placeholder some cameras
/// write when no GPS fix was available.
///
/// # Arguments
///
/// * `path` - Path to the photo file
///
/// # Returns
///
/// * `Some((lat, lon))` - Decimal degrees; negative for south/west
/// * `None` - If GPS data is missing or invalid
pub fn extract_gps<P: AsRef<Path>>(path: P) -> Option<(f64, f64)> {
    let exif = read_exif_buffered(path)?;
    gps_from_exif(&exif)
}

/// Reads GPS coordinates from an already-parsed EXIF block.
fn gps_from_exif(exif: &exif::Exif) -> Option<(f64, f64)> {
    let lat = gps_coordinate(exif, Tag::GPSLatitude, Tag::GPSLatitudeRef, b'S')?;
    let lon = gps_coordinate(exif, Tag::GPSLongitude, Tag::GPSLongitudeRef, b'W')?;

    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    if lat == 0.0 && lon == 0.0 {
        return None;
    }

    Some((lat, lon))
}

/// Reads one GPS coordinate (DMS rational triplet + hemisphere ref) from EXIF.
fn gps_coordinate(exif: &exif::Exif, tag: Tag, ref_tag: Tag, negative_ref: u8) -> Option<f64> {
    let field = exif.get_field(tag, In::PRIMARY)?;
    let dms = match &field.value {
        exif::Value::Rational(values) if values.len() >= 3 => values,
        _ => return None,
    };

    let negative = match exif.get_field(ref_tag, In::PRIMARY).map(|f| &f.value) {
        Some(exif::Value::Ascii(values)) => values
            .first()
            .and_then(|v| v.first())
            .map(|&c| c.to_ascii_uppercase() == negative_ref)
            .unwrap_or(false),
        _ => false,
    };

    Some(dms_to_decimal(
        dms[0].to_f64(),
        dms[1].to_f64(),
        dms[2].to_f64(),
        negative,
    ))
}

/// Extracts the date taken from a photo file.
///
/// This function uses the file's modification time (mtime) as the source for date extraction.
///
/// # Arguments
///
/// * `path` - Path to the photo file
///
/// # Returns
///
/// * `Ok(NaiveDate)` - The date the photo was taken
/// * `Err(io::Error)` - If the file cannot be accessed
///
/// # Examples
///
/// ```no_run
/// # use sift::metadata;
/// let date = metadata::extract_date("photo.jpg")?;
/// println!("Taken on: {}", date);
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn extract_date<P: AsRef<Path>>(path: P) -> io::Result<NaiveDate> {
    let path_ref = path.as_ref();

    // Extract date from file modification time
    let metadata = fs::metadata(path_ref)?;
    let modified = metadata.modified()?;

    let datetime: DateTime<Local> = modified.into();
    Ok(datetime.naive_local().date())
}

/// Extracts the date taken from a photo file, returning `None` on error.
///
/// This is a safe wrapper around `extract_date` that returns `None` instead of
/// propagating errors. Useful for batch operations where you want to skip files
/// that can't be read.
///
/// # Arguments
///
/// * `path` - Path to the photo file
///
/// # Returns
///
/// * `Some(NaiveDate)` - The date the photo was taken
/// * `None` - If the date cannot be extracted
///
/// # Examples
///
/// ```no_run
/// # use sift::metadata;
/// if let Some(date) = metadata::extract_date_safe("photo.jpg") {
///     println!("Photo taken: {}", date);
/// } else {
///     println!("Could not extract date");
/// }
/// ```
pub fn extract_date_safe<P: AsRef<Path>>(path: P) -> Option<NaiveDate> {
    extract_date(path).ok()
}

/// Builds a chronological folder path from a date.
///
/// Creates a path string in the format `YYYY/MM/DD` suitable for organizing
/// files into date-based directory structures.
///
/// # Arguments
///
/// * `date` - The date to convert
///
/// # Returns
///
/// A string in the format `YYYY/MM/DD`
///
/// # Examples
///
/// ```
/// # use sift::metadata;
/// # use chrono::NaiveDate;
/// let date = NaiveDate::from_ymd_opt(2023, 10, 15).unwrap();
/// let path = metadata::build_chronological_path(date);
/// assert_eq!(path, "2023/10/15");
/// ```
pub fn build_chronological_path(date: NaiveDate) -> String {
    format!(
        "{}/{:02}/{:02}",
        date.year(),
        date.month(),
        date.day()
    )
}

/// Extracts the date from a filename using YYYYMMDD, YYYY-MM-DD, or YYYY_MM_DD patterns.
///
/// Attempts to parse a filename for a date.
/// For example:
/// - "IMG_20240211_001.jpg" -> 2024-02-11
/// - "Screenshot_2024-02-11-103000.png" -> 2024-02-11
/// - "VID_2024_02_11_120000.mp4" -> 2024-02-11
///
/// # Arguments
///
/// * `filename` - The filename to parse (without path)
///
/// # Returns
///
/// * `Some(NaiveDate)` - If a valid date pattern is found
/// * `None` - If no valid date pattern is found
pub fn extract_date_from_filename(filename: &str) -> Option<NaiveDate> {
    let bytes = filename.as_bytes();

    // 1. Look for delimited YYYY-MM-DD or YYYY_MM_DD pattern (10 chars)
    if bytes.len() >= 10 {
        for i in 0..=bytes.len() - 10 {
            let sep1 = bytes[i + 4];
            let sep2 = bytes[i + 7];
            if (sep1 == b'-' || sep1 == b'_') && sep1 == sep2
                && bytes[i..i + 4].iter().all(|b| b.is_ascii_digit())
                && bytes[i + 5..i + 7].iter().all(|b| b.is_ascii_digit())
                && bytes[i + 8..i + 10].iter().all(|b| b.is_ascii_digit())
            {
                if let (Ok(year), Ok(month), Ok(day)) = (
                    std::str::from_utf8(&bytes[i..i + 4]).unwrap_or("").parse::<i32>(),
                    std::str::from_utf8(&bytes[i + 5..i + 7]).unwrap_or("").parse::<u32>(),
                    std::str::from_utf8(&bytes[i + 8..i + 10]).unwrap_or("").parse::<u32>(),
                ) {
                    if (2000..=2100).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day) {
                        if let Some(d) = NaiveDate::from_ymd_opt(year, month, day) {
                            return Some(d);
                        }
                    }
                }
            }
        }
    }

    // 2. Look for continuous YYYYMMDD pattern in filename (8 chars)
    if bytes.len() >= 8 {
        for i in 0..=bytes.len() - 8 {
            if bytes[i..i + 8].iter().all(|b| b.is_ascii_digit()) {
                if let (Ok(year), Ok(month), Ok(day)) = (
                    std::str::from_utf8(&bytes[i..i + 4]).unwrap_or("").parse::<i32>(),
                    std::str::from_utf8(&bytes[i + 4..i + 6]).unwrap_or("").parse::<u32>(),
                    std::str::from_utf8(&bytes[i + 6..i + 8]).unwrap_or("").parse::<u32>(),
                ) {
                    if (2000..=2100).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day) {
                        if let Some(d) = NaiveDate::from_ymd_opt(year, month, day) {
                            return Some(d);
                        }
                    }
                }
            }
        }
    }
    None
}

/// Extracts a date and time from a filename.
///
/// Recognizes a time right after the date, as cameras name files:
/// `PXL_20250103_144949967`, `20190329_130910`, `2024-02-21-184723136`,
/// `IMG_20240101_101010`. A filename with a date but no time yields midnight.
pub fn extract_datetime_from_filename(filename: &str) -> Option<NaiveDateTime> {
    let date = extract_date_from_filename(filename)?;
    let bytes = filename.as_bytes();
    let ymd_compact = format!("{}", date.format("%Y%m%d"));
    let ymd_dashed = format!("{}", date.format("%Y-%m-%d"));
    let ymd_under = format!("{}", date.format("%Y_%m_%d"));

    for pattern in [&ymd_compact, &ymd_dashed, &ymd_under] {
        if let Some(pos) = filename.find(pattern.as_str()) {
            let after = pos + pattern.len();
            // separator then 6 digits HHMMSS
            if bytes.len() >= after + 7
                && matches!(bytes[after], b'_' | b'-' | b' ' | b'T')
                && bytes[after + 1..after + 7].iter().all(|b| b.is_ascii_digit())
            {
                let digits = &filename[after + 1..after + 7];
                let h = digits[0..2].parse::<u32>().ok();
                let m = digits[2..4].parse::<u32>().ok();
                let s = digits[4..6].parse::<u32>().ok();
                if let (Some(h), Some(m), Some(s)) = (h, m, s)
                    && let Some(time) = NaiveTime::from_hms_opt(h, m, s) {
                        return Some(date.and_time(time));
                    }
            }
        }
    }
    Some(date.and_time(NaiveTime::MIN))
}

/// Extracts date using a priority-based fallback strategy.
///
/// Attempts to extract the date from a photo file using the following priority:
/// 1. EXIF metadata (DateTimeOriginal)
/// 2. Filename pattern (YYYYMMDD format)
/// 3. File modification time (mtime)
///
/// This function provides a best-effort approach to finding the most accurate
/// capture date for a photo file.
///
/// # Arguments
///
/// * `path` - Path to the photo file
///
/// # Returns
///
/// * `Some(NaiveDate)` - The extracted date
/// * `None` - If the date cannot be extracted by any method
pub fn extract_date_with_fallback<P: AsRef<Path>>(path: P) -> Option<NaiveDate> {
    let path_ref = path.as_ref();

    // 1. Try EXIF
    if let Some(date) = extract_exif_date(path_ref) {
        return Some(date);
    }

    // 2. Try to extract from filename
    if let Some(filename) = path_ref.file_name()
        && let Some(filename_str) = filename.to_str()
            && let Some(date) = extract_date_from_filename(filename_str) {
                return Some(date);
            }

    // 3. Fallback to file modification time
    extract_date_safe(path_ref)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn test_build_chronological_path() {
        let date = NaiveDate::from_ymd_opt(2023, 10, 15).unwrap();
        let path = build_chronological_path(date);
        assert_eq!(path, "2023/10/15");
    }

    #[test]
    fn test_build_chronological_path_january() {
        let date = NaiveDate::from_ymd_opt(2024, 1, 5).unwrap();
        let path = build_chronological_path(date);
        assert_eq!(path, "2024/01/05");
    }

    #[test]
    fn test_build_chronological_path_december() {
        let date = NaiveDate::from_ymd_opt(2024, 12, 31).unwrap();
        let path = build_chronological_path(date);
        assert_eq!(path, "2024/12/31");
    }

    #[test]
    fn test_build_chronological_path_padding() {
        // Ensure month and day are zero-padded
        let date = NaiveDate::from_ymd_opt(2024, 1, 1).unwrap();
        let path = build_chronological_path(date);
        assert_eq!(path, "2024/01/01");
        assert!(path.contains("/01/"));
    }

    #[test]
    fn test_extract_date_from_mtime() -> io::Result<()> {
        let mut temp_file = NamedTempFile::new()?;
        temp_file.write_all(b"Test")?;
        temp_file.flush()?;

        let date = extract_date(temp_file.path())?;
        let now = Local::now().naive_local().date();
        assert!(date <= now, "Extracted date should not be in the future");
        Ok(())
    }

    #[test]
    fn test_extract_date_safe_valid_file() -> io::Result<()> {
        let mut temp_file = NamedTempFile::new()?;
        temp_file.write_all(b"Test")?;
        temp_file.flush()?;

        let date = extract_date_safe(temp_file.path());
        assert!(date.is_some(), "Should extract date from valid file");
        Ok(())
    }

    #[test]
    fn test_extract_date_safe_missing_file() {
        let date = extract_date_safe("/nonexistent/path/file.jpg");
        assert!(date.is_none(), "Should return None for missing file");
    }

    #[test]
    fn test_extract_date_nonexistent_file() {
        let result = extract_date("/nonexistent/path/file.jpg");
        assert!(result.is_err(), "Should return error for nonexistent file");
    }

    #[test]
    fn test_extract_date_multiple_files() -> io::Result<()> {
        let mut file1 = NamedTempFile::new()?;
        file1.write_all(b"File 1")?;
        file1.flush()?;

        let mut file2 = NamedTempFile::new()?;
        file2.write_all(b"File 2")?;
        file2.flush()?;

        let date1 = extract_date(file1.path())?;
        let date2 = extract_date(file2.path())?;

        assert_eq!(date1, date2, "Files created at same time should have same date");
        Ok(())
    }

    #[test]
    fn test_photo_metadata_creation() {
        let metadata = PhotoMetadata {
            file_path: "/photos/img.jpg".to_string(),
            date_taken: NaiveDate::from_ymd_opt(2023, 10, 15).unwrap(),
        };

        assert_eq!(metadata.file_path, "/photos/img.jpg");
        assert_eq!(metadata.date_taken.year(), 2023);
        assert_eq!(metadata.date_taken.month(), 10);
        assert_eq!(metadata.date_taken.day(), 15);
    }

    #[test]
    fn test_build_chronological_path_range() {
        // Test a range of dates
        for month in 1..=12 {
            let date = NaiveDate::from_ymd_opt(2024, month, 15).unwrap();
            let path = build_chronological_path(date);
            assert!(path.contains("2024"));
            assert!(path.contains(&format!("/{:02}/", month)));
        }
    }

    #[test]
    fn test_extract_date_from_filename_valid() {
        let date = extract_date_from_filename("IMG_20240211_001.jpg");
        assert!(date.is_some());
        let d = date.unwrap();
        assert_eq!(d.year(), 2024);
        assert_eq!(d.month(), 2);
        assert_eq!(d.day(), 11);
    }

    #[test]
    fn test_extract_date_from_filename_no_date() {
        let date = extract_date_from_filename("random_photo.jpg");
        assert!(date.is_none());
    }

    #[test]
    fn test_extract_date_from_filename_various_patterns() {
        assert!(extract_date_from_filename("photo_20200101.jpg").is_some());
        assert!(extract_date_from_filename("IMG_20231231_123.raw").is_some());
        assert!(extract_date_from_filename("20240615_test.png").is_some());
        assert!(extract_date_from_filename("Screenshot_2024-02-11-103000.png").is_some());
        assert!(extract_date_from_filename("VID_2024_02_11_120000.mp4").is_some());
        assert_eq!(
            extract_date_from_filename("20240211.jpg"),
            Some(NaiveDate::from_ymd_opt(2024, 2, 11).unwrap())
        );
        assert_eq!(
            extract_date_from_filename("photo_2023-10-15_test.jpg"),
            Some(NaiveDate::from_ymd_opt(2023, 10, 15).unwrap())
        );
    }

    #[test]
    fn test_extract_date_from_filename_invalid_dates() {
        // Invalid month
        assert!(extract_date_from_filename("photo_20241301.jpg").is_none());
        // Invalid day
        assert!(extract_date_from_filename("photo_20240232.jpg").is_none());
        // Year out of range
        assert!(extract_date_from_filename("photo_19900101.jpg").is_none());
    }

    #[test]
    fn test_extract_date_with_fallback_filename_priority() {
        // Even if the file doesn't exist, if the filename has a date, it should be used
        let path = Path::new("IMG_20200101_999.jpg");
        let date = extract_date_with_fallback(path);
        assert_eq!(date, Some(NaiveDate::from_ymd_opt(2020, 1, 1).unwrap()));
    }

    #[test]
    fn test_dms_to_decimal_positive() {
        let coord = dms_to_decimal(48.0, 51.0, 24.0, false);
        assert!((coord - 48.8567).abs() < 0.001, "Paris latitude, got {}", coord);
    }

    #[test]
    fn test_dms_to_decimal_negative() {
        let coord = dms_to_decimal(122.0, 25.0, 9.8, true);
        assert!((coord + 122.4194).abs() < 0.001, "San Francisco longitude, got {}", coord);
    }

    #[test]
    fn test_dms_to_decimal_zero() {
        assert_eq!(dms_to_decimal(0.0, 0.0, 0.0, false), 0.0);
        assert_eq!(dms_to_decimal(0.0, 0.0, 0.0, true), 0.0);
    }

    #[test]
    fn test_extract_gps_non_photo_file() -> io::Result<()> {
        let mut temp_file = NamedTempFile::new()?;
        temp_file.write_all(b"not a jpeg at all")?;
        temp_file.flush()?;

        assert!(extract_gps(temp_file.path()).is_none());
        Ok(())
    }

    #[test]
    fn test_extract_gps_missing_file() {
        assert!(extract_gps("/nonexistent/photo.jpg").is_none());
    }

    #[test]
    fn test_extract_exif_quick_non_photo() -> io::Result<()> {
        let mut temp_file = NamedTempFile::new()?;
        temp_file.write_all(b"plain text, no exif")?;
        temp_file.flush()?;

        let quick = extract_exif_quick(temp_file.path(), true);
        assert!(quick.date.is_none());
        assert!(quick.gps.is_none());
        Ok(())
    }

    #[test]
    fn test_extract_exif_quick_missing_file() {
        let quick = extract_exif_quick("/nonexistent/photo.jpg", true);
        assert!(quick.date.is_none());
        assert!(quick.datetime.is_none());
        assert!(quick.gps.is_none());
    }

    #[test]
    fn test_parse_exif_datetime_with_and_without_time() {
        let dt = parse_exif_datetime("2025:07:27 03:12:45").unwrap();
        assert_eq!(dt.to_string(), "2025-07-27 03:12:45");
        let dt = parse_exif_datetime("2025-07-27 03:12:45").unwrap();
        assert_eq!(dt.to_string(), "2025-07-27 03:12:45");
        let midnight = parse_exif_datetime("2025:07:27").unwrap();
        assert_eq!(midnight.to_string(), "2025-07-27 00:00:00");
        assert!(parse_exif_datetime("garbage").is_none());
        assert!(parse_exif_datetime("2025:13:40 10:00:00").is_none());
    }

    #[test]
    fn test_extract_datetime_from_camera_filenames() {
        let cases = [
            ("PXL_20250103_144949967.jpg", "2025-01-03 14:49:49"),
            ("PXL_20250102_113546774.TS.mp4", "2025-01-02 11:35:46"),
            ("20190329_130910.jpg", "2019-03-29 13:09:10"),
            ("2024-02-21-184723136.mp4", "2024-02-21 18:47:23"),
            ("IMG_20240101_101010.jpg", "2024-01-01 10:10:10"),
            ("VID-20240101-WA0001.mp4", "2024-01-01 00:00:00"),
            ("photo_20240212.jpg", "2024-02-12 00:00:00"),
        ];
        for (name, expected) in cases {
            let dt = extract_datetime_from_filename(name).unwrap_or_else(|| panic!("{}", name));
            assert_eq!(dt.to_string(), expected, "{}", name);
        }
        assert!(extract_datetime_from_filename("DSC_0415.JPG").is_none());
    }

    #[test]
    fn test_extract_date_with_fallback_mtime_fallback() -> io::Result<()> {
        let mut temp_file = NamedTempFile::new()?;
        temp_file.write_all(b"test")?;
        temp_file.flush()?;

        // File name has no date
        let date = extract_date_with_fallback(temp_file.path());
        assert!(date.is_some());
        // Should be today's date (or whenever the file was created in the test)
        let now = Local::now().naive_local().date();
        assert_eq!(date.unwrap(), now);
        Ok(())
    }
}
