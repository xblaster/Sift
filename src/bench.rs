//! Preflight bench (`sift bench`) and the guard of large real runs.
//!
//! Library and sources are reached over the network, and a full import runs
//! for hours and is mirrored to cloud storage. Before a large run, `sift
//! bench` measures a sample, estimates the run, checks blocking conditions
//! and writes a report in `.sift/`. Real `import` / `index-existing` runs of
//! more than [`GUARD_THRESHOLD`] files require a recent, non-blocking report
//! made with the same profile.

use std::error::Error;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::library::SIFT_DIR;
use crate::profile::Profile;

/// Real runs above this many files need a recent bench.
pub const GUARD_THRESHOLD: usize = 1000;
/// Maximum age of the bench report accepted by the guard.
pub const GUARD_MAX_AGE_SECS: u64 = 7 * 24 * 3600;

/// Verdict of one check or of the whole bench.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    Ok,
    Attention,
    Bloquant,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Ok => "OK",
            Verdict::Attention => "ATTENTION",
            Verdict::Bloquant => "BLOQUANT",
        }
    }

    pub fn parse(s: &str) -> Option<Verdict> {
        match s.trim() {
            "OK" => Some(Verdict::Ok),
            "ATTENTION" => Some(Verdict::Attention),
            "BLOQUANT" => Some(Verdict::Bloquant),
            _ => None,
        }
    }
}

/// Header of a saved bench report, as read back by the guard.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportHeader {
    pub path: PathBuf,
    pub date_unix: u64,
    pub profile: String,
    pub verdict: Verdict,
    /// Checks that were BLOQUANT, for the refusal message
    pub blocking: Vec<String>,
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Report header lines, shared by the writer and the reader.
pub fn header_lines(date_unix: u64, profile: &str, verdict: Verdict, blocking: &[String]) -> String {
    let mut s = format!(
        "# sift bench report\ndate_unix={}\nprofil={}\nverdict={}\n",
        date_unix,
        profile,
        verdict.as_str()
    );
    for b in blocking {
        s.push_str(&format!("bloquant={}\n", b));
    }
    s
}

/// Reads the header of a report.
pub fn read_header(path: &Path) -> io::Result<ReportHeader> {
    let text = fs::read_to_string(path)?;
    let mut date_unix = None;
    let mut profile = None;
    let mut verdict = None;
    let mut blocking = Vec::new();
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("date_unix=") {
            date_unix = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("profil=") {
            profile = Some(v.trim().to_string());
        } else if let Some(v) = line.strip_prefix("verdict=") {
            verdict = Verdict::parse(v);
        } else if let Some(v) = line.strip_prefix("bloquant=") {
            blocking.push(v.trim().to_string());
        }
    }
    match (date_unix, profile, verdict) {
        (Some(date_unix), Some(profile), Some(verdict)) => Ok(ReportHeader {
            path: path.to_path_buf(),
            date_unix,
            profile,
            verdict,
            blocking,
        }),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, format!("{:?} is not a bench report", path))),
    }
}

/// Most recent bench report of a library, if any.
pub fn latest_report(root: &Path) -> Option<ReportHeader> {
    let dir = root.join(SIFT_DIR);
    let mut names: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| {
                    let n = n.to_string_lossy();
                    n.starts_with("bench-") && n.ends_with(".txt")
                })
                .unwrap_or(false)
        })
        .collect();
    names.sort();
    names.iter().rev().find_map(|p| read_header(p).ok())
}

