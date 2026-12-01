//! Private library profile (`sift.toml`).
//!
//! The profile lives at the root of the destination library, never in the
//! code repository. It lists the sources to import, the person each source
//! belongs to, an optional filename prefix/suffix and an optional filter,
//! plus an optional home position used by vacation detection.
//!
//! ```toml
//! [domicile]
//! lat = 48.85
//! lon = 2.35
//!
//! [[source]]
//! chemin   = "/mnt/phones/alice/Camera"
//! personne = "Alice"
//! prefixe  = "A_"
//! filtre   = "pixel"
//! ```

use serde::Deserialize;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// File name of the profile at the root of the destination.
pub const PROFILE_FILE: &str = "sift.toml";

/// Filter applied to a source before import.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceFilter {
    /// Keep only Google Pixel camera captures (PXL_/MVIMG_ name or EXIF)
    Pixel,
}

/// One source declared in the profile.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub path: PathBuf,
    pub person: String,
    pub prefix: Option<String>,
    pub suffix: Option<String>,
    pub filter: Option<SourceFilter>,
}

/// A loaded and validated library profile.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Profile {
    pub sources: Vec<Source>,
    /// Home position (lat, lon), used by `suggest-events`
    pub home: Option<(f64, f64)>,
}

/// Error raised while loading a profile.
#[derive(Debug)]
pub enum ProfileError {
    Io(std::io::Error),
    Syntax(String),
    /// Source number (1-based) and what is wrong with it
    InvalidSource(usize, String),
    InvalidHome(String),
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProfileError::Io(e) => write!(f, "cannot read profile: {}", e),
            ProfileError::Syntax(e) => write!(f, "invalid profile syntax: {}", e),
            ProfileError::InvalidSource(n, why) => write!(f, "profile source #{}: {}", n, why),
            ProfileError::InvalidHome(why) => write!(f, "profile [domicile]: {}", why),
        }
    }
}

impl std::error::Error for ProfileError {}

#[derive(Deserialize)]
struct RawProfile {
    domicile: Option<RawHome>,
    #[serde(default, rename = "source")]
    sources: Vec<RawSource>,
}

#[derive(Deserialize)]
struct RawHome {
    lat: Option<f64>,
    lon: Option<f64>,
}

#[derive(Deserialize)]
struct RawSource {
    chemin: Option<String>,
    personne: Option<String>,
    prefixe: Option<String>,
    suffixe: Option<String>,
    filtre: Option<String>,
}

impl Profile {
    /// Path of the profile file for a destination.
    pub fn path_for(destination: &Path) -> PathBuf {
        destination.join(PROFILE_FILE)
    }

    /// Loads the profile from the root of `destination`.
    ///
    /// A relative `chemin` is resolved from the library root, so one profile
    /// works whether the library is reached over the network or locally.
    pub fn load(destination: &Path) -> Result<Profile, ProfileError> {
        let text = fs::read_to_string(Self::path_for(destination)).map_err(ProfileError::Io)?;
        let mut profile = Self::parse(&text)?;
        for s in &mut profile.sources {
            if s.path.is_relative() {
                s.path = normalize(&destination.join(&s.path));
            }
        }
        Ok(profile)
    }

    /// Parses and validates a profile from its TOML text.
    pub fn parse(text: &str) -> Result<Profile, ProfileError> {
        let raw: RawProfile = toml::from_str(text).map_err(|e| ProfileError::Syntax(e.to_string()))?;

        let mut sources = Vec::new();
        for (i, s) in raw.sources.into_iter().enumerate() {
            let n = i + 1;
            let path = s
                .chemin
                .filter(|c| !c.trim().is_empty())
                .ok_or_else(|| ProfileError::InvalidSource(n, "missing `chemin`".into()))?;
            let person = s
                .personne
                .filter(|p| !p.trim().is_empty())
                .ok_or_else(|| ProfileError::InvalidSource(n, "missing `personne`".into()))?;
            if person.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
                return Err(ProfileError::InvalidSource(
                    n,
                    format!("`personne` = {:?} is not a valid folder name", person),
                ));
            }
            let filter = match s.filtre.as_deref() {
                None | Some("") => None,
                Some("pixel") => Some(SourceFilter::Pixel),
                Some(other) => {
                    return Err(ProfileError::InvalidSource(
                        n,
                        format!("unknown `filtre` = {:?} (expected \"pixel\")", other),
                    ));
                }
            };
            sources.push(Source {
                path: PathBuf::from(path),
                person,
                prefix: s.prefixe.filter(|p| !p.is_empty()),
                suffix: s.suffixe.filter(|p| !p.is_empty()),
                filter,
            });
        }

