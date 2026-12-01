//! Sift - High-performance photo organization utility for network storage
//!
//! Sift is a Rust-based CLI tool for organizing massive photo libraries on network
//! storage (SMB/NFS) with minimal dependencies and maximum performance.
//!
//! # Features
//!
//! - **Blake3 Hashing**: Fast, parallelized file hashing for duplicate detection
//! - **Local Index**: Persistent indexing for idempotent operations
//! - **Date Extraction**: Automatic date extraction from file metadata
//! - **Chronological Organization**: Automatic folder hierarchy (YYYY/MM/DD/)
//! - **Geographic Clustering**: DBSCAN-based spatial clustering with reverse geocoding
//! - **Network Optimization**: Buffered I/O and exponential backoff retry logic
//! - **Full CLI**: Comprehensive command-line interface with multiple operations
//!
//! # Architecture
//!
//! The application is organized into functional modules:
//!
//! - `hash`: Blake3 hashing engine with parallelization
//! - `index`: Persistent deduplication index
//! - `metadata`: Date extraction from file metadata
//! - `organization`: Folder structure management
//! - `clustering`: Geographic clustering with reverse geocoding
//! - `geonames`: Embedded location database
//! - `network_io`: Network-optimized I/O operations
//! - `cli`: Command-line argument parsing
//!
//! # Examples
//!
//! ```bash
//! # Organize photos with automatic clustering
//! sift organize /source/photos /destination/organized --with-clustering
//!
//! # Hash a single file
//! sift hash /photos/image.jpg
//!
//! # Hash an entire directory in parallel
//! sift hash /photos --recursive
//!
//! # View index contents
//! sift index my_index.bin --limit 20
//!
//! # Benchmark network performance
//! sift benchmark /mnt/network/share --size-mb 500
//! ```

pub mod error;
pub mod hash;
pub mod index;
pub mod metadata;
pub mod organization;
pub mod clustering;
pub mod geonames;
pub mod network_io;
pub mod cli;
pub mod organize;
pub mod profile;
pub mod events;
pub mod placement;
pub mod library;
pub mod journal;
pub mod places;
pub mod import;
pub mod bench;
pub mod bootstrap;
pub mod suggest;

use std::error::Error;
use std::path::PathBuf;
use cli::{Cli, Commands};
use organize::{OrganizeContext, Orchestrator};

