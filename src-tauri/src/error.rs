//! User-facing errors. Every error that reaches the UI carries a short code
//! for logic and a plain-language message for people.

use serde::Serialize;

use crate::domain::cleanup::CleanupError;
use crate::domain::status::ProviderKind;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppError {
    pub code: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<ProviderKind>,
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        AppError {
            code,
            message: message.into(),
            provider: None,
        }
    }

    pub fn with_provider(mut self, p: ProviderKind) -> Self {
        self.provider = Some(p);
        self
    }

    pub fn internal(detail: impl std::fmt::Display) -> Self {
        AppError::new("internal", format!("Something went wrong: {detail}"))
    }

    pub fn not_found(what: &str) -> Self {
        AppError::new("not_found", format!("{what} no longer exists."))
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        AppError::new("invalid", message)
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AppError {}

impl From<rusqlite::Error> for AppError {
    fn from(e: rusqlite::Error) -> Self {
        AppError::new("database", format!("The download database could not be updated ({e})."))
    }
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        AppError::new("io", format!("A file operation failed: {e}"))
    }
}

impl From<CleanupError> for AppError {
    fn from(e: CleanupError) -> Self {
        AppError::new("cleanup", e.to_string())
    }
}

impl From<serde_json::Error> for AppError {
    fn from(e: serde_json::Error) -> Self {
        AppError::internal(e)
    }
}

/// Debug-only diagnostics. Never pass tokens or sharing links to this.
#[macro_export]
macro_rules! dlog {
    ($($arg:tt)*) => {
        if cfg!(debug_assertions) {
            eprintln!("[downloaderr] {}", format!($($arg)*));
        }
    };
}
