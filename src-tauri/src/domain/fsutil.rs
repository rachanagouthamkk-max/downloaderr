//! Filename safety, duplicate handling and atomic finalisation.

use std::collections::HashSet;
use std::io;
use std::path::{Component, Path, PathBuf};

/// Extension appended to incomplete downloads.
pub const PART_EXTENSION: &str = "downloaderr-part";

/// Longest component we produce, leaving room for " (123)" and the
/// ".downloaderr-part" suffix inside the 255-byte limit of most filesystems.
const MAX_COMPONENT_BYTES: usize = 200;

const WINDOWS_RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Makes one remote name safe as a single path component on both Windows and
/// macOS. Never returns an empty string, "." or "..".
pub fn sanitize_component(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if (c as u32) < 0x20 || c == '\u{7f}' => '_',
            c => c,
        })
        .collect();

    // Windows strips trailing dots and spaces; leading spaces are confusing.
    while out.ends_with('.') || out.ends_with(' ') {
        out.pop();
    }
    let trimmed = out.trim_start_matches(' ');
    out = trimmed.to_string();

    if out.is_empty() || out == "." || out == ".." {
        out = "_".to_string();
    }

    let (stem, _ext) = split_extension(&out);
    let stem_upper = stem.to_ascii_uppercase();
    if WINDOWS_RESERVED.iter().any(|r| *r == stem_upper) {
        out = format!("_{out}");
    }

    truncate_preserving_extension(&out, MAX_COMPONENT_BYTES)
}

/// Splits "clip.final.MOV" into ("clip.final", Some("MOV")). Dotfiles such as
/// ".env" have no extension.
pub fn split_extension(name: &str) -> (&str, Option<&str>) {
    match name.rfind('.') {
        Some(0) | None => (name, None),
        Some(i) if i == name.len() - 1 => (name, None),
        Some(i) => (&name[..i], Some(&name[i + 1..])),
    }
}

fn truncate_preserving_extension(name: &str, max: usize) -> String {
    if name.len() <= max {
        return name.to_string();
    }
    let (stem, ext) = split_extension(name);
    let ext_part = ext.map(|e| format!(".{e}")).unwrap_or_default();
    if ext_part.len() >= max / 2 {
        return truncate_to_bytes(name, max).to_string();
    }
    let keep = max - ext_part.len();
    format!("{}{}", truncate_to_bytes(stem, keep), ext_part)
}

fn truncate_to_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Builds a safe relative path from cloud folder names and a file name.
pub fn safe_relative_path(folders: &[&str], file_name: &str) -> PathBuf {
    let mut p = PathBuf::new();
    for f in folders {
        if f.trim().is_empty() {
            continue;
        }
        p.push(sanitize_component(f));
    }
    p.push(sanitize_component(file_name));
    p
}

/// True when `rel` only contains normal components (no root, prefix, `..`).
pub fn is_safe_relative(rel: &Path) -> bool {
    !rel.as_os_str().is_empty() && rel.components().all(|c| matches!(c, Component::Normal(_)))
}

/// "Clip.MOV" -> "Clip (1).MOV" for n = 1.
pub fn numbered_name(name: &str, n: u32) -> String {
    let (stem, ext) = split_extension(name);
    match ext {
        Some(e) => format!("{stem} ({n}).{e}"),
        None => format!("{stem} ({n})"),
    }
}

/// Appends the part extension: "Clip.MOV" -> "Clip.MOV.downloaderr-part".
pub fn part_path_for(final_rel: &Path) -> PathBuf {
    let mut s = final_rel.as_os_str().to_os_string();
    s.push(".");
    s.push(PART_EXTENSION);
    PathBuf::from(s)
}

/// Case-insensitive name registry used to make duplicate cloud names unique
/// within one task (Google Drive allows two files with the same name).
#[derive(Default)]
pub struct NameRegistry {
    used: HashSet<String>,
}

