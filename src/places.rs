//! Place subfolders inside events.
//!
//! Geographic clustering only runs **inside a declared event**: outside
//! events, photos stay in their person (or day) folder with no place level.
//! Within one event:
//! - DBSCAN groups the geotagged photos; each group is named after the
//!   nearest GeoNames city of its centroid;
//! - a geotagged photo outside any group takes its nearest city;
//! - a photo or video without GPS takes the dominant place of the event's
//!   photos taken the same day, and stays at the event root otherwise;
//! - if the event covers fewer than two distinct places, no subfolder at all.

use chrono::NaiveDate;
use std::collections::{HashMap, HashSet};

use crate::clustering::{self, GeoNameEntry, GeoPoint};

/// Maximum distance (km) between points in the same geographic cluster.
pub const CLUSTER_EPS_KM: f64 = 1.0;
/// Minimum number of photos to form a geographic cluster.
pub const CLUSTER_MIN_POINTS: usize = 3;

/// What the place logic needs to know about one photo.
#[derive(Debug, Clone, Copy)]
pub struct PlaceInput {
    pub day: Option<NaiveDate>,
    pub gps: Option<(f64, f64)>,
}

/// Places for the photos of ONE event, in input order.
pub fn event_places(items: &[PlaceInput], geonames: &[GeoNameEntry]) -> Vec<Option<String>> {
    let mut places: Vec<Option<String>> = vec![None; items.len()];

    // dbscan requires `id` == position in `points`; `item_of` maps back to items
    let item_of: Vec<usize> = items.iter().enumerate().filter(|(_, it)| it.gps.is_some()).map(|(i, _)| i).collect();
    let points: Vec<GeoPoint> = item_of
        .iter()
        .enumerate()
        .map(|(pos, &i)| {
            let (lat, lon) = items[i].gps.expect("filtered on gps");
            GeoPoint { id: pos, latitude: lat, longitude: lon }
        })
        .collect();
    if points.is_empty() {
        return places;
    }

    let mut assigned = HashSet::new();
    // Sorted cluster ids: the same input always yields the same names
    let mut clusters: Vec<(usize, Vec<usize>)> =
        clustering::dbscan(&points, CLUSTER_EPS_KM, CLUSTER_MIN_POINTS).into_iter().collect();
    clusters.sort_by_key(|(id, _)| *id);
    for (_, members) in clusters {
        let n = members.len() as f64;
        let (lat, lon) = members.iter().fold((0.0, 0.0), |acc, &m| {
            (acc.0 + points[m].latitude, acc.1 + points[m].longitude)
        });
        let centroid = GeoPoint { id: 0, latitude: lat / n, longitude: lon / n };
        if let Some(name) = clustering::find_closest_location(&centroid, geonames) {
            for &m in &members {
                places[item_of[m]] = Some(name.clone());
                assigned.insert(m);
            }
        }
    }
    for pt in &points {
        if !assigned.contains(&pt.id) {
            places[item_of[pt.id]] = clustering::find_closest_location(pt, geonames);
        }
    }

    // Day-dominant place for photos and videos without GPS
    let mut per_day: HashMap<NaiveDate, HashMap<String, usize>> = HashMap::new();
    for (it, place) in items.iter().zip(&places) {
        if let (Some(day), Some(place)) = (it.day, place) {
            *per_day.entry(day).or_default().entry(place.clone()).or_default() += 1;
        }
    }
    let dominant: HashMap<NaiveDate, String> = per_day
        .into_iter()
        .filter_map(|(day, counts)| {
            // Ties broken by name so the result is stable
            counts
                .into_iter()
                .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
                .map(|(place, _)| (day, place))
        })
        .collect();
    for (it, place) in items.iter().zip(places.iter_mut()) {
        if place.is_none()
            && let Some(day) = it.day {
                *place = dominant.get(&day).cloned();
            }
    }

    let distinct: HashSet<&String> = places.iter().flatten().collect();
    if distinct.len() < 2 {
        return vec![None; items.len()];
    }
    places
}