/// Guard of large real runs: refuses `files` > [`GUARD_THRESHOLD`] without a
/// recent, non-blocking bench made with the current profile.
pub fn require_recent_bench(root: &Path, files: usize) -> Result<(), Box<dyn Error>> {
    if files <= GUARD_THRESHOLD {
        return Ok(());
    }
    let refuse = |why: String| -> Result<(), Box<dyn Error>> {
        Err(Box::new(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} files to process: a preflight bench is required ({}). Run `sift bench {}` first, \
                 or pass --sans-bench.",
                files,
                why,
                root.display()
            ),
        )))
    };
    let Some(report) = latest_report(root) else {
        return refuse("no bench report found".into());
    };
    if now_unix().saturating_sub(report.date_unix) > GUARD_MAX_AGE_SECS {
        return refuse(format!("last bench {:?} is older than 7 days", report.path));
    }
    if report.profile != Profile::fingerprint(root) {
        return refuse("the profile changed since the last bench".into());
    }
    if report.verdict == Verdict::Bloquant {
        return refuse(format!("last bench is BLOQUANT: {}", report.blocking.join("; ")));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Measures
// ---------------------------------------------------------------------------

use rayon::prelude::*;
use std::time::Instant;

use crate::events::Events;
use crate::hash;
use crate::import::load_index;
use crate::index::Index;
use crate::library;
use crate::metadata;
use crate::placement;
use crate::profile::{ProfileError, Source, SourceFilter};

/// Fixed seed: the same library always yields the same sample.
const SAMPLE_SEED: usize = 42;
/// Size of the write test.
const WRITE_TEST_MB: usize = 50;
/// Cap of bytes hashed per sampled tree (keeps the bench short with videos).
const HASH_CAP_BYTES: u64 = 400 * 1024 * 1024;
/// Share of undated files above which a source gets ATTENTION.
const NO_DATE_LIMIT: f64 = 0.05;
/// Free space margin over the volume to copy.
const SPACE_MARGIN: f64 = 1.10;

/// Picks up to `n` items spread over the whole (sorted) list.
pub fn sample_evenly<T: Clone>(items: &[T], n: usize) -> Vec<T> {
    if n == 0 || items.is_empty() {
        return Vec::new();
    }
    if items.len() <= n {
        return items.to_vec();
    }
    let stride = items.len() as f64 / n as f64;
    let offset = (SAMPLE_SEED as f64 % stride.max(1.0)).floor();
    (0..n)
        .map(|i| items[((offset + i as f64 * stride) as usize).min(items.len() - 1)].clone())
        .collect()
}

/// Measures taken on one tree (a source or the library).
#[derive(Debug, Default, Clone)]
pub struct Measures {
    pub label: String,
    pub readable: bool,
    pub files: usize,
    pub bytes: u64,
    pub list_secs: f64,
    pub sampled: usize,
    pub exif_ms: f64,
    pub hashed_bytes: u64,
    pub hash_secs: f64,
    pub unchanged: usize,
    pub filtered: usize,
    pub no_date: usize,
    pub no_date_examples: Vec<String>,
    pub dup_checked: usize,
    pub duplicates: usize,
    /// (source file, planned library folder) for sampled files to copy
    pub preview: Vec<(String, Preview)>,
}

/// Where a sampled source file would go.
#[derive(Debug, Clone, PartialEq)]
pub enum Preview {
    Person(String),
    Event(String),
    AlreadyInLibrary,
    Undated,
}

impl Measures {
    pub fn hash_mb_s(&self) -> Option<f64> {
        (self.hashed_bytes > 0 && self.hash_secs > 0.0)
            .then(|| self.hashed_bytes as f64 / 1_048_576.0 / self.hash_secs)
    }

    fn ratio(&self, n: usize) -> f64 {
        if self.sampled == 0 { 0.0 } else { n as f64 / self.sampled as f64 }
    }

    /// Share of files that would actually be copied.
    pub fn copy_fraction(&self) -> f64 {
        let kept = 1.0 - self.ratio(self.unchanged) - self.ratio(self.filtered);
        let dup = if self.dup_checked == 0 { 0.0 } else { self.duplicates as f64 / self.dup_checked as f64 };
        (kept * (1.0 - dup)).max(0.0)
    }

    /// Share of files not yet stamped in the index.
    pub fn new_fraction(&self) -> f64 {
        1.0 - self.ratio(self.unchanged)
    }

    pub fn no_date_share(&self) -> f64 {
        let pool = self.sampled.saturating_sub(self.filtered);
        if pool == 0 { 0.0 } else { self.no_date as f64 / pool as f64 }
    }
}

fn list_media(dir: &Path) -> (Vec<(PathBuf, u64, i64)>, f64) {
    let start = Instant::now();
    let mut files: Vec<(PathBuf, u64, i64)> = library::walk_media(dir)
        .filter_map(|p| {
            let m = fs::metadata(&p).ok()?;
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            Some((p, m.len(), mtime))
        })
        .collect();
    files.sort();
    (files, start.elapsed().as_secs_f64())
}

fn folder_key(rel: PathBuf) -> String {
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join("/")
}

/// Chooses which sampled files are hashed within `cap` bytes, spread over
/// the whole sample (bit-reversed order) rather than first come first served:
/// a sorted list puts one period first, which would bias the duplicate rate.
pub fn spread_within_cap(sizes: &[u64], cap: u64) -> Vec<bool> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|&i| (i as u32).reverse_bits());
    let mut chosen = vec![false; sizes.len()];
    let mut budget = cap;
    for i in order {
        if sizes[i] <= budget {
            budget -= sizes[i];
            chosen[i] = true;
        }
    }
    chosen
}

