//! `sift import`: every source of the profile into the library.
//!
//! Stages:
//! 1. load the profile, the declared events and the index; refuse a library
//!    that holds photos but was never indexed (`sift index-existing` first);
//! 2. scan and analyze each source (date-time, GPS, Pixel filter); unchanged
//!    files are skipped through their index stamp;
//! 3. hash new files and drop those whose content is already in the library,
//!    whatever their name or folder;
//! 4. find already filed photos (`YYYY/MM/<Person>/`) that now fall in a
//!    declared event: they will be **moved**, never copied;
//! 5. place everything (event, then person), with place subfolders inside
//!    events when clustering is on;
//! 6. copy new photos, move filed ones through the journal, save the index.
//!
//! Sources are only ever read. `--dry-run` prints the plan and writes nothing.

use rayon::prelude::*;
use std::collections::HashSet;
use std::error::Error;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::NaiveDateTime;

use crate::events::{Event, Events};
use crate::hash;
use crate::index::Index;
use crate::journal::{self, Journal, Move};
use crate::library::{self, INDEX_FILE};
use crate::metadata;
use crate::organization;
use crate::organize::{FileRecord, OrganizeContext, Orchestrator};
use crate::placement;
use crate::places::{self, PlaceInput};
use crate::profile::{Profile, Source, SourceFilter};

/// Options of `sift import`.
#[derive(Debug, Clone, Default)]
pub struct ImportOptions {
    pub destination: PathBuf,
    pub dry_run: bool,
    pub with_clustering: bool,
    pub jobs: Option<usize>,
    pub skip_bench: bool,
}

/// Per-source counters.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SourceSummary {
    pub person: String,
    pub path: PathBuf,
    pub missing: bool,
    pub scanned: usize,
    pub unchanged: usize,
    pub filtered: usize,
    pub duplicates: usize,
    pub copied: usize,
    pub failed: usize,
}

/// Outcome of an import.
#[derive(Debug, Default)]
pub struct ImportReport {
    pub sources: Vec<SourceSummary>,
    /// Planned (dry run) or done copies: (source path, library key)
    pub copies: Vec<(PathBuf, String)>,
    /// Planned (dry run) or done moves of already filed photos
    pub moves: Vec<Move>,
    pub journal: Option<PathBuf>,
    /// Event folders found in the library with no matching declaration
    pub undeclared_event_dirs: Vec<String>,
    pub errors: Vec<String>,
}

/// A new file from a source, after analysis.
struct NewItem {
    source: usize,
    record: FileRecord,
    hash: Option<String>,
    duplicate: bool,
}

/// An already filed photo that now belongs to an event.
struct Relocation {
    hash: String,
    from: String,
    person: String,
    datetime: NaiveDateTime,
    gps: Option<(f64, f64)>,
}

fn invalid(msg: String) -> Box<dyn Error> {
    Box::new(io::Error::new(io::ErrorKind::InvalidInput, msg))
}

/// Refuses a library that already holds photos but has no index.
pub fn require_index(destination: &Path) -> Result<(), Box<dyn Error>> {
    if !destination.join(INDEX_FILE).exists() && library::has_media(destination) {
        return Err(invalid(format!(
            "{:?} already contains photos but has no index. Run `sift index-existing {}` first.",
            destination,
            destination.display()
        )));
    }
    Ok(())
}

/// Loads the library index (empty if absent).
pub fn load_index(destination: &Path) -> io::Result<Index> {
    let path = destination.join(INDEX_FILE);
    if path.exists() { Index::load_from_file(&path) } else { Ok(Index::new()) }
}

/// Date-time of a file already in the library: EXIF, filename, then mtime.
pub fn library_datetime(path: &Path, need_gps: bool) -> (Option<NaiveDateTime>, Option<(f64, f64)>) {
    let from_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(metadata::extract_datetime_from_filename);
    if from_name.is_some() && !need_gps {
        return (from_name, None);
    }
    let quick = if library::is_media(path) && !is_video(path) {
        metadata::extract_exif_quick(path, need_gps)
    } else {
        Default::default()
    };
    let mtime = || {
        fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .map(|t| chrono::DateTime::<chrono::Local>::from(t).naive_local())
    };
    (quick.datetime.or(from_name).or_else(mtime), quick.gps)
}

