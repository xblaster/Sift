//! GeoNames database for offline reverse geocoding.
//!
//! This module provides an embedded database of over 34,000 cities worldwide
//! (cities with population > 15,000 from GeoNames cities15000), enabling
//! accurate offline reverse geocoding without external API calls.

use crate::clustering::GeoNameEntry;

const CITIES15000_DATA: &str = include_str!("data/cities15000.txt");

/// Returns the embedded list of 34,000+ GeoNames entries for reverse geocoding.
pub fn load_geonames() -> Vec<GeoNameEntry> {
    load_geonames_from_str(CITIES15000_DATA)
}

/// Loads GeoNames entries from a string containing tab-separated values.
pub fn load_geonames_from_str(data: &str) -> Vec<GeoNameEntry> {
    data.lines()
        .filter_map(parse_geonames_line)
        .collect()
}

/// Loads GeoNames entries from an external file path.
pub fn load_geonames_from_file<P: AsRef<std::path::Path>>(path: P) -> std::io::Result<Vec<GeoNameEntry>> {
    let content = std::fs::read_to_string(path)?;
    Ok(load_geonames_from_str(&content))
}

/// Parses a single line from the GeoNames cities1000/cities15000 tab-separated file format.
///
/// Format: `geonameid\tname\tasciiname\talternatenames\tlatitude\tlongitude\t...\tpopulation`
pub fn parse_geonames_line(line: &str) -> Option<GeoNameEntry> {
    let mut parts = line.split('\t');
    let _id = parts.next()?;
    let name = parts.next()?.to_string();
    if name.is_empty() {
        return None;
    }
    let _ascii_name = parts.next()?;
    let _alt_names = parts.next()?;
    let latitude = parts.next()?.parse::<f64>().ok()?;
    let longitude = parts.next()?.parse::<f64>().ok()?;

    if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
        return None;
    }

    // Population is column index 14 (skip 8 intermediate columns)
    let population = parts
        .nth(8)
        .and_then(|p| p.parse::<u32>().ok())
        .unwrap_or(0);

    Some(GeoNameEntry {
        name,
        latitude,
        longitude,
        population,
    })
}



#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_load_geonames_not_empty() {
        let locations = load_geonames();
        assert!(!locations.is_empty());
    }

    #[test]
    fn test_load_geonames_contains_major_cities() {
        let locations = load_geonames();
        assert!(locations.iter().any(|l| l.name == "Paris"));
        assert!(locations.iter().any(|l| l.name == "Nice"));
        assert!(locations.iter().any(|l| l.name == "Tokyo"));
        assert!(locations.iter().any(|l| l.name == "New York City"));
        assert!(locations.iter().any(|l| l.name == "London"));
        assert!(locations.iter().any(|l| l.name == "Berlin"));
    }

    #[test]
    fn test_load_geonames_has_coordinates() {
        let locations = load_geonames();
        for location in locations {
            // Latitude should be between -90 and 90
            assert!(location.latitude >= -90.0 && location.latitude <= 90.0);
            // Longitude should be between -180 and 180
            assert!(location.longitude >= -180.0 && location.longitude <= 180.0);
        }
    }

    #[test]
    fn test_load_geonames_population_reasonable() {
        let locations = load_geonames();
        for location in locations {
            // Population should be non-negative and reasonable
            assert!(location.population >= 0);
            assert!(location.population < 100_000_000); // Less than 100 million
        }
    }

    #[test]
    fn test_parse_geonames_line_valid() {
        let line = "2988507\tParis\tParis\tParis city\t48.85341\t2.3488\t\t\t\t\t\t\t\t\t2161000\t";
        let entry = parse_geonames_line(line);
        assert!(entry.is_some());
        let e = entry.unwrap();
        assert_eq!(e.name, "Paris");
        assert_eq!(e.population, 2161000);
        assert_eq!(e.latitude, 48.85341);
        assert_eq!(e.longitude, 2.3488);
    }

    #[test]
    fn test_parse_geonames_line_missing_population() {
        let line = "2988507\tParis\tParis\tParis city\t48.85341\t2.3488\t\t\t\t\t\t\t\t\t\t";
        let entry = parse_geonames_line(line);
        assert!(entry.is_some());
        let e = entry.unwrap();
        assert_eq!(e.name, "Paris");
        assert_eq!(e.population, 0); // Should default to 0
    }

    #[test]
    fn test_parse_geonames_line_invalid_latitude() {
        let line = "2988507\tParis\tParis\tParis city\tinvalid\t2.3488\t\t\t\t\t\t\t\t\t2161000\t";
        let entry = parse_geonames_line(line);
        assert!(entry.is_none());
    }

    #[test]
    fn test_parse_geonames_line_invalid_longitude() {
        let line = "2988507\tParis\tParis\tParis city\t48.85341\tinvalid\t\t\t\t\t\t\t\t\t2161000\t";
        let entry = parse_geonames_line(line);
        assert!(entry.is_none());
    }

    #[test]
    fn test_parse_geonames_line_too_short() {
        let line = "2988507\tParis\tParis";
        let entry = parse_geonames_line(line);
        assert!(entry.is_none());
    }

    #[test]
    fn test_parse_geonames_line_empty() {
        let line = "";
        let entry = parse_geonames_line(line);
        assert!(entry.is_none());
    }

    #[test]
    fn test_parse_geonames_line_zero_population() {
        let line = "123\tTestCity\tTestCity\t\t10.0\t20.0\t\t\t\t\t\t\t\t\t0\t";
        let entry = parse_geonames_line(line);
        assert!(entry.is_some());
        assert_eq!(entry.unwrap().population, 0);
    }

    #[test]
    fn test_load_geonames_all_have_names() {
        let locations = load_geonames();
        for location in locations {
            assert!(!location.name.is_empty());
        }
    }
}