/// Measures one tree. `source` is `None` for the library itself.
fn measure(label: &str, dir: &Path, source: Option<&Source>, index: &Index, events: &Events, sample_n: usize) -> Measures {
    measure_with_cap(label, dir, source, index, events, sample_n, HASH_CAP_BYTES)
}

fn measure_with_cap(
    label: &str,
    dir: &Path,
    source: Option<&Source>,
    index: &Index,
    events: &Events,
    sample_n: usize,
    hash_cap: u64,
) -> Measures {
    let mut m = Measures { label: label.to_string(), ..Default::default() };
    if !dir.is_dir() || fs::read_dir(dir).is_err() {
        return m;
    }
    m.readable = true;
    let (files, list_secs) = list_media(dir);
    m.files = files.len();
    m.bytes = files.iter().map(|f| f.1).sum();
    m.list_secs = list_secs;
    let sample = sample_evenly(&files, sample_n);
    m.sampled = sample.len();

    let pixel_only = source.map(|s| s.filter == Some(SourceFilter::Pixel)).unwrap_or(false);
    let hashed = spread_within_cap(&sample.iter().map(|s| s.1).collect::<Vec<_>>(), hash_cap);
    let mut exif_total = 0.0;
    for (k, (path, size, mtime)) in sample.iter().enumerate() {
        let unchanged = index.is_unchanged(&path.to_string_lossy(), *size, *mtime);
        if unchanged {
            m.unchanged += 1;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let t = Instant::now();
        let quick = metadata::extract_exif_quick(path, false);
        exif_total += t.elapsed().as_secs_f64();
        if pixel_only && !metadata::is_pixel_filename(name) && !quick.is_pixel {
            m.filtered += 1;
            continue;
        }
        let datetime = quick.datetime.or_else(|| metadata::extract_datetime_from_filename(name));
        if datetime.is_none() {
            m.no_date += 1;
            if m.no_date_examples.len() < 5 {
                m.no_date_examples.push(path.display().to_string());
            }
        }
        let mut duplicate = false;
        if hashed[k] {
            let t = Instant::now();
            if let Ok(h) = hash::hash_file(path) {
                m.hash_secs += t.elapsed().as_secs_f64();
                m.hashed_bytes += size;
                m.dup_checked += 1;
                duplicate = index.contains_hash(&h.to_hex().to_string());
                if duplicate {
                    m.duplicates += 1;
                }
            }
        }
        if let Some(src) = source
            && !unchanged {
                let preview = if duplicate {
                    Preview::AlreadyInLibrary
                } else {
                    match datetime {
                        None => Preview::Undated,
                        Some(dt) => match events.find(dt) {
                            Some(ev) => Preview::Event(folder_key(placement::place(dt, Some(&src.person), Some(ev), None))),
                            None => Preview::Person(folder_key(placement::place(dt, Some(&src.person), None, None))),
                        },
                    }
                };
                m.preview.push((path.display().to_string(), preview));
            }
    }
    m.exif_ms = if m.sampled == 0 { 0.0 } else { exif_total * 1000.0 / m.sampled as f64 };
    m
}

/// Writes then deletes `WRITE_TEST_MB` in `.sift/bench-tmp/`; returns MB/s.
fn write_test(root: &Path) -> io::Result<f64> {
    use std::io::Write;
    let dir = root.join(SIFT_DIR).join("bench-tmp");
    fs::create_dir_all(&dir)?;
    let result = (|| -> io::Result<f64> {
        let chunk: Vec<u8> = (0..1_048_576).map(|i| (i % 251) as u8).collect();
        let start = Instant::now();
        let mut f = fs::File::create(dir.join("write-test.bin"))?;
        for _ in 0..WRITE_TEST_MB {
            f.write_all(&chunk)?;
        }
        f.sync_all()?;
        Ok(WRITE_TEST_MB as f64 / start.elapsed().as_secs_f64().max(0.001))
    })();
    let _ = fs::remove_dir_all(&dir);
    result
}

// ---------------------------------------------------------------------------
// Checks and report
// ---------------------------------------------------------------------------

/// One control of the preflight bench.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub name: String,
    pub verdict: Verdict,
    pub detail: String,
}