fn is_video(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .map(|e| Orchestrator::VIDEO_EXTENSIONS.contains(&e.as_str()))
        .unwrap_or(false)
}

/// Already filed photos (`YYYY/MM/<Person>/`) that fall in a declared event.
fn find_relocations(
    root: &Path,
    index: &Index,
    profile: &Profile,
    events: &Events,
    with_clustering: bool,
) -> Vec<Relocation> {
    if events.is_empty() {
        return Vec::new();
    }
    let candidates: Vec<(String, String, String)> = index
        .entries()
        .filter_map(|e| {
            placement::person_folder_of(&library::key_path(&e.file_path), |n| profile.has_person(n))
                .map(|person| (e.hash.clone(), e.file_path.clone(), person))
        })
        .collect();
    candidates
        .into_par_iter()
        .filter_map(|(hash, key, person)| {
            let abs = library::from_key(root, &key);
            if !abs.is_file() {
                return None;
            }
            let (dt, _) = library_datetime(&abs, false);
            let dt = dt?;
            events.find(dt)?;
            let gps = if with_clustering { library_datetime(&abs, true).1 } else { None };
            Some(Relocation { hash, from: key, person, datetime: dt, gps })
        })
        .collect()
}

/// Event folders (`YYYY/YYYY-MM <Name>`) present in the library without a declaration.
pub fn undeclared_event_dirs(root: &Path, events: &Events) -> Vec<String> {
    let declared: HashSet<PathBuf> = events.list.iter().map(Event::folder).collect();
    let mut found = Vec::new();
    let Ok(years) = fs::read_dir(root) else { return found };
    for year in years.flatten() {
        let y = year.file_name().to_string_lossy().to_string();
        if y.len() != 4 || !y.chars().all(|c| c.is_ascii_digit()) || !year.path().is_dir() {
            continue;
        }
        let Ok(subs) = fs::read_dir(year.path()) else { continue };
        for sub in subs.flatten() {
            let name = sub.file_name().to_string_lossy().to_string();
            let b = name.as_bytes();
            let looks_like_event = b.len() > 8
                && name.starts_with(&y)
                && b[4] == b'-'
                && b[5].is_ascii_digit()
                && b[6].is_ascii_digit()
                && b[7] == b' ';
            if looks_like_event && sub.path().is_dir() && !declared.contains(&PathBuf::from(&y).join(&name)) {
                found.push(format!("{}/{}", y, name));
            }
        }
    }
    found.sort();
    found
}

fn run_in_pool<T: Send, F: FnOnce() -> T + Send>(jobs: Option<usize>, f: F) -> io::Result<T> {
    match jobs {
        Some(n) => {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(n).build().map_err(io::Error::other)?;
            Ok(pool.install(f))
        }
        None => Ok(f()),
    }
}

