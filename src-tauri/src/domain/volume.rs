//! Drive identification helpers: path matching across platforms, drive type
//! labels and parsing `diskutil` output on macOS.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(std_only), derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(not(std_only), serde(rename_all = "snake_case"))]
pub enum DriveKind {
    InternalSsd,
    InternalHdd,
    ExternalSsd,
    ExternalHdd,
    External,
    Network,
    Local,
}

impl DriveKind {
    pub fn classify(removable: bool, ssd: Option<bool>, file_system: &str) -> DriveKind {
        let fs = file_system.to_ascii_lowercase();
        if ["smbfs", "nfs", "afpfs", "webdav", "cifs", "smb2", "smb"].iter().any(|n| fs == *n) {
            return DriveKind::Network;
        }
        match (removable, ssd) {
            (true, Some(true)) => DriveKind::ExternalSsd,
            (true, Some(false)) => DriveKind::ExternalHdd,
            (true, None) => DriveKind::External,
            (false, Some(true)) => DriveKind::InternalSsd,
            (false, Some(false)) => DriveKind::InternalHdd,
            (false, None) => DriveKind::Local,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DriveKind::InternalSsd => "Internal SSD",
            DriveKind::InternalHdd => "Internal HDD",
            DriveKind::ExternalSsd => "External SSD",
            DriveKind::ExternalHdd => "External HDD",
            DriveKind::External => "External drive",
            DriveKind::Network => "Network drive",
            DriveKind::Local => "Local drive",
        }
    }

    pub fn is_external(self) -> bool {
        matches!(self, DriveKind::ExternalSsd | DriveKind::ExternalHdd | DriveKind::External)
    }
}

/// Turns Windows verbatim paths produced by `canonicalize` (`\\?\C:\x`,
/// `\\?\UNC\server\share`) back into their ordinary form so they can be
/// compared with mount points. Other paths are returned unchanged.
pub fn simplify_path(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
            return PathBuf::from(rest.to_string());
        }
    }
    p.to_path_buf()
}

fn normalise(s: &str, case_insensitive: bool) -> String {
    let mut s = s.replace('\\', "/");
    while s.len() > 1 && s.ends_with('/') && !s.ends_with(":/") {
        s.pop();
    }
    if case_insensitive {
        s.to_lowercase()
    } else {
        s
    }
}

/// True when `path` is `mount` or inside it, comparing whole components.
pub fn is_within(path: &Path, mount: &Path, case_insensitive: bool) -> bool {
    let p = normalise(&simplify_path(path).to_string_lossy(), case_insensitive);
    let m = normalise(&simplify_path(mount).to_string_lossy(), case_insensitive);
    if p == m {
        return true;
    }
    if m.ends_with('/') {
        return p.starts_with(&m);
    }
    p.starts_with(&format!("{m}/"))
}

/// Picks the mount point that contains `path` (longest match wins).
pub fn best_mount<'a>(path: &Path, mounts: &'a [PathBuf], case_insensitive: bool) -> Option<&'a PathBuf> {
    mounts
        .iter()
        .filter(|m| is_within(path, m, case_insensitive))
        .max_by_key(|m| normalise(&m.to_string_lossy(), case_insensitive).len())
}

/// `path` relative to `mount` (empty when equal).
pub fn relative_to_mount(path: &Path, mount: &Path, case_insensitive: bool) -> Option<PathBuf> {
    if !is_within(path, mount, case_insensitive) {
        return None;
    }
    let p = simplify_path(path).to_string_lossy().replace('\\', "/");
    let m = normalise(&simplify_path(mount).to_string_lossy(), false);
    let rest = &p[m.len().min(p.len())..];
    let rest = rest.trim_start_matches('/');
    let mut out = PathBuf::new();
    for part in rest.split('/').filter(|s| !s.is_empty()) {
        out.push(part);
    }
    Some(out)
}

/// Reads `<key>NAME</key><string>VALUE</string>` from a plist.
pub fn plist_string_value(plist: &str, key: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let start = plist.find(&needle)? + needle.len();
    let rest = &plist[start..];
    let open = rest.find("<string>")?;
    // The value must be the very next element.
    if !rest[..open].trim().is_empty() {
        return None;
    }
    let value_start = open + "<string>".len();
    let close = rest[value_start..].find("</string>")?;
    let v = rest[value_start..value_start + close].trim();
    if v.is_empty() {
        None
    } else {
        Some(v.to_string())
    }
}

