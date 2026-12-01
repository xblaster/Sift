//! Orchestration module for the organize command.
//!
//! This module handles the high-level coordination of the photo organization pipeline,
//! including index loading, file discovery, analysis, clustering, and file operations.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Instant, UNIX_EPOCH};
use chrono::{NaiveDate, NaiveDateTime};
use rayon::prelude::*;

use crate::clustering::{self, GeoPoint};
use crate::geonames;
use crate::index::Index;
use crate::metadata;
use crate::network_io;
use crate::organization;

/// Maximum distance (km) between points in the same geographic cluster.
const CLUSTER_EPS_KM: f64 = 1.0;
/// Minimum number of photos to form a geographic cluster.
const CLUSTER_MIN_POINTS: usize = 3;

/// Renders an in-place progress bar on stderr (carriage-return based).
///
/// Prints a bar like `[=========>          ] 45% (3612/8025) 87.3/s ~51s left`
/// that overwrites itself on each call. Emits a final newline when done == total.
/// Safe to call from parallel workers: each call writes one complete line.
fn print_progress_bar(label: &str, done: usize, total: usize, start: &Instant) {
    use std::io::Write;
    const BAR_WIDTH: usize = 30;

    let total = total.max(1);
    let filled = (done * BAR_WIDTH / total).min(BAR_WIDTH);
    let arrow = if filled < BAR_WIDTH { ">" } else { "" };
    let elapsed = start.elapsed().as_secs_f64();
    let rate = done as f64 / elapsed.max(0.001);
    let remaining = (total.saturating_sub(done)) as f64 / rate.max(0.001);

    eprint!(
        "\r  {} [{}{}{}] {}% ({}/{}) {:.1}/s ~{:.0}s left    ",
        label,
        "=".repeat(filled),
        arrow,
        " ".repeat(BAR_WIDTH.saturating_sub(filled + arrow.len())),
        done * 100 / total,
        done,
        total,
        rate,
        remaining,
    );
    if done >= total {
        eprintln!();
    }
    let _ = io::stderr().flush();
}

/// Context for an organize operation.
///
/// Holds all configuration and state needed for a photo organization run.
/// This struct encapsulates the settings that control how photos are discovered,
/// analyzed, organized, and indexed.
///
/// # Fields
///
/// * `source` - Source directory containing photos to organize
/// * `destination` - Destination directory for organized photos
/// * `with_clustering` - Whether to enable geographic clustering (optional)
/// * `jobs` - Number of parallel workers (None = auto-detect CPU count)
/// * `index_path` - Path to load/save index file (None = use default `.sift_index.bin`)
/// * `dry_run` - Preview mode: no files copied, no index written
///
/// # Examples
///
/// ```no_run
/// # use std::path::PathBuf;
/// # use sift::organize::OrganizeContext;
/// let ctx = OrganizeContext::new(
///     PathBuf::from("/source"),
///     PathBuf::from("/dest"),
///     false,
///     None,
///     None,
///     false,
///     false,
///     None,
///     None,
/// );
/// ```
#[derive(Debug, Clone)]
pub struct OrganizeContext {
    /// Source directory containing photos to organize
    pub source: PathBuf,
    /// Destination directory for organized photos
    pub destination: PathBuf,
    /// Whether to enable geographic clustering
    pub with_clustering: bool,
    /// Number of parallel workers (None = auto-detect CPU count)
    pub jobs: Option<usize>,
    /// Path to load/save index file (None = use default)
    pub index_path: Option<PathBuf>,
    /// Preview mode: analyze and report but never copy files or write the index
    pub dry_run: bool,
    /// Only organize photos and videos originating from Google Pixel devices
    pub pixel_only: bool,
    /// Prefix to add to destination filenames
    pub prefix: Option<String>,
    /// Suffix to add to destination filenames before extension
    pub suffix: Option<String>,
}

impl OrganizeContext {
    /// Creates a new OrganizeContext with the given parameters.
    pub fn new(
        source: PathBuf,
        destination: PathBuf,
        with_clustering: bool,
        jobs: Option<usize>,
        index_path: Option<PathBuf>,
        dry_run: bool,
        pixel_only: bool,
        prefix: Option<String>,
        suffix: Option<String>,
    ) -> Self {
        OrganizeContext {
            source,
            destination,
            with_clustering,
            jobs,
            index_path,
            dry_run,
            pixel_only,
            prefix,
            suffix,
        }
    }

    /// Gets the path to the index file, using the default if not specified.
    ///
    /// If a custom index path was provided during construction, returns that path.
    /// Otherwise, returns the default path: `{destination}/.sift_index.bin`
    ///
    /// # Returns
    ///
    /// The path to the index file to use for this organization operation.
    pub fn get_index_path(&self) -> PathBuf {
        self.index_path.clone().unwrap_or_else(|| {
            self.destination.join(".sift_index.bin")
        })
    }
}

/// Represents a file record after analysis.
///
/// Contains metadata about a photo file that has been analyzed for hashing,
/// date extraction, and geographic information. This record is used throughout
/// the organization pipeline to track file attributes.
///
/// # Fields
///
/// * `path` - Original path to the file
/// * `date` - Extracted date from file metadata (for chronological organization)
/// * `location` - GPS coordinates (latitude, longitude) if available (for clustering)
/// * `size` / `mtime_secs` - Filesystem fingerprint, stamped into the index
///   after organization so later runs skip the file without reading it
///
/// The optimistic pipeline computes no content hash here: hashing only
/// happens on a destination name collision, inside the organization module.
#[derive(Debug, Clone)]
pub struct FileRecord {
    /// Original file path
    pub path: PathBuf,
    /// Capture date and local time (EXIF, then filename, then mtime)
    pub datetime: Option<NaiveDateTime>,
    /// GPS coordinates if available (lat, lon)
    pub location: Option<(f64, f64)>,
    /// File size in bytes
    pub size: u64,
    /// Modification time as seconds since the Unix epoch
    pub mtime_secs: i64,
}

/// Outcome of analyzing one source file.
enum AnalyzeOutcome {
    /// New or modified file to organize
    Record(FileRecord),
    /// Unchanged since a previous run (stamp hit): skipped without reading
    Unchanged,
    /// Filtered out because pixel_only mode is active and file is not from a Google Pixel
    SkippedNonPixel,
    /// Could not be analyzed
    Failed(String),
}