impl NameRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn key(p: &Path) -> String {
        p.to_string_lossy().to_lowercase()
    }

    pub fn contains(&self, p: &Path) -> bool {
        self.used.contains(&Self::key(p))
    }

    pub fn insert(&mut self, p: &Path) {
        self.used.insert(Self::key(p));
    }

    /// Returns `rel` or the first numbered variant that is free, then
    /// reserves it.
    pub fn claim(&mut self, rel: &Path) -> PathBuf {
        let mut candidate = rel.to_path_buf();
        let name = rel
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "_".into());
        let mut n = 1;
        while self.contains(&candidate) {
            candidate = rel.with_file_name(numbered_name(&name, n));
            n += 1;
        }
        self.insert(&candidate);
        candidate
    }
}

/// First "name (n).ext" path in the same directory that does not exist.
pub fn unique_path(path: &Path, exists: impl Fn(&Path) -> bool) -> PathBuf {
    if !exists(path) {
        return path.to_path_buf();
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "_".into());
    let mut n = 1;
    loop {
        let candidate = path.with_file_name(numbered_name(&name, n));
        if !exists(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// Moves a finished part file into place. Existing files are only replaced
/// when `replace` is true (the user chose "Replace"); otherwise the file is
/// kept and a numbered name is used.
pub fn finalize(part: &Path, final_path: &Path, replace: bool) -> io::Result<PathBuf> {
    let target = if replace {
        if final_path.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "a folder with the same name already exists",
            ));
        }
        final_path.to_path_buf()
    } else {
        unique_path(final_path, |p| p.exists())
    };
    let mut attempt = 0u64;
    loop {
        match std::fs::rename(part, &target) {
            Ok(()) => return Ok(target),
            // Antivirus and indexing tools on Windows often open a file for a
            // moment right after it is written; wait briefly instead of failing.
            Err(e) if attempt < 10 && is_transient_lock(&e) => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(50 * attempt));
            }
            Err(e) => return Err(e),
        }
    }
}

/// True for the Windows errors raised while another program briefly holds a
/// file open (access denied, sharing violation, lock violation).
pub fn is_transient_lock(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(5) | Some(32) | Some(33))
}

