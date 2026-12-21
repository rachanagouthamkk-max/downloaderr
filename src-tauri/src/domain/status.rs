//! Status and provider enums shared by the scheduler, the database and the UI.
//!
//! This module is dependency-free (std only) so it can be unit-tested in
//! isolation. Serde derives are only enabled in the real build.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(not(std_only), derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(not(std_only), serde(rename_all = "lowercase"))]
pub enum ProviderKind {
    Google,
    OneDrive,
}

impl ProviderKind {
    pub const ALL: [ProviderKind; 2] = [ProviderKind::Google, ProviderKind::OneDrive];

    /// Prefix used for task identifiers (G1, G2, O1 ...).
    pub fn prefix(self) -> char {
        match self {
            ProviderKind::Google => 'G',
            ProviderKind::OneDrive => 'O',
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ProviderKind::Google => "google",
            ProviderKind::OneDrive => "onedrive",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ProviderKind::Google => "Google Drive",
            ProviderKind::OneDrive => "OneDrive",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "google" => Some(ProviderKind::Google),
            "onedrive" => Some(ProviderKind::OneDrive),
            _ => None,
        }
    }
}

impl fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(not(std_only), derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(not(std_only), serde(rename_all = "snake_case"))]
pub enum TaskStatus {
    Downloading,
    Queued,
    PausedManual,
    PausedPriority,
    PausedNetwork,
    PausedStorage,
    PausedDrive,
    Completed,
    Failed,
    Cancelled,
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskStatus::Downloading => "downloading",
            TaskStatus::Queued => "queued",
            TaskStatus::PausedManual => "paused_manual",
            TaskStatus::PausedPriority => "paused_priority",
            TaskStatus::PausedNetwork => "paused_network",
            TaskStatus::PausedStorage => "paused_storage",
            TaskStatus::PausedDrive => "paused_drive",
            TaskStatus::Completed => "completed",
            TaskStatus::Failed => "failed",
            TaskStatus::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "downloading" => TaskStatus::Downloading,
            "queued" => TaskStatus::Queued,
            "paused_manual" => TaskStatus::PausedManual,
            "paused_priority" => TaskStatus::PausedPriority,
            "paused_network" => TaskStatus::PausedNetwork,
            "paused_storage" => TaskStatus::PausedStorage,
            "paused_drive" => TaskStatus::PausedDrive,
            "completed" => TaskStatus::Completed,
            "failed" => TaskStatus::Failed,
            "cancelled" => TaskStatus::Cancelled,
            _ => return None,
        })
    }

    /// Completed, failed and cancelled tasks never run again on their own.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
        )
    }

    /// Paused because of an external condition (network, storage, drive).
    pub fn is_condition_pause(self) -> bool {
        matches!(
            self,
            TaskStatus::PausedNetwork | TaskStatus::PausedStorage | TaskStatus::PausedDrive
        )
    }

    /// Paused automatically by the app (never by the user).
    pub fn is_auto_pause(self) -> bool {
        self == TaskStatus::PausedPriority || self.is_condition_pause()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(not(std_only), derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(not(std_only), serde(rename_all = "snake_case"))]
pub enum FileStatus {
    Queued,
    Downloading,
    Verifying,
    PausedManual,
    /// Resuming is impossible (remote changed / no range support): the user
    /// must allow a restart from zero.
    NeedsPermission,
    Completed,
    Failed,
    Cancelled,
    Skipped,
}

impl FileStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            FileStatus::Queued => "queued",
            FileStatus::Downloading => "downloading",
            FileStatus::Verifying => "verifying",
            FileStatus::PausedManual => "paused_manual",
            FileStatus::NeedsPermission => "needs_permission",
            FileStatus::Completed => "completed",
            FileStatus::Failed => "failed",
            FileStatus::Cancelled => "cancelled",
            FileStatus::Skipped => "skipped",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "queued" => FileStatus::Queued,
            "downloading" => FileStatus::Downloading,
            "verifying" => FileStatus::Verifying,
            "paused_manual" => FileStatus::PausedManual,
            "needs_permission" => FileStatus::NeedsPermission,
            "completed" => FileStatus::Completed,
            "failed" => FileStatus::Failed,
            "cancelled" => FileStatus::Cancelled,
            "skipped" => FileStatus::Skipped,
            _ => return None,
        })
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            FileStatus::Completed | FileStatus::Failed | FileStatus::Cancelled | FileStatus::Skipped
        )
    }

    /// Files that still want bytes and may be scheduled without user input.
    pub fn is_pending(self) -> bool {
        matches!(
            self,
            FileStatus::Queued | FileStatus::Downloading | FileStatus::Verifying
        )
    }

    /// Files whose remaining bytes count against a task's storage needs.
    pub fn counts_towards_remaining(self) -> bool {
        !self.is_terminal()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_status_round_trips() {
        for s in [
            TaskStatus::Downloading,
            TaskStatus::Queued,
            TaskStatus::PausedManual,
            TaskStatus::PausedPriority,
            TaskStatus::PausedNetwork,
            TaskStatus::PausedStorage,
            TaskStatus::PausedDrive,
            TaskStatus::Completed,
            TaskStatus::Failed,
            TaskStatus::Cancelled,
        ] {
            assert_eq!(TaskStatus::parse(s.as_str()), Some(s));
        }
    }

    #[test]
    fn file_status_round_trips() {
        for s in [
            FileStatus::Queued,
            FileStatus::Downloading,
            FileStatus::Verifying,
            FileStatus::PausedManual,
            FileStatus::NeedsPermission,
            FileStatus::Completed,
            FileStatus::Failed,
            FileStatus::Cancelled,
            FileStatus::Skipped,
        ] {
            assert_eq!(FileStatus::parse(s.as_str()), Some(s));
        }
    }

    #[test]
    fn provider_prefixes() {
        assert_eq!(ProviderKind::Google.prefix(), 'G');
        assert_eq!(ProviderKind::OneDrive.prefix(), 'O');
        assert_eq!(ProviderKind::parse("onedrive"), Some(ProviderKind::OneDrive));
    }
}
