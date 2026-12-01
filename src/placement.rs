//! Where a photo goes in the library: one pure decision function.
//!
//! Rule, in order:
//! 1. its capture time falls in a declared event: `YYYY/YYYY-MM <Event>/[<Place>/]`
//! 2. it is attributed to a person: `YYYY/MM/<Person>/`
//! 3. otherwise: `YYYY/MM/DD/`
//!
//! Import and the after-the-fact move of already filed photos both rely on
//! this function, so a photo always ends up where a fresh import would put it.

use chrono::{Datelike, NaiveDateTime};
use std::path::{Component, Path, PathBuf};

use crate::events::Event;
use crate::organization::sanitize_folder_name;

/// Destination folder of a photo, relative to the library root.
pub fn place(
    datetime: NaiveDateTime,
    person: Option<&str>,
    event: Option<&Event>,
    location: Option<&str>,
) -> PathBuf {
    if let Some(event) = event {
        let folder = event.folder();
        return match location {
            Some(place) => folder.join(sanitize_folder_name(place)),
            None => folder,
        };
    }
    let year = format!("{}", datetime.year());
    let month = format!("{:02}", datetime.month());
    match person {
        Some(person) => PathBuf::from(year).join(month).join(person),
        None => PathBuf::from(year).join(month).join(format!("{:02}", datetime.day())),
    }
}

/// Destination file name with the source prefix and suffix, each added only
/// if the name does not already carry it.
pub fn tagged_name(file_name: &str, prefix: Option<&str>, suffix: Option<&str>) -> String {
    let path = Path::new(file_name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(file_name);
    let ext = path.extension().and_then(|e| e.to_str());

    let mut new_stem = stem.to_string();
    if let Some(p) = prefix
        && !new_stem.starts_with(p) {
            new_stem = format!("{}{}", p, new_stem);
        }
    if let Some(s) = suffix
        && !new_stem.ends_with(s) {
            new_stem.push_str(s);
        }
    match ext {
        Some(e) => format!("{}.{}", new_stem, e),
        None => new_stem,
    }
}

/// If `relative` is `YYYY/MM/<Person>/<file>` for a person accepted by
/// `is_person`, returns that person. Any other layout returns `None`.
pub fn person_folder_of<F: Fn(&str) -> bool>(relative: &Path, is_person: F) -> Option<String> {
    let parts: Vec<&str> = relative
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect();
    if parts.len() != 4 {
        return None;
    }
    let (year, month, person) = (parts[0], parts[1], parts[2]);
    let is_year = year.len() == 4 && year.chars().all(|c| c.is_ascii_digit());
    let is_month = month.len() == 2
        && month.chars().all(|c| c.is_ascii_digit())
        && (1..=12).contains(&month.parse::<u32>().unwrap_or(0));
    if is_year && is_month && is_person(person) {
        Some(person.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn dt(y: i32, m: u32, d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }

    fn event(name: &str, start: (i32, u32, u32), end: (i32, u32, u32)) -> Event {
        Event {
            name: name.to_string(),
            start: NaiveDate::from_ymd_opt(start.0, start.1, start.2).unwrap(),
            end: NaiveDate::from_ymd_opt(end.0, end.1, end.2).unwrap(),
            margin_hours: 0,
        }
    }

    fn p(s: &str) -> PathBuf {
        s.split('/').collect()
    }

    #[test]
    fn placement_table() {
        let sea = event("Vacances mer", (2025, 7, 12), (2025, 7, 26));
        let straddle = event("Fin juillet", (2025, 7, 28), (2025, 8, 3));
        let trip = event("Road trip", (2025, 8, 10), (2025, 8, 20));

        let cases: Vec<(NaiveDateTime, Option<&str>, Option<&Event>, Option<&str>, &str)> = vec![
            // chronological-organization: no person -> YYYY/MM/DD
            (dt(2024, 10, 15, 9), None, None, None, "2024/10/15"),
            // chronological-organization: attributed photo -> YYYY/MM/<Person>
            (dt(2024, 10, 15, 9), Some("Alice"), None, None, "2024/10/Alice"),
            // event-organization: two people in the same event share one folder
            (dt(2025, 7, 15, 9), Some("Alice"), Some(&sea), None, "2025/2025-07 Vacances mer"),
            (dt(2025, 7, 15, 9), Some("Bob"), Some(&sea), None, "2025/2025-07 Vacances mer"),
            // event-organization: outside the event -> person folder
            (dt(2025, 7, 27, 9), Some("Alice"), None, None, "2025/07/Alice"),
            // event-organization: event across two months -> month of start
            (dt(2025, 8, 2, 9), Some("Bob"), Some(&straddle), None, "2025/2025-07 Fin juillet"),
            // geographic-clustering: place subfolder inside an event
            (dt(2025, 8, 12, 9), Some("Alice"), Some(&trip), Some("Lyon"), "2025/2025-08 Road trip/Lyon"),
        ];
        for (when, person, ev, place_name, expected) in cases {
            assert_eq!(place(when, person, ev, place_name), p(expected), "{:?} {:?}", when, person);
        }
    }

    #[test]
    fn tagged_name_adds_prefix_and_suffix_once() {
        assert_eq!(tagged_name("PXL_1.jpg", Some("A_"), None), "A_PXL_1.jpg");
        assert_eq!(tagged_name("A_PXL_1.jpg", Some("A_"), None), "A_PXL_1.jpg");
        assert_eq!(tagged_name("x.TS.mp4", Some("A_"), Some(" a")), "A_x.TS a.mp4");
        assert_eq!(tagged_name("A_x a.jpg", Some("A_"), Some(" a")), "A_x a.jpg");
        assert_eq!(tagged_name("noext", None, Some("_s")), "noext_s");
        assert_eq!(tagged_name("plain.jpg", None, None), "plain.jpg");
    }

    #[test]
    fn person_folder_is_recognized_only_for_known_people() {
        let known = |n: &str| n == "Alice";
        assert_eq!(person_folder_of(&p("2025/07/Alice/A_1.jpg"), known), Some("Alice".into()));
        assert_eq!(person_folder_of(&p("2025/07/Carol/C_1.jpg"), known), None);
        assert_eq!(person_folder_of(&p("2025/07/15/A_1.jpg"), known), None);
        assert_eq!(person_folder_of(&p("2025/2025-07 Mer/A_1.jpg"), known), None);
        assert_eq!(person_folder_of(&p("2025/13/Alice/A_1.jpg"), known), None);
        assert_eq!(person_folder_of(&p("old phone/Alice/2025/A_1.jpg"), known), None);
    }
}