/// Creates one folder if it isn't there yet. Returns `true` only when this
/// call created it, so that exactly one of several downloads starting at the
/// same moment records the folder as Downloaderr-created. A folder that
/// appears between the check and the creation is not an error.
pub fn create_dir_if_missing(path: &Path) -> io::Result<bool> {
    if path.is_dir() {
        return Ok(false);
    }
    match std::fs::create_dir(path) {
        Ok(()) => Ok(true),
        Err(e) if path.is_dir() && (e.kind() == io::ErrorKind::AlreadyExists || is_transient_lock(&e)) => {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_dir_if_missing_reports_only_the_creator() {
        let base = std::env::temp_dir().join(format!("dl-mkdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let dir = base.join("Shoot");
        assert!(create_dir_if_missing(&dir).unwrap());
        assert!(!create_dir_if_missing(&dir).unwrap());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn create_dir_if_missing_survives_simultaneous_starts() {
        for round in 0..20 {
            let base = std::env::temp_dir().join(format!("dl-race-{}-{round}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(&base).unwrap();
            let dir = base.join("Shoot");
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    let (d, b) = (dir.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        b.wait();
                        create_dir_if_missing(&d)
                    })
                })
                .collect();
            let results: Vec<bool> = handles.into_iter().map(|h| h.join().unwrap().unwrap()).collect();
            assert_eq!(results.iter().filter(|c| **c).count(), 1, "exactly one creator");
            std::fs::remove_dir_all(&base).unwrap();
        }
    }

    #[test]
    fn create_dir_if_missing_still_reports_real_errors() {
        let base = std::env::temp_dir().join(format!("dl-mkerr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("not-a-folder");
        std::fs::write(&file, b"x").unwrap();
        assert!(create_dir_if_missing(&file).is_err());
        assert!(create_dir_if_missing(&base.join("missing-parent").join("child")).is_err());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn sanitizes_illegal_characters() {
        assert_eq!(sanitize_component("a/b\\c:d*e?f\"g<h>i|j"), "a_b_c_d_e_f_g_h_i_j");
        assert_eq!(sanitize_component("tab\there"), "tab_here");
    }

    #[test]
    fn rejects_dot_names_and_empty() {
        assert_eq!(sanitize_component(".."), "_");
        assert_eq!(sanitize_component("."), "_");
        assert_eq!(sanitize_component(""), "_");
        assert_eq!(sanitize_component("   "), "_");
    }

    #[test]
    fn strips_trailing_dots_and_spaces() {
        assert_eq!(sanitize_component("Final cut. . "), "Final cut");
    }

    #[test]
    fn escapes_windows_reserved_names() {
        assert_eq!(sanitize_component("CON"), "_CON");
        assert_eq!(sanitize_component("nul.txt"), "_nul.txt");
        assert_eq!(sanitize_component("CONSOLE.txt"), "CONSOLE.txt");
    }

    #[test]
    fn keeps_unicode_and_extension_when_truncating() {
        let long = format!("{}.MOV", "é".repeat(300));
        let s = sanitize_component(&long);
        assert!(s.len() <= MAX_COMPONENT_BYTES);
        assert!(s.ends_with(".MOV"));
    }

    #[test]
    fn split_extension_cases() {
        assert_eq!(split_extension("clip.MOV"), ("clip", Some("MOV")));
        assert_eq!(split_extension("a.b.c"), ("a.b", Some("c")));
        assert_eq!(split_extension(".env"), (".env", None));
        assert_eq!(split_extension("noext"), ("noext", None));
        assert_eq!(split_extension("trailing."), ("trailing.", None));
    }

    #[test]
    fn relative_paths_are_safe() {
        let p = safe_relative_path(&["Project", "..", "Day 1"], "../../etc/passwd");
        assert!(is_safe_relative(&p));
        assert!(!p.components().any(|c| matches!(c, Component::ParentDir)));
        assert!(!is_safe_relative(Path::new("../x")));
        assert!(!is_safe_relative(Path::new("/abs")));
        assert!(!is_safe_relative(Path::new("")));
    }

    #[test]
    fn duplicate_names_get_numbers() {
        let mut reg = NameRegistry::new();
        assert_eq!(reg.claim(Path::new("A/clip.mov")), PathBuf::from("A/clip.mov"));
        assert_eq!(reg.claim(Path::new("A/Clip.MOV")), PathBuf::from("A/Clip (1).MOV"));
        assert_eq!(reg.claim(Path::new("A/clip.mov")), PathBuf::from("A/clip (2).mov"));
        assert_eq!(reg.claim(Path::new("B/clip.mov")), PathBuf::from("B/clip.mov"));
    }

    #[test]
    fn part_path_appends_extension() {
        assert_eq!(
            part_path_for(Path::new("A/Clip_001.MOV")),
            PathBuf::from("A/Clip_001.MOV.downloaderr-part")
        );
    }

    #[test]
    fn unique_path_skips_existing() {
        let taken: HashSet<PathBuf> = [PathBuf::from("x/a.txt"), PathBuf::from("x/a (1).txt")]
            .into_iter()
            .collect();
        let p = unique_path(Path::new("x/a.txt"), |p| taken.contains(p));
        assert_eq!(p, PathBuf::from("x/a (2).txt"));
    }

    #[test]
    fn finalize_never_overwrites_without_permission() {
        let dir = std::env::temp_dir().join(format!("dlr-fin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let existing = dir.join("a.txt");
        std::fs::write(&existing, b"user data").unwrap();
        let part = dir.join("a.txt.downloaderr-part");
        std::fs::write(&part, b"new").unwrap();

        let out = finalize(&part, &existing, false).unwrap();
        assert_eq!(out, dir.join("a (1).txt"));
        assert_eq!(std::fs::read(&existing).unwrap(), b"user data");
        assert_eq!(std::fs::read(&out).unwrap(), b"new");

        let part2 = dir.join("b.downloaderr-part");
        std::fs::write(&part2, b"replacement").unwrap();
        let out2 = finalize(&part2, &existing, true).unwrap();
        assert_eq!(out2, existing);
        assert_eq!(std::fs::read(&existing).unwrap(), b"replacement");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