fn main() -> Result<(), Box<dyn Error>> {
    let cli = Cli::parse_args();

    if cli.verbose {
        eprintln!("Sift v0.1.0 - Photo organization utility");
    }

    match cli.command {
        Commands::Organize {
            source,
            destination,
            with_clustering,
            jobs,
            index,
            dry_run,
            pixel_only,
            prefix,
            suffix,
        } => {
            let ctx = OrganizeContext::new(
                source,
                destination,
                with_clustering,
                jobs,
                index,
                dry_run,
                pixel_only,
                prefix,
                suffix,
            );
            let mut orchestrator = Orchestrator::new(ctx);
            orchestrator.run()?;
        }

        Commands::Import { destination, dry_run, with_clustering, jobs, sans_bench } => {
            let opts = import::ImportOptions {
                destination,
                dry_run,
                with_clustering,
                jobs,
                skip_bench: sans_bench,
            };
            import::run(&opts)?;
        }

        Commands::IndexExisting { destination, jobs, sans_bench } => {
            bootstrap::run(&destination, jobs, sans_bench)?;
        }

        Commands::Undo { journal } => {
            let root = journal::root_of(&journal)?;
            let index_path = root.join(library::INDEX_FILE);
            let mut idx = import::load_index(&root)?;
            let report = journal::undo(&journal, &mut idx)?;
            idx.save_to_file(&index_path)?;
            eprintln!(
                "Undo: {} restored, {} never moved, {} left in place",
                report.restored,
                report.not_moved,
                report.left.len()
            );
        }

        Commands::Bench { destination, sample, sans_ecriture } => {
            bench::run(&destination, sample, !sans_ecriture)?;
        }

        Commands::SuggestEvents { destination, distance_km } => {
            suggest::run(&destination, distance_km)?;
        }

        Commands::Hash { path, recursive } => {
            if path.is_file() {
                match hash::hash_file(&path) {
                    Ok(h) => println!("{}: {}", path.display(), h.to_hex()),
                    Err(e) => eprintln!("Error hashing {}: {}", path.display(), e),
                }
            } else if path.is_dir() {
                let mut files = Vec::new();
                if recursive {
                    for entry in walkdir::WalkDir::new(&path).into_iter().filter_map(|e| e.ok()) {
                        if entry.file_type().is_file() {
                            files.push(entry.path().to_path_buf());
                        }
                    }
                } else {
                    for entry in std::fs::read_dir(&path)? {
                        let entry = entry?;
                        if entry.path().is_file() {
                            files.push(entry.path());
                        }
                    }
                }

                let results = hash::hash_files_parallel(files);
                for (file_path, h) in results {
                    println!("{}: {}", file_path, h.to_hex());
                }
            } else {
                eprintln!("Path not found: {}", path.display());
            }
        }

        Commands::Index { path, limit } => {
            match index::Index::load_from_file(&path) {
                Ok(idx) => {
                    println!(
                        "Index loaded from {:?}: {} known files, {} legacy hash entries",
                        path,
                        idx.stamps_len(),
                        idx.len()
                    );
                    for (i, entry) in idx.entries().enumerate() {
                        if i >= limit {
                            break;
                        }
                        println!("{}: {}", entry.hash, entry.file_path);
                    }
                }
                Err(e) => eprintln!("Error loading index {:?}: {}", path, e),
            }
        }

        Commands::Cluster { source, details } => {
            use rayon::prelude::*;
            eprintln!("Scanning for photos in {:?}...", source);
            let photo_extensions = organize::Orchestrator::PHOTO_EXTENSIONS;
            let mut photo_paths = Vec::new();

            for entry in walkdir::WalkDir::new(&source).into_iter().filter_map(|e| e.ok()) {
                if entry.file_type().is_file() {
                    let path = entry.path();
                    if let Some(ext) = path.extension() {
                        let ext_lower = ext.to_string_lossy().to_lowercase();
                        if photo_extensions.contains(&ext_lower.as_str()) {
                            photo_paths.push(path.to_path_buf());
                        }
                    }
                }
            }

            eprintln!("Checking EXIF GPS in {} photos...", photo_paths.len());
            let results: Vec<(PathBuf, Option<(f64, f64)>)> = photo_paths
                .into_par_iter()
                .map(|p| {
                    let gps = metadata::extract_exif_quick(&p, true).gps;
                    (p, gps)
                })
                .collect();

            let mut points = Vec::new();
            let mut paths = Vec::new();
            for (p, gps) in results {
                if let Some((lat, lon)) = gps {
                    points.push(clustering::GeoPoint {
                        id: points.len(),
                        latitude: lat,
                        longitude: lon,
                    });
                    paths.push(p);
                }
            }

            if points.is_empty() {
                println!("No photos with GPS coordinates found in {:?}", source);
                return Ok(());
            }

            let clusters = clustering::dbscan(&points, 1.0, 3);
            let geonames = geonames::load_geonames();

            println!("Found {} clusters in {}", clusters.len(), source.display());

            for (id, cluster_points) in clusters {
                let first_point_id = cluster_points[0];
                let first_point = &points[first_point_id];
                let location_name = clustering::find_closest_location(first_point, &geonames)
                    .unwrap_or_else(|| "Unknown Location".to_string());

                println!("Cluster {}: {} ({} photos)", id, location_name, cluster_points.len());
                if details {
                    for &p_id in &cluster_points {
                        println!("  - {:?}", paths[p_id]);
                    }
                }
            }
        }

        Commands::Benchmark {
            path,
            size_mb,
            iterations,
        } => {
            use std::io::Write;
            use std::time::Instant;

            println!("Benchmarking performance on: {:?}", path);
            let test_file = path.join(".sift_benchmark.tmp");

            // Non-zero pattern: an all-zeros file can be stored sparse or
            // compressed by the filesystem, which skews the measurement
            let data: Vec<u8> = (0..size_mb * 1024 * 1024)
                .map(|i| (i % 251) as u8)
                .collect();

            // Run inside a closure so the temp file is removed even on error
            let bench_result = (|| -> std::io::Result<()> {
                print!("Creating {} MB test file... ", size_mb);
                std::io::stdout().flush()?;
                std::fs::write(&test_file, &data)?;
                println!("Done.");

                let mut total_duration = std::time::Duration::default();

                for i in 1..=iterations {
                    print!("Iteration {}/{}... ", i, iterations);
                    std::io::stdout().flush()?;
                    let start = Instant::now();
                    let _read_data = network_io::buffered_read_file(&test_file)?;
                    let duration = start.elapsed();
                    total_duration += duration;
                    println!("{:?}", duration);
                }

                let avg_duration = total_duration / iterations as u32;
                let throughput = (size_mb as f64) / avg_duration.as_secs_f64();

                println!("\nBenchmark Results:");
                println!("  Average Duration: {:?}", avg_duration);
                println!("  Throughput: {:.2} MB/s", throughput);
                println!("  Note: repeated reads may be served from the OS cache;");
                println!("  treat results as an upper bound for network throughput.");
                Ok(())
            })();

            if test_file.exists() {
                let _ = std::fs::remove_file(&test_file);
            }
            bench_result?;
        }
    }

    Ok(())
}
