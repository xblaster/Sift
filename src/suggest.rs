//! `sift suggest-events`: spot holidays spent away from home.
//!
//! A day is "away" when the median distance of its geotagged photos to home
//! exceeds a threshold (50 km by default). Runs of at least two consecutive
//! away days are suggested; a single day without any geotagged photo inside
//! a run does not break it. Home is the profile's `[domicile]`, or else the
//! dominant place of the previous 60 days.
//!
//! The output is a list of `[[evenement]]` entries to copy by hand into
//! `evenements.toml`. Nothing is written, moved or mixed.

use chrono::{Duration, NaiveDate};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::error::Error;
use std::path::Path;

use crate::clustering::{self, GeoPoint};
use crate::events::Events;
use crate::import::library_datetime;
use crate::library;
use crate::placement;
use crate::profile::{Profile, ProfileError};

/// Days of history used to infer home when none is declared.
pub const HOME_WINDOW_DAYS: i64 = 60;
/// Minimum run length, in days.
pub const MIN_DAYS: i64 = 2;

/// One dated photo or video of the library.
#[derive(Debug, Clone)]
pub struct Observation {
    pub day: NaiveDate,
    pub gps: Option<(f64, f64)>,
    pub person: String,
}

/// One suggested period.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub name: String,
    pub start: NaiveDate,
    pub end: NaiveDate,
    /// Photos per person in the period, sorted by person
    pub per_person: Vec<(String, usize)>,
}

fn distance_km(a: (f64, f64), b: (f64, f64)) -> f64 {
    clustering::haversine_distance(
        &GeoPoint { id: 0, latitude: a.0, longitude: a.1 },
        &GeoPoint { id: 0, latitude: b.0, longitude: b.1 },
    )
}

