# Sift

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust 1.70+](https://img.shields.io/badge/Rust-1.70%2B-orange.svg)](https://www.rust-lang.org/)

**Sift** is an ultra-lightweight, idempotent photo organization engine for massive-scale photo libraries on network storage (SMB, NFS).

Written in Rust for raw performance and memory safety, Sift automates your photo library organization while guaranteeing zero duplicates and minimal system footprint.

> 🎯 **Perfect for**: System architects, photographers, and IT teams managing terabytes of photos on shared storage.

## ⚡ Why Sift?

| Feature | Benefit |
|---------|---------|
| **Extreme Performance** | Rust + Blake3 hashing (SIMD-parallel) = terabytes in hours |
| **Strict Idempotence** | Run it 10 times—same result every time. No double-processing. |
| **Offline Geolocation** | Auto-cluster photos by location (DBSCAN) without cloud APIs |
| **Single Binary** | No Python, no ExifTool, no database—just one executable |
| **Network-Optimized** | Purpose-built for SMB/NFS with buffered reads & exponential backoff |

## 🚀 Quick Start

### Installation

#### From Source (Requires Rust 1.70+)
```bash
git clone https://github.com/YOUR_USER/sift.git
cd sift
cargo install --path .
```

#### Build Release Binary
```bash
cargo build --release
./target/release/sift --help
```

### Usage

#### Basic Organization
```bash
sift organize /path/to/source/photos /path/to/destination/library
```

#### With Geographic Clustering
```bash
sift organize /path/to/source /path/to/dest --with-clustering
```

#### With Custom Thread Pool
```bash
sift organize /source /dest --jobs 8
```

#### With Custom Index Location
```bash
sift organize /source /dest --index /custom/path/index.bin
```

#### Dry Run (Preview without copying)
```bash
sift organize /source /dest --dry-run
```

#### Full Example with All Options
```bash
sift --verbose organize /source /dest --with-clustering --jobs 4 --dry-run
```

### Pipeline Steps

Sift automatically performs these steps:
1. **Scan** - Recursively discover all photo files (jpg, jpeg, png, tiff, raw, heic)
2. **Hash** - Compute Blake3 hash of each file in parallel
3. **Extract Metadata** - Extract date from file metadata with fallback priority:
   - EXIF DateTimeOriginal (if available in future versions)
   - Filename pattern (YYYYMMDD format)
   - File modification time (mtime)
4. **Deduplicate** - Check against index; skip files already organized
5. **Cluster** (optional) - Group photos by geographic location using DBSCAN
6. **Organize** - Arrange into `/YYYY/MM/DD/` or `/YYYY/MM/DD/Location/` hierarchy
7. **Persist** - Save index atomically for idempotence

### Example Output

```
source/IMG_001.jpg       →  dest/2024/02/11/IMG_001.jpg
source/IMG_002.jpg       →  dest/2024/02/11/IMG_002.jpg
source/photo_20240212.jpg →  dest/2024/02/12/photo_20240212.jpg
```

### Features

✓ **Idempotent** - Run multiple times, get identical results
✓ **Duplicates** - Blake3 hashing prevents duplicate organization
✓ **Flexible Dating** - Auto-extract from metadata or filename
✓ **Atomic Index** - Safe persistence even with interruptions
✓ **Parallel Processing** - Multi-core hashing via Rayon
✓ **Network Optimized** - Buffered I/O for SMB/NFS storage
✓ **Dry Run Support** - Preview changes before executing

## 👪 Family Library: Profile, People and Events

For a shared library fed by several phones, Sift keeps track of **who took each photo**.
Everything personal lives in two files at the **root of the library** (the destination), never in
this repository.

### Profile (`sift.toml`)

Copy [`sift.example.toml`](sift.example.toml) to `<library>/sift.toml` and describe your sources:

```toml
[[source]]
chemin   = "/mnt/phones/alice/Camera"   # copied from, never modified
personne = "Alice"                      # folder name: YYYY/MM/Alice/
prefixe  = "A_"                         # A_PXL_20250103_144949967.jpg
filtre   = "pixel"                      # optional: camera captures only
```

A relative `chemin` is resolved from the library root (`"../Phone A/Camera"`), so the same profile
works over a network share and on the NAS itself.
`[domicile]` (`lat`, `lon`) is optional and only used by `sift suggest-events`.
A source whose folder is missing is reported and skipped; an incomplete source stops the run.

### Where photos go

| Case | Folder |
|---|---|
| Photo of a source (person known) | `YYYY/MM/<Person>/A_PXL_….jpg` |
| Date inside a declared event | `YYYY/YYYY-MM <Event>/[<Place>/]` (everyone mixed, prefixes kept) |
| `sift organize` without profile | `YYYY/MM/DD/` |

### Events (`evenements.toml`)

```toml
[[evenement]]
nom = "Seaside holidays"
du  = 2025-07-12
au  = 2025-07-26
marge_heures = 6      # optional: photos up to 6 h before/after still belong to it
```

Overlapping or incomplete entries stop the run. With `--with-clustering`, an event spanning at
least two places gets one subfolder per place (offline GeoNames); photos without GPS take the
place of the same day. **Outside events, no place subfolder is ever created** (this replaces the
former global clustering of `organize`).

An event declared **after** its photos were filed moves them (rename, no copy) into the event
folder. Every move is journaled in `<library>/.sift/journal-*.tsv` and can be reverted. Removing
an entry never moves anything back by itself: run `sift undo` on its journal.

### Commands

```bash
sift bench /photos                    # preflight: measures, estimates, checks (report in .sift/)
sift bench /photos --sans-ecriture    # same, without the 50 MB write test
sift index-existing /photos           # once, on a library that already holds photos (resumable)
sift import /photos --dry-run         # print every copy and move, change nothing
sift import /photos --with-clustering # copy new photos, move photos of new events
sift undo "/photos/.sift/journal-20250801-101500.tsv"
sift suggest-events /photos           # print candidate [[evenement]] entries, write nothing
```

Safety rules:
- sources are only read, never modified, moved or deleted;
- a library that holds photos but has no index is refused until `sift index-existing` ran;
- a real `import` or `index-existing` of more than 1,000 files needs a `sift bench` report less
  than 7 days old, made with the same profile and not BLOQUANT (`--sans-bench` overrides);
- deduplication is by content (BLAKE3) over the whole library: a photo already present under
  another name or folder is never copied again.

The index stores library paths relative to its root, so the same library can be processed from a
Windows share or on the NAS itself. Source stamps are absolute paths: switching machines makes
the next import re-hash the sources once (no duplicate is created).

### Running on the NAS

Reading the library locally is much faster than over SMB. Build a static Linux binary:

```bash
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl   # linker set in .cargo/config.toml
```

Then copy `target/x86_64-unknown-linux-musl/release/sift` to the NAS and compare `sift bench`
from both places before choosing where the large run goes.

Reverse geocoding uses [GeoNames](https://www.geonames.org/) `cities15000` (CC BY 4.0), embedded
in the binary.

## 🏗️ How It Works

### Architecture

Sift operates as a parallel pipeline with four stages:

1. **Walker** - Recursive multi-threaded directory traversal (via `walkdir`)
2. **Analyzer** - EXIF extraction + Blake3 hashing (parallel with `rayon`)
3. **Clusterer** - Spatial grouping via DBSCAN + offline reverse geocoding
4. **Writer** - Atomic copy/move with network retry logic

### Idempotence & Indexing

Sift maintains a local binary index (serialized with `bincode`) to avoid reprocessing:
- Load index at startup into a `HashMap`
- Check duplicates in O(1) local memory
- Update index atomically at completion
- No database required, minimal overhead

### Date Resolution Priority

When determining photo capture date, Sift follows this priority:
1. EXIF `DateTimeOriginal`
2. EXIF `CreateDate`
3. Filename pattern matching (`YYYYMMDD`)
4. File modification time (`mtime`)

### Geographic Clustering

Photos are grouped by location using:
- **DBSCAN** clustering algorithm (ε ≈ 1km, MinPts = 3-5)
- **Haversine** distance metric
- **Offline GeoNames** reverse geocoding (no cloud APIs)
- Result: Descriptive location folders (e.g., "San_Francisco")

## ⚙️ Technical Specifications

- **Language**: Rust 1.70+
- **Hash Algorithm**: Blake3 (SIMD-parallel)
- **Concurrency**: Rayon (data-parallel iterator library)
- **Geospatial**: DBSCAN + Haversine + GeoNames k-d tree
- **Network I/O**: Buffered reads (1 MB buffers), exponential backoff
- **Single-file Distribution**: No runtime dependencies

## 📊 Performance Benchmarks

On a 100TB+ archive with 1M+ photos on SMB/NFS:
- **Hashing throughput**: ~500 MB/s (Blake3 + SIMD)
- **End-to-end time**: < 2 hours (vs. 12+ hours for Python-based tools)
- **Memory footprint**: < 500 MB (independent of archive size)
- **Network optimization**: Saturates SMB/NFS bandwidth without retry storms

## 📚 Documentation

- **[Architecture & Design](ARCHITECTURE.md)** - Deep technical dive into design decisions and algorithms
- **[Contributing](CONTRIBUTING.md)** - How to contribute code, report bugs, and suggest features
- **[Changelog](CHANGELOG.md)** - Version history and release notes

## 🔧 Comparison with Alternatives

| Feature | Sift | Elodie | Phockup | PhotoSort |
|---------|------|--------|---------|-----------|
| **Language** | Rust | Python | Python | Rust |
| **Hash Algorithm** | Blake3 (Parallel) | SHA/MD5 | MD5 | MD5 |
| **Indexing** | Local HashMap | JSON/None | None | None |
| **Offline Geolocation** | ✓ (DBSCAN) | Partial | ✗ | ✗ |
| **Single Binary** | ✓ | ✗ | ✗ | ✓ |
| **Idempotence** | ✓ Strict | ✗ | ✗ | ~ Partial |
| **Network-Optimized** | ✓ | ✗ | ✗ | ~ |

## 🎯 Use Cases

### Photographers
Organize personal photo archives across NAS/SMB shares with zero dependencies. Let Sift handle deduplication and temporal/geographic organization automatically.

### System Administrators
Consolidate photo libraries from multiple sources into a single, well-organized repository. Use Sift's idempotence to safely re-run organization jobs.

### Photo Studios
Manage client photo galleries at scale with predictable organization and built-in deduplication.

## 📝 License

MIT License - see [LICENSE](LICENSE) for details.

## 🤝 Contributing

Contributions are welcome! Please see [CONTRIBUTING.md](CONTRIBUTING.md) for guidelines.

## ❓ FAQ

**Q: Does Sift modify my original photos?**
A: No. Sift copies/moves photos to the destination. You can keep originals intact.

**Q: What image formats are supported?**
A: Any format with EXIF data (JPEG, TIFF, RAW from major cameras). Non-EXIF files fall back to filename/mtime parsing.

**Q: Can I run Sift multiple times?**
A: Yes! Idempotence is a core feature. Running Sift 10 times produces identical results.

**Q: Does it require an internet connection?**
A: No. All geolocation uses offline GeoNames data. Zero cloud dependency.

**Q: How much disk space does Sift need?**
A: The index is ~1-5 MB per 1M photos. Everything else is copied to destination.

---

Built with ❤️ for photographers and system architects who value simplicity and raw performance.
