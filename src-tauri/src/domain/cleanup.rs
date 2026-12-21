//! Safe deletion of Downloaderr's own incomplete files after cancellation.
//!
//! Only a file that
//!   * is recorded in Downloaderr's database for the cancelled item,
//!   * has the `.downloaderr-part` extension,
//!   * resolves (after following symlinked folders) inside the task's
//!     destination folder, and
//!   * is a regular file, not a symlink or folder,
//! is ever removed. Completed files, the destination folder and anything else
//! in it are never touched. Nothing here talks to a cloud provider.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::fsutil::{is_safe_relative, PART_EXTENSION};

#[derive(Debug, PartialEq, Eq)]
pub enum CleanupOutcome {
    Deleted,
    /// Nothing to delete (never created or already removed).
    AlreadyGone,
    /// The destination folder is not reachable (e.g. drive disconnected).
    DestinationUnavailable,
}

#[derive(Debug)]
pub enum CleanupError {
    NotAPartFile,
    OutsideDestination,
    NotARegularFile,
    Io(io::Error),
}

impl std::fmt::Display for CleanupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CleanupError::NotAPartFile => write!(f, "refused: not a Downloaderr partial file"),
            CleanupError::OutsideDestination => write!(f, "refused: path is outside the download folder"),
            CleanupError::NotARegularFile => write!(f, "refused: not a regular file"),
            CleanupError::Io(e) => write!(f, "could not delete partial file: {e}"),
        }
    }
}

impl From<io::Error> for CleanupError {
    fn from(e: io::Error) -> Self {
        CleanupError::Io(e)
    }
}

fn has_part_extension(p: &Path) -> bool {
    let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let suffix = format!(".{PART_EXTENSION}");
    name.len() > suffix.len() && name.ends_with(&suffix)
}

/// Validates that `part_rel` (relative to `dest_root`, as stored in the
/// database) names a Downloaderr partial file inside `dest_root`, and returns
/// its canonical absolute path.
pub fn verify_part_path(dest_root: &Path, part_rel: &Path) -> Result<PathBuf, CleanupError> {
    if !is_safe_relative(part_rel) {
        return Err(CleanupError::OutsideDestination);
    }
    if !has_part_extension(part_rel) {
        return Err(CleanupError::NotAPartFile);
    }
    let root = dest_root.canonicalize()?;
    let candidate = root.join(part_rel);
    let parent = candidate.parent().ok_or(CleanupError::OutsideDestination)?;
    let parent = parent.canonicalize()?;
    if !parent.starts_with(&root) {
        return Err(CleanupError::OutsideDestination);
    }
    let file_name = candidate.file_name().ok_or(CleanupError::NotAPartFile)?;
    let full = parent.join(file_name);
    let meta = std::fs::symlink_metadata(&full)?;
    if !meta.file_type().is_file() {
        return Err(CleanupError::NotARegularFile);
    }
    Ok(full)
}

/// Deletes a verified partial file. Retries briefly because antivirus tools
/// and indexers on Windows can hold a just-closed file for a moment.
pub fn delete_part(dest_root: &Path, part_rel: &Path) -> Result<CleanupOutcome, CleanupError> {
    if !dest_root.exists() {
        return Ok(CleanupOutcome::DestinationUnavailable);
    }
    let full = match verify_part_path(dest_root, part_rel) {
        Ok(p) => p,
        Err(CleanupError::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(CleanupOutcome::AlreadyGone)
        }
        Err(e) => return Err(e),
    };
    let mut last_err = None;
    for attempt in 0..8u64 {
        match std::fs::remove_file(&full) {
            Ok(()) => return Ok(CleanupOutcome::Deleted),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(CleanupOutcome::AlreadyGone),
            Err(e) => {
                last_err = Some(e);
                std::thread::sleep(Duration::from_millis(60 * (attempt + 1)));
            }
        }
    }
    Err(CleanupError::Io(last_err.unwrap_or_else(|| io::Error::other("unknown error"))))
}

