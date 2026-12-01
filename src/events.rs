//! Declared events (`evenements.toml`).
//!
//! An event is a named period (holidays, a precise occasion) during which the
//! photos of every person are filed together in `YYYY/YYYY-MM <Name>/`.
//! Events are only ever declared by a human; `sift suggest-events` merely
//! prints candidate entries.
//!
//! ```toml
//! [[evenement]]
//! nom = "Seaside holidays"
//! du  = 2025-07-12
//! au  = 2025-07-26
//! marge_heures = 6     # optional
//! ```

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime};
use serde::Deserialize;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// File name of the event list at the root of the destination.
pub const EVENTS_FILE: &str = "evenements.toml";

/// One declared event.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub name: String,
    /// First day, inclusive
    pub start: NaiveDate,
    /// Last day, inclusive
    pub end: NaiveDate,
    /// Tolerance before the first day and after the last day (time zones)
    pub margin_hours: u32,
}

impl Event {
    /// Returns `true` if `dt` falls in the event's days (without margin).
    pub fn contains_strict(&self, dt: NaiveDateTime) -> bool {
        let d = dt.date();
        d >= self.start && d <= self.end
    }

    /// Returns `true` if `dt` falls in the event, margin included.
    pub fn contains(&self, dt: NaiveDateTime) -> bool {
        let margin = Duration::hours(self.margin_hours as i64);
        let from = self.start.and_time(NaiveTime::MIN) - margin;
        let to = (self.end + Duration::days(1)).and_time(NaiveTime::MIN) + margin;
        dt >= from && dt < to
    }

    /// Folder of the event, relative to the library root: `YYYY/YYYY-MM <Name>`.
    pub fn folder(&self) -> PathBuf {
        PathBuf::from(format!("{}", self.start.year())).join(format!(
            "{}-{:02} {}",
            self.start.year(),
            self.start.month(),
            sanitize_event_name(&self.name)
        ))
    }
}

/// Removes characters that are illegal in folder names; spaces are kept.
pub fn sanitize_event_name(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c => c,
        })
        .collect::<String>()
        .trim()
        .trim_end_matches('.')
        .to_string()
}

/// The validated list of declared events.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Events {
    pub list: Vec<Event>,
}

/// Error raised while loading the event list.
#[derive(Debug)]
pub enum EventsError {
    Io(std::io::Error),
    Syntax(String),
    /// Entry number (1-based) and what is wrong with it
    InvalidEntry(usize, String),
    /// Names of two overlapping entries
    Overlap(String, String),
}

impl fmt::Display for EventsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EventsError::Io(e) => write!(f, "cannot read {}: {}", EVENTS_FILE, e),
            EventsError::Syntax(e) => write!(f, "invalid {} syntax: {}", EVENTS_FILE, e),
            EventsError::InvalidEntry(n, why) => write!(f, "{} entry #{}: {}", EVENTS_FILE, n, why),
            EventsError::Overlap(a, b) => {
                write!(f, "{}: events {:?} and {:?} overlap", EVENTS_FILE, a, b)
            }
        }
    }
}

impl std::error::Error for EventsError {}

#[derive(Deserialize)]
struct RawEvents {
    #[serde(default, rename = "evenement")]
    events: Vec<RawEvent>,
}

#[derive(Deserialize)]
struct RawEvent {
    nom: Option<String>,
    du: Option<toml::value::Datetime>,
    au: Option<toml::value::Datetime>,
    marge_heures: Option<u32>,
}

fn toml_date(value: Option<toml::value::Datetime>) -> Option<NaiveDate> {
    let d = value?.date?;
    NaiveDate::from_ymd_opt(d.year as i32, d.month as u32, d.day as u32)
}

impl Events {
    /// Path of the event file for a destination.
    pub fn path_for(destination: &Path) -> PathBuf {
        destination.join(EVENTS_FILE)
    }

    /// Loads events from the root of `destination`. A missing file means no event.
    pub fn load(destination: &Path) -> Result<Events, EventsError> {
        let path = Self::path_for(destination);
        if !path.exists() {
            return Ok(Events::default());
        }
        let text = fs::read_to_string(path).map_err(EventsError::Io)?;
        Self::parse(&text)
    }

