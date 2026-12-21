//! Typed events from the backend to the UI.

use serde::Serialize;

pub const TASK_UPSERT: &str = "task-upsert";
pub const TASK_REMOVED: &str = "task-removed";
pub const TASK_ORDER: &str = "task-order";
pub const PROGRESS: &str = "progress";
pub const NETWORK: &str = "network";
pub const STORAGE: &str = "storage";
pub const TOAST: &str = "toast";
pub const SETTINGS: &str = "settings";
pub const ACCOUNTS: &str = "accounts";

/// Where events go. The Tauri implementation forwards them to the window;
/// tests record them.
pub trait EventSink: Send + Sync {
    fn emit_json(&self, event: &str, payload: serde_json::Value);
    /// Native OS notification (only called when the user enabled them).
    fn native_notification(&self, title: &str, body: &str);
}

pub fn emit<T: Serialize>(sink: &dyn EventSink, event: &str, payload: &T) {
    match serde_json::to_value(payload) {
        Ok(v) => sink.emit_json(event, v),
        Err(e) => crate::dlog!("could not serialise event {event}: {e}"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Toast {
    pub kind: &'static str,
    pub level: Level,
    pub title: String,
    pub message: String,
    /// Also show as a native desktop notification (if enabled).
    #[serde(skip)]
    pub native: bool,
}

impl Toast {
    pub fn new(kind: &'static str, level: Level, title: impl Into<String>, message: impl Into<String>) -> Self {
        Toast {
            kind,
            level,
            title: title.into(),
            message: message.into(),
            native: false,
        }
    }

    pub fn native(mut self) -> Self {
        self.native = true;
        self
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileProgressView {
    pub id: i64,
    pub task_id: i64,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub speed: f64,
    pub eta: Option<u64>,
    pub verifying: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskProgressView {
    pub id: i64,
    pub downloaded: u64,
    pub total: u64,
    pub size_known: bool,
    pub speed: f64,
    pub eta: Option<u64>,
    pub active_files: usize,
    pub completed_files: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressEvent {
    pub tasks: Vec<TaskProgressView>,
    pub files: Vec<FileProgressView>,
}
