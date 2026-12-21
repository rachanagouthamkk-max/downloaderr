//! Drive discovery, free space and stable drive identity.
//!
//! Drives are identified by the operating system's volume identity (the
//! volume GUID path on Windows, the APFS/HFS volume UUID on macOS), so an
//! external drive is recognised again when it comes back under another drive
//! letter or mount path. If the OS gives no identity, a fingerprint of label,
//! capacity and filesystem is used.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;

use crate::domain::volume::{best_mount, fingerprint_id, is_system_mount, DriveKind};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VolumeInfo {
    pub id: String,
    pub label: String,
    pub mount_point: PathBuf,
    pub total: u64,
    pub available: u64,
    pub kind: DriveKind,
    pub kind_label: String,
}

pub trait VolumeProbe: Send + Sync {
    /// Currently mounted volumes (may block briefly; call off the UI thread).
    fn volumes(&self) -> Vec<VolumeInfo>;
}

/// Windows and macOS (APFS default) compare paths case-insensitively.
pub const CASE_INSENSITIVE_PATHS: bool = cfg!(any(windows, target_os = "macos"));

pub fn find_volume<'a>(vols: &'a [VolumeInfo], path: &Path) -> Option<&'a VolumeInfo> {
    let mounts: Vec<PathBuf> = vols.iter().map(|v| v.mount_point.clone()).collect();
    let best = best_mount(path, &mounts, CASE_INSENSITIVE_PATHS)?.clone();
    vols.iter().find(|v| v.mount_point == best)
}

pub struct SystemVolumes {
    ids: Mutex<HashMap<String, String>>,
}

impl SystemVolumes {
    pub fn new() -> Self {
        SystemVolumes {
            ids: Mutex::new(HashMap::new()),
        }
    }
}

impl Default for SystemVolumes {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(windows)]
fn platform_volume_id(mount: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetVolumeNameForVolumeMountPointW;

    let mut wide: Vec<u16> = mount.as_os_str().encode_wide().collect();
    if wide.last() != Some(&(b'\\' as u16)) {
        wide.push(b'\\' as u16);
    }
    wide.push(0);
    let mut buf = [0u16; 80];
    // SAFETY: `wide` is NUL-terminated and `buf` is a valid writable buffer
    // whose length is passed to the call.
    let ok = unsafe { GetVolumeNameForVolumeMountPointW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if ok == 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..len]);
    if s.is_empty() {
        None
    } else {
        Some(format!("win:{s}"))
    }
}

#[cfg(target_os = "macos")]
fn platform_volume_id(mount: &Path) -> Option<String> {
    use crate::domain::volume::plist_string_value;
    let out = std::process::Command::new("/usr/sbin/diskutil")
        .arg("info")
        .arg("-plist")
        .arg(mount)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    plist_string_value(&text, "VolumeUUID")
        .or_else(|| plist_string_value(&text, "DiskUUID"))
        .map(|u| format!("mac:{u}"))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn platform_volume_id(_mount: &Path) -> Option<String> {
    None
}

fn display_label(name: &str, mount: &Path, kind: DriveKind) -> String {
    let n = name.trim();
    if !n.is_empty() && n != "/" {
        return n.to_string();
    }
    let m = mount.to_string_lossy();
    let m = m.trim_end_matches(['\\', '/']);
    if m.is_empty() {
        kind.label().to_string()
    } else if cfg!(windows) {
        format!("{} ({m})", kind.label())
    } else {
        m.to_string()
    }
}

impl VolumeProbe for SystemVolumes {
    fn volumes(&self) -> Vec<VolumeInfo> {
        let disks = sysinfo::Disks::new_with_refreshed_list();
        let mut ids = self.ids.lock().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<VolumeInfo> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for d in disks.list() {
            let mount = d.mount_point().to_path_buf();
            if is_system_mount(&mount) {
                continue;
            }
            let name = d.name().to_string_lossy().to_string();
            let fs = d.file_system().to_string_lossy().to_string();
            let ssd = match d.kind() {
                sysinfo::DiskKind::SSD => Some(true),
                sysinfo::DiskKind::HDD => Some(false),
                _ => None,
            };
            let kind = DriveKind::classify(d.is_removable(), ssd, &fs);
            let total = d.total_space();
            let fingerprint = fingerprint_id(&name, total, &fs);
            // Cache per (mount, fingerprint) so a different drive mounted at
            // the same path is never mistaken for the previous one.
            let cache_key = format!("{}|{fingerprint}", mount.to_string_lossy());
            let id = match ids.get(&cache_key) {
                Some(id) => id.clone(),
                None => {
                    let id = platform_volume_id(&mount).unwrap_or_else(|| fingerprint.clone());
                    ids.insert(cache_key, id.clone());
                    id
                }
            };
            if !seen.insert(id.clone()) {
                continue;
            }
            out.push(VolumeInfo {
                id,
                label: display_label(&name, &mount, kind),
                mount_point: mount,
                total,
                available: d.available_space(),
                kind,
                kind_label: kind.label().to_string(),
            });
        }
        out
    }
}