/// Dominant place (0.1 degree cell, averaged) among `points`.
fn dominant_place(points: &[(f64, f64)]) -> Option<(f64, f64)> {
    let mut cells: HashMap<(i64, i64), (usize, f64, f64)> = HashMap::new();
    for &(lat, lon) in points {
        let cell = ((lat * 10.0).round() as i64, (lon * 10.0).round() as i64);
        let e = cells.entry(cell).or_insert((0, 0.0, 0.0));
        e.0 += 1;
        e.1 += lat;
        e.2 += lon;
    }
    cells
        .into_iter()
        .max_by(|a, b| a.1.0.cmp(&b.1.0).then_with(|| b.0.cmp(&a.0)))
        .map(|(_, (n, lat, lon))| (lat / n as f64, lon / n as f64))
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

/// Pure detection over observations.
pub fn detect(
    observations: &[Observation],
    home: Option<(f64, f64)>,
    threshold_km: f64,
    events: &Events,
    name_of: &dyn Fn(&[(f64, f64)]) -> String,
) -> Vec<Suggestion> {
    let mut gps_by_day: BTreeMap<NaiveDate, Vec<(f64, f64)>> = BTreeMap::new();
    for o in observations {
        if let Some(g) = o.gps {
            gps_by_day.entry(o.day).or_default().push(g);
        }
    }

    // Classify each day that has geotagged photos
    let mut away: BTreeSet<NaiveDate> = BTreeSet::new();
    for (day, points) in &gps_by_day {
        let reference = home.or_else(|| {
            let from = *day - Duration::days(HOME_WINDOW_DAYS);
            let history: Vec<(f64, f64)> = gps_by_day
                .range(from..*day)
                .flat_map(|(_, pts)| pts.iter().copied())
                .collect();
            dominant_place(&history)
        });
        let Some(reference) = reference else { continue };
        let d = median(points.iter().map(|&p| distance_km(p, reference)).collect());
        if d > threshold_km {
            away.insert(*day);
        }
    }

    // Runs of away days; a single day without GPS photos does not break a run
    let mut runs: Vec<(NaiveDate, NaiveDate)> = Vec::new();
    for day in away.iter().copied() {
        match runs.last_mut() {
            Some((_, end)) if day == *end + Duration::days(1) => *end = day,
            Some((_, end))
                if day == *end + Duration::days(2)
                    && !gps_by_day.contains_key(&(*end + Duration::days(1))) =>
            {
                *end = day
            }
            _ => runs.push((day, day)),
        }
    }

    runs.into_iter()
        .filter(|(s, e)| (*e - *s).num_days() + 1 >= MIN_DAYS)
        .filter(|(s, e)| !events.overlaps(*s, *e))
        .map(|(start, end)| {
            let points: Vec<(f64, f64)> =
                gps_by_day.range(start..=end).flat_map(|(_, p)| p.iter().copied()).collect();
            let mut per_person: BTreeMap<String, usize> = BTreeMap::new();
            for o in observations.iter().filter(|o| o.day >= start && o.day <= end) {
                *per_person.entry(o.person.clone()).or_default() += 1;
            }
            Suggestion { name: name_of(&points), start, end, per_person: per_person.into_iter().collect() }
        })
        .collect()
}

/// Suggestion as a ready-to-paste `evenements.toml` entry.
pub fn to_toml(s: &Suggestion) -> String {
    let people: Vec<String> = s.per_person.iter().map(|(p, n)| format!("{}: {}", p, n)).collect();
    format!(
        "# {} days, {}\n[[evenement]]\nnom = {:?}\ndu  = {}\nau  = {}\n",
        (s.end - s.start).num_days() + 1,
        people.join(", "),
        s.name,
        s.start,
        s.end
    )
}

fn person_of(root: &Path, path: &Path, profile: &Profile) -> String {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if let Some(p) = profile.person_for_prefix(name) {
        return p.to_string();
    }
    library::rel_key(root, path)
        .and_then(|k| placement::person_folder_of(&library::key_path(&k), |_| true))
        .unwrap_or_else(|| "?".to_string())
}

/// Runs `sift suggest-events`: prints suggestions, writes nothing.
pub fn run(root: &Path, threshold_km: f64) -> Result<Vec<Suggestion>, Box<dyn Error>> {
    let profile = match Profile::load(root) {
        Ok(p) => p,
        Err(ProfileError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Profile::default(),
        Err(e) => return Err(e.to_string().into()),
    };
    let events = Events::load(root).map_err(|e| e.to_string())?;

    eprintln!("Reading dates and GPS of the library {}...", root.display());
    let files: Vec<_> = library::walk_media(root).collect();
    let observations: Vec<Observation> = files
        .par_iter()
        .filter_map(|p| {
            let (dt, gps) = library_datetime(p, true);
            Some(Observation { day: dt?.date(), gps, person: person_of(root, p, &profile) })
        })
        .collect();
    let with_gps = observations.iter().filter(|o| o.gps.is_some()).count();
    eprintln!("{} dated files, {} with GPS", observations.len(), with_gps);

    match profile.home {
        Some((lat, lon)) => eprintln!("Home: declared in the profile ({:.3}, {:.3})", lat, lon),
        None => eprintln!(
            "Home: not declared in sift.toml, using the dominant place of the previous {} days",
            HOME_WINDOW_DAYS
        ),
    }

    let geonames = crate::geonames::load_geonames();
    let name_of = |points: &[(f64, f64)]| -> String {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for &(lat, lon) in points {
            if let Some(n) = clustering::find_closest_location(
                &GeoPoint { id: 0, latitude: lat, longitude: lon },
                &geonames,
            ) {
                *counts.entry(n).or_default() += 1;
            }
        }
        counts
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
            .map(|(n, _)| n)
            .unwrap_or_else(|| "Voyage".to_string())
    };
    let suggestions = detect(&observations, profile.home, threshold_km, &events, &name_of);

    if suggestions.is_empty() {
        println!("# No new period away from home found.");
    }
    for s in &suggestions {
        println!("{}", to_toml(s));
    }
    Ok(suggestions)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: (f64, f64) = (48.85, 2.35);
    const FAR: (f64, f64) = (43.30, 5.37); // ~660 km away

    fn d(m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2025, m, day).unwrap()
    }

    fn obs(day: NaiveDate, gps: Option<(f64, f64)>, person: &str) -> Observation {
        Observation { day, gps, person: person.into() }
    }

    fn name(_: &[(f64, f64)]) -> String {
        "Somewhere".into()
    }

    fn stay(from: u32, to: u32) -> Vec<Observation> {
        (from..=to).flat_map(|day| [obs(d(7, day), Some(FAR), "Alice"), obs(d(7, day), None, "Bob")]).collect()
    }

    #[test]
    fn stay_away_is_suggested_with_counts() {
        let mut o = stay(12, 26);
        o.push(obs(d(7, 5), Some(HOME), "Alice"));
        let s = detect(&o, Some(HOME), 50.0, &Events::default(), &name);
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].start, s[0].end), (d(7, 12), d(7, 26)));
        assert_eq!(s[0].per_person, vec![("Alice".into(), 15), ("Bob".into(), 15)]);
        let toml_text = to_toml(&s[0]);
        assert!(Events::parse(&toml_text).is_ok(), "output must be a valid evenements.toml entry");
    }

    #[test]
    fn single_day_trip_is_not_suggested() {
        let o = vec![obs(d(7, 10), Some(HOME), "A"), obs(d(7, 11), Some(FAR), "A"), obs(d(7, 12), Some(HOME), "A")];
        assert!(detect(&o, Some(HOME), 50.0, &Events::default(), &name).is_empty());
    }

    #[test]
    fn day_without_gps_inside_a_stay_is_covered() {
        let mut o = stay(12, 14);
        o.retain(|x| !(x.day == d(7, 13) && x.gps.is_some()));
        o.extend(stay(15, 16));
        let s = detect(&o, Some(HOME), 50.0, &Events::default(), &name);
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].start, s[0].end), (d(7, 12), d(7, 16)));
    }

    #[test]
    fn day_at_home_breaks_the_run() {
        let mut o = stay(12, 13);
        o.push(obs(d(7, 14), Some(HOME), "A"));
        o.extend(stay(15, 16));
        assert_eq!(detect(&o, Some(HOME), 50.0, &Events::default(), &name).len(), 2);
    }

    #[test]
    fn declared_period_is_not_suggested_again() {
        let ev = Events::parse("[[evenement]]\nnom = \"X\"\ndu = 2025-07-20\nau = 2025-07-22\n").unwrap();
        assert!(detect(&stay(12, 26), Some(HOME), 50.0, &ev, &name).is_empty());
    }

    #[test]
    fn without_declared_home_uses_previous_weeks() {
        let mut o: Vec<Observation> = (1..=30).map(|day| obs(d(6, day), Some(HOME), "A")).collect();
        o.extend(stay(12, 14));
        let s = detect(&o, None, 50.0, &Events::default(), &name);
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].start, s[0].end), (d(7, 12), d(7, 14)));
    }

    #[test]
    fn suggest_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("2025/07/Alice")).unwrap();
        std::fs::write(root.join("2025/07/Alice/A_PXL_20250712_101010000.jpg"), b"x").unwrap();
        std::fs::write(root.join("evenements.toml"), "").unwrap();
        let before = snapshot(root);
        run(root, 50.0).unwrap();
        assert_eq!(snapshot(root), before);
    }

    fn snapshot(root: &Path) -> Vec<(String, Vec<u8>)> {
        let mut v: Vec<(String, Vec<u8>)> = walkdir::WalkDir::new(root)
            .into_iter()
            .flatten()
            .filter(|e| e.file_type().is_file())
            .map(|e| (e.path().to_string_lossy().to_string(), std::fs::read(e.path()).unwrap()))
            .collect();
        v.sort();
        v
    }
}