/// Statistics for an organize operation.
///
/// Tracks metrics about the organization process, including counts of files
/// at each stage (scanned, analyzed, organized, duplicates, failures).
/// This allows users to understand the results and impact of the organization run.
///
/// # Fields
///
/// * `files_scanned` - Total unique files discovered in source
/// * `files_analyzed` - Files analyzed (new or modified since last run)
/// * `files_skipped_unchanged` - Files skipped via index stamp, without any read
/// * `files_skipped_duplicates` - Files whose identical copy already existed at destination
/// * `files_skipped_non_pixel` - Files skipped because they are not from Google Pixel (when `--pixel` is used)
/// * `files_organized` - Files actually copied to destination
/// * `files_failed` - Files that encountered errors during organization
#[derive(Debug, Default, Clone)]
pub struct OrganizeStats {
    /// Total files discovered
    pub files_scanned: usize,
    /// Files analyzed (new or modified since last run)
    pub files_analyzed: usize,
    /// Files skipped without reading (unchanged since a previous run)
    pub files_skipped_unchanged: usize,
    /// Files skipped because an identical copy already exists at destination
    pub files_skipped_duplicates: usize,
    /// Files skipped because not from Google Pixel
    pub files_skipped_non_pixel: usize,
    /// Files successfully organized
    pub files_organized: usize,
    /// Files that failed
    pub files_failed: usize,
}

/// Main orchestrator for photo organization.
///
/// Coordinates all stages of the photo organization pipeline:
/// 1. Index loading
/// 2. Source directory scanning
/// 3. File analysis (hashing, metadata extraction)
/// 4. Deduplication against existing index
/// 5. File organization and copying
/// 6. Index persistence
///
/// The orchestrator manages the overall flow and error handling,
/// while delegating specific operations to specialized modules.
pub struct Orchestrator {
    context: OrganizeContext,
    stats: OrganizeStats,
    errors: Vec<String>,
}

impl Orchestrator {
    /// Creates a new Orchestrator with the given context.
    ///
    /// # Arguments
    ///
    /// * `context` - Configuration and settings for the organize operation
    ///
    /// # Returns
    ///
    /// A new Orchestrator instance ready to coordinate a photo organization run.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use std::path::PathBuf;
    /// # use sift::organize::{OrganizeContext, Orchestrator};
    /// let ctx = OrganizeContext::new(
    ///     PathBuf::from("/source"),
    ///     PathBuf::from("/dest"),
    ///     false,
    ///     None,
    ///     None,
    ///     false,
    ///     false,
    ///     None,
    ///     None,
    /// );
    /// let orchestrator = Orchestrator::new(ctx);
    /// // Can now call orchestrator.run()
    /// ```
    pub fn new(context: OrganizeContext) -> Self {
        Orchestrator {
            context,
            stats: OrganizeStats::default(),
            errors: Vec::new(),
        }
    }

    /// Runs the complete organize pipeline.
    ///
    /// Stages:
    /// 1. Load index from destination
    /// 2. Scan source directory for photo files
    /// 3. Analyze files: stat + quick EXIF (header only); unchanged files
    ///    are skipped via index stamps without any read
    /// 4. Optionally cluster by location
    /// 5. Organize into destination folder structure (optimistic dedup:
    ///    content is hashed only on a destination name collision)
    /// 6. Save updated index
    pub fn run(&mut self) -> io::Result<OrganizeStats> {
        eprintln!("Starting photo organization...");
        eprintln!("Source: {:?}", self.context.source);
        eprintln!("Destination: {:?}", self.context.destination);
        if self.context.dry_run {
            eprintln!("[DRY RUN] No files will be copied and the index will not be saved");
        }

        // Stage 1: Load index
        eprintln!("Loading index...");
        let mut index = self.load_index()?;
        eprintln!(
            "Index loaded: {} known files, {} legacy entries",
            index.stamps_len(),
            index.len()
        );

        // Stage 2: Scan source
        eprintln!("Scanning source directory...");
        let files = self.scan_source()?;
        self.stats.files_scanned = files.len();
        eprintln!("Found {} files", files.len());

        if files.is_empty() {
            eprintln!("No files to process");
            return Ok(self.stats.clone());
        }

        // Stage 3: Analyze files (on a dedicated pool when --jobs is given,
        // to cap concurrent reads against the network share). Only metadata
        // and EXIF headers are read; unchanged files are skipped entirely.
        eprintln!(
            "Analyzing {} files (stat + EXIF header{})...",
            files.len(),
            if self.context.with_clustering { " + GPS" } else { "" },
        );
        let analyze_start = Instant::now();
        let (records, analyze_errors, skipped_unchanged, skipped_non_pixel) = match self.context.jobs {
            Some(n) => {
                let pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(n)
                    .build()
                    .map_err(io::Error::other)?;
                pool.install(|| self.analyze_files(&files, &index))
            }
            None => self.analyze_files(&files, &index),
        };
        self.stats.files_analyzed = records.len();
        self.stats.files_skipped_unchanged = skipped_unchanged;
        self.stats.files_skipped_non_pixel = skipped_non_pixel;
        self.stats.files_failed += analyze_errors.len();
        self.errors.extend(analyze_errors);
        eprintln!(
            "Analyzed {} new/modified files in {:.1}s ({} unchanged, {} non-Pixel skipped)",
            records.len(),
            analyze_start.elapsed().as_secs_f64(),
            skipped_unchanged,
            skipped_non_pixel,
        );

        // Stage 4: Assign geographic cluster locations
        let locations = self.assign_locations(&records);

        // Stage 5: Organize files. Optimistic dedup: no upfront hashing;
        // content is compared only when a name collision occurs at the
        // destination (handled inside the organization module).
        let to_organize = records.len();
        eprintln!("Organizing {} files...", to_organize);
        let organize_start = Instant::now();
        let progress_step = (to_organize.max(1) / 50).clamp(1, 500);

        for (i, (record, location)) in records.into_iter().zip(locations).enumerate() {
            if self.context.dry_run {
                eprintln!("[DRY RUN] Would organize {:?}", record.path);
                self.stats.files_organized += 1;
            } else {
                match self.organize_file(&record, location.as_deref()) {
                    Ok((_, copied)) => {
                        if copied {
                            self.stats.files_organized += 1;
                        } else {
                            // Identical copy already present at destination
                            self.stats.files_skipped_duplicates += 1;
                        }
                        // Stamp so later runs skip this file without reading it
                        index.add_stamp(
                            record.path.to_string_lossy().to_string(),
                            record.size,
                            record.mtime_secs,
                        );
                    }
                    Err(e) => {
                        let err_msg = format!("Failed to organize {:?}: {}", record.path, e);
                        eprintln!("{}", err_msg);
                        self.errors.push(err_msg);
                        self.stats.files_failed += 1;
                    }
                }
            }

            let done = i + 1;
            if done.is_multiple_of(progress_step) || done == to_organize {
                print_progress_bar("Organizing", done, to_organize, &organize_start);
            }
        }

        // Stage 6: Save index
        if self.context.dry_run {
            eprintln!("[DRY RUN] Index not saved");
        } else {
            eprintln!("Saving index...");
            let index_path = self.context.get_index_path();
            index.save_to_file(&index_path)?;
            eprintln!("Index saved to {:?}", index_path);
        }

        eprintln!("\nOrganization complete!");
        eprintln!("Files organized (copied): {}", self.stats.files_organized);
        eprintln!(
            "Skipped - unchanged since last run: {}",
            self.stats.files_skipped_unchanged
        );
        eprintln!(
            "Skipped - identical copy already at destination: {}",
            self.stats.files_skipped_duplicates
        );
        if self.context.pixel_only {
            eprintln!(
                "Skipped - not from Google Pixel: {}",
                self.stats.files_skipped_non_pixel
            );
        }
        eprintln!("Failed: {}", self.stats.files_failed);

        let retried = crate::network_io::retried_operations_count();
        if retried > 0 {
            eprintln!(
                "Network note: {} reads needed retries (normal on SMB/OneDrive on-demand files)",
                retried
            );
        }

        if !self.errors.is_empty() {
            eprintln!("\nErrors encountered:");
            for err in &self.errors {
                eprintln!("  - {}", err);
            }
        }

        Ok(self.stats.clone())
    }