/// Runs `sift import`.
pub fn run(opts: &ImportOptions) -> Result<ImportReport, Box<dyn Error>> {
    let root = opts.destination.as_path();
    let profile = Profile::load(root).map_err(|e| {
        invalid(format!("{} ({})", e, Profile::path_for(root).display()))
    })?;
    let events = Events::load(root).map_err(|e| invalid(e.to_string()))?;
    require_index(root)?;
    let mut index = load_index(root)?;
    let mut report = ImportReport::default();
    // GPS is only useful to name places inside events
    let with_clustering = opts.with_clustering && !events.is_empty();

    eprintln!("Library: {}", root.display());
    if opts.dry_run {
        eprintln!("[DRY RUN] nothing will be copied, moved or saved");
    }

    // Stage 2: analyze every available source
    let mut new_items: Vec<NewItem> = Vec::new();
    for (n, source) in profile.sources.iter().enumerate() {
        let mut summary = SourceSummary {
            person: source.person.clone(),
            path: source.path.clone(),
            ..Default::default()
        };
        if !source.path.is_dir() {
            eprintln!("Source missing, skipped: {} ({})", source.path.display(), source.person);
            summary.missing = true;
            report.sources.push(summary);
            continue;
        }
        eprintln!("Source {} ({}): {}", n + 1, source.person, source.path.display());
        let analysis = Orchestrator::new(source_context(source, opts, with_clustering)).analyze_source(&index)?;
        summary.scanned = analysis.scanned;
        summary.unchanged = analysis.unchanged;
        summary.filtered = analysis.filtered;
        summary.failed = analysis.errors.len();
        report.errors.extend(analysis.errors);
        new_items.extend(analysis.records.into_iter().map(|record| NewItem {
            source: n,
            record,
            hash: None,
            duplicate: false,
        }));
        report.sources.push(summary);
    }

    // Large real runs need a recent preflight bench
    if !opts.dry_run && !opts.skip_bench {
        crate::bench::require_recent_bench(root, new_items.len())?;
    }

    // Stage 3: content deduplication against the whole library
    eprintln!("Hashing {} new file(s)...", new_items.len());
    let hashes: Vec<io::Result<String>> = run_in_pool(opts.jobs, || {
        new_items
            .par_iter()
            .map(|it| hash::hash_file_with_retries(&it.record.path).map(|h| h.to_hex().to_string()))
            .collect()
    })?;
    let mut seen: HashSet<String> = HashSet::new();
    for (item, h) in new_items.iter_mut().zip(hashes) {
        match h {
            Ok(h) => {
                item.duplicate = index.contains_hash(&h) || !seen.insert(h.clone());
                item.hash = Some(h);
            }
            Err(e) => {
                report.errors.push(format!("Cannot read {:?}: {}", item.record.path, e));
                report.sources[item.source].failed += 1;
            }
        }
    }

    // Stage 4: filed photos that now belong to an event
    let relocations = find_relocations(root, &index, &profile, &events, with_clustering);

    // Stage 5: placement (events first, places inside events)
    let to_copy: Vec<&NewItem> = new_items.iter().filter(|i| i.hash.is_some() && !i.duplicate).collect();
    let mut inputs = Vec::new();
    let mut event_of = Vec::new();
    for it in &to_copy {
        inputs.push(PlaceInput { day: it.record.datetime.map(|d| d.date()), gps: it.record.location });
        event_of.push(it.record.datetime.and_then(|d| event_index(&events, d)));
    }
    for r in &relocations {
        inputs.push(PlaceInput { day: Some(r.datetime.date()), gps: r.gps });
        event_of.push(event_index(&events, r.datetime));
    }
    let places_found = places::places_by_event(&inputs, &event_of, with_clustering);

    // Stage 6a: copies
    for item in new_items.iter().filter(|i| i.duplicate) {
        report.sources[item.source].duplicates += 1;
        if !opts.dry_run {
            stamp(&mut index, &item.record);
        }
    }
    for (k, item) in to_copy.iter().enumerate() {
        let source = &profile.sources[item.source];
        let Some(dt) = item.record.datetime else {
            report.errors.push(format!("No date for {:?}", item.record.path));
            report.sources[item.source].failed += 1;
            continue;
        };
        let event = event_of[k].map(|e| &events.list[e]);
        let rel_dir = placement::place(dt, Some(&source.person), event, places_found[k].as_deref());
        let file_name = item.record.path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let name = placement::tagged_name(file_name, source.prefix.as_deref(), source.suffix.as_deref());
        let hash = item.hash.clone().unwrap_or_default();

        if opts.dry_run {
            let key = library::rel_key(root, &root.join(&rel_dir).join(&name)).unwrap_or_default();
            println!("[DRY RUN] copy {} -> {}", item.record.path.display(), key);
            report.copies.push((item.record.path.clone(), key));
            report.sources[item.source].copied += 1;
            continue;
        }
        match organization::copy_into(&item.record.path, &root.join(&rel_dir), OsStr::new(&name)) {
            Ok((final_path, copied)) => {
                let key = library::rel_key(root, &final_path).unwrap_or_default();
                index.add_entry(hash, key.clone());
                stamp(&mut index, &item.record);
                if copied {
                    report.sources[item.source].copied += 1;
                    report.copies.push((item.record.path.clone(), key));
                } else {
                    report.sources[item.source].duplicates += 1;
                }
            }
            Err(e) => {
                report.errors.push(format!("Failed to copy {:?}: {}", item.record.path, e));
                report.sources[item.source].failed += 1;
            }
        }
    }

    // Stage 6b: moves of filed photos into their event (journaled)
    let mut journal: Option<Journal> = None;
    for (k, r) in relocations.iter().enumerate() {
        let k = to_copy.len() + k;
        let Some(e) = event_of[k] else { continue };
        let rel_dir = placement::place(r.datetime, Some(&r.person), Some(&events.list[e]), places_found[k].as_deref());
        let from_abs = library::from_key(root, &r.from);
        let name = from_abs.file_name().unwrap_or_default().to_os_string();
        let target_dir = root.join(&rel_dir);
        if from_abs.parent() == Some(target_dir.as_path()) {
            continue;
        }
        let target = if opts.dry_run { target_dir.join(&name) } else { organization::free_name(&target_dir, &name)? };
        let m = Move {
            from: r.from.clone(),
            to: library::rel_key(root, &target).unwrap_or_default(),
            hash: r.hash.clone(),
        };
        if opts.dry_run {
            println!("[DRY RUN] move {} -> {}", m.from, m.to);
            report.moves.push(m);
            continue;
        }
        if journal.is_none() {
            journal = Some(Journal::create(root)?);
        }
        let j = journal.as_mut().expect("journal just created");
        match journal::journaled_move(root, j, &mut index, &m) {
            Ok(()) => report.moves.push(m),
            Err(e) => report.errors.push(format!("Failed to move {}: {}", m.from, e)),
        }
    }
    report.journal = journal.map(|j| j.path().to_path_buf());

    // Event folders without declaration are reported, never touched
    report.undeclared_event_dirs = undeclared_event_dirs(root, &events);

    if !opts.dry_run {
        index.save_to_file(root.join(INDEX_FILE))?;
    }
    print_summary(&report, opts.dry_run);
    Ok(report)
}