    /// Parses and validates the event list.
    pub fn parse(text: &str) -> Result<Events, EventsError> {
        let raw: RawEvents = toml::from_str(text).map_err(|e| EventsError::Syntax(e.to_string()))?;
        let mut list = Vec::new();
        for (i, e) in raw.events.into_iter().enumerate() {
            let n = i + 1;
            let name = e
                .nom
                .filter(|s| !sanitize_event_name(s).is_empty())
                .ok_or_else(|| EventsError::InvalidEntry(n, "missing `nom`".into()))?;
            let start = toml_date(e.du)
                .ok_or_else(|| EventsError::InvalidEntry(n, format!("{:?}: missing or invalid `du`", name)))?;
            let end = toml_date(e.au)
                .ok_or_else(|| EventsError::InvalidEntry(n, format!("{:?}: missing or invalid `au`", name)))?;
            if end < start {
                return Err(EventsError::InvalidEntry(
                    n,
                    format!("{:?}: `au` ({}) is before `du` ({})", name, end, start),
                ));
            }
            list.push(Event { name, start, end, margin_hours: e.marge_heures.unwrap_or(0) });
        }

        for (i, a) in list.iter().enumerate() {
            for b in &list[i + 1..] {
                if a.start <= b.end && b.start <= a.end {
                    return Err(EventsError::Overlap(a.name.clone(), b.name.clone()));
                }
            }
        }
        list.sort_by_key(|e| e.start);
        Ok(Events { list })
    }

    /// Finds the event a capture time belongs to.
    ///
    /// An event whose days contain the date wins over one that only matches
    /// through its margin.
    pub fn find(&self, dt: NaiveDateTime) -> Option<&Event> {
        self.list
            .iter()
            .find(|e| e.contains_strict(dt))
            .or_else(|| self.list.iter().find(|e| e.contains(dt)))
    }

    /// Returns `true` if a period overlaps an existing event.
    pub fn overlaps(&self, start: NaiveDate, end: NaiveDate) -> bool {
        self.list.iter().any(|e| e.start <= end && start <= e.end)
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
    }

    #[test]
    fn valid_file_declares_inclusive_period() {
        let ev = Events::parse("[[evenement]]\nnom = \"Vacances mer\"\ndu = 2025-07-12\nau = 2025-07-26\n").unwrap();
        assert_eq!(ev.list.len(), 1);
        let e = &ev.list[0];
        assert!(e.contains(dt("2025-07-12 00:00")));
        assert!(e.contains(dt("2025-07-26 23:59")));
        assert!(!e.contains(dt("2025-07-27 00:00")));
        assert!(!e.contains(dt("2025-07-11 23:59")));
        assert_eq!(e.folder(), PathBuf::from("2025").join("2025-07 Vacances mer"));
    }

    #[test]
    fn margin_extends_both_ends() {
        let ev = Events::parse(
            "[[evenement]]\nnom = \"Mer\"\ndu = 2025-07-12\nau = 2025-07-26\nmarge_heures = 6\n",
        )
        .unwrap();
        assert!(ev.find(dt("2025-07-27 03:00")).is_some());
        assert!(ev.find(dt("2025-07-27 06:00")).is_none());
        assert!(ev.find(dt("2025-07-11 19:00")).is_some());
    }

    #[test]
    fn overlapping_entries_are_rejected_with_both_names() {
        let text = "[[evenement]]\nnom = \"A\"\ndu = 2025-07-01\nau = 2025-07-10\n\
                    [[evenement]]\nnom = \"B\"\ndu = 2025-07-10\nau = 2025-07-12\n";
        let msg = Events::parse(text).unwrap_err().to_string();
        assert!(msg.contains("\"A\"") && msg.contains("\"B\""), "{}", msg);
    }

    #[test]
    fn incomplete_or_reversed_entries_are_rejected() {
        assert!(Events::parse("[[evenement]]\ndu = 2025-07-01\nau = 2025-07-10\n").is_err());
        assert!(Events::parse("[[evenement]]\nnom = \"A\"\nau = 2025-07-10\n").is_err());
        assert!(Events::parse("[[evenement]]\nnom = \"A\"\ndu = 2025-07-01\n").is_err());
        let msg = Events::parse("[[evenement]]\nnom = \"A\"\ndu = 2025-07-10\nau = 2025-07-01\n")
            .unwrap_err()
            .to_string();
        assert!(msg.contains("#1"), "{}", msg);
    }

    #[test]
    fn missing_file_means_no_event() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Events::load(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn strict_match_wins_over_margin_match() {
        let text = "[[evenement]]\nnom = \"A\"\ndu = 2025-07-01\nau = 2025-07-10\nmarge_heures = 12\n\
                    [[evenement]]\nnom = \"B\"\ndu = 2025-07-11\nau = 2025-07-12\n";
        let ev = Events::parse(text).unwrap();
        assert_eq!(ev.find(dt("2025-07-11 02:00")).unwrap().name, "B");
        assert_eq!(ev.find(dt("2025-07-10 23:00")).unwrap().name, "A");
    }

    #[test]
    fn illegal_characters_are_removed_from_folder_name() {
        assert_eq!(sanitize_event_name("Road trip: Alpes/Jura "), "Road trip_ Alpes_Jura");
    }
}
