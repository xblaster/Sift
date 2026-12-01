//! Move journal and undo.
//!
//! Every move of an already filed photo (into an event declared after the
//! fact) is written to `.sift/journal-YYYYMMDD-HHMMSS.tsv` **before** the
//! rename (`PREVU`) and confirmed after it (`FAIT`). The file is plain TSV so
//! it can be read and repaired by hand:
//!
//! ```text
//! PREVU	2025/07/Alice/A_1.jpg	2025/2025-07 Sea/A_1.jpg	<blake3>
//! FAIT	2025/07/Alice/A_1.jpg	2025/2025-07 Sea/A_1.jpg	<blake3>
//! ```
//!
//! `sift undo <journal>` walks the planned moves backwards and puts every file
//! whose content is unchanged back where it was.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use crate::hash;
use crate::index::Index;
use crate::library::{self, SIFT_DIR};

/// One planned move read from a journal.
#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    pub from: String,
    pub to: String,
    pub hash: String,
}

/// An open journal being written.
pub struct Journal {
    path: PathBuf,
    file: File,
}

impl Journal {
    /// Creates a new timestamped journal in `<root>/.sift/`.
    pub fn create(root: &Path) -> io::Result<Journal> {
        let dir = root.join(SIFT_DIR);
        fs::create_dir_all(&dir)?;
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let mut path = dir.join(format!("journal-{}.tsv", stamp));
        let mut n = 1;
        while path.exists() {
            path = dir.join(format!("journal-{}-{}.tsv", stamp, n));
            n += 1;
        }
        let file = OpenOptions::new().create_new(true).append(true).open(&path)?;
        Ok(Journal { path, file })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn write(&mut self, kind: &str, m: &Move) -> io::Result<()> {
        writeln!(self.file, "{}\t{}\t{}\t{}", kind, m.from, m.to, m.hash)?;
        self.file.flush()?;
        self.file.sync_data()
    }

    /// Records a move before it happens.
    pub fn planned(&mut self, m: &Move) -> io::Result<()> {
        self.write("PREVU", m)
    }

    /// Confirms a move after the rename succeeded.
    pub fn done(&mut self, m: &Move) -> io::Result<()> {
        self.write("FAIT", m)
    }
}

/// Reads the planned moves of a journal, in writing order.
pub fn read_moves(path: &Path) -> io::Result<Vec<Move>> {
    let reader = BufReader::new(File::open(path)?);
    let mut moves = Vec::new();
    for line in reader.lines() {
        let line = line?;
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() == 4 && parts[0] == "PREVU" {
            moves.push(Move {
                from: parts[1].to_string(),
                to: parts[2].to_string(),
                hash: parts[3].to_string(),
            });
        }
    }
    Ok(moves)
}

/// Moves one library file, journaled: `PREVU` line, rename, `FAIT` line.
/// Updates the index entry and the file's stamp.
pub fn journaled_move(
    root: &Path,
    journal: &mut Journal,
    index: &mut Index,
    m: &Move,
) -> io::Result<()> {
    let from = library::from_key(root, &m.from);
    let to = library::from_key(root, &m.to);
    journal.planned(m)?;
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::rename(&from, &to)?;
    journal.done(m)?;
    move_index_record(index, &from, &to, &m.hash, &m.to);
    Ok(())
}

fn move_index_record(index: &mut Index, from: &Path, to: &Path, hash: &str, to_key: &str) {
    index.set_entry_path(hash, to_key.to_string());
    if let Some(stamp) = index.remove_stamp(&from.to_string_lossy()) {
        index.add_stamp(to.to_string_lossy().to_string(), stamp.size, stamp.mtime_secs);
    }
}

/// Result of an undo.
#[derive(Debug, Default, PartialEq)]
pub struct UndoReport {
    /// Files put back to their previous path
    pub restored: usize,
    /// Moves that never happened (file still at its previous path)
    pub not_moved: usize,
    /// Files left in place: content changed, missing, or previous path taken
    pub left: Vec<String>,
}

/// Library root of a journal stored in `<root>/.sift/`.
pub fn root_of(journal: &Path) -> io::Result<PathBuf> {
    journal
        .parent()
        .filter(|d| d.file_name().map(|n| n == SIFT_DIR).unwrap_or(false))
        .and_then(|d| d.parent())
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{:?} is not inside a library's {} folder", journal, SIFT_DIR),
            )
        })
}