fn check(name: &str, verdict: Verdict, detail: String) -> Check {
    Check { name: name.to_string(), verdict, detail }
}

/// Free space control: available must exceed the volume to copy + 10 %.
pub fn space_check(available: u64, to_copy: u64) -> Check {
    let needed = (to_copy as f64 * SPACE_MARGIN) as u64;
    let detail = format!("{} free, {} needed (volume to copy + 10 %)", human(available), human(needed));
    let verdict = if available < needed { Verdict::Bloquant } else { Verdict::Ok };
    check("place libre", verdict, detail)
}

/// Undated share control for one source.
pub fn dates_check(m: &Measures) -> Check {
    let share = m.no_date_share();
    let name = format!("dates {}", m.label);
    if share > NO_DATE_LIMIT {
        check(
            &name,
            Verdict::Attention,
            format!(
                "{:.0} % of sampled files have neither EXIF nor a date in their name, e.g. {}",
                share * 100.0,
                m.no_date_examples.join(", ")
            ),
        )
    } else {
        check(&name, Verdict::Ok, format!("{:.1} % undated", share * 100.0))
    }
}

pub fn human(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e12 {
        format!("{:.2} TB", b / 1e12)
    } else if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else {
        format!("{} B", bytes)
    }
}

fn duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}h{:02}", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{} min", s / 60)
    } else {
        format!("{} s", s)
    }
}

/// Result of a bench run.
#[derive(Debug)]
pub struct BenchReport {
    pub checks: Vec<Check>,
    pub verdict: Verdict,
    pub path: PathBuf,
    pub sources: Vec<Measures>,
    pub library: Measures,
    pub person_dirs: usize,
    pub event_dirs: usize,
    pub already_in_library: usize,
}