/// Fallback identity when the OS gives no volume UUID: label + capacity +
/// filesystem survive a change of drive letter or mount path.
pub fn fingerprint_id(label: &str, total_bytes: u64, file_system: &str) -> String {
    let clean: String = label
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    format!("fp:{clean}:{total_bytes}:{}", file_system.to_ascii_lowercase())
}

/// Mount points that never hold user downloads (macOS system volumes etc.).
pub fn is_system_mount(mount: &Path) -> bool {
    let s = mount.to_string_lossy();
    s.starts_with("/System/Volumes/")
        || s.starts_with("/private/var/vm")
        || s == "/dev"
        || s.starts_with("/boot")
        || s.starts_with("/snap/")
        || s.starts_with("/run/")
        || s.starts_with("/sys")
        || s.starts_with("/proc")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_drive_kinds() {
        assert_eq!(DriveKind::classify(true, Some(true), "exfat"), DriveKind::ExternalSsd);
        assert_eq!(DriveKind::classify(true, Some(false), "ntfs"), DriveKind::ExternalHdd);
        assert_eq!(DriveKind::classify(false, Some(true), "apfs"), DriveKind::InternalSsd);
        assert_eq!(DriveKind::classify(false, None, "apfs"), DriveKind::Local);
        assert_eq!(DriveKind::classify(false, Some(true), "smbfs"), DriveKind::Network);
        assert_eq!(DriveKind::ExternalSsd.label(), "External SSD");
    }

    #[test]
    fn simplifies_verbatim_paths() {
        assert_eq!(simplify_path(Path::new(r"\\?\C:\Users\a")), PathBuf::from(r"C:\Users\a"));
        assert_eq!(simplify_path(Path::new(r"\\?\UNC\srv\share\x")), PathBuf::from(r"\\srv\share\x"));
        assert_eq!(simplify_path(Path::new("/Volumes/SSD")), PathBuf::from("/Volumes/SSD"));
    }

    #[test]
    fn mount_matching_uses_whole_components() {
        assert!(is_within(Path::new("/Volumes/SSD/Projects"), Path::new("/Volumes/SSD"), false));
        assert!(!is_within(Path::new("/Volumes/SSD2/Projects"), Path::new("/Volumes/SSD"), false));
        assert!(is_within(Path::new("/Users/me"), Path::new("/"), false));
        assert!(is_within(Path::new(r"\\?\E:\Footage"), Path::new(r"E:\"), true));
        assert!(is_within(Path::new(r"e:\Footage"), Path::new(r"E:\"), true));
        assert!(!is_within(Path::new(r"F:\Footage"), Path::new(r"E:\"), true));
    }

    #[test]
    fn best_mount_picks_longest() {
        let mounts = vec![PathBuf::from("/"), PathBuf::from("/Volumes/SSD")];
        assert_eq!(
            best_mount(Path::new("/Volumes/SSD/a/b"), &mounts, false),
            Some(&PathBuf::from("/Volumes/SSD"))
        );
        assert_eq!(best_mount(Path::new("/Users/me"), &mounts, false), Some(&PathBuf::from("/")));
    }

    #[test]
    fn relative_paths_from_mounts() {
        assert_eq!(
            relative_to_mount(Path::new("/Volumes/SSD/Projects/Ad"), Path::new("/Volumes/SSD"), false),
            Some(PathBuf::from("Projects/Ad"))
        );
        assert_eq!(
            relative_to_mount(Path::new("/Volumes/SSD"), Path::new("/Volumes/SSD"), false),
            Some(PathBuf::new())
        );
        assert_eq!(
            relative_to_mount(Path::new(r"\\?\E:\Footage\Day1"), Path::new(r"E:\"), true),
            Some(PathBuf::from("Footage").join("Day1"))
        );
        assert_eq!(relative_to_mount(Path::new("/Users/me"), Path::new("/Volumes/SSD"), false), None);
    }

    #[test]
    fn reads_diskutil_plist() {
        let plist = "<dict>\n\t<key>VolumeName</key>\n\t<string>Untitled</string>\n\t<key>VolumeUUID</key>\n\t<string>8C2A-11E3</string>\n</dict>";
        assert_eq!(plist_string_value(plist, "VolumeUUID").as_deref(), Some("8C2A-11E3"));
        assert_eq!(plist_string_value(plist, "Missing"), None);
        let tricky = "<key>VolumeUUID</key><true/><string>x</string>";
        assert_eq!(plist_string_value(tricky, "VolumeUUID"), None);
    }

    #[test]
    fn fingerprints_are_stable() {
        assert_eq!(fingerprint_id("My SSD", 1000, "ExFAT"), "fp:My_SSD:1000:exfat");
    }
}