        let home = match raw.domicile {
            None => None,
            Some(RawHome { lat: Some(lat), lon: Some(lon) }) => {
                if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
                    return Err(ProfileError::InvalidHome("lat/lon out of range".into()));
                }
                Some((lat, lon))
            }
            Some(_) => return Err(ProfileError::InvalidHome("both `lat` and `lon` are required".into())),
        };

        Ok(Profile { sources, home })
    }

    /// Returns the person whose source uses `prefix`, if any.
    pub fn person_for_prefix(&self, file_name: &str) -> Option<&str> {
        self.sources
            .iter()
            .filter_map(|s| s.prefix.as_deref().map(|p| (p, s.person.as_str())))
            .filter(|(p, _)| file_name.starts_with(p))
            .max_by_key(|(p, _)| p.len())
            .map(|(_, person)| person)
    }

    /// Returns `true` if `name` is the person of at least one source.
    pub fn has_person(&self, name: &str) -> bool {
        self.sources.iter().any(|s| s.person == name)
    }

    /// Splits sources into those whose path exists and those missing.
    pub fn split_available(&self) -> (Vec<&Source>, Vec<&Source>) {
        self.sources.iter().partition(|s| s.path.is_dir())
    }

    /// Blake3 fingerprint of the profile file content (empty string if absent).
    pub fn fingerprint(destination: &Path) -> String {
        let content = fs::read(Self::path_for(destination)).unwrap_or_default();
        blake3::hash(&content).to_hex().to_string()
    }
}

/// Removes `.` and `..` components without touching the filesystem.
fn normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = r#"
[domicile]
lat = 45.0
lon = 5.0

[[source]]
chemin = "/phones/alice"
personne = "Alice"
prefixe = "A_"
filtre = "pixel"

[[source]]
chemin = "/phones/bob"
personne = "Bob"
prefixe = "B_"
suffixe = " b"
"#;

    #[test]
    fn valid_profile_loads_two_sources() {
        let p = Profile::parse(VALID).unwrap();
        assert_eq!(p.sources.len(), 2);
        assert_eq!(p.sources[0].person, "Alice");
        assert_eq!(p.sources[0].prefix.as_deref(), Some("A_"));
        assert_eq!(p.sources[0].filter, Some(SourceFilter::Pixel));
        assert_eq!(p.sources[1].suffix.as_deref(), Some(" b"));
        assert_eq!(p.sources[1].filter, None);
        assert_eq!(p.home, Some((45.0, 5.0)));
    }

    #[test]
    fn source_without_path_is_rejected_and_named() {
        let err = Profile::parse("[[source]]\npersonne = \"Alice\"\n").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("#1") && msg.contains("chemin"), "{}", msg);
    }

    #[test]
    fn source_without_person_is_rejected_and_named() {
        let text = "[[source]]\nchemin = \"/a\"\npersonne = \"A\"\n[[source]]\nchemin = \"/b\"\n";
        let msg = Profile::parse(text).unwrap_err().to_string();
        assert!(msg.contains("#2") && msg.contains("personne"), "{}", msg);
    }

    #[test]
    fn unknown_filter_is_rejected() {
        let text = "[[source]]\nchemin = \"/a\"\npersonne = \"A\"\nfiltre = \"canon\"\n";
        assert!(Profile::parse(text).unwrap_err().to_string().contains("filtre"));
    }

    #[test]
    fn invalid_person_folder_name_is_rejected() {
        let text = "[[source]]\nchemin = \"/a\"\npersonne = \"A/B\"\n";
        assert!(Profile::parse(text).is_err());
    }

    #[test]
    fn incomplete_home_is_rejected() {
        assert!(Profile::parse("[domicile]\nlat = 1.0\n").is_err());
    }

    #[test]
    fn person_for_prefix_picks_longest_match() {
        let p = Profile::parse(VALID).unwrap();
        assert_eq!(p.person_for_prefix("A_PXL_1.jpg"), Some("Alice"));
        assert_eq!(p.person_for_prefix("B_x.jpg"), Some("Bob"));
        assert_eq!(p.person_for_prefix("C_x.jpg"), None);
    }

    #[test]
    fn missing_source_path_is_reported_separately() {
        let dir = tempfile::tempdir().unwrap();
        let present = dir.path().join("present");
        std::fs::create_dir(&present).unwrap();
        let text = format!(
            "[[source]]\nchemin = {:?}\npersonne = \"A\"\n[[source]]\nchemin = {:?}\npersonne = \"B\"\n",
            present.to_string_lossy(),
            dir.path().join("absent").to_string_lossy()
        );
        let p = Profile::parse(&text).unwrap();
        let (ok, missing) = p.split_available();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].person, "A");
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].person, "B");
    }

    #[test]
    fn relative_path_is_resolved_from_the_library_whatever_the_mount() {
        let dir = tempfile::tempdir().unwrap();
        for mount in ["share-a", "share-b"] {
            let lib = dir.path().join(mount).join("Pictures");
            std::fs::create_dir_all(&lib).unwrap();
            std::fs::create_dir_all(dir.path().join(mount).join("Phone A")).unwrap();
            std::fs::write(
                lib.join(PROFILE_FILE),
                "[[source]]
chemin = \"../Phone A\"
personne = \"A\"
",
            )
            .unwrap();
            let p = Profile::load(&lib).unwrap();
            assert_eq!(p.sources[0].path, dir.path().join(mount).join("Phone A"));
            assert!(p.sources[0].path.is_dir());
        }
        // Same text, same fingerprint, from both mounts
        assert_eq!(
            Profile::fingerprint(&dir.path().join("share-a").join("Pictures")),
            Profile::fingerprint(&dir.path().join("share-b").join("Pictures"))
        );
    }

    #[test]
    fn load_from_destination_and_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(Profile::load(dir.path()), Err(ProfileError::Io(_))));
        std::fs::write(dir.path().join(PROFILE_FILE), VALID).unwrap();
        assert_eq!(Profile::load(dir.path()).unwrap().sources.len(), 2);
    }
}