/// Runs `sift bench`: measures, estimates, checks, writes the report.
/// Never modifies photos, sources or the index.
pub fn run(root: &Path, sample_n: usize, write: bool) -> Result<BenchReport, Box<dyn Error>> {
    if !root.is_dir() {
        return Err(format!("library {:?} not found", root).into());
    }
    let mut checks = Vec::new();

    let profile = match Profile::load(root) {
        Ok(p) => {
            checks.push(check("profil", Verdict::Ok, format!("{} source(s)", p.sources.len())));
            Some(p)
        }
        Err(e) => {
            let detail = match &e {
                ProfileError::Io(io) if io.kind() == io::ErrorKind::NotFound => "sift.toml missing".to_string(),
                other => other.to_string(),
            };
            checks.push(check("profil", Verdict::Bloquant, detail));
            None
        }
    };
    let events = match Events::load(root) {
        Ok(ev) => {
            checks.push(check("evenements", Verdict::Ok, format!("{} declared", ev.list.len())));
            ev
        }
        Err(e) => {
            checks.push(check("evenements", Verdict::Bloquant, e.to_string()));
            Events::default()
        }
    };
    let index_exists = root.join(library::INDEX_FILE).exists();
    let index = load_index(root).unwrap_or_default();

    eprintln!("Measuring the library {}...", root.display());
    let lib = measure("library", root, None, &index, &events, sample_n);
    if !index_exists && lib.files > 0 {
        checks.push(check(
            "index",
            Verdict::Attention,
            "library not indexed: run `sift index-existing` before importing".into(),
        ));
    } else {
        checks.push(check("index", Verdict::Ok, format!("{} known contents", index.len())));
    }

    let mut sources = Vec::new();
    if let Some(p) = &profile {
        let measured: Vec<Measures> = p
            .sources
            .par_iter()
            .map(|s| {
                let label = format!("{} ({})", s.person, s.path.display());
                eprintln!("Measuring source {}...", label);
                measure(&label, &s.path, Some(s), &index, &events, sample_n)
            })
            .collect();
        for m in measured {
            if m.readable {
                checks.push(check(&format!("lecture {}", m.label), Verdict::Ok, format!("{} files, {}", m.files, human(m.bytes))));
                checks.push(dates_check(&m));
            } else {
                checks.push(check(&format!("lecture {}", m.label), Verdict::Bloquant, "source missing or unreadable".into()));
            }
            sources.push(m);
        }
    }

    let write_rate = if write {
        match write_test(root) {
            Ok(rate) => {
                checks.push(check("ecriture", Verdict::Ok, format!("{:.1} MB/s", rate)));
                Some(rate)
            }
            Err(e) => {
                checks.push(check("ecriture", Verdict::Bloquant, format!("cannot write in the library: {}", e)));
                None
            }
        }
    } else {
        checks.push(check("ecriture", Verdict::Attention, "not tested (--sans-ecriture)".into()));
        None
    };

    // Estimates
    let to_copy_bytes: u64 = sources.iter().map(|m| (m.bytes as f64 * m.copy_fraction()) as u64).sum();
    let to_copy_files: usize = sources.iter().map(|m| (m.files as f64 * m.copy_fraction()).round() as usize).sum();
    let mut import_secs = 0.0;
    let mut incomplete = false;
    for m in sources.iter().filter(|m| m.readable) {
        let new_files = m.files as f64 * m.new_fraction();
        let new_bytes = m.bytes as f64 * m.new_fraction();
        let copy_bytes = m.bytes as f64 * m.copy_fraction();
        import_secs += m.list_secs + new_files * m.exif_ms / 1000.0;
        match m.hash_mb_s() {
            Some(rate) => {
                import_secs += new_bytes / 1_048_576.0 / rate;
                let copy_rate = write_rate.map(|w| w.min(rate)).unwrap_or(rate);
                import_secs += copy_bytes / 1_048_576.0 / copy_rate;
            }
            None if new_bytes > 0.0 => incomplete = true,
            None => {}
        }
    }
    let index_secs = lib.list_secs
        + lib.hash_mb_s().map(|r| lib.bytes as f64 * lib.new_fraction() / 1_048_576.0 / r).unwrap_or(0.0);

    match fs2::available_space(root) {
        Ok(avail) => checks.push(space_check(avail, to_copy_bytes)),
        Err(e) => checks.push(check("place libre", Verdict::Attention, format!("unknown: {}", e))),
    }

    let verdict = checks.iter().map(|c| c.verdict).max().unwrap_or(Verdict::Ok);
    let blocking: Vec<String> = checks
        .iter()
        .filter(|c| c.verdict == Verdict::Bloquant)
        .map(|c| format!("{}: {}", c.name, c.detail))
        .collect();

    // Report body
    let mut body = format!("\nLibrary: {}\n\nMeasures\n", root.display());
    let line = |m: &Measures| {
        format!(
            "  {:<40} {:>7} files {:>10}  list {:>6.1}s  EXIF {:>6.1} ms/file  hash {}  sample {} (unchanged {}, filtered {}, in library {}/{})\n",
            m.label,
            m.files,
            human(m.bytes),
            m.list_secs,
            m.exif_ms,
            m.hash_mb_s().map(|r| format!("{:.1} MB/s", r)).unwrap_or_else(|| "n/a".into()),
            m.sampled,
            m.unchanged,
            m.filtered,
            m.duplicates,
            m.dup_checked
        )
    };
    body.push_str(&line(&lib));
    for m in &sources {
        body.push_str(&line(m));
    }
    if let Some(w) = write_rate {
        body.push_str(&format!("  write test: {:.1} MB/s\n", w));
    }
    body.push_str("\nEstimates\n");
    body.push_str(&format!(
        "  index-existing: ~{} ({} files, {} not yet indexed)\n",
        duration(index_secs),
        lib.files,
        human((lib.bytes as f64 * lib.new_fraction()) as u64)
    ));
    body.push_str(&format!(
        "  import: ~{}{} ; ~{} files / {} to copy\n",
        duration(import_secs),
        if incomplete { " (incomplete: some rates unknown)" } else { "" },
        to_copy_files,
        human(to_copy_bytes)
    ));
    body.push_str("\nChecks\n");
    for c in &checks {
        body.push_str(&format!("  [{}] {}: {}\n", c.verdict.as_str(), c.name, c.detail));
    }
    body.push_str(&format!("\nVERDICT: {}\n", verdict.as_str()));

    let (mut person_dirs, mut event_dirs, mut already) = (0, 0, 0);
    let mut preview_lines = Vec::new();
    for m in &sources {
        for (src, p) in &m.preview {
            let target = match p {
                Preview::Person(f) => {
                    person_dirs += 1;
                    f.clone()
                }
                Preview::Event(f) => {
                    event_dirs += 1;
                    f.clone()
                }
                Preview::AlreadyInLibrary => {
                    already += 1;
                    "(already in library)".to_string()
                }
                Preview::Undated => "(no date: file time used)".to_string(),
            };
            preview_lines.push(format!("  {} -> {}", src, target));
        }
    }
    body.push_str(&format!(
        "\nPlacement preview (sample): {} to person folders, {} to event folders, {} already in library\n",
        person_dirs, event_dirs, already
    ));

    let header = header_lines(now_unix(), &Profile::fingerprint(root), verdict, &blocking);
    let dir = root.join(SIFT_DIR);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("bench-{}.txt", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    fs::write(&path, format!("{}{}{}\n", header, body, preview_lines.join("\n")))?;

    print!("{}", body);
    for l in preview_lines.iter().take(10) {
        println!("{}", l);
    }
    println!("\nFull report: {}", path.display());

    Ok(BenchReport {
        checks,
        verdict,
        path,
        sources,
        library: lib,
        person_dirs,
        event_dirs,
        already_in_library: already,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::snapshot;
    use tempfile::TempDir;

    struct Setup {
        _tmp: TempDir,
        lib: PathBuf,
        alice: PathBuf,
    }

    fn setup(names: &[&str]) -> Setup {
        let tmp = TempDir::new().unwrap();
        let lib = tmp.path().join("library");
        let alice = tmp.path().join("alice");
        fs::create_dir_all(lib.join("2024/01/Alice")).unwrap();
        fs::create_dir_all(&alice).unwrap();
        fs::write(lib.join("2024/01/Alice/A_old.jpg"), b"old photo").unwrap();
        for (i, n) in names.iter().enumerate() {
            fs::write(alice.join(n), format!("photo {}", i)).unwrap();
        }
        fs::write(
            lib.join("sift.toml"),
            format!("[[source]]\nchemin = {:?}\npersonne = \"Alice\"\nprefixe = \"A_\"\n", alice.to_string_lossy()),
        )
        .unwrap();
        Setup { _tmp: tmp, lib, alice }
    }

    fn sift_dir_files(lib: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(lib.join(SIFT_DIR))
            .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect())
            .unwrap_or_default();
        v.sort();
        v
    }

    #[test]
    fn bench_leaves_library_sources_and_index_intact() {
        let s = setup(&["PXL_20250103_101010000.jpg", "PXL_20250104_101010000.jpg"]);
        crate::bootstrap::run(&s.lib, None, true).unwrap();
        let (lib, src) = (snapshot(&s.lib), snapshot(&s.alice));
        let report = run(&s.lib, 50, true).unwrap();
        assert_eq!(snapshot(&s.lib), lib, "photos and index unchanged");
        assert_eq!(snapshot(&s.alice), src, "source unchanged");
        let files = sift_dir_files(&s.lib);
        assert_eq!(files.len(), 1, "only the report remains: {:?}", files);
        assert!(files[0].starts_with("bench-"));
        assert!(report.checks.iter().any(|c| c.name == "ecriture" && c.verdict == Verdict::Ok));
    }

    #[test]
    fn bench_without_write_test_writes_only_the_report() {
        let s = setup(&["PXL_20250103_101010000.jpg"]);
        let before = snapshot(&s.lib);
        let report = run(&s.lib, 50, false).unwrap();
        assert_eq!(snapshot(&s.lib), before);
        assert_eq!(sift_dir_files(&s.lib).len(), 1);
        assert!(report.checks.iter().any(|c| c.name == "ecriture" && c.verdict == Verdict::Attention));
    }

    #[test]
    fn sample_is_spread_and_reproducible() {
        let items: Vec<usize> = (0..1000).collect();
        let a = sample_evenly(&items, 10);
        assert_eq!(a, sample_evenly(&items, 10));
        assert_eq!(a.len(), 10);
        assert!(a[0] < 100 && a[9] >= 900, "{:?}", a);
        assert_eq!(sample_evenly(&items[..5], 10).len(), 5);
    }

    #[test]
    fn sample_size_is_respected() {
        let names: Vec<String> = (0..30).map(|i| format!("PXL_20250103_{:06}000.jpg", i)).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let s = setup(&refs);
        let report = run(&s.lib, 5, false).unwrap();
        assert_eq!(report.sources[0].sampled, 5);
        assert_eq!(report.sources[0].files, 30);
    }

    #[test]
    fn hash_budget_is_spread_over_the_sample() {
        let chosen = spread_within_cap(&[10; 16], 40);
        assert_eq!(chosen.iter().filter(|c| **c).count(), 4);
        assert!(chosen[0] && chosen[8] && chosen[4] && chosen[12], "{:?}", chosen);
    }

    #[test]
    fn duplicate_rate_is_not_biased_by_file_order() {
        // Regression: a sorted source whose first half is already in the
        // library used to exhaust the hash budget on that half only.
        let sorted: Vec<String> = (0..20).map(|i| format!("PXL_20250101_{:06}000.jpg", i)).collect();
        let refs: Vec<&str> = sorted.iter().map(String::as_str).collect();
        let s = setup(&refs);
        let mut index = Index::new();
        for (i, n) in sorted.iter().enumerate() {
            let content = format!("photo {}", i);
            if i < 10 {
                index.add_entry(hash::hash_bytes(content.as_bytes()).to_hex().to_string(), n.clone());
            }
        }
        let src = Profile::load(&s.lib).unwrap().sources[0].clone();
        // Budget for 8 of the 20 files (7-8 bytes each); first-come would pick 8 duplicates
        let m = measure_with_cap("a", &s.alice, Some(&src), &index, &Events::default(), 20, 60);
        assert_eq!(m.dup_checked, 8);
        assert_eq!(m.duplicates, 4, "half of a spread subset, not all of the first files");
    }

    #[test]
    fn insufficient_space_is_blocking() {
        assert_eq!(space_check(100, 1000).verdict, Verdict::Bloquant);
        assert_eq!(space_check(1_000_000, 1000).verdict, Verdict::Ok);
        assert_eq!(space_check(1050, 1000).verdict, Verdict::Bloquant, "10 % margin");
    }

    #[test]
    fn undated_source_gets_attention_with_examples() {
        let s = setup(&["DSC_0001.jpg", "DSC_0002.jpg", "PXL_20250103_101010000.jpg"]);
        let report = run(&s.lib, 50, false).unwrap();
        let c = report.checks.iter().find(|c| c.name.starts_with("dates Alice")).unwrap();
        assert_eq!(c.verdict, Verdict::Attention);
        assert!(c.detail.contains("DSC_0001.jpg"), "{}", c.detail);
        assert_eq!(report.verdict, Verdict::Attention);
    }

    #[test]
    fn missing_profile_or_source_is_blocking() {
        let s = setup(&[]);
        fs::remove_dir_all(&s.alice).unwrap();
        assert_eq!(run(&s.lib, 10, false).unwrap().verdict, Verdict::Bloquant);
        fs::remove_file(s.lib.join("sift.toml")).unwrap();
        let r = run(&s.lib, 10, false).unwrap();
        assert!(r.checks.iter().any(|c| c.name == "profil" && c.verdict == Verdict::Bloquant));
    }

    #[test]
    fn preview_splits_person_event_and_duplicates() {
        let s = setup(&["PXL_20250715_101010000.jpg", "PXL_20250801_101010000.jpg"]);
        fs::write(s.alice.join("PXL_20240101_101010000.jpg"), b"old photo").unwrap();
        fs::write(
            s.lib.join("evenements.toml"),
            "[[evenement]]\nnom = \"Mer\"\ndu = 2025-07-12\nau = 2025-07-26\n",
        )
        .unwrap();
        crate::bootstrap::run(&s.lib, None, true).unwrap();
        let r = run(&s.lib, 50, false).unwrap();
        assert_eq!((r.person_dirs, r.event_dirs, r.already_in_library), (1, 1, 1));
        let text = fs::read_to_string(&r.path).unwrap();
        assert!(text.contains("2025/2025-07 Mer"), "{}", text);
    }

    #[test]
    fn guard_refuses_without_recent_non_blocking_bench() {
        let s = setup(&["PXL_20250103_101010000.jpg"]);
        let big = GUARD_THRESHOLD + 1;
        // Small runs never need a bench
        assert!(require_recent_bench(&s.lib, GUARD_THRESHOLD).is_ok());
        // No report
        assert!(require_recent_bench(&s.lib, big).is_err());
        // A fresh OK report with the same profile
        run(&s.lib, 10, false).unwrap();
        assert!(require_recent_bench(&s.lib, big).is_ok());
        // Profile changed since the bench
        let p = s.lib.join("sift.toml");
        let mut text = fs::read_to_string(&p).unwrap();
        text.push_str("\n# edited\n");
        fs::write(&p, &text).unwrap();
        assert!(require_recent_bench(&s.lib, big).unwrap_err().to_string().contains("profile"));
    }

    #[test]
    fn guard_refuses_old_or_blocking_report() {
        let s = setup(&[]);
        let fp = Profile::fingerprint(&s.lib);
        fs::create_dir_all(s.lib.join(SIFT_DIR)).unwrap();
        let big = GUARD_THRESHOLD + 1;

        let blocking = header_lines(now_unix(), &fp, Verdict::Bloquant, &["place libre: 1 B free".into()]);
        fs::write(s.lib.join(SIFT_DIR).join("bench-20990101-000000.txt"), blocking).unwrap();
        let err = require_recent_bench(&s.lib, big).unwrap_err().to_string();
        assert!(err.contains("BLOQUANT") && err.contains("place libre"), "{}", err);

        let old = header_lines(now_unix() - GUARD_MAX_AGE_SECS - 10, &fp, Verdict::Ok, &[]);
        fs::write(s.lib.join(SIFT_DIR).join("bench-20990101-000001.txt"), old).unwrap();
        assert!(require_recent_bench(&s.lib, big).unwrap_err().to_string().contains("7 days"));

        let attention = header_lines(now_unix(), &fp, Verdict::Attention, &[]);
        fs::write(s.lib.join(SIFT_DIR).join("bench-20990101-000002.txt"), attention).unwrap();
        assert!(require_recent_bench(&s.lib, big).is_ok(), "ATTENTION does not block");
    }
}
