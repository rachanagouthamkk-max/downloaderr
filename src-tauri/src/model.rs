//! In-memory records for tasks and files (mirrored in SQLite) and the views
//! sent to the UI.

use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::domain::status::{FileStatus, ProviderKind, TaskStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChecksumKind {
    Md5,
    Sha1,
    Sha256,
    QuickXor,
}

impl ChecksumKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ChecksumKind::Md5 => "md5",
            ChecksumKind::Sha1 => "sha1",
            ChecksumKind::Sha256 => "sha256",
            ChecksumKind::QuickXor => "quickxor",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "md5" => Some(ChecksumKind::Md5),
            "sha1" => Some(ChecksumKind::Sha1),
            "sha256" => Some(ChecksumKind::Sha256),
            "quickxor" => Some(ChecksumKind::QuickXor),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checksum {
    pub kind: ChecksumKind,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConflictPolicy {
    Rename,
    Skip,
    Replace,
}

#[derive(Debug, Clone)]
pub struct TaskRec {
    pub id: i64,
    pub code: String,
    pub name: String,
    pub provider: ProviderKind,
    pub account_id: Option<String>,
    /// Absolute destination folder (last known mount path).
    pub dest_root: PathBuf,
    pub volume_id: String,
    pub volume_label: String,
    /// `dest_root` relative to the drive's mount point, used to find the
    /// folder again when a drive comes back under a different path/letter.
    pub volume_rel: PathBuf,
    pub position: f64,
    pub status: TaskStatus,
    pub error: Option<String>,
    pub replace_existing: bool,
    pub created_at: i64,
    pub completed_at: Option<i64>,
    /// File ids in download order.
    pub file_ids: Vec<i64>,
}

#[derive(Debug, Clone)]
pub struct FileRec {
    pub id: i64,
    pub task_id: i64,
    pub position: i64,
    pub remote_id: String,
    pub drive_id: Option<String>,
    pub resource_key: Option<String>,
    pub name: String,
    /// Folder location in the cloud, e.g. "Video project/Day 1".
    pub remote_path: String,
    /// Path under `dest_root` where the finished file goes.
    pub local_rel: PathBuf,
    pub mime_type: Option<String>,
    pub size: Option<u64>,
    pub checksum: Option<Checksum>,
    pub version: Option<String>,
    pub export_mime: Option<String>,
    pub thumbnail: Option<String>,
    pub status: FileStatus,
    pub downloaded: u64,
    pub attempts: u32,
    pub error: Option<String>,
    pub restart_approved: bool,
    pub completed_at: Option<i64>,
    /// Runtime only: earliest time the next retry may start.
    pub retry_at: Option<Instant>,
}

impl FileRec {
    /// Cancelled and skipped files are not part of the task any more.
    pub fn counts(&self) -> bool {
        !matches!(self.status, FileStatus::Cancelled | FileStatus::Skipped)
    }

    pub fn remaining(&self) -> u64 {
        if self.status.is_terminal() {
            return 0;
        }
        self.size.map(|s| s.saturating_sub(self.downloaded)).unwrap_or(0)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileView {
    pub id: i64,
    pub task_id: i64,
    pub name: String,
    pub remote_path: String,
    pub local_path: String,
    pub mime_type: Option<String>,
    pub size: Option<u64>,
    pub downloaded: u64,
    pub status: FileStatus,
    pub error: Option<String>,
    pub attempts: u32,
    pub retry_in_ms: Option<u64>,
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskView {
    pub id: i64,
    pub code: String,
    pub name: String,
    pub provider: ProviderKind,
    pub status: TaskStatus,
    pub error: Option<String>,
    pub destination: String,
    pub volume_label: String,
    pub created_at: i64,
    pub completed_at: Option<i64>,
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
    pub size_known: bool,
    pub total_files: usize,
    pub completed_files: usize,
    pub active_files: usize,
    pub failed_files: usize,
    pub files: Vec<FileView>,
}

impl FileRec {
    pub fn view(&self, dest_root: &std::path::Path, now: Instant) -> FileView {
        FileView {
            id: self.id,
            task_id: self.task_id,
            name: self.name.clone(),
            remote_path: self.remote_path.clone(),
            local_path: dest_root.join(&self.local_rel).to_string_lossy().to_string(),
            mime_type: self.mime_type.clone(),
            size: self.size,
            downloaded: if self.status == FileStatus::Completed {
                self.size.unwrap_or(self.downloaded)
            } else {
                self.downloaded
            },
            status: self.status,
            error: self.error.clone(),
            attempts: self.attempts,
            retry_in_ms: self
                .retry_at
                .filter(|at| *at > now)
                .map(|at| at.duration_since(now).as_millis() as u64),
            thumbnail: self.thumbnail.clone(),
        }
    }
}

/// Byte and file totals for a task, computed from downloaded bytes (never by
/// averaging per-file percentages).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
    pub size_known: bool,
    pub total_files: usize,
    pub completed_files: usize,
    pub active_files: usize,
    pub failed_files: usize,
}

pub fn totals<'a>(files: impl Iterator<Item = &'a FileRec>) -> Totals {
    let mut t = Totals {
        size_known: true,
        ..Totals::default()
    };
    for f in files {
        if !f.counts() {
            continue;
        }
        t.total_files += 1;
        match f.size {
            Some(s) => {
                t.total_bytes += s;
                t.downloaded_bytes += if f.status == FileStatus::Completed {
                    s
                } else {
                    f.downloaded.min(s)
                };
            }
            None => {
                t.size_known = false;
                t.downloaded_bytes += f.downloaded;
            }
        }
        match f.status {
            FileStatus::Completed => t.completed_files += 1,
            FileStatus::Downloading | FileStatus::Verifying => t.active_files += 1,
            FileStatus::Failed => t.failed_files += 1,
            _ => {}
        }
    }
    t
}

/// A connected cloud account. Tokens are never part of this struct.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub provider: ProviderKind,
    pub email: String,
    pub display_name: Option<String>,
    pub added_at: i64,
}

pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