    /// Loads the index from the destination directory.
    ///
    /// A corrupt or unreadable index is not fatal: the run proceeds with an
    /// empty index. Files are then re-analyzed, but the destination collision
    /// check still prevents duplicate copies.
    fn load_index(&self) -> io::Result<Index> {
        let index_path = self.context.get_index_path();
        if index_path.exists() {
            match Index::load_from_file(&index_path) {
                Ok(index) => Ok(index),
                Err(e) => {
                    eprintln!("Warning: index unreadable ({}), rebuilding from scratch", e);
                    Ok(Index::new())
                }
            }
        } else {
            Ok(Index::new())
        }
    }

    /// Recursively scans the source directory for photo files.
    ///
    /// Uses `walkdir` to traverse the full directory tree, which is the common
    /// layout on network shares (e.g. `\\nas\photos\2023\...`). Unreadable
    /// entries (permissions, transient network errors) are reported as warnings
    /// and skipped rather than aborting the whole scan.
    ///
    /// If the destination directory lives inside the source tree, it is
    /// excluded so already-organized photos are not rescanned.
    ///
    /// Supported photo file extensions.
    pub const PHOTO_EXTENSIONS: &'static [&'static str] = &["jpg", "jpeg", "png", "tiff", "raw", "heic"];
    /// Supported video file extensions.
    pub const VIDEO_EXTENSIONS: &'static [&'static str] = &["mp4", "mov", "m4v", "mkv", "avi", "webm"];

    /// Recursively scans the source directory for photo and video files.
    ///
    /// Uses `walkdir` to traverse the full directory tree, which is the common
    /// layout on network shares (e.g. `\\nas\photos\2023\...`). Unreadable
    /// entries (permissions, transient network errors) are reported as warnings
    /// and skipped rather than aborting the whole scan.
    ///
    /// If the destination directory lives inside the source tree, it is
    /// excluded so already-organized photos are not rescanned.
    ///
    /// # Symlink Behavior
    ///
    /// Symbolic links are not followed, which prevents infinite loops from
    /// circular symlink references on network shares.
    fn scan_source(&self) -> io::Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        let destination = self.context.destination.as_path();

        for entry in walkdir::WalkDir::new(&self.context.source) {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    eprintln!("Warning: skipping unreadable entry: {}", e);
                    continue;
                }
            };

            let path = entry.path();
            if path.starts_with(destination) {
                continue;
            }

            if entry.file_type().is_file()
                && let Some(ext) = path.extension() {
                    let ext_lower = ext.to_string_lossy().to_lowercase();
                    let ext_str = ext_lower.as_str();
                    if Self::PHOTO_EXTENSIONS.contains(&ext_str) || Self::VIDEO_EXTENSIONS.contains(&ext_str) {
                        files.push(path.to_path_buf());
                    }
                }
        }

        Ok(files)
    }

    /// Analyzes files: stat, stamp check, and quick EXIF extraction.
    ///
    /// This is the optimistic fast path: no file content is hashed here.
    /// Per file, the cost is one `stat` call, plus one EXIF header read for
    /// new or modified files. Files whose size and mtime match their index
    /// Analyzes files: stat, stamp check, pixel check, and quick EXIF extraction.
    ///
    /// This is the optimistic fast path: no file content is hashed here.
    /// Per file, the cost is one `stat` call, plus one EXIF header read for
    /// new or modified files. Files whose size and mtime match their index
    /// stamp are skipped without any read at all.
    ///
    /// # Returns
    ///
    /// A tuple of (records to organize, error messages, unchanged-skip count, non-pixel-skip count).
    fn analyze_files(&self, files: &[PathBuf], index: &Index) -> (Vec<FileRecord>, Vec<String>, usize, usize) {
        let total = files.len();
        let progress = AtomicUsize::new(0);
        // Print at most every `step` files so huge runs stay readable
        let step = (total / 50).clamp(1, 500);
        let start = Instant::now();

        let results: Vec<AnalyzeOutcome> = files
            .par_iter()
            .map(|path| {
                let outcome = self.analyze_one(path, index);

                let done = progress.fetch_add(1, Ordering::Relaxed) + 1;
                if done.is_multiple_of(step) || done == total {
                    print_progress_bar("Analyzing ", done, total, &start);
                }

                outcome
            })
            .collect();

        let mut records = Vec::new();
        let mut errors = Vec::new();
        let mut skipped_unchanged = 0;
        let mut skipped_non_pixel = 0;
        for outcome in results {
            match outcome {
                AnalyzeOutcome::Record(record) => records.push(record),
                AnalyzeOutcome::Unchanged => skipped_unchanged += 1,
                AnalyzeOutcome::SkippedNonPixel => skipped_non_pixel += 1,
                AnalyzeOutcome::Failed(e) => errors.push(e),
            }
        }
        (records, errors, skipped_unchanged, skipped_non_pixel)
    }

    /// Analyzes a single source file.
    fn analyze_one(&self, path: &PathBuf, index: &Index) -> AnalyzeOutcome {
        // One stat call, with retry for flaky network shares
        let file_meta = match network_io::retry_with_backoff(|| std::fs::metadata(path)) {
            Ok(meta) => meta,
            Err(e) => {
                let err_msg = format!("Failed to stat {:?}: {}", path, e);
                eprintln!("{}", err_msg);
                return AnalyzeOutcome::Failed(err_msg);
            }
        };

        let size = file_meta.len();
        let modified = file_meta.modified().ok();
        let mtime_secs = modified
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        // Stamp hit: same path, size and mtime as a previous run -> no read
        let path_key = path.to_string_lossy();
        if index.is_unchanged(&path_key, size, mtime_secs) {
            return AnalyzeOutcome::Unchanged;
        }

        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        let is_video = Self::VIDEO_EXTENSIONS.contains(&ext.as_str());

        // Fast-path: Check filename for date first (avoids remote file read entirely)
        let filename_dt = path.file_name()
            .and_then(|f| f.to_str())
            .and_then(metadata::extract_datetime_from_filename);
        let mtime_dt = || {
            modified.map(|t| chrono::DateTime::<chrono::Local>::from(t).naive_local())
        };

        // Pixel-only mode filter
        if self.context.pixel_only {
            let is_pixel_by_name = path.file_name()
                .and_then(|f| f.to_str())
                .map(metadata::is_pixel_filename)
                .unwrap_or(false);

            if !is_pixel_by_name {
                // If it's a video not named PXL_, skip it
                if is_video {
                    return AnalyzeOutcome::SkippedNonPixel;
                }
                // If it's a photo, verify EXIF Make/Model
                if !metadata::is_google_pixel(path) {
                    return AnalyzeOutcome::SkippedNonPixel;
                }
            }
        }

        let (datetime, location) = if !self.context.with_clustering && filename_dt.is_some() {
            // Fast path: date found from filename and clustering not requested
            (filename_dt, None)
        } else if is_video {
            // Video file: date from filename or mtime
            (filename_dt.or_else(mtime_dt), None)
        } else {
            // Photo requiring EXIF (for GPS clustering or date fallback)
            let quick = metadata::extract_exif_quick(path, self.context.with_clustering);
            (quick.datetime.or(filename_dt).or_else(mtime_dt), quick.gps)
        };

        AnalyzeOutcome::Record(FileRecord {
            path: path.clone(),
            datetime,
            location,
            size,
            mtime_secs,
        })
    }

    /// Assigns a cluster location name to each record when clustering is enabled.
    ///
    /// Runs DBSCAN over the records that have GPS coordinates, then reverse
    /// geocodes each cluster's centroid against the embedded GeoNames database.
    /// Records without GPS data or outside any cluster get `None` and fall back
    /// Assigns a cluster location name to each record when clustering is enabled.
    ///
    /// 1. Runs DBSCAN over records with GPS coordinates to find spatial clusters.
    /// 2. Reverse geocodes cluster centroids and isolated GPS points against the 34,000+ GeoNames database.
    /// 3. Videos and non-GPS photos taken on the same day inherit the dominant location of that day.
    fn assign_locations(&self, records: &[FileRecord]) -> Vec<Option<String>> {
        let mut locations = vec![None; records.len()];
        if !self.context.with_clustering {
            return locations;
        }

        // GeoPoint.id stores the index into `records`
        let points: Vec<GeoPoint> = records
            .iter()
            .enumerate()
            .filter_map(|(i, record)| {
                record.location.map(|(lat, lon)| GeoPoint {
                    id: i,
                    latitude: lat,
                    longitude: lon,
                })
            })
            .collect();

        if points.is_empty() {
            eprintln!("Clustering enabled but no photos have GPS coordinates");
            return locations;
        }

        eprintln!("Clustering {} photos with GPS coordinates...", points.len());
        let geonames_db = geonames::load_geonames();
        let clusters = clustering::dbscan(&points, CLUSTER_EPS_KM, CLUSTER_MIN_POINTS);

        let mut assigned_point_ids = std::collections::HashSet::new();

        for (cluster_id, member_indices) in clusters {
            // Reverse geocode the cluster centroid
            let (lat_sum, lon_sum) = member_indices.iter().fold((0.0, 0.0), |acc, &i| {
                (acc.0 + points[i].latitude, acc.1 + points[i].longitude)
            });
            let count = member_indices.len() as f64;
            let centroid = GeoPoint {
                id: 0,
                latitude: lat_sum / count,
                longitude: lon_sum / count,
            };

            if let Some(name) = clustering::find_closest_location(&centroid, &geonames_db) {
                eprintln!("Cluster {}: {} ({} photos)", cluster_id, name, member_indices.len());
                for &point_index in &member_indices {
                    let record_id = points[point_index].id;
                    locations[record_id] = Some(name.clone());
                    assigned_point_ids.insert(record_id);
                }
            }
        }

        // Isolated GPS points (outside multi-photo DBSCAN clusters): assign nearest city directly
        for pt in &points {
            if !assigned_point_ids.contains(&pt.id) {
                if let Some(name) = clustering::find_closest_location(pt, &geonames_db) {
                    locations[pt.id] = Some(name);
                }
            }
        }

        // Temporal inheritance for videos and non-GPS photos taken on the same vacation day
        let mut date_to_location_counts: std::collections::HashMap<NaiveDate, std::collections::HashMap<String, usize>> = std::collections::HashMap::new();
        for (i, record) in records.iter().enumerate() {
            if let (Some(date), Some(loc)) = (record.datetime.map(|dt| dt.date()), &locations[i]) {
                *date_to_location_counts.entry(date).or_default().entry(loc.clone()).or_insert(0) += 1;
            }
        }

        let date_to_dominant_location: std::collections::HashMap<NaiveDate, String> = date_to_location_counts
            .into_iter()
            .filter_map(|(date, counts)| {
                counts.into_iter().max_by_key(|(_, count)| *count).map(|(loc, _)| (date, loc))
            })
            .collect();

        let mut inherited_count = 0;
        for (i, record) in records.iter().enumerate() {
            if locations[i].is_none() {
                if let Some(date) = record.datetime.map(|dt| dt.date()) {
                    if let Some(loc) = date_to_dominant_location.get(&date) {
                        locations[i] = Some(loc.clone());
                        inherited_count += 1;
                    }
                }
            }
        }

        if inherited_count > 0 {
            eprintln!("Assigned location to {} videos/photos from daily cluster", inherited_count);
        }

        locations
    }

    /// Organizes a single file to its destination.
    ///
    /// Files with a cluster location go to `YYYY/MM/DD/<location>/`, the rest
    /// to `YYYY/MM/DD/`.
    fn organize_file(&self, record: &FileRecord, location: Option<&str>) -> io::Result<(PathBuf, bool)> {
        let date = record.datetime.map(|dt| dt.date()).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Cannot organize file without date",
            )
        })?;

        let mut custom_name_str = None;
        if self.context.prefix.is_some() || self.context.suffix.is_some() {
            let stem = record.path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let ext = record.path.extension().and_then(|e| e.to_str());

            let mut new_stem = stem.to_string();
            if let Some(ref p) = self.context.prefix {
                if !new_stem.starts_with(p) {
                    new_stem = format!("{}{}", p, new_stem);
                }
            }
            if let Some(ref s) = self.context.suffix {
                if !new_stem.ends_with(s) {
                    new_stem = format!("{}{}", new_stem, s);
                }
            }

            let final_name = match ext {
                Some(e) => format!("{}.{}", new_stem, e),
                None => new_stem,
            };
            custom_name_str = Some(final_name);
        }

        let custom_os_str = custom_name_str.as_ref().map(std::ffi::OsStr::new);

        match location {
            Some(location_name) => organization::organize_by_date_and_location_with_custom_name(
                record.path.as_path(),
                self.context.destination.as_path(),
                date,
                location_name,
                custom_os_str,
            ),
            None => organization::organize_by_date_with_custom_name(
                record.path.as_path(),
                self.context.destination.as_path(),
                date,
                custom_os_str,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;
    use chrono::Datelike;

    #[test]
    fn test_organize_context_creation() {
        let ctx = OrganizeContext::new(
            PathBuf::from("/source"),
            PathBuf::from("/dest"),
            false,
            Some(4),
            None,
            false,
            false,
            Some("G_".to_string()),
            Some("_tag".to_string()),
        );

        assert_eq!(ctx.source, PathBuf::from("/source"));
        assert_eq!(ctx.destination, PathBuf::from("/dest"));
        assert!(!ctx.with_clustering);
        assert_eq!(ctx.jobs, Some(4));
        assert!(!ctx.dry_run);
        assert!(!ctx.pixel_only);
        assert_eq!(ctx.prefix, Some("G_".to_string()));
        assert_eq!(ctx.suffix, Some("_tag".to_string()));
    }

    #[test]
    fn test_organize_context_default_index_path() {
        let ctx = OrganizeContext::new(
            PathBuf::from("/source"),
            PathBuf::from("/dest"),
            false,
            None,
            None,
            false,
            false,
            None,
            None,
        );

        let index_path = ctx.get_index_path();
        assert!(index_path.ends_with(".sift_index.bin"));
    }

    #[test]
    fn test_organize_context_custom_index_path() {
        let custom_path = PathBuf::from("/custom/index.bin");
        let ctx = OrganizeContext::new(
            PathBuf::from("/source"),
            PathBuf::from("/dest"),
            false,
            None,
            Some(custom_path.clone()),
            false,
            false,
            None,
            None,
        );

        let index_path = ctx.get_index_path();
        assert_eq!(index_path, custom_path);
    }

    fn analyze_single(name: &str) -> FileRecord {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(name);
        fs::write(&path, b"not a real image").unwrap();
        let ctx = OrganizeContext::new(
            dir.path().to_path_buf(),
            dir.path().join("dest"),
            false, None, None, true, false, None, None,
        );
        let orch = Orchestrator::new(ctx);
        match orch.analyze_one(&path, &Index::new()) {
            AnalyzeOutcome::Record(r) => r,
            _ => panic!("expected a record for {}", name),
        }
    }

    #[test]
    fn test_analyze_datetime_photo_video_and_no_time() {
        // Photo without EXIF: time comes from the camera filename
        let photo = analyze_single("PXL_20250103_144949967.jpg");
        assert_eq!(photo.datetime.unwrap().to_string(), "2025-01-03 14:49:49");
        // Video: dated from its filename, with time
        let video = analyze_single("PXL_20250726_230501000.mp4");
        assert_eq!(video.datetime.unwrap().to_string(), "2025-07-26 23:05:01");
        // Filename with a date but no time: midnight
        let no_time = analyze_single("photo_20240212.jpg");
        assert_eq!(no_time.datetime.unwrap().to_string(), "2024-02-12 00:00:00");
        // No date anywhere: falls back to mtime (today), never None
        assert!(analyze_single("DSC_0415.JPG").datetime.is_some());
    }

    #[test]
    fn test_stats_default() {
        let stats = OrganizeStats::default();
        assert_eq!(stats.files_scanned, 0);
        assert_eq!(stats.files_analyzed, 0);
        assert_eq!(stats.files_organized, 0);
    }

    #[test]
    fn test_file_record_creation() {
        let record = FileRecord {
            path: PathBuf::from("/source/photo.jpg"),
            datetime: None,
            location: None,
            size: 1024,
            mtime_secs: 1700000000,
        };

        assert_eq!(record.path, PathBuf::from("/source/photo.jpg"));
        assert_eq!(record.size, 1024);
        assert_eq!(record.mtime_secs, 1700000000);
        assert!(record.datetime.is_none());
        assert!(record.location.is_none());
    }

    #[test]
    fn test_file_record_with_date() {
        use chrono::NaiveDate;

        let datetime = NaiveDate::from_ymd_opt(2024, 2, 11).and_then(|d| d.and_hms_opt(10, 0, 0));
        let record = FileRecord {
            path: PathBuf::from("/source/photo.jpg"),
            datetime,
            location: None,
            size: 0,
            mtime_secs: 0,
        };

        assert!(record.datetime.is_some());
        assert_eq!(record.datetime.unwrap().year(), 2024);
    }

    #[test]
    fn test_file_record_with_location() {
        let record = FileRecord {
            path: PathBuf::from("/source/photo.jpg"),
            datetime: None,
            location: Some((37.7749, -122.4194)), // San Francisco
            size: 0,
            mtime_secs: 0,
        };

        assert!(record.location.is_some());
        let (lat, lon) = record.location.unwrap();
        assert_eq!(lat, 37.7749);
        assert_eq!(lon, -122.4194);
    }

    #[test]
    fn test_scan_source_empty_directory() -> io::Result<()> {
        let temp = TempDir::new()?;
        let dest = TempDir::new()?;

        let ctx = OrganizeContext::new(
            temp.path().to_path_buf(),
            dest.path().to_path_buf(),
            false,
            None,
            None,
            false,
            false,
            None,
            None,
        );

        let orchestrator = Orchestrator::new(ctx);
        let files = orchestrator.scan_source()?;

        assert_eq!(files.len(), 0);
        Ok(())
    }

    #[test]
    fn test_scan_source_with_photos() -> io::Result<()> {
        let temp = TempDir::new()?;
        let dest = TempDir::new()?;

        // Create test photo files
        fs::write(temp.path().join("photo1.jpg"), "test")?;
        fs::write(temp.path().join("photo2.jpeg"), "test")?;
        fs::write(temp.path().join("photo3.png"), "test")?;
        fs::write(temp.path().join("document.txt"), "test")?; // Should be ignored

        let ctx = OrganizeContext::new(
            temp.path().to_path_buf(),
            dest.path().to_path_buf(),
            false,
            None,
            None,
            false,
            false,
            None,
            None,
        );

        let orchestrator = Orchestrator::new(ctx);
        let files = orchestrator.scan_source()?;

        assert_eq!(files.len(), 3, "Should find 3 photo files (not txt)");
        Ok(())
    }

    #[test]
    fn test_orchestrator_new() {
        let ctx = OrganizeContext::new(
            PathBuf::from("/source"),
            PathBuf::from("/dest"),
            false,
            None,
            None,
            false,
            false,
            None,
            None,
        );

        let orchestrator = Orchestrator::new(ctx.clone());

        assert_eq!(orchestrator.stats.files_scanned, 0);
        assert_eq!(orchestrator.stats.files_analyzed, 0);
        assert_eq!(orchestrator.errors.len(), 0);
    }

    #[test]
    fn test_organize_context_clone() {
        let ctx = OrganizeContext::new(
            PathBuf::from("/source"),
            PathBuf::from("/dest"),
            true,
            Some(8),
            Some(PathBuf::from("/custom/index.bin")),
            true,
            false,
            Some("G_".to_string()),
            Some("_tag".to_string()),
        );

        let cloned = ctx.clone();

        assert_eq!(ctx.source, cloned.source);
        assert_eq!(ctx.destination, cloned.destination);
        assert_eq!(ctx.with_clustering, cloned.with_clustering);
        assert_eq!(ctx.jobs, cloned.jobs);
        assert_eq!(ctx.index_path, cloned.index_path);
        assert_eq!(ctx.dry_run, cloned.dry_run);
        assert_eq!(ctx.pixel_only, cloned.pixel_only);
        assert_eq!(ctx.prefix, cloned.prefix);
        assert_eq!(ctx.suffix, cloned.suffix);
    }

    #[test]
    fn test_stats_with_values() {
        let mut stats = OrganizeStats::default();
        stats.files_scanned = 100;
        stats.files_analyzed = 95;
        stats.files_skipped_duplicates = 5;
        stats.files_organized = 90;
        stats.files_failed = 0;

        assert_eq!(stats.files_scanned, 100);
        assert_eq!(stats.files_organized, 90);
        assert_eq!(stats.files_skipped_duplicates, 5);
    }

    #[test]
    fn test_stats_clone() {
        let stats = OrganizeStats {
            files_scanned: 50,
            files_analyzed: 48,
            files_skipped_unchanged: 0,
            files_skipped_duplicates: 2,
            files_skipped_non_pixel: 0,
            files_organized: 46,
            files_failed: 2,
        };

        let cloned = stats.clone();
        assert_eq!(stats.files_scanned, cloned.files_scanned);
        assert_eq!(stats.files_organized, cloned.files_organized);
    }

    fn make_ctx(source: &TempDir, dest: &TempDir, dry_run: bool) -> OrganizeContext {
        OrganizeContext::new(
            source.path().to_path_buf(),
            dest.path().to_path_buf(),
            false,
            None,
            None,
            dry_run,
            false,
            None,
            None,
        )
    }

    #[test]
    fn test_scan_source_recursive() -> io::Result<()> {
        let temp = TempDir::new()?;
        let dest = TempDir::new()?;

        // Nested layout, typical of a network share
        let nested = temp.path().join("2023").join("vacances");
        fs::create_dir_all(&nested)?;
        fs::write(temp.path().join("root.jpg"), "test")?;
        fs::write(temp.path().join("2023").join("mid.png"), "test")?;
        fs::write(nested.join("deep.jpeg"), "test")?;
        fs::write(nested.join("notes.txt"), "test")?; // Should be ignored

        let orchestrator = Orchestrator::new(make_ctx(&temp, &dest, false));
        let files = orchestrator.scan_source()?;

        assert_eq!(files.len(), 3, "Should find photos at every depth");
        Ok(())
    }

    #[test]
    fn test_scan_source_excludes_destination_inside_source() -> io::Result<()> {
        let temp = TempDir::new()?;

        // Destination nested inside source
        let dest_path = temp.path().join("organized");
        fs::create_dir_all(dest_path.join("2023").join("01").join("01"))?;
        fs::write(temp.path().join("new.jpg"), "fresh photo")?;
        fs::write(
            dest_path.join("2023").join("01").join("01").join("old.jpg"),
            "already organized",
        )?;

        let ctx = OrganizeContext::new(
            temp.path().to_path_buf(),
            dest_path,
            false,
            None,
            None,
            false,
            false,
            None,
            None,
        );
        let orchestrator = Orchestrator::new(ctx);
        let files = orchestrator.scan_source()?;

        assert_eq!(files.len(), 1, "Photos already in destination must be skipped");
        assert!(files[0].ends_with("new.jpg"));
        Ok(())
    }

    #[test]
    fn test_run_organizes_by_filename_date() -> io::Result<()> {
        let temp = TempDir::new()?;
        let dest = TempDir::new()?;

        fs::write(temp.path().join("IMG_20230615_001.jpg"), "photo A")?;
        fs::write(temp.path().join("IMG_20240102_002.jpg"), "photo B")?;

        let mut orchestrator = Orchestrator::new(make_ctx(&temp, &dest, false));
        let stats = orchestrator.run()?;

        assert_eq!(stats.files_scanned, 2);
        assert_eq!(stats.files_organized, 2);
        assert_eq!(stats.files_failed, 0);
        assert!(dest.path().join("2023/06/15/IMG_20230615_001.jpg").exists());
        assert!(dest.path().join("2024/01/02/IMG_20240102_002.jpg").exists());
        assert!(dest.path().join(".sift_index.bin").exists(), "Index must be saved");
        Ok(())
    }

    #[test]
    fn test_run_dry_run_copies_nothing() -> io::Result<()> {
        let temp = TempDir::new()?;
        let dest = TempDir::new()?;

        fs::write(temp.path().join("IMG_20230615_001.jpg"), "photo A")?;

        let mut orchestrator = Orchestrator::new(make_ctx(&temp, &dest, true));
        let stats = orchestrator.run()?;

        assert_eq!(stats.files_organized, 1, "Dry run still reports what it would do");
        let dest_entries = fs::read_dir(dest.path())?.count();
        assert_eq!(dest_entries, 0, "Dry run must not copy files nor save the index");
        Ok(())
    }

    #[test]
    fn test_run_skips_same_name_duplicates() -> io::Result<()> {
        let temp = TempDir::new()?;
        let dest = TempDir::new()?;

        // Same file name in two subdirectories, identical content:
        // both target the same destination slot, second is detected
        // as an identical copy (optimistic dedup on name collision)
        let sub_a = temp.path().join("a");
        let sub_b = temp.path().join("b");
        fs::create_dir_all(&sub_a)?;
        fs::create_dir_all(&sub_b)?;
        fs::write(sub_a.join("IMG_20230615_x.jpg"), "same bytes")?;
        fs::write(sub_b.join("IMG_20230615_x.jpg"), "same bytes")?;

        let mut orchestrator = Orchestrator::new(make_ctx(&temp, &dest, false));
        let stats = orchestrator.run()?;

        assert_eq!(stats.files_organized, 1, "Identical content must be copied once");
        assert_eq!(stats.files_skipped_duplicates, 1, "Second copy detected on name collision");
        let day_dir = dest.path().join("2023/06/15");
        assert_eq!(fs::read_dir(&day_dir)?.count(), 1);
        Ok(())
    }

    #[test]
    fn test_run_is_idempotent_across_runs() -> io::Result<()> {
        let temp = TempDir::new()?;
        let dest = TempDir::new()?;

        fs::write(temp.path().join("IMG_20230615_001.jpg"), "photo A")?;

        let mut first = Orchestrator::new(make_ctx(&temp, &dest, false));
        let stats_1 = first.run()?;
        assert_eq!(stats_1.files_organized, 1);

        let mut second = Orchestrator::new(make_ctx(&temp, &dest, false));
        let stats_2 = second.run()?;
        assert_eq!(stats_2.files_organized, 0, "Second run must skip via index stamps");
        assert_eq!(
            stats_2.files_skipped_unchanged, 1,
            "Unchanged file must be skipped without reading"
        );
        assert_eq!(stats_2.files_analyzed, 0, "Nothing new to analyze");
        Ok(())
    }

    #[test]
    fn test_run_reprocesses_modified_file() -> io::Result<()> {
        let temp = TempDir::new()?;
        let dest = TempDir::new()?;

        let source_file = temp.path().join("IMG_20230615_001.jpg");
        fs::write(&source_file, "photo A")?;

        let mut first = Orchestrator::new(make_ctx(&temp, &dest, false));
        first.run()?;

        // Modify the source file (different size -> stamp mismatch)
        fs::write(&source_file, "photo A but modified with more bytes")?;

        let mut second = Orchestrator::new(make_ctx(&temp, &dest, false));
        let stats_2 = second.run()?;

        assert_eq!(stats_2.files_skipped_unchanged, 0, "Modified file must not be skipped");
        assert_eq!(stats_2.files_analyzed, 1, "Modified file must be re-analyzed");
        // New content, same name -> collision resolved with a numbered suffix
        assert_eq!(stats_2.files_organized, 1);
        assert!(dest.path().join("2023/06/15/IMG_20230615_001_1.jpg").exists());
        Ok(())
    }

    #[test]
    fn test_run_rebuilds_after_index_loss() -> io::Result<()> {
        let temp = TempDir::new()?;
        let dest = TempDir::new()?;

        fs::write(temp.path().join("IMG_20230615_001.jpg"), "photo A")?;

        let mut first = Orchestrator::new(make_ctx(&temp, &dest, false));
        first.run()?;

        // Simulate index loss (deleted or corrupted on the share)
        fs::remove_file(dest.path().join(".sift_index.bin"))?;

        let mut second = Orchestrator::new(make_ctx(&temp, &dest, false));
        let stats_2 = second.run()?;

        // Without stamps, the file is re-analyzed, but the destination
        // collision check detects the identical copy: no duplicate created
        assert_eq!(stats_2.files_organized, 0);
        assert_eq!(stats_2.files_skipped_duplicates, 1, "Identical copy detected at destination");
        let day_dir = dest.path().join("2023/06/15");
        assert_eq!(fs::read_dir(&day_dir)?.count(), 1, "No duplicate copy created");
        Ok(())
    }

    #[test]
    fn test_run_with_jobs_limit() -> io::Result<()> {
        let temp = TempDir::new()?;
        let dest = TempDir::new()?;

        fs::write(temp.path().join("IMG_20230615_001.jpg"), "photo A")?;
        fs::write(temp.path().join("IMG_20230616_002.jpg"), "photo B")?;

        let ctx = OrganizeContext::new(
            temp.path().to_path_buf(),
            dest.path().to_path_buf(),
            false,
            Some(1),
            None,
            false,
            false,
            None,
            None,
        );
        let mut orchestrator = Orchestrator::new(ctx);
        let stats = orchestrator.run()?;

        assert_eq!(stats.files_organized, 2, "Pipeline must work with a 1-thread pool");
        Ok(())
    }

    #[test]
    fn test_assign_locations_disabled() {
        let temp = TempDir::new().unwrap();
        let dest = TempDir::new().unwrap();
        let orchestrator = Orchestrator::new(make_ctx(&temp, &dest, false));

        let records = vec![FileRecord {
            path: PathBuf::from("/photo.jpg"),
            datetime: None,
            location: Some((48.85, 2.35)),
            size: 0,
            mtime_secs: 0,
        }];

        let locations = orchestrator.assign_locations(&records);
        assert_eq!(locations, vec![None], "Clustering disabled: no locations assigned");
    }

    #[test]
    fn test_assign_locations_no_gps() {
        let temp = TempDir::new().unwrap();
        let dest = TempDir::new().unwrap();
        let ctx = OrganizeContext::new(
            temp.path().to_path_buf(),
            dest.path().to_path_buf(),
            true, // clustering enabled
            None,
            None,
            false,
            false,
            None,
            None,
        );
        let orchestrator = Orchestrator::new(ctx);

        let records = vec![FileRecord {
            path: PathBuf::from("/photo.jpg"),
            datetime: None,
            location: None,
            size: 0,
            mtime_secs: 0,
        }];

        let locations = orchestrator.assign_locations(&records);
        assert_eq!(locations, vec![None], "No GPS data: no locations assigned");
    }

    #[test]
    fn test_run_pixel_only_filters_non_pixel() -> io::Result<()> {
        let temp = TempDir::new()?;
        let dest = TempDir::new()?;

        // Pixel photo and video (PXL_ prefix)
        fs::write(temp.path().join("PXL_20230615_120000.jpg"), "pixel photo")?;
        fs::write(temp.path().join("PXL_20230615_130000.TS.mp4"), "pixel video")?;

        // Non-Pixel files (screenshot, third party)
        fs::write(temp.path().join("Screenshot_20230615-100000.png"), "screenshot")?;
        fs::write(temp.path().join("video_other_20230615.mp4"), "other video")?;

        let ctx = OrganizeContext::new(
            temp.path().to_path_buf(),
            dest.path().to_path_buf(),
            false,
            None,
            None,
            false,
            true, // pixel_only active!
            None,
            None,
        );

        let mut orchestrator = Orchestrator::new(ctx);
        let stats = orchestrator.run()?;

        assert_eq!(stats.files_scanned, 4);
        assert_eq!(stats.files_organized, 2, "Only 2 Google Pixel files should be organized");
        assert_eq!(stats.files_skipped_non_pixel, 2, "2 non-Pixel files should be skipped");
        Ok(())
    }

    #[test]
    fn test_run_with_prefix_and_suffix() -> io::Result<()> {
        let temp = TempDir::new()?;
        let dest = TempDir::new()?;

        fs::write(temp.path().join("PXL_20230615_120000.jpg"), "photo A")?;

        let ctx = OrganizeContext::new(
            temp.path().to_path_buf(),
            dest.path().to_path_buf(),
            false,
            None,
            None,
            false,
            false,
            Some("G_".to_string()),
            Some("_tagged".to_string()),
        );

        let mut orchestrator = Orchestrator::new(ctx);
        let stats = orchestrator.run()?;

        assert_eq!(stats.files_organized, 1);
        let expected = dest.path().join("2023/06/15/G_PXL_20230615_120000_tagged.jpg");
        assert!(expected.exists(), "File should have G_ prefix and _tagged suffix");
        Ok(())
    }

    #[test]
    fn test_analyze_files_reports_failures() {
        let temp = TempDir::new().unwrap();
        let dest = TempDir::new().unwrap();
        let orchestrator = Orchestrator::new(make_ctx(&temp, &dest, false));

        let existing = temp.path().join("ok.jpg");
        fs::write(&existing, "content").unwrap();
        let missing = temp.path().join("missing.jpg");

        let index = Index::new();
        let (records, errors, skipped, skipped_pixel) = orchestrator.analyze_files(&[existing, missing], &index);
        assert_eq!(records.len(), 1, "Readable file must be analyzed");
        assert_eq!(errors.len(), 1, "Missing file must be counted as a failure");
        assert_eq!(skipped, 0);
        assert_eq!(skipped_pixel, 0);
    }

    #[test]
    fn test_analyze_files_skips_stamped_unchanged() -> io::Result<()> {
        let temp = TempDir::new()?;
        let dest = TempDir::new()?;
        let orchestrator = Orchestrator::new(make_ctx(&temp, &dest, false));

        let file = temp.path().join("photo.jpg");
        fs::write(&file, "content")?;

        let meta = fs::metadata(&file)?;
        let mtime_secs = meta
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        let mut index = Index::new();
        index.add_stamp(file.to_string_lossy().to_string(), meta.len(), mtime_secs);

        let (records, errors, skipped, skipped_pixel) = orchestrator.analyze_files(&[file], &index);
        assert_eq!(records.len(), 0, "Stamped unchanged file must not be analyzed");
        assert_eq!(errors.len(), 0);
        assert_eq!(skipped, 1);
        assert_eq!(skipped_pixel, 0);
        Ok(())
    }
}
