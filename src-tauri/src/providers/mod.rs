//! Cloud storage providers.
//!
//! Each provider implements [`CloudProvider`]. Adding a new service means
//! implementing the trait, teaching `domain::links::detect` its URLs and
//! registering it in `lib.rs`; the engine, queue and UI work unchanged.

pub mod google;
pub mod onedrive;

use std::time::Duration;

use async_trait::async_trait;
use serde::Serialize;

use crate::domain::links::LinkTarget;
use crate::domain::status::ProviderKind;
use crate::model::Checksum;

/// Credentials for one API call: a bearer token, or none for public access.
#[derive(Clone, Debug, Default)]
pub struct Creds {
    pub token: Option<String>,
}

impl Creds {
    pub fn bearer(token: String) -> Self {
        Creds { token: Some(token) }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteItem {
    pub id: String,
    #[serde(skip)]
    pub drive_id: Option<String>,
    #[serde(skip)]
    pub resource_key: Option<String>,
    pub name: String,
    pub is_folder: bool,
    pub mime_type: Option<String>,
    pub size: Option<u64>,
    /// Cloud folder names from the shared root down to this item's parent.
    pub path: Vec<String>,
    pub parent_id: Option<String>,
    pub thumbnail: Option<String>,
    #[serde(skip)]
    pub checksum: Option<Checksum>,
    #[serde(skip)]
    pub version: Option<String>,
    #[serde(skip)]
    pub export_mime: Option<String>,
    pub downloadable: bool,
    /// Short explanation shown in the browser ("Exported as .docx").
    pub note: Option<String>,
    pub modified: Option<String>,
    pub child_count: Option<u64>,
}

impl RemoteItem {
    pub fn remote_ref(&self) -> RemoteRef {
        RemoteRef {
            id: self.id.clone(),
            drive_id: self.drive_id.clone(),
            resource_key: self.resource_key.clone(),
            export_mime: self.export_mime.clone(),
        }
    }

    /// Path components for this folder's children.
    pub fn child_path(&self) -> Vec<String> {
        let mut p = self.path.clone();
        p.push(self.name.clone());
        p
    }
}

/// Enough information to fetch a file again later (stored per task file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteRef {
    pub id: String,
    pub drive_id: Option<String>,
    pub resource_key: Option<String>,
    pub export_mime: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub items: Vec<RemoteItem>,
    pub next_page_token: Option<String>,
}

/// Where and how to fetch a file's bytes right now.
#[derive(Debug, Clone)]
pub struct DownloadSource {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub size: Option<u64>,
    /// Content version used to detect remote changes before resuming.
    pub version: Option<String>,
    pub supports_range: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderError {
    /// Sign-in needed (no account, or the token was rejected).
    AuthRequired,
    AccessDenied(String),
    NotFound,
    RateLimited { retry_after: Option<Duration> },
    QuotaExceeded(String),
    Unavailable(String),
    Network(String),
    Invalid(String),
    NotConfigured(String),
}

impl ProviderError {
    /// Errors that mean "this identity can't see the item": try another
    /// account, or ask the user to sign in.
    pub fn is_access(&self) -> bool {
        matches!(
            self,
            ProviderError::AuthRequired | ProviderError::AccessDenied(_) | ProviderError::NotFound
        )
    }

    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            ProviderError::RateLimited { .. } | ProviderError::Unavailable(_) | ProviderError::Network(_)
        )
    }

    pub fn user_message(&self, provider: ProviderKind) -> String {
        let name = provider.display_name();
        match self {
            ProviderError::AuthRequired => format!("Sign in to {name} to continue."),
            ProviderError::AccessDenied(m) => m.clone(),
            ProviderError::NotFound => {
                "This file or folder doesn't exist, or it isn't shared with your account.".into()
            }
            ProviderError::RateLimited { .. } => {
                format!("{name} is limiting requests right now. Downloaderr will retry automatically.")
            }
            ProviderError::QuotaExceeded(m) => m.clone(),
            ProviderError::Unavailable(_) => format!("{name} is temporarily unavailable. Try again shortly."),
            ProviderError::Network(_) => "Couldn't reach the internet. Check your connection.".into(),
            ProviderError::Invalid(m) => format!("{name} returned an unexpected response: {m}"),
            ProviderError::NotConfigured(m) => m.clone(),
        }
    }
}

pub(crate) fn network_error(e: &reqwest::Error) -> ProviderError {
    if e.is_timeout() {
        ProviderError::Network("timed out".into())
    } else if e.is_decode() {
        ProviderError::Invalid("unreadable response".into())
    } else {
        ProviderError::Network("connection failed".into())
    }
}

pub(crate) fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(crate::domain::http::parse_retry_after)
}

#[async_trait]
pub trait CloudProvider: Send + Sync {
    fn kind(&self) -> ProviderKind;

    /// Whether links can be opened without signing in.
    fn supports_anonymous(&self) -> bool;

    /// Looks up the file or folder a pasted link points to.
    async fn resolve(&self, target: &LinkTarget, creds: &Creds) -> Result<RemoteItem, ProviderError>;

    /// One page of a folder's children.
    async fn list_children(
        &self,
        folder: &RemoteItem,
        page_token: Option<&str>,
        creds: &Creds,
    ) -> Result<Page, ProviderError>;

    /// Fresh download URL and current metadata for a file.
    async fn download_source(&self, file: &RemoteRef, creds: &Creds) -> Result<DownloadSource, ProviderError>;
}

/// Runs `f` up to three times, backing off on transient provider errors.
pub async fn with_retries<T, F, Fut>(mut f: F) -> Result<T, ProviderError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, ProviderError>>,
{
    let mut attempt = 0u32;
    loop {
        match f().await {
            Ok(v) => return Ok(v),
            Err(e) if e.is_transient() && attempt < 3 => {
                attempt += 1;
                let wait = match &e {
                    ProviderError::RateLimited { retry_after: Some(d) } => (*d).min(Duration::from_secs(30)),
                    _ => Duration::from_millis(500 * 2u64.pow(attempt)),
                };
                tokio::time::sleep(wait).await;
            }
            Err(e) => return Err(e),
        }
    }
}