/// Places for a batch of photos: `event_of[i]` is the event index of item
/// `i` (or `None` outside events). Items outside events never get a place.
pub fn places_by_event(
    items: &[PlaceInput],
    event_of: &[Option<usize>],
    with_clustering: bool,
) -> Vec<Option<String>> {
    let mut result: Vec<Option<String>> = vec![None; items.len()];
    if !with_clustering || event_of.iter().all(Option::is_none) {
        return result;
    }
    let geonames = crate::geonames::load_geonames();
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, ev) in event_of.iter().enumerate() {
        if let Some(ev) = ev {
            groups.entry(*ev).or_default().push(i);
        }
    }
    for members in groups.values() {
        let inputs: Vec<PlaceInput> = members.iter().map(|&i| items[i]).collect();
        for (&i, place) in members.iter().zip(event_places(&inputs, &geonames)) {
            result[i] = place;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geo() -> Vec<GeoNameEntry> {
        let e = |name: &str, lat: f64, lon: f64| GeoNameEntry {
            name: name.into(),
            latitude: lat,
            longitude: lon,
            population: 100_000,
        };
        vec![e("Lyon", 45.764, 4.835), e("Grenoble", 45.188, 5.724)]
    }

    fn day(d: u32) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(2025, 8, d)
    }

    fn at(d: u32, lat: f64, lon: f64) -> PlaceInput {
        PlaceInput { day: day(d), gps: Some((lat, lon)) }
    }

    fn no_gps(d: u32) -> PlaceInput {
        PlaceInput { day: day(d), gps: None }
    }

    #[test]
    fn two_places_give_subfolders_and_no_gps_inherits_day() {
        let items = vec![
            at(10, 45.764, 4.835), at(10, 45.765, 4.836), at(10, 45.763, 4.834),
            at(12, 45.188, 5.724), at(12, 45.189, 5.725), at(12, 45.187, 5.723),
            no_gps(12),
            no_gps(15),
        ];
        let places = event_places(&items, &geo());
        assert_eq!(places[0].as_deref(), Some("Lyon"));
        assert_eq!(places[3].as_deref(), Some("Grenoble"));
        assert_eq!(places[6].as_deref(), Some("Grenoble"), "no GPS takes the day's dominant place");
        assert_eq!(places[7], None, "no GPS and no place that day: event root");
    }

    #[test]
    fn photos_without_gps_before_geotagged_ones_do_not_break_clustering() {
        // Regression: dbscan indexes points by id; ids must be positions in the point list
        let mut items = vec![no_gps(9); 40];
        items.extend([
            at(10, 45.764, 4.835), at(10, 45.765, 4.836), at(10, 45.763, 4.834),
            at(12, 45.188, 5.724), at(12, 45.189, 5.725), at(12, 45.187, 5.723),
        ]);
        items.push(no_gps(12));
        let places = event_places(&items, &geo());
        assert_eq!(places[40].as_deref(), Some("Lyon"));
        assert_eq!(places[43].as_deref(), Some("Grenoble"));
        assert_eq!(places[46].as_deref(), Some("Grenoble"));
        assert_eq!(places[0], None);
    }

    #[test]
    fn single_place_gives_no_subfolder() {
        let items = vec![at(10, 45.764, 4.835), at(10, 45.765, 4.836), at(11, 45.763, 4.834), no_gps(10)];
        assert!(event_places(&items, &geo()).iter().all(Option::is_none));
    }

    #[test]
    fn isolated_point_takes_nearest_city() {
        let items = vec![
            at(10, 45.764, 4.835), at(10, 45.765, 4.836), at(10, 45.763, 4.834),
            at(11, 45.30, 5.60), // alone, near Grenoble
        ];
        let places = event_places(&items, &geo());
        assert_eq!(places[3].as_deref(), Some("Grenoble"));
    }

    #[test]
    fn outside_events_or_without_flag_no_place() {
        let items = vec![at(10, 45.764, 4.835), at(12, 45.188, 5.724)];
        assert_eq!(places_by_event(&items, &[None, None], true), vec![None, None]);
        assert_eq!(places_by_event(&items, &[Some(0), Some(0)], false), vec![None, None]);
    }

    #[test]
    fn same_input_same_names() {
        let items = vec![
            at(10, 45.764, 4.835), at(10, 45.765, 4.836), at(10, 45.763, 4.834),
            at(12, 45.188, 5.724), at(12, 45.189, 5.725), at(12, 45.187, 5.723),
        ];
        assert_eq!(event_places(&items, &geo()), event_places(&items, &geo()));
    }
}
