//! User settings, persisted as JSON in the SQLite `settings` table.

use serde::{Deserialize, Serialize};

use crate::domain::scheduler::{Limits, Mode};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// "light" | "dark" | "system"
    pub theme: String,
    pub default_destination: Option<String>,
    pub mode: Mode,
    pub max_tasks: u32,
    pub max_files_per_task: u32,
    pub max_total_files: u32,
    /// KiB per second; 0 = unlimited.
    pub speed_limit_kib: u64,
    pub retry_attempts: u32,
    pub auto_resume: bool,
    pub notifications: bool,
    /// Free space to always keep on a destination drive, in MiB.
    pub reserve_mib: u64,
    pub restore_queue: bool,
    pub show_completed: bool,
    /// Set by "Pause all", cleared by "Resume all". Not edited in Settings.
    pub global_paused: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: "system".into(),
            default_destination: None,
            mode: Mode::Sequential,
            max_tasks: 2,
            max_files_per_task: 3,
            max_total_files: 4,
            speed_limit_kib: 0,
            retry_attempts: 5,
            auto_resume: true,
            notifications: true,
            reserve_mib: 2048,
            restore_queue: true,
            show_completed: true,
            global_paused: false,
        }
    }
}

impl Settings {
    /// Clamps values to safe ranges so a bad value can't overwhelm the
    /// connection, the drive or the provider.
    pub fn sanitized(mut self) -> Self {
        if !matches!(self.theme.as_str(), "light" | "dark" | "system") {
            self.theme = "system".into();
        }
        self.max_tasks = self.max_tasks.clamp(1, 8);
        self.max_files_per_task = self.max_files_per_task.clamp(1, 8);
        self.max_total_files = self.max_total_files.clamp(1, 16);
        self.retry_attempts = self.retry_attempts.clamp(0, 20);
        self.reserve_mib = self.reserve_mib.min(1024 * 1024);
        if let Some(d) = &self.default_destination {
            if d.trim().is_empty() {
                self.default_destination = None;
            }
        }
        self
    }

    pub fn limits(&self) -> Limits {
        Limits {
            mode: self.mode,
            max_tasks: self.max_tasks as usize,
            max_files_per_task: self.max_files_per_task as usize,
            max_total_files: self.max_total_files as usize,
        }
    }

    pub fn speed_limit_bytes(&self) -> u64 {
        self.speed_limit_kib.saturating_mul(1024)
    }

    pub fn reserve_bytes(&self) -> u64 {
        self.reserve_mib.saturating_mul(1024 * 1024)
    }
}