/// Removes folders Downloaderr created for a task, deepest first, but only
/// when they are empty. `remove_dir` refuses non-empty folders, so files the
/// user put there are always kept. The destination root itself is never
/// removed.
pub fn remove_created_dirs(dest_root: &Path, created: &[PathBuf]) -> usize {
    let Ok(root) = dest_root.canonicalize() else {
        return 0;
    };
    let mut dirs: Vec<&PathBuf> = created.iter().filter(|d| is_safe_relative(d)).collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    let mut removed = 0;
    for rel in dirs {
        let full = root.join(rel);
        let Ok(canon) = full.canonicalize() else { continue };
        if canon == root || !canon.starts_with(&root) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&canon) else { continue };
        if !meta.is_dir() {
            continue;
        }
        if std::fs::remove_dir(&canon).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "dlr-cleanup-{}-{}-{}",
                tag,
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn deletes_only_the_recorded_partial_file() {
        let t = TempDir::new("only");
        let root = &t.0;
        fs::create_dir_all(root.join("Project")).unwrap();
        fs::write(root.join("Project/Clip_001.MOV.downloaderr-part"), b"partial").unwrap();
        fs::write(root.join("Project/Clip_002.MOV"), b"completed").unwrap();
        fs::write(root.join("unrelated.txt"), b"user file").unwrap();

        let out = delete_part(root, Path::new("Project/Clip_001.MOV.downloaderr-part")).unwrap();
        assert_eq!(out, CleanupOutcome::Deleted);
        assert!(!root.join("Project/Clip_001.MOV.downloaderr-part").exists());
        assert!(root.join("Project/Clip_002.MOV").exists(), "completed file kept");
        assert!(root.join("unrelated.txt").exists(), "unrelated file kept");
        assert!(root.exists(), "destination kept");
    }

    #[test]
    fn refuses_files_without_part_extension() {
        let t = TempDir::new("ext");
        fs::write(t.0.join("Clip.MOV"), b"completed").unwrap();
        let err = delete_part(&t.0, Path::new("Clip.MOV")).unwrap_err();
        assert!(matches!(err, CleanupError::NotAPartFile));
        assert!(t.0.join("Clip.MOV").exists());
        let err = delete_part(&t.0, Path::new(".downloaderr-part")).unwrap_err();
        assert!(matches!(err, CleanupError::NotAPartFile));
    }

    #[test]
    fn refuses_path_traversal() {
        let outer = TempDir::new("trav");
        let root = outer.0.join("dest");
        fs::create_dir_all(&root).unwrap();
        fs::write(outer.0.join("victim.downloaderr-part"), b"x").unwrap();
        let err = delete_part(&root, Path::new("../victim.downloaderr-part")).unwrap_err();
        assert!(matches!(err, CleanupError::OutsideDestination));
        assert!(outer.0.join("victim.downloaderr-part").exists());
        let abs = outer.0.join("victim.downloaderr-part");
        let err = delete_part(&root, &abs).unwrap_err();
        assert!(matches!(err, CleanupError::OutsideDestination));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_folder_escaping_destination() {
        let outer = TempDir::new("link");
        let root = outer.0.join("dest");
        let elsewhere = outer.0.join("elsewhere");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(elsewhere.join("a.downloaderr-part"), b"x").unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("sub")).unwrap();
        let err = delete_part(&root, Path::new("sub/a.downloaderr-part")).unwrap_err();
        assert!(matches!(err, CleanupError::OutsideDestination));
        assert!(elsewhere.join("a.downloaderr-part").exists());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlink_part_file() {
        let outer = TempDir::new("flink");
        let root = outer.0.join("dest");
        fs::create_dir_all(&root).unwrap();
        fs::write(outer.0.join("target.txt"), b"precious").unwrap();
        std::os::unix::fs::symlink(outer.0.join("target.txt"), root.join("x.downloaderr-part")).unwrap();
        let err = delete_part(&root, Path::new("x.downloaderr-part")).unwrap_err();
        assert!(matches!(err, CleanupError::NotARegularFile));
        assert!(outer.0.join("target.txt").exists());
    }

    #[test]
    fn missing_part_is_already_gone() {
        let t = TempDir::new("gone");
        let out = delete_part(&t.0, Path::new("never.downloaderr-part")).unwrap();
        assert_eq!(out, CleanupOutcome::AlreadyGone);
        let out = delete_part(&t.0, Path::new("nofolder/never.downloaderr-part")).unwrap();
        assert_eq!(out, CleanupOutcome::AlreadyGone);
    }

    #[test]
    fn unavailable_destination_is_reported_not_deleted() {
        let t = TempDir::new("unavail");
        let missing = t.0.join("unplugged-drive");
        let out = delete_part(&missing, Path::new("a.downloaderr-part")).unwrap();
        assert_eq!(out, CleanupOutcome::DestinationUnavailable);
    }

    #[test]
    fn removes_only_empty_created_dirs() {
        let t = TempDir::new("dirs");
        let root = &t.0;
        fs::create_dir_all(root.join("Proj/Day1")).unwrap();
        fs::create_dir_all(root.join("Proj/Day2")).unwrap();
        fs::write(root.join("Proj/Day2/keep.MOV"), b"done").unwrap();
        let created = vec![
            PathBuf::from("Proj"),
            PathBuf::from("Proj/Day1"),
            PathBuf::from("Proj/Day2"),
        ];
        let n = remove_created_dirs(root, &created);
        assert_eq!(n, 1);
        assert!(!root.join("Proj/Day1").exists());
        assert!(root.join("Proj/Day2/keep.MOV").exists());
        assert!(root.join("Proj").exists());
        assert!(root.exists());
    }
}