fn event_index(events: &Events, dt: NaiveDateTime) -> Option<usize> {
    let ev = events.find(dt)?;
    events.list.iter().position(|e| e == ev)
}

fn stamp(index: &mut Index, record: &FileRecord) {
    index.add_stamp(record.path.to_string_lossy().to_string(), record.size, record.mtime_secs);
}

fn source_context(source: &Source, opts: &ImportOptions, with_clustering: bool) -> OrganizeContext {
    OrganizeContext::new(
        source.path.clone(),
        opts.destination.clone(),
        with_clustering,
        opts.jobs,
        None,
        opts.dry_run,
        source.filter == Some(SourceFilter::Pixel),
        source.prefix.clone(),
        source.suffix.clone(),
    )
}

fn print_summary(report: &ImportReport, dry_run: bool) {
    let verb = if dry_run { "to copy" } else { "copied" };
    eprintln!("\nImport summary{}:", if dry_run { " (dry run)" } else { "" });
    for s in &report.sources {
        if s.missing {
            eprintln!("  {:<12} MISSING SOURCE {}", s.person, s.path.display());
            continue;
        }
        eprintln!(
            "  {:<12} {} found, {} {}, {} already in library, {} unchanged, {} filtered, {} failed",
            s.person, s.scanned, s.copied, verb, s.duplicates, s.unchanged, s.filtered, s.failed
        );
    }
    if !report.moves.is_empty() {
        eprintln!(
            "  {} filed photo(s) {} into events",
            report.moves.len(),
            if dry_run { "to move" } else { "moved" }
        );
    }
    if let Some(j) = &report.journal {
        eprintln!("  Journal: {} (undo: sift undo \"{}\")", j.display(), j.display());
    }
    for d in &report.undeclared_event_dirs {
        eprintln!("  Warning: event folder without declaration, left as is: {}", d);
    }
    if !report.errors.is_empty() {
        eprintln!("  {} error(s):", report.errors.len());
        for e in report.errors.iter().take(50) {
            eprintln!("    - {}", e);
        }
    }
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
        bob: PathBuf,
    }

    fn setup() -> Setup {
        let tmp = TempDir::new().unwrap();
        let lib = tmp.path().join("library");
        let alice = tmp.path().join("phones").join("alice");
        let bob = tmp.path().join("phones").join("bob");
        for d in [&lib, &alice, &bob] {
            fs::create_dir_all(d).unwrap();
        }
        let profile = format!(
            "[[source]]\nchemin = {:?}\npersonne = \"Alice\"\nprefixe = \"A_\"\n\n\
             [[source]]\nchemin = {:?}\npersonne = \"Bob\"\nprefixe = \"B_\"\n",
            alice.to_string_lossy(),
            bob.to_string_lossy()
        );
        fs::write(lib.join("sift.toml"), profile).unwrap();
        Setup { _tmp: tmp, lib, alice, bob }
    }

    fn put(dir: &Path, name: &str, content: &str) {
        fs::write(dir.join(name), content).unwrap();
    }

    fn opts(lib: &Path) -> ImportOptions {
        ImportOptions { destination: lib.to_path_buf(), skip_bench: true, ..Default::default() }
    }

    fn exists(lib: &Path, key: &str) -> bool {
        library::from_key(lib, key).is_file()
    }

    #[test]
    fn import_files_each_source_by_person_with_prefix() {
        let s = setup();
        put(&s.alice, "PXL_20250103_101010000.jpg", "a1");
        put(&s.bob, "PXL_20250104_101010000.jpg", "b1");
        put(&s.bob, "notes.txt", "ignored");
        let report = run(&opts(&s.lib)).unwrap();
        assert!(exists(&s.lib, "2025/01/Alice/A_PXL_20250103_101010000.jpg"));
        assert!(exists(&s.lib, "2025/01/Bob/B_PXL_20250104_101010000.jpg"));
        assert_eq!(report.sources.len(), 2);
        assert_eq!((report.sources[0].copied, report.sources[1].copied), (1, 1));

        // Second run: nothing new
        let again = run(&opts(&s.lib)).unwrap();
        assert_eq!(again.sources[0].unchanged + again.sources[1].unchanged, 2);
        assert!(again.copies.is_empty());
    }

    #[test]
    fn sources_are_never_modified() {
        let s = setup();
        put(&s.alice, "PXL_20250103_101010000.jpg", "a1");
        put(&s.bob, "PXL_20250715_101010000.jpg", "b1");
        let (a, b) = (snapshot(&s.alice), snapshot(&s.bob));
        run(&opts(&s.lib)).unwrap();
        assert_eq!(snapshot(&s.alice), a);
        assert_eq!(snapshot(&s.bob), b);
    }

    #[test]
    fn dry_run_touches_nothing() {
        let s = setup();
        put(&s.alice, "PXL_20250103_101010000.jpg", "a1");
        let before = snapshot(&s.lib);
        let report = run(&ImportOptions { dry_run: true, ..opts(&s.lib) }).unwrap();
        assert_eq!(report.copies.len(), 1);
        assert_eq!(report.copies[0].1, "2025/01/Alice/A_PXL_20250103_101010000.jpg");
        assert_eq!(snapshot(&s.lib), before);
        assert!(!s.lib.join(INDEX_FILE).exists());
    }

    #[test]
    fn relative_source_path_is_read_from_the_library_root() {
        let s = setup();
        put(&s.alice, "PXL_20250103_101010000.jpg", "a1");
        // library = <tmp>/library, alice = <tmp>/phones/alice
        fs::write(
            s.lib.join("sift.toml"),
            "[[source]]
chemin = \"../phones/alice\"
personne = \"Alice\"
prefixe = \"A_\"
",
        )
        .unwrap();
        let report = run(&opts(&s.lib)).unwrap();
        assert_eq!(report.sources[0].copied, 1);
        assert!(exists(&s.lib, "2025/01/Alice/A_PXL_20250103_101010000.jpg"));
    }

    #[test]
    fn missing_source_is_reported_and_others_imported() {
        let s = setup();
        put(&s.alice, "PXL_20250103_101010000.jpg", "a1");
        fs::remove_dir_all(&s.bob).unwrap();
        let report = run(&opts(&s.lib)).unwrap();
        assert!(report.sources[1].missing);
        assert_eq!(report.sources[0].copied, 1);
    }

    #[test]
    fn invalid_profile_stops_before_any_file() {
        let s = setup();
        put(&s.alice, "PXL_20250103_101010000.jpg", "a1");
        fs::write(s.lib.join("sift.toml"), "[[source]]\npersonne = \"X\"\n").unwrap();
        let before = snapshot(&s.lib);
        assert!(run(&opts(&s.lib)).is_err());
        assert_eq!(snapshot(&s.lib), before);
    }

    #[test]
    fn non_empty_library_without_index_is_refused() {
        let s = setup();
        fs::create_dir_all(s.lib.join("2024/01/Alice")).unwrap();
        put(&s.lib.join("2024/01/Alice"), "A_old.jpg", "old");
        let err = run(&opts(&s.lib)).unwrap_err().to_string();
        assert!(err.contains("index-existing"), "{}", err);
    }

    #[test]
    fn same_content_elsewhere_in_library_is_not_copied_after_bootstrap() {
        let s = setup();
        fs::create_dir_all(s.lib.join("old phone")).unwrap();
        put(&s.lib.join("old phone"), "beach copy.jpg", "same picture");
        crate::bootstrap::run(&s.lib, None, true).unwrap();
        put(&s.alice, "PXL_20250103_101010000.jpg", "same picture");
        let report = run(&opts(&s.lib)).unwrap();
        assert_eq!(report.sources[0].copied, 0);
        assert_eq!(report.sources[0].duplicates, 1);
        assert!(!exists(&s.lib, "2025/01/Alice/A_PXL_20250103_101010000.jpg"));
    }

    #[test]
    fn same_content_in_two_sources_is_copied_once() {
        let s = setup();
        put(&s.alice, "PXL_20250103_101010000.jpg", "shared");
        put(&s.bob, "IMG_20250103_101010.jpg", "shared");
        let report = run(&opts(&s.lib)).unwrap();
        assert_eq!(report.sources[0].copied + report.sources[1].copied, 1);
        assert_eq!(report.sources[1].duplicates, 1);
    }

    fn declare(lib: &Path, text: &str) {
        fs::write(lib.join("evenements.toml"), text).unwrap();
    }

    const SEA: &str = "[[evenement]]\nnom = \"Vacances mer\"\ndu = 2025-07-12\nau = 2025-07-26\nmarge_heures = 6\n";

    #[test]
    fn event_mixes_people_and_keeps_prefixes() {
        let s = setup();
        declare(&s.lib, SEA);
        put(&s.alice, "PXL_20250715_101010000.jpg", "a-sea");
        put(&s.bob, "PXL_20250715_111111000.jpg", "b-sea");
        put(&s.alice, "PXL_20250727_030000000.jpg", "a-margin");
        put(&s.alice, "PXL_20250727_090000000.jpg", "a-after");
        run(&opts(&s.lib)).unwrap();
        assert!(exists(&s.lib, "2025/2025-07 Vacances mer/A_PXL_20250715_101010000.jpg"));
        assert!(exists(&s.lib, "2025/2025-07 Vacances mer/B_PXL_20250715_111111000.jpg"));
        assert!(exists(&s.lib, "2025/2025-07 Vacances mer/A_PXL_20250727_030000000.jpg"));
        assert!(exists(&s.lib, "2025/07/Alice/A_PXL_20250727_090000000.jpg"));
    }

    #[test]
    fn event_declared_afterwards_moves_filed_photos_with_journal_and_undo() {
        let s = setup();
        put(&s.alice, "PXL_20250715_101010000.jpg", "a-sea");
        put(&s.bob, "PXL_20250720_101010000.jpg", "b-sea");
        put(&s.alice, "PXL_20250801_101010000.jpg", "a-aug");
        run(&opts(&s.lib)).unwrap();
        assert!(exists(&s.lib, "2025/07/Alice/A_PXL_20250715_101010000.jpg"));

        declare(&s.lib, SEA);
        // Dry run lists the moves and moves nothing
        let before = snapshot(&s.lib);
        let plan = run(&ImportOptions { dry_run: true, ..opts(&s.lib) }).unwrap();
        assert_eq!(plan.moves.len(), 2);
        assert_eq!(snapshot(&s.lib), before);

        // Real run moves (no copy), journals and updates the index
        let done = run(&opts(&s.lib)).unwrap();
        assert_eq!(done.moves.len(), 2);
        assert!(done.copies.is_empty());
        assert!(exists(&s.lib, "2025/2025-07 Vacances mer/A_PXL_20250715_101010000.jpg"));
        assert!(exists(&s.lib, "2025/2025-07 Vacances mer/B_PXL_20250720_101010000.jpg"));
        assert!(!exists(&s.lib, "2025/07/Alice/A_PXL_20250715_101010000.jpg"));
        assert!(exists(&s.lib, "2025/08/Alice/A_PXL_20250801_101010000.jpg"));
        let journal_path = done.journal.clone().expect("journal written");
        assert_eq!(journal::read_moves(&journal_path).unwrap().len(), 2);

        // Undo puts everything back
        let mut index = load_index(&s.lib).unwrap();
        let undo = journal::undo(&journal_path, &mut index).unwrap();
        assert_eq!(undo.restored, 2);
        assert!(exists(&s.lib, "2025/07/Alice/A_PXL_20250715_101010000.jpg"));
        assert!(exists(&s.lib, "2025/07/Bob/B_PXL_20250720_101010000.jpg"));
    }

    #[test]
    fn removed_event_leaves_photos_and_is_reported() {
        let s = setup();
        declare(&s.lib, SEA);
        put(&s.alice, "PXL_20250715_101010000.jpg", "a-sea");
        run(&opts(&s.lib)).unwrap();
        declare(&s.lib, "");
        let report = run(&opts(&s.lib)).unwrap();
        assert!(report.moves.is_empty());
        assert!(exists(&s.lib, "2025/2025-07 Vacances mer/A_PXL_20250715_101010000.jpg"));
        assert_eq!(report.undeclared_event_dirs, vec!["2025/2025-07 Vacances mer".to_string()]);
    }

    #[test]
    fn large_real_import_needs_a_bench_but_dry_run_does_not() {
        let s = setup();
        for i in 0..(crate::bench::GUARD_THRESHOLD + 1) {
            put(&s.alice, &format!("PXL_20250103_{:06}000.jpg", i), &format!("p{}", i));
        }
        let guarded = ImportOptions { skip_bench: false, ..opts(&s.lib) };
        let err = run(&guarded).unwrap_err().to_string();
        assert!(err.contains("sift bench"), "{}", err);
        assert!(run(&ImportOptions { dry_run: true, ..guarded.clone() }).is_ok());
        assert!(!exists(&s.lib, "2025/01/Alice/A_PXL_20250103_000000000.jpg"));
    }

    #[test]
    fn small_real_import_needs_no_bench() {
        let s = setup();
        put(&s.alice, "PXL_20250103_101010000.jpg", "a1");
        assert!(run(&ImportOptions { skip_bench: false, ..opts(&s.lib) }).is_ok());
    }
}