/// Undoes a journal: every moved file whose content still matches is put
/// back to its previous path, newest move first. The index is updated.
pub fn undo(journal_path: &Path, index: &mut Index) -> io::Result<UndoReport> {
    let root = root_of(journal_path)?;
    let mut report = UndoReport::default();
    for m in read_moves(journal_path)?.into_iter().rev() {
        let from = library::from_key(&root, &m.from);
        let to = library::from_key(&root, &m.to);

        let at_new = to.is_file() && hash::hash_file(&to).map(|h| h.to_hex().to_string() == m.hash).unwrap_or(false);
        if !at_new {
            let at_old = from.is_file()
                && hash::hash_file(&from).map(|h| h.to_hex().to_string() == m.hash).unwrap_or(false);
            if at_old {
                report.not_moved += 1;
            } else {
                eprintln!("Left in place (changed or missing): {}", m.to);
                report.left.push(m.to.clone());
            }
            continue;
        }
        if from.exists() {
            eprintln!("Left in place (previous path now taken): {}", m.to);
            report.left.push(m.to.clone());
            continue;
        }
        if let Some(parent) = from.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&to, &from)?;
        move_index_record(index, &to, &from, &m.hash, &m.from);
        report.restored += 1;
        // Remove the folders the undo emptied (place subfolder, event folder)
        let mut dir = to.parent();
        while let Some(d) = dir {
            if d == root.as_path() || !d.starts_with(&root) || fs::remove_dir(d).is_err() {
                break;
            }
            dir = d.parent();
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, key: &str, content: &[u8]) -> String {
        let p = library::from_key(root, key);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, content).unwrap();
        hash::hash_bytes(content).to_hex().to_string()
    }

    fn mv(from: &str, to: &str, hash: &str) -> Move {
        Move { from: from.into(), to: to.into(), hash: hash.into() }
    }

    #[test]
    fn move_then_undo_restores_file_and_index() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let h = put(root, "2025/07/Alice/A_1.jpg", b"one");
        let mut index = Index::new();
        index.add_entry(h.clone(), "2025/07/Alice/A_1.jpg".into());

        let mut j = Journal::create(root).unwrap();
        let m = mv("2025/07/Alice/A_1.jpg", "2025/2025-07 Sea/Lyon/A_1.jpg", &h);
        journaled_move(root, &mut j, &mut index, &m).unwrap();
        assert!(library::from_key(root, &m.to).exists());
        assert_eq!(index.get_entry(&h).unwrap().file_path, m.to);

        let report = undo(j.path(), &mut index).unwrap();
        assert_eq!(report.restored, 1);
        assert!(library::from_key(root, &m.from).exists());
        assert!(!library::from_key(root, "2025/2025-07 Sea").exists(), "emptied event and place folders removed");
        assert!(library::from_key(root, "2025").is_dir(), "non-empty parents kept");
        assert_eq!(index.get_entry(&h).unwrap().file_path, m.from);
    }

    #[test]
    fn interrupted_move_leaves_a_consistent_journal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let h1 = put(root, "2025/07/Alice/A_1.jpg", b"one");
        let h2 = put(root, "2025/07/Alice/A_2.jpg", b"two");
        let mut index = Index::new();
        let mut j = Journal::create(root).unwrap();

        // First move completes
        journaled_move(root, &mut j, &mut index, &mv("2025/07/Alice/A_1.jpg", "2025/E/A_1.jpg", &h1)).unwrap();
        // Second is interrupted after PREVU, before the rename
        j.planned(&mv("2025/07/Alice/A_2.jpg", "2025/E/A_2.jpg", &h2)).unwrap();

        let moves = read_moves(j.path()).unwrap();
        assert_eq!(moves.len(), 2);
        let report = undo(j.path(), &mut index).unwrap();
        assert_eq!(report.restored, 1);
        assert_eq!(report.not_moved, 1);
        assert!(report.left.is_empty());
        assert!(library::from_key(root, "2025/07/Alice/A_1.jpg").exists());
        assert!(library::from_key(root, "2025/07/Alice/A_2.jpg").exists());
    }

    #[test]
    fn changed_file_is_left_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let h = put(root, "2025/07/Alice/A_1.jpg", b"one");
        let mut index = Index::new();
        let mut j = Journal::create(root).unwrap();
        journaled_move(root, &mut j, &mut index, &mv("2025/07/Alice/A_1.jpg", "2025/E/A_1.jpg", &h)).unwrap();
        fs::write(library::from_key(root, "2025/E/A_1.jpg"), b"edited").unwrap();

        let report = undo(j.path(), &mut index).unwrap();
        assert_eq!(report.restored, 0);
        assert_eq!(report.left, vec!["2025/E/A_1.jpg".to_string()]);
        assert!(library::from_key(root, "2025/E/A_1.jpg").exists());
    }

    #[test]
    fn journal_outside_sift_folder_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("journal.tsv");
        fs::write(&p, "").unwrap();
        assert!(undo(&p, &mut Index::new()).is_err());
    }
}
